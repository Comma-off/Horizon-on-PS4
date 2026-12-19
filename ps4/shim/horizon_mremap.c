// Resizing a large heap block.
//
// The SDK's realloc keeps blocks above 224 KiB in mappings of their own and resizes them with
// mremap, which is a stub here that always fails. It then allocates the new size and copies the
// *old* one, so every shrink (Rust's Vec::shrink_to_fit, into_boxed_slice) writes past the new
// block and over the rest of the heap. With an mremap that works it never gets there.

#include <stddef.h>
#include <string.h>

void *__mmap(void *address, size_t length, int protection, int flags, int fd, long offset);
int __munmap(void *address, size_t length);

#define FAILED ((void *)-1)

__attribute__((visibility("hidden"))) void *__mremap(void *old, size_t old_length,
                                                     size_t new_length, int flags, ...) {
    (void)flags; // only realloc calls this, and it always allows the block to move
    // The exact request orbis-compat serves from its own memory: read and write, private, anonymous.
    void *new = __mmap(NULL, new_length, 3, 0x1002, -1, 0);
    if (new == FAILED) {
        // Out of memory. A growing realloc handles that; a shrinking one would do the copy above,
        // so it keeps its block. Freeing it later only leaks it, as the lengths no longer match.
        return new_length < old_length ? old : FAILED;
    }
    memcpy(new, old, old_length < new_length ? old_length : new_length);
    __munmap(old, old_length);
    return new;
}
