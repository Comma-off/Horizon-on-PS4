// Changes to the finished command list on its way to the graphics chip, which stops at draws that
// read an index list (why is not known). Nearly all of the game's are quads, so they are drawn with
// the chip's own quad mode, which reads no list; the others are left out and logged.
// For tests, debug.txt can ask for something else:
//   HORIZON_GPU_LISTS=quads   let the draws that can't be quads through
//   HORIZON_GPU_LISTS=skip    leave every draw with a list out
//   HORIZON_GPU_LISTS=keep    change none of them
//   HORIZON_GPU_PREFETCH=0    don't load shaders and descriptors into the chip's cache ahead of use
// Packets are only overwritten in place.

#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

void horizon_ps4_log(const char *line);

#ifdef HORIZON_GPU_EDIT_HOST_TEST
const uint32_t *horizon_gpu_indices(uint64_t address, uint32_t count);
#else
#include <orbis/libkernel.h>
static uint64_t g_readable_from, g_readable_to; // the last range found readable, for one submission

// The indices as the CPU reads them, or NULL where it may not.
static const uint32_t *horizon_gpu_indices(uint64_t address, uint32_t count) {
    uint64_t end = address + 4ull * count;
    if (address >= g_readable_from && end <= g_readable_to) return (const uint32_t *)address;
    for (uint64_t at = address; at < end;) {
        void *from = NULL, *to = NULL;
        int32_t access = 0;
        if (sceKernelQueryMemoryProtection((void *)at, &from, &to, &access) != 0 || !(access & 1))
            return NULL;
        if ((uint64_t)to <= at) return NULL;
        at = (uint64_t)to;
        g_readable_from = (uint64_t)from;
        g_readable_to = (uint64_t)to;
    }
    return (const uint32_t *)address;
}
#endif

enum { NOP = 0x10, DRAW_INDEX_2 = 0x27, DRAW_INDEX_AUTO = 0x2d, DMA_DATA = 0x50, SET_UCONFIG = 0x79 };
enum { TRIANGLES = 4, QUADS = 0x13, PRIMITIVE_TYPE = 0x242 };
enum { AS_IS, AS_QUADS, SKIP, ONLY_QUADS };

#define HEADER(op, words) (0xc0000000u | ((uint32_t)(words) - 2) << 16 | (op) << 8)

static uint32_t operation(uint32_t header) { return (header >> 8) & 0xff; }

// How many words the packet takes, or 0 where the list can't be followed.
static uint32_t length(const uint32_t *p, uint32_t left) {
    if (p[0] >> 30 == 2) return 1;
    uint32_t words = ((p[0] >> 16) & 0x3fff) + 2;
    return p[0] >> 30 == 3 && words <= left ? words : 0;
}

static int is_prefetch(const uint32_t *p, uint32_t words) {
    return operation(p[0]) == DMA_DATA && words == 7 && p[2] == p[4] && p[3] == p[5];
}

// Whether the packet sets the primitive type, and to what.
static int sets_primitive(const uint32_t *p, uint32_t words, uint32_t *type) {
    uint32_t first = p[1] & 0xffff;
    if (operation(p[0]) != SET_UCONFIG || PRIMITIVE_TYPE < first || PRIMITIVE_TYPE >= first + words - 2)
        return 0;
    *type = p[2 + PRIMITIVE_TYPE - first];
    return 1;
}

static int is_plain_draw(uint32_t op) { return op == 0x24 || op == 0x2c || op == DRAW_INDEX_AUTO; }

// Draws with a list whose count is in memory, or that take it from an earlier packet.
static int is_other_list_draw(uint32_t op) { return op == 0x25 || op == 0x35 || op == 0x38 || op == 0x9a; }

// Whether the list is quads counted up from vertex 0, as the quad mode counts them.
static int draws_quads(const uint32_t *p) {
    uint32_t count = p[4];
    if (p[5] != 0 || count == 0 || count % 6 != 0) return 0;
    const uint32_t *list = horizon_gpu_indices((uint64_t)p[3] << 32 | p[2], count);
    if (!list) return 0;
    static const uint32_t corner[6] = {0, 1, 2, 0, 2, 3};
    uint32_t last = count / 6 - 1;
    for (uint32_t i = 0; i < 6; i++)
        if (list[i] != corner[i] || list[6 * last + i] != 4 * last + corner[i]) return 0;
    return 1;
}

// Where the triangle mode can be set again after the draw at `at`, before anything needs it, or 0.
static uint32_t way_back(const uint32_t *list, uint32_t at, uint32_t words, int lists) {
    uint32_t type;
    for (uint32_t step = length(list + at, words - at); (at += step) < words;) {
        const uint32_t *p = list + at;
        step = length(p, words - at);
        if (!step) return 0;
        if (step == 1) continue;
        if (is_prefetch(p, step) || sets_primitive(p, step, &type)) return at;
        uint32_t op = operation(p[0]);
        if (is_plain_draw(op)) return 0;
        if (lists == ONLY_QUADS) continue; // no other draw with a list stays
        if (is_other_list_draw(op) || (op == DRAW_INDEX_2 && !draws_quads(p))) return 0;
    }
    return 0;
}

// Logs a draw that is left out, the first few of each kind.
static void left_out(const uint32_t *p, uint32_t type) {
    static uint32_t seen[16][3];
    static uint32_t kinds;
    uint32_t op = operation(p[0]), first[3] = {0};
    if (op == DRAW_INDEX_2) {
        const uint32_t *list = horizon_gpu_indices((uint64_t)p[3] << 32 | p[2], 3);
        if (list) memcpy(first, list, sizeof(first));
    }
    uint32_t count = op == DRAW_INDEX_2 ? p[4] : 0, start = first[0] != 0;
    for (uint32_t i = 0; i < kinds; i++)
        if (seen[i][0] == op && seen[i][1] == type && seen[i][2] == start) return;
    if (kinds == 16) return;
    seen[kinds][0] = op;
    seen[kinds][1] = type;
    seen[kinds++][2] = start;
    char line[160];
    snprintf(line, sizeof(line), "gpu edit: left out a draw: packet 0x%x, primitive %u, %u indices: %u %u %u", op,
             type, count, first[0], first[1], first[2]);
    horizon_ps4_log(line);
}

struct edits {
    uint32_t quads, kept, skipped, prefetches;
};

static void edit(uint32_t *list, uint32_t words, int lists, int prefetch, struct edits *done) {
    uint32_t type = 0, on_chip = 0; // the primitive type the driver set, and the one in force
    uint32_t back = 0; // where the triangle mode can be set again
    for (uint32_t at = 0, step; at < words; at += step) {
        uint32_t *p = list + at;
        step = length(p, words - at);
        if (!step) return;
        if (step == 1) continue;
        if (sets_primitive(p, step, &type)) on_chip = type;
        uint32_t op = operation(p[0]);
        int leave_out = lists == SKIP || lists == ONLY_QUADS;
        if ((op == DRAW_INDEX_2 || is_other_list_draw(op)) && lists != AS_IS) {
            int quads = lists != SKIP && op == DRAW_INDEX_2 && step == 6 && type == TRIANGLES && draws_quads(p);
            if (quads && back <= at) back = way_back(list, at, words, lists);
            if (quads && back > at) {
                uint32_t corners = p[4] / 6 * 4, flags = p[0] & 0xff;
                p[0] = HEADER(SET_UCONFIG, 3);
                p[1] = PRIMITIVE_TYPE;
                p[2] = on_chip = QUADS;
                p[3] = HEADER(DRAW_INDEX_AUTO, 3) | flags;
                p[4] = corners;
                p[5] = 2; // numbered by the chip
                done->quads++;
            } else if (leave_out) {
                if (lists == ONLY_QUADS) left_out(p, type);
                p[0] = HEADER(NOP, step);
                done->skipped++;
            } else {
                done->kept++;
            }
        } else if (is_prefetch(p, step)) {
            if (on_chip != type) {
                p[0] = HEADER(SET_UCONFIG, 3);
                p[1] = PRIMITIVE_TYPE;
                p[2] = on_chip = type;
                p[3] = HEADER(NOP, 4);
            } else if (!prefetch) {
                p[0] = HEADER(NOP, step);
                done->prefetches++;
            }
        }
    }
}

#ifdef HORIZON_GPU_EDIT_HOST_TEST
void horizon_gpu_edit_test(uint32_t *list, uint32_t words, int lists, int prefetch, uint32_t *counts) {
    struct edits done = {0};
    edit(list, words, lists, prefetch, &done);
    memcpy(counts, &done, sizeof(done));
}
#else
void sceGnmFlushGarlic(void);
int32_t __real_sceGnmSubmitCommandBuffers(uint32_t count, void *lists[], uint32_t *bytes,
                                          void *constant_lists[], uint32_t *constant_bytes);

int32_t __wrap_sceGnmSubmitCommandBuffers(uint32_t count, void *lists[], uint32_t *bytes,
                                          void *constant_lists[], uint32_t *constant_bytes) {
    const char *asked = getenv("HORIZON_GPU_LISTS"), *ahead = getenv("HORIZON_GPU_PREFETCH");
    int how = !asked                    ? ONLY_QUADS
              : !strcmp(asked, "quads") ? AS_QUADS
              : !strcmp(asked, "skip")  ? SKIP
              : !strcmp(asked, "keep")  ? AS_IS
                                        : ONLY_QUADS;
    int prefetch = !ahead || strcmp(ahead, "0");
    if (how != AS_IS || !prefetch) {
        static struct edits total; // the driver submits one list at a time
        static uint32_t submits, logged;
        g_readable_from = g_readable_to = 0;
        uint32_t lists_before = total.quads + total.kept + total.skipped;
        for (uint32_t i = 0; i < count; i++) edit(lists[i], bytes[i] / 4, how, prefetch, &total);
        sceGnmFlushGarlic();
        submits++;
        // The first few lists with such draws, then now and then.
        int changed = total.quads + total.kept + total.skipped != lists_before;
        if ((changed && logged < 12) || (submits & (submits - 1)) == 0) {
            char line[200];
            logged += changed;
            snprintf(line, sizeof(line),
                     "gpu edit: after %u submissions: %u draws with a list now quads, %u kept, %u left "
                     "out; %u prefetches left out",
                     submits, total.quads, total.kept, total.skipped, total.prefetches);
            horizon_ps4_log(line);
        }
    }
    return __real_sceGnmSubmitCommandBuffers(count, lists, bytes, constant_lists, constant_bytes);
}
#endif
