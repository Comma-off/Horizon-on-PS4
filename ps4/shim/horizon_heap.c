// How much the heap grows by when nothing free fits.
//
// The SDK's malloc (musl's old one) doubles the step on every second growth. Splitting a free block
// also takes it off the lists for a moment, and a thread that looks just then finds nothing and
// grows the heap as well. With many threads the step reached 1 GiB, which the console refused, and
// the game stopped for lack of memory with most of its 2 GiB unused. Here the step stays the same.

#include <errno.h>
#include <stddef.h>
#include <stdint.h>

void orbis_log(const char *format, ...);
void *__mmap(void *address, size_t length, int protection, int flags, int fd, long offset);

#define PAGE ((size_t)0x4000)
#define STEP ((size_t)8 << 20)

// malloc calls this with its own lock held. Takes the size needed and gives the size gained, or
// returns NULL.
__attribute__((visibility("hidden"))) void *__expand_heap(size_t *size) {
    size_t needed = *size;
    if (needed > SIZE_MAX / 2 - PAGE) {
        errno = ENOMEM;
        return NULL;
    }
    needed = (needed + PAGE - 1) & ~(PAGE - 1);
    size_t step = needed > STEP ? needed : STEP;
    // The exact request orbis-compat serves from direct memory: read and write, private, anonymous.
    void *area = __mmap(NULL, step, 3, 0x1002, -1, 0);
    if (area == (void *)-1 && step > needed) {
        step = needed;
        area = __mmap(NULL, step, 3, 0x1002, -1, 0);
    }
    if (area == (void *)-1) return NULL;
    *size = step;
    // So that a log tells whether the heap or the large blocks took the memory. The caller holds
    // malloc's lock, so these need none.
    static size_t grown, shown;
    grown += step;
    if (grown - shown >= (size_t)256 << 20) {
        shown = grown;
        orbis_log("mem heap: grown to %zu MiB", grown >> 20);
    }
    return area;
}
