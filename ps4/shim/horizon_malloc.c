// The SDK's malloc, with the fix musl made to it later.
//
// The SDK has musl's old allocator. When a thread splits or joins a free block, it takes the block
// off the lists for a moment. Another thread that looks just then finds no free memory and grows
// the heap. Steps of the heap
// follow each other here, so free memory joins into one piece that threads keep taking from each
// other, and the heap grows without need. musl 1.2.1 fixed that with one lock
// around splitting and joining, which is what this file has.
//
// Everything malloc.o and memalign.o define in the SDK's libc.a is defined here, so the linker
// takes neither. Tested on a computer by ps4/shim/test/malloc.c.
//
// From musl, https://musl.libc.org
// Copyright © 2005-2020 Rich Felker, et al.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy of this software and
// associated documentation files (the "Software"), to deal in the Software without restriction,
// including without limitation the rights to use, copy, modify, merge, publish, distribute,
// sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all copies or
// substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT
// NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
// NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

#include <errno.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#define HIDDEN __attribute__((visibility("hidden")))

void *__mmap(void *address, size_t length, int protection, int flags, int fd, long offset);
int __munmap(void *address, size_t length);
HIDDEN void *__mremap(void *old, size_t old_length, size_t new_length, int flags, ...);
HIDDEN void *__expand_heap(size_t *size);

void *malloc(size_t n);
void free(void *p);
struct chunk;
HIDDEN void __bin_chunk(struct chunk *self);

struct chunk {
    size_t psize, csize;
    struct chunk *next, *prev;
};

struct bin {
    int lock;
    struct chunk *head;
    struct chunk *tail;
};

#define PAGE ((size_t)0x4000)
#define SIZE_ALIGN (4 * sizeof(size_t))
#define SIZE_MASK (-SIZE_ALIGN)
#define OVERHEAD (2 * sizeof(size_t))
#define MMAP_THRESHOLD (0x1c00 * SIZE_ALIGN)
#define DONTCARE 16
#define C_INUSE ((size_t)1)

#define CHUNK_SIZE(c) ((c)->csize & -2)
#define CHUNK_PSIZE(c) ((c)->psize & -2)
#define PREV_CHUNK(c) ((struct chunk *)((char *)(c) - CHUNK_PSIZE(c)))
#define NEXT_CHUNK(c) ((struct chunk *)((char *)(c) + CHUNK_SIZE(c)))
#define MEM_TO_CHUNK(p) ((struct chunk *)((char *)(p) - OVERHEAD))
#define CHUNK_TO_MEM(c) ((void *)((char *)(c) + OVERHEAD))
#define BIN_TO_CHUNK(i) (MEM_TO_CHUNK(&mal.bins[i].head))
#define IS_MMAPPED(c) (!((c)->csize & C_INUSE))

static struct {
    uint64_t binmap;
    struct bin bins[64];
    int split_merge_lock;
} mal;

HIDDEN int __malloc_replaced;

#ifdef __ORBIS__
int sceKernelUsleep(unsigned microseconds);
#else
int usleep(unsigned microseconds);
#define sceKernelUsleep usleep
#endif

// Nothing here may allocate, and the SDK's own lock waits on a futex, which the console lacks.
// After a short spin it sleeps rather than yields, so that a thread of a lower priority that holds
// the lock gets to run.
static inline void lock(int *lk) {
    unsigned spins = 0;
    while (__atomic_exchange_n(lk, 1, __ATOMIC_ACQUIRE)) {
        do {
            if (++spins % 256) __builtin_ia32_pause();
            else sceKernelUsleep(20);
        } while (__atomic_load_n(lk, __ATOMIC_RELAXED));
    }
}

static inline void unlock(int *lk) { __atomic_store_n(lk, 0, __ATOMIC_RELEASE); }

static inline void lock_bin(int i) {
    lock(&mal.bins[i].lock);
    if (!mal.bins[i].head) mal.bins[i].head = mal.bins[i].tail = BIN_TO_CHUNK(i);
}

static inline void unlock_bin(int i) { unlock(&mal.bins[i].lock); }

static inline uint64_t binmap(void) { return __atomic_load_n(&mal.binmap, __ATOMIC_ACQUIRE); }

static const unsigned char bin_tab[60] = {
                    32,33,34,35,36,36,37,37,38,38,39,39,
    40,40,40,40,41,41,41,41,42,42,42,42,43,43,43,43,
    44,44,44,44,44,44,44,44,45,45,45,45,45,45,45,45,
    46,46,46,46,46,46,46,46,47,47,47,47,47,47,47,47,
};

static int bin_index(size_t x) {
    x = x / SIZE_ALIGN - 1;
    if (x <= 32) return x;
    if (x < 512) return bin_tab[x / 8 - 4];
    if (x > 0x1c00) return 63;
    return bin_tab[x / 128 - 4] + 16;
}

static int bin_index_up(size_t x) {
    x = x / SIZE_ALIGN - 1;
    if (x <= 32) return x;
    x--;
    if (x < 512) return bin_tab[x / 8 - 4] + 1;
    return bin_tab[x / 128 - 4] + 17;
}

// Called with `split_merge_lock` held.
static struct chunk *expand_heap(size_t n) {
    static void *end;

    // `n` already counts the caller's own overhead, but if the heap can't be extended in place,
    // an extra zero-sized sentinel chunk needs room.
    n += SIZE_ALIGN;
    char *p = __expand_heap(&n);
    if (!p) return NULL;

    struct chunk *w;
    // If not just expanding existing space, a new sentinel chunk goes below the allocated space.
    if (p != end) {
        n -= SIZE_ALIGN;
        p += SIZE_ALIGN;
        w = MEM_TO_CHUNK(p);
        w->psize = 0 | C_INUSE;
    }

    // The new end of the heap, and its footer.
    end = p + n;
    w = MEM_TO_CHUNK(end);
    w->psize = n | C_INUSE;
    w->csize = 0 | C_INUSE;

    // The header, which may be new or replace a sentinel at the old end.
    w = MEM_TO_CHUNK(p);
    w->csize = n | C_INUSE;
    return w;
}

static int adjust_size(size_t *n) {
    // The result of a pointer difference must fit in ptrdiff_t.
    if (*n - 1 > PTRDIFF_MAX - SIZE_ALIGN - PAGE) {
        if (*n) {
            errno = ENOMEM;
            return -1;
        }
        *n = SIZE_ALIGN;
        return 0;
    }
    *n = (*n + OVERHEAD + SIZE_ALIGN - 1) & SIZE_MASK;
    return 0;
}

static void unbin(struct chunk *c, int i) {
    if (c->prev == c->next) __atomic_and_fetch(&mal.binmap, ~(1ULL << i), __ATOMIC_SEQ_CST);
    c->prev->next = c->next;
    c->next->prev = c->prev;
    c->csize |= C_INUSE;
    NEXT_CHUNK(c)->psize |= C_INUSE;
}

static void bin_chunk(struct chunk *self, int i) {
    self->next = BIN_TO_CHUNK(i);
    self->prev = mal.bins[i].tail;
    self->next->prev = self;
    self->prev->next = self;
    if (self->prev == BIN_TO_CHUNK(i)) {
        __atomic_or_fetch(&mal.binmap, 1ULL << i, __ATOMIC_SEQ_CST);
    }
}

// Called with `split_merge_lock` held. Gives back what `self` has beyond `n`.
static void trim(struct chunk *self, size_t n) {
    size_t n1 = CHUNK_SIZE(self);
    if (n >= n1 - DONTCARE) return;

    struct chunk *next = NEXT_CHUNK(self);
    struct chunk *split = (struct chunk *)((char *)self + n);

    split->psize = n | C_INUSE;
    split->csize = n1 - n;
    next->psize = n1 - n;
    self->csize = n | C_INUSE;

    int i = bin_index(n1 - n);
    lock_bin(i);
    bin_chunk(split, i);
    unlock_bin(i);
}

void *malloc(size_t n) {
    if (adjust_size(&n) < 0) return NULL;

    struct chunk *c;
    if (n > MMAP_THRESHOLD) {
        size_t len = (n + OVERHEAD + PAGE - 1) & -PAGE;
#ifdef __ORBIS__
        char *base = __mmap(NULL, len, 3, 0x1002, -1, 0);
#else
        char *base = __mmap(NULL, len, 3, 0x22, -1, 0);
#endif
        if (base == (void *)-1) return NULL;
        c = (struct chunk *)(base + SIZE_ALIGN - OVERHEAD);
        c->csize = len - (SIZE_ALIGN - OVERHEAD);
        c->psize = SIZE_ALIGN - OVERHEAD;
        return CHUNK_TO_MEM(c);
    }

    int i = bin_index_up(n);
    // A block of this very size needs no splitting, so not the lock either.
    if (i < 63 && (binmap() & (1ULL << i))) {
        lock_bin(i);
        c = mal.bins[i].head;
        if (c != BIN_TO_CHUNK(i) && CHUNK_SIZE(c) - n <= DONTCARE) {
            unbin(c, i);
            unlock_bin(i);
            return CHUNK_TO_MEM(c);
        }
        unlock_bin(i);
    }

    lock(&mal.split_merge_lock);
    uint64_t mask;
    for (mask = binmap() & -(1ULL << i); mask; mask -= (mask & -mask)) {
        int j = __builtin_ctzll(mask);
        lock_bin(j);
        c = mal.bins[j].head;
        if (c != BIN_TO_CHUNK(j)) {
            unbin(c, j);
            unlock_bin(j);
            break;
        }
        unlock_bin(j);
    }
    if (!mask) {
        c = expand_heap(n);
        if (!c) {
            unlock(&mal.split_merge_lock);
            return NULL;
        }
    }
    trim(c, n);
    unlock(&mal.split_merge_lock);
    return CHUNK_TO_MEM(c);
}

void *calloc(size_t m, size_t n) {
    if (n && m > (size_t)-1 / n) {
        errno = ENOMEM;
        return NULL;
    }
    n *= m;
    void *p = malloc(n);
    // Memory of its own comes zeroed from the system, or zeroed by orbis-compat.
    if (!p || IS_MMAPPED(MEM_TO_CHUNK(p))) return p;
    // Not the name memset: the compiler would make malloc and memset a call to calloc.
    void *(*volatile fill)(void *, int, size_t) = memset;
    return fill(p, 0, n);
}

void *realloc(void *p, size_t n) {
    if (!p) return malloc(n);
    if (adjust_size(&n) < 0) return NULL;

    struct chunk *self = MEM_TO_CHUNK(p);
    size_t n0 = CHUNK_SIZE(self);
    void *new;

    if (IS_MMAPPED(self)) {
        size_t extra = self->psize;
        char *base = (char *)self - extra;
        size_t oldlen = n0 + extra;
        size_t newlen = n + extra;
        if (extra & 1) __builtin_trap(); // a freed block
        if (newlen < PAGE && (new = malloc(n - OVERHEAD))) {
            n0 = n;
            goto copy_free_ret;
        }
        newlen = (newlen + PAGE - 1) & -PAGE;
        if (oldlen == newlen) return p;
        base = __mremap(base, oldlen, newlen, 1 /* MREMAP_MAYMOVE */);
        if (base == (void *)-1) goto copy_realloc;
        self = (struct chunk *)(base + extra);
        self->csize = newlen - extra;
        return CHUNK_TO_MEM(self);
    }

    struct chunk *next = NEXT_CHUNK(self);
    if (next->psize != self->csize) __builtin_trap(); // a corrupted footer

    if (n <= n0) {
        if (n0 - n > DONTCARE) {
            struct chunk *split = (struct chunk *)((char *)self + n);
            self->csize = split->psize = n | C_INUSE;
            split->csize = next->psize = (n0 - n) | C_INUSE;
            __bin_chunk(split);
        }
        return CHUNK_TO_MEM(self);
    }

    lock(&mal.split_merge_lock);
    size_t nsize = next->csize & C_INUSE ? 0 : CHUNK_SIZE(next);
    if (n0 + nsize >= n) {
        int i = bin_index(nsize);
        lock_bin(i);
        if (!(next->csize & C_INUSE)) {
            unbin(next, i);
            unlock_bin(i);
            next = NEXT_CHUNK(next);
            self->csize = next->psize = (n0 + nsize) | C_INUSE;
            trim(self, n);
            unlock(&mal.split_merge_lock);
            return CHUNK_TO_MEM(self);
        }
        unlock_bin(i);
    }
    unlock(&mal.split_merge_lock);

copy_realloc:
    new = malloc(n - OVERHEAD);
    if (!new) return NULL;
copy_free_ret:
    memcpy(new, p, (n0 < n ? n0 : n) - OVERHEAD);
    free(CHUNK_TO_MEM(self));
    return new;
}

HIDDEN void __bin_chunk(struct chunk *self) {
    struct chunk *next = NEXT_CHUNK(self);
    if (next->psize != self->csize) __builtin_trap(); // a corrupted footer

    lock(&mal.split_merge_lock);

    size_t size = CHUNK_SIZE(self);
    // With the lock held, a neighbour may still go from free to in use, but not the other way.
    size_t psize = self->psize & C_INUSE ? 0 : CHUNK_PSIZE(self);
    size_t nsize = next->csize & C_INUSE ? 0 : CHUNK_SIZE(next);

    if (psize) {
        int i = bin_index(psize);
        lock_bin(i);
        if (!(self->psize & C_INUSE)) {
            struct chunk *prev = PREV_CHUNK(self);
            unbin(prev, i);
            self = prev;
            size += psize;
        }
        unlock_bin(i);
    }
    if (nsize) {
        int i = bin_index(nsize);
        lock_bin(i);
        if (!(next->csize & C_INUSE)) {
            unbin(next, i);
            next = NEXT_CHUNK(next);
            size += nsize;
        }
        unlock_bin(i);
    }

    int i = bin_index(size);
    lock_bin(i);
    self->csize = size;
    next->psize = size;
    bin_chunk(self, i);
    unlock_bin(i);
    unlock(&mal.split_merge_lock);
    // musl hands the middle of a large block back to the system here. The console can't take it.
}

void free(void *p) {
    if (!p) return;
    struct chunk *self = MEM_TO_CHUNK(p);
    if (!IS_MMAPPED(self)) {
        __bin_chunk(self);
        return;
    }
    size_t extra = self->psize;
    if (extra & 1) __builtin_trap(); // freed twice
    __munmap((char *)self - extra, CHUNK_SIZE(self) + extra);
}

// The SDK's start-up code gives the heap what is left over in the last page of the program's data.
HIDDEN void __malloc_donate(char *start, char *end) {
    size_t align_start_up = (SIZE_ALIGN - 1) & (-(uintptr_t)start - OVERHEAD);
    size_t align_end_down = (SIZE_ALIGN - 1) & (uintptr_t)end;
    if (end - start <= (ptrdiff_t)(OVERHEAD + align_start_up + align_end_down)) return;
    start += align_start_up + OVERHEAD;
    end -= align_end_down;

    struct chunk *c = MEM_TO_CHUNK(start), *n = MEM_TO_CHUNK(end);
    c->psize = n->csize = C_INUSE;
    c->csize = n->psize = C_INUSE | (size_t)(end - start);
    __bin_chunk(c);
}

HIDDEN void *__memalign(size_t align, size_t len) {
    if ((align & -align) != align) {
        errno = EINVAL;
        return NULL;
    }
    if (len > SIZE_MAX - align) {
        errno = ENOMEM;
        return NULL;
    }
    if (align <= SIZE_ALIGN) return malloc(len);

    char *mem = malloc(len + align - 1);
    if (!mem) return NULL;
    char *new = (char *)(((uintptr_t)mem + align - 1) & -align);
    if (new == mem) return mem;

    struct chunk *c = MEM_TO_CHUNK(mem);
    struct chunk *n = MEM_TO_CHUNK(new);
    if (IS_MMAPPED(c)) {
        n->psize = c->psize + (size_t)(new - mem);
        n->csize = c->csize - (size_t)(new - mem);
        return new;
    }

    // Two chunks: the part before the aligned address is freed.
    struct chunk *t = NEXT_CHUNK(c);
    n->psize = c->csize = C_INUSE | (size_t)(new - mem);
    n->csize = t->psize -= (size_t)(new - mem);
    __bin_chunk(c);
    return new;
}

void *memalign(size_t align, size_t len) __attribute__((weak, alias("__memalign")));
