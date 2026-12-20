// The console's heap (horizon_malloc.c, horizon_heap.c, horizon_mremap.c) under many threads, on a
// PC. Run by ps4/shim/test/run.sh.
#define _GNU_SOURCE
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <unistd.h>

#define BLOCK ((size_t)8 << 20)

void *memalign(size_t align, size_t size);
void orbis_log(const char *format, ...) { (void)format; }

static char g_area[(size_t)4 << 30] __attribute__((aligned(0x4000)));
static size_t g_heap;

// Steps of the heap follow each other, as in orbis-compat's blocks of 128 MiB: free memory there
// joins into one piece, which one thread at a time can hold.
void *__mmap(void *address, size_t length, int protection, int flags, int fd, long offset) {
    (void)address, (void)protection, (void)flags, (void)fd, (void)offset;
    if (length != BLOCK) return (void *)syscall(SYS_mmap, NULL, length, 3, 0x22, -1, 0L);
    size_t at = __atomic_fetch_add(&g_heap, length, __ATOMIC_SEQ_CST);
    if (at + length > sizeof(g_area)) return (void *)-1;
    for (int i = 0; i < 5; ++i) { // the console clears memory slowly
        memset(g_area + at, 0, length);
        __asm__ volatile("" ::: "memory");
    }
    return g_area + at;
}
int __munmap(void *address, size_t length) { return (int)syscall(SYS_munmap, address, length); }

enum { THREADS = 8, PIECES = 2000 };

static void fail(const char *what) {
    (void)!write(2, what, strlen(what));
    _exit(1);
}

// Every way to get and drop memory, checking that no piece is given out twice or not cleared.
static void *mixed(void *seed) {
    unsigned long x = (unsigned long)seed * 7919 + 1;
    unsigned char **piece = calloc(PIECES, sizeof(*piece));
    size_t *size = calloc(PIECES, sizeof(*size));
    for (int round = 0; round < 400000; ++round) {
        x ^= x << 13, x ^= x >> 7, x ^= x << 17;
        size_t i = x % PIECES, want = 1 + (x >> 32) % ((x >> 20) % 100 < 98 ? 600 : 300000);
        unsigned char mark = (unsigned char)(i ^ (unsigned long)seed);
        unsigned char *p = piece[i];
        if (p && (p[0] != mark || p[size[i] / 2] != mark || p[size[i] - 1] != mark)) {
            fail("malloc: a piece was overwritten\n");
        }
        switch ((x >> 16) & 3) {
        case 0: free(p); piece[i] = NULL; continue;
        case 1:
            p = realloc(p, want);
            if (piece[i] && p[0] != mark) fail("malloc: realloc lost a piece's contents\n");
            break;
        case 2: {
            size_t align = (size_t)8 << (x >> 18) % 12;
            free(p);
            p = memalign(align, want);
            if ((size_t)p % align) fail("malloc: memalign gave an unaligned piece\n");
            break;
        }
        default:
            free(p);
            p = calloc(1, want);
            for (size_t k = 0; k < want; k += 97) {
                if (p[k]) fail("malloc: calloc gave a piece that isn't clear\n");
            }
        }
        memset(p, mark, want);
        piece[i] = p, size[i] = want;
    }
    for (int i = 0; i < PIECES; ++i) free(piece[i]);
    free(piece), free(size);
    return NULL;
}

static size_t g_needed;
// What loading does: most pieces stay.
static void *growing(void *seed) {
    unsigned long x = (unsigned long)seed * 104729 + 1;
    size_t needed = 0;
    for (int round = 0; round < 250000; ++round) {
        x ^= x << 13, x ^= x >> 7, x ^= x << 17;
        size_t want = (x >> 32) % 400 + 8;
        char *p = malloc(want);
        p[0] = 1;
        needed += want + 48; // at most, with its header and rounding
        if (x & 1) free(malloc((x >> 20) % 20000 + 1));
    }
    __atomic_add_fetch(&g_needed, needed, __ATOMIC_SEQ_CST);
    return NULL;
}

static void run(void *(*body)(void *)) {
    pthread_t threads[THREADS];
    for (long i = 0; i < THREADS; ++i) pthread_create(&threads[i], NULL, body, (void *)(i + 1));
    for (int i = 0; i < THREADS; ++i) pthread_join(threads[i], NULL);
}

int main(void) {
    run(mixed);
    size_t before = g_heap;
    run(growing);
    size_t grown = g_heap - before;
    if (grown > g_needed + (size_t)THREADS * BLOCK) {
        printf("malloc: the heap grew by %zu MiB for %zu MiB\n", grown >> 20, g_needed >> 20);
        return 1;
    }
    printf("malloc: ok, %zu MiB for at most %zu MiB\n", grown >> 20, g_needed >> 20);
}
