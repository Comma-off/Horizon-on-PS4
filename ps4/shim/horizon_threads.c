// Where threads get their stacks.
//
// The console takes them from its flexible memory: about 417 MiB, and the program itself is 200 of
// them, while the game's threads ask for 8 MiB each. This gives every thread a stack from direct
// memory, of which there are gigabytes, and keeps it for a later thread. All threads pass here: orbis-compat's
// pthread_create, which Rust and C both call, ends in scePthreadCreate.
//
// A stack may be used again only when its thread is truly gone, and only a join says so. So a
// "detached" thread stays joinable and is joined here, some time after its function returned.
//
// Stacks aren't the only limit. Each thread's copy of the thread-local variables comes out of a
// small pool inside libkernel, and scePthreadCreate fails with AGAIN once that is used up. With
// 73 KiB of them the game got some 18 threads, so big ones belong on the heap (build.sh checks).

#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#ifdef HORIZON_THREADS_HOST_TEST
#include "host_stubs.h"
#else
#include <orbis/libkernel.h>
int32_t flexible_available(size_t *size) __asm__("sceKernelAvailableFlexibleMemorySize");
#endif

void horizon_ps4_log(const char *line); // horizon_diag.c

typedef void *(*Entry)(void *);
int __real_scePthreadCreate(pthread_t *, const pthread_attr_t *, Entry, void *, const char *);
int __real_pthread_join(pthread_t, void **);
int __real_pthread_detach(pthread_t);

#define PAGE ((size_t)0x4000)
#define STACKS 512
// After a detached thread's function returns, its thread-local destructors still run. Joining it
// only later means never waiting for them.
#define SETTLE_US 1000000
// The game stops when a thread doesn't start, so wait a while for others to end.
#define AGAIN ((int)0x80020023)
#define PATIENCE_US 5000000

enum { UNUSED, FREE, RUNNING, DETACHED, JOINING };

static struct Stack {
    char *base; // the guard page
    size_t size; // with the guard page
    int state;
    int has_thread;
    pthread_t thread;
    Entry entry;
    void *argument;
    uint64_t returned; // process time, or 0
} g_stacks[STACKS];
static pthread_mutex_t g_lock = PTHREAD_MUTEX_INITIALIZER;

static void *run(void *pointer) {
    struct Stack *stack = pointer;
    pthread_mutex_lock(&g_lock); // a thread may detach itself before its creator goes on
    stack->thread = pthread_self();
    stack->has_thread = 1;
    pthread_mutex_unlock(&g_lock);
    void *result = stack->entry(stack->argument);
    __atomic_store_n(&stack->returned, sceKernelGetProcessTime() | 1, __ATOMIC_RELEASE);
    return result;
}

static void release(struct Stack *stack) {
    pthread_mutex_lock(&g_lock);
    stack->has_thread = 0;
    stack->state = FREE;
    pthread_mutex_unlock(&g_lock);
}

static void join_the_detached(uint64_t settle) {
    for (int i = 0; i < STACKS; ++i) {
        struct Stack *stack = &g_stacks[i];
        pthread_mutex_lock(&g_lock);
        uint64_t returned = __atomic_load_n(&stack->returned, __ATOMIC_ACQUIRE);
        int over = stack->state == DETACHED && returned
                   && sceKernelGetProcessTime() > returned + settle;
        if (over) stack->state = JOINING;
        pthread_mutex_unlock(&g_lock);
        if (over && __real_pthread_join(stack->thread, NULL) == 0) release(stack);
    }
}

// Returns a stack of at least `size` usable bytes in the state RUNNING, or NULL.
static struct Stack *take(size_t size) {
    size = ((size + PAGE - 1) & ~(PAGE - 1)) + PAGE;
    struct Stack *best = NULL, *unused = NULL;
    pthread_mutex_lock(&g_lock);
    for (int i = 0; i < STACKS; ++i) {
        struct Stack *stack = &g_stacks[i];
        if (stack->state == UNUSED && !unused) unused = stack;
        if (stack->state == FREE && stack->size >= size && (!best || stack->size < best->size)) {
            best = stack;
        }
    }
    struct Stack *stack = best ? best : unused;
    if (stack) {
        stack->returned = 0;
        stack->has_thread = 0;
        stack->state = RUNNING;
    }
    pthread_mutex_unlock(&g_lock);
    if (best || !stack) return stack;

    off_t offset = 0;
    void *base = NULL;
    int rc = sceKernelAllocateDirectMemory(0, sceKernelGetDirectMemorySize(), size, PAGE,
                                           0, &offset); // 0: ordinary cached memory
    if (rc >= 0) {
        rc = sceKernelMapDirectMemory(&base, size, 3, 0, offset, PAGE); // 3: read and write
        if (rc < 0) sceKernelReleaseDirectMemory(offset, size);
    }
    if (rc < 0) {
        char line[96];
        snprintf(line, sizeof(line), "No memory for a thread's stack of %zu KiB: %x", size / 1024,
                 (unsigned)rc);
        horizon_ps4_log(line);
        pthread_mutex_lock(&g_lock);
        stack->state = UNUSED;
        pthread_mutex_unlock(&g_lock);
        return NULL;
    }
    // So that a stack overflow crashes here, not in someone else's memory.
    (void)sceKernelMprotect(base, PAGE, 0);
    stack->base = base;
    stack->size = size;
    return stack;
}

// What is left of libkernel's own pool. Looked up by name, so that a firmware without it still runs
// the game. Nobody documents it: it either returns the size or writes it, and this takes both.
static long long pool_left(void) {
    static unsigned long long (*meter)(void *, unsigned long long, unsigned long long);
    static int looked;
    if (!looked) {
        void *found = NULL;
        if (sceKernelDlsym(0x2001, "sceKernelInternalMemoryGetAvailableSize", &found) == 0) {
            meter = (unsigned long long (*)(void *, unsigned long long, unsigned long long))found;
        }
        looked = 1;
    }
    if (!meter) return -1;
    unsigned long long room[8] = {0};
    unsigned long long returned = meter(room, sizeof(room), 0);
    return (long long)(room[0] ? room[0] : returned);
}

static void report(const char *what) {
    int running = 0;
    size_t held = 0, flexible = 0;
    pthread_mutex_lock(&g_lock);
    for (int i = 0; i < STACKS; ++i) {
        running += g_stacks[i].state >= RUNNING;
        if (g_stacks[i].state != UNUSED) held += g_stacks[i].size;
    }
    pthread_mutex_unlock(&g_lock);
    (void)flexible_available(&flexible);
    char line[200];
    snprintf(line, sizeof(line),
             "%s. %d threads on our stacks (%zu MiB), %zu MiB of flexible memory left, thread pool %lld",
             what, running, held >> 20, flexible >> 20, pool_left());
    horizon_ps4_log(line);
}

int __wrap_scePthreadCreate(pthread_t *thread, const pthread_attr_t *attributes, Entry entry,
                            void *argument, const char *name) {
    join_the_detached(SETTLE_US);
    size_t size = 0;
    int detached = 0;
    if (!attributes || pthread_attr_getstacksize(attributes, &size) != 0 || size == 0
        || pthread_attr_getdetachstate(attributes, &detached) != 0
        || detached == PTHREAD_CREATE_DETACHED) {
        return __real_scePthreadCreate(thread, attributes, entry, argument, name);
    }
    struct Stack *stack = take(size);
    if (stack) {
        stack->entry = entry;
        stack->argument = argument;
        pthread_attr_t own;
        int rc = pthread_attr_init(&own);
        if (rc == 0) {
            rc = pthread_attr_setstack(&own, stack->base + PAGE, stack->size - PAGE);
            if (rc == 0) rc = __real_scePthreadCreate(thread, &own, run, stack, name);
            if (rc == AGAIN) {
                uint64_t start = sceKernelGetProcessTime(), now = start;
                while (rc == AGAIN && now - start < PATIENCE_US) {
                    join_the_detached(SETTLE_US / 20);
                    sceKernelUsleep(5000);
                    rc = __real_scePthreadCreate(thread, &own, run, stack, name);
                    now = sceKernelGetProcessTime();
                }
                char what[80];
                snprintf(what, sizeof(what), "Waited %llu ms for room for a thread",
                         (unsigned long long)(now - start) / 1000);
                report(what);
            }
            pthread_attr_destroy(&own);
        }
        static int created;
        if (rc == 0) {
            // (`run` may not have started, and may even have finished and been joined by now.)
            pthread_mutex_lock(&g_lock);
            if (stack->state == RUNNING && !stack->has_thread) {
                stack->thread = *thread;
                stack->has_thread = 1;
            }
            pthread_mutex_unlock(&g_lock);
            // 1, 2, 4, 8 ...: enough to see how it grows.
            int n = __atomic_add_fetch(&created, 1, __ATOMIC_RELAXED);
            if ((n & (n - 1)) == 0) {
                char what[48];
                snprintf(what, sizeof(what), "%d threads started so far", n);
                report(what);
            }
            return 0;
        }
        release(stack);
        char what[64];
        snprintf(what, sizeof(what), "A thread didn't start on our stack: %x", (unsigned)rc);
        report(what);
    }
    int rc = __real_scePthreadCreate(thread, attributes, entry, argument, name);
    if (rc != 0) {
        char what[64];
        snprintf(what, sizeof(what), "A thread didn't start: %x", (unsigned)rc);
        report(what);
    }
    return rc;
}

static struct Stack *stack_of(pthread_t thread, int next) {
    struct Stack *found = NULL;
    pthread_mutex_lock(&g_lock);
    for (int i = 0; i < STACKS && !found; ++i) {
        struct Stack *stack = &g_stacks[i];
        if (stack->state == RUNNING && stack->has_thread && pthread_equal(stack->thread, thread)) {
            stack->state = next;
            found = stack;
        }
    }
    pthread_mutex_unlock(&g_lock);
    return found;
}

int __wrap_pthread_join(pthread_t thread, void **result) {
    struct Stack *stack = stack_of(thread, JOINING);
    int rc = __real_pthread_join(thread, result);
    if (stack) {
        if (rc == 0) {
            release(stack);
        } else {
            pthread_mutex_lock(&g_lock);
            stack->state = RUNNING;
            pthread_mutex_unlock(&g_lock);
        }
    }
    return rc;
}

int __wrap_pthread_detach(pthread_t thread) {
    return stack_of(thread, DETACHED) ? 0 : __real_pthread_detach(thread);
}

// Rust's threads ask this as they start, and stop the game when the answer is none. That is what
// libkernel says of a stack it was given, though `take` made a guard page just below it, which is
// where Rust expects one.
int horizon_rs_pthread_attr_getguardsize(const pthread_attr_t *attributes, size_t *size) {
    int rc = pthread_attr_getguardsize(attributes, size);
    if (rc == 0 && *size == 0) *size = PAGE;
    return rc;
}
