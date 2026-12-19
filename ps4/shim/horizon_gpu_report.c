// When the graphics chip stops, the driver logs the command list it stopped in, but not what the
// unfinished draws pointed at. This adds that: their whole shaders, descriptors, vertices and
// uniforms, and whether the chip may read each texture and buffer.
//
// The driver logs through mesa_log, which the linker sends here first (--wrap=mesa_log). Its report
// runs on the CPU after the chip has stopped, so nothing here changes what is drawn.

#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#ifdef HORIZON_GPU_REPORT_HOST_TEST
int horizon_gpu_access(uint64_t address, uint64_t *start, uint64_t *end);
#else
#include <orbis/libkernel.h>
// What the kernel lets the CPU (1 read, 2 write) and the chip (0x10 read, 0x20 write) do at
// `address`, and the range that holds for; -1 where nothing is mapped.
static int horizon_gpu_access(uint64_t address, uint64_t *start, uint64_t *end) {
    void *from = NULL, *to = NULL;
    int32_t access = 0;
    if (sceKernelQueryMemoryProtection((void *)address, &from, &to, &access) != 0) return -1;
    *start = (uint64_t)from;
    *end = (uint64_t)to;
    return access;
}
#endif

void horizon_ps4_log(const char *line);
void mesa_log_v(int level, const char *tag, const char *format, va_list args);

#define PAGE 0x4000ull
#define MOST_DRAWS 90
// Draws this many words before the last finished mark are reported too, to compare with.
#define BEFORE 250

static const uint32_t *g_stream;
static uint32_t g_words;
static uint64_t g_reported[4 * MOST_DRAWS];
static int g_reported_count;

static void say(const char *format, ...) {
    char line[320];
    va_list args;
    va_start(args, format);
    vsnprintf(line, sizeof(line), format, args);
    va_end(args);
    horizon_ps4_log(line);
}

static int readable(uint64_t address, uint64_t size) {
    for (uint64_t at = address & ~(PAGE - 1); at < address + size; at += PAGE) {
        uint64_t start, end;
        int access = horizon_gpu_access(at, &start, &end);
        if (access < 0 || !(access & 1)) return 0;
    }
    return 1;
}

static void dump(const char *what, uint64_t address, uint32_t words) {
    if (!readable(address, 4ull * words)) {
        say("gpu report:   %s at 0x%llx can't be read", what, (unsigned long long)address);
        return;
    }
    const uint32_t *at = (const uint32_t *)address;
    say("gpu report:   %s at 0x%llx, %u words", what, (unsigned long long)address, words);
    for (uint32_t i = 0; i < words; i += 8) {
        char line[128];
        int used = snprintf(line, sizeof(line), "gpu report:     %04x:", i * 4);
        for (uint32_t j = i; j < i + 8 && j < words; j++)
            used += snprintf(line + used, sizeof(line) - used, " %08x", at[j]);
        horizon_ps4_log(line);
    }
}

// Whether the chip may read all of `size` bytes at `address`.
static void check(const char *what, uint64_t address, uint64_t size) {
    uint64_t start = 0, end = 0;
    int access = horizon_gpu_access(address, &start, &end);
    if (access < 0) {
        say("gpu report:     %s 0x%llx + 0x%llx: NOTHING MAPPED", what, (unsigned long long)address,
            (unsigned long long)size);
        return;
    }
    uint64_t bad = 0;
    for (uint64_t at = address & ~(PAGE - 1); at < address + size && !bad; at += PAGE) {
        uint64_t from, to;
        int here = horizon_gpu_access(at, &from, &to);
        if (here < 0 || !(here & 0x10)) bad = at;
    }
    say("gpu report:     %s 0x%llx + 0x%llx: access 0x%x in 0x%llx..0x%llx%s", what,
        (unsigned long long)address, (unsigned long long)size, access, (unsigned long long)start,
        (unsigned long long)end, bad ? "" : ", all readable by the chip");
    if (bad) say("gpu report:     THE CHIP MAY NOT READ 0x%llx of it", (unsigned long long)bad);
}

// A texture descriptor: GFX7's SQ_IMG_RSRC words.
static void check_image(uint32_t offset, const uint32_t *d) {
    static const uint8_t bytes[16] = {0, 1, 2, 2, 4, 4, 4, 4, 4, 4, 4, 8, 8, 12, 16, 0};
    uint32_t type = d[3] >> 28, format = (d[1] >> 20) & 0x3f;
    if (type < 8) return;
    uint64_t base = ((uint64_t)(d[1] & 0xff) << 32 | d[0]) << 8;
    uint32_t width = (d[2] & 0x3fff) + 1, height = ((d[2] >> 14) & 0x3fff) + 1;
    uint32_t pitch = ((d[4] >> 13) & 0x3fff) + 1, texel = format < 16 ? bytes[format] : 4;
    uint32_t last = (d[3] >> 16) & 15;
    char what[112];
    snprintf(what, sizeof(what), "+%02x texture %ux%u pitch %u format %u tiling %u levels %u-%u", offset,
             width, height, pitch, format, (d[3] >> 20) & 31, (d[3] >> 12) & 15, last);
    if (pitch < width) pitch = width;
    uint64_t size = (uint64_t)pitch * height * texel;
    check(what, base, last ? size + size / 3 : size);
}

static void check_buffer(uint32_t offset, const uint32_t *d) {
    uint64_t base = (uint64_t)(d[1] & 0xffff) << 32 | d[0];
    uint32_t stride = (d[1] >> 16) & 0x3fff;
    uint64_t size = stride ? (uint64_t)stride * d[2] : d[2];
    char what[64];
    snprintf(what, sizeof(what), "+%02x buffer stride %u", offset, stride);
    check(what, base, size ? size : 1);
}

static int reported(uint64_t address) {
    for (int i = 0; i < g_reported_count; i++)
        if (g_reported[i] == address) return 1;
    if (g_reported_count < (int)(sizeof(g_reported) / sizeof(*g_reported)))
        g_reported[g_reported_count++] = address;
    return 0;
}

static void shader(const char *what, uint64_t address) {
    if (reported(address)) return;
    uint32_t words = 0;
    while (words < 2048 && readable(address + 4ull * words, 4)) {
        // s_endpgm, where a shader ends.
        if (((const uint32_t *)address)[words++] == 0xbf810000) break;
    }
    dump(what, address, words);
}

// A set of 0x140 bytes, as the entity draws have: each part is told by its words.
static void set(uint64_t address) {
    if (reported(address)) return;
    dump("descriptors", address, 80);
    if (!readable(address, 320)) return;
    const uint32_t *d = (const uint32_t *)address;
    check_buffer(0, d);
    uint64_t uniforms = (uint64_t)(d[1] & 0xffff) << 32 | d[0];
    for (uint32_t i = 4; i + 8 <= 80; i += 4) check_image(i * 4, d + i);
    if (d[0]) dump("uniforms", uniforms, 96);
}

static void draw(uint32_t at, uint32_t retired, const uint32_t *sh, const uint32_t *packet) {
    uint64_t vs = (uint64_t)(sh[0x49] & 0xff) << 40 | (uint64_t)sh[0x48] << 8;
    uint64_t ps = (uint64_t)(sh[0x09] & 0xff) << 40 | (uint64_t)sh[0x08] << 8;
    int indexed = ((packet[0] >> 8) & 0xff) == 0x27; // DRAW_INDEX_2
    uint64_t indices = indexed ? (uint64_t)(packet[3] & 0xffff) << 32 | packet[2] : 0;
    say("gpu report: draw at dword %u (%s), vertex shader 0x%llx, pixel shader 0x%llx, indices 0x%llx", at,
        at < retired ? "finished" : "NOT finished", (unsigned long long)vs, (unsigned long long)ps,
        (unsigned long long)indices);
    if (indexed && !reported(indices)) {
        // As the CPU reads them from memory: the chip's own caches may hold something newer.
        dump("indices", indices, 12);
        check("indices", indices, 4ull * packet[4]);
    }
    static uint64_t last_vs, last_ps; // a draw with the last one's shaders needs no more than the line
    if (vs == last_vs && ps == last_ps) return;
    last_vs = vs;
    last_ps = ps;
    dump("vertex stage registers", (uint64_t)(sh + 0x46), 22);
    dump("pixel stage registers", (uint64_t)(sh + 0x06), 22);
    shader("vertex shader", vs);
    shader("pixel shader", ps);
    uint64_t high = 0x200000000ull; // the driver's window starts at 0x20d804000
    uint64_t vertex = high | sh[0x4e];
    if (sh[0x4e] && readable(vertex, 7 * 16)) {
        const uint32_t *d = (const uint32_t *)vertex;
        dump("vertex buffer descriptors", vertex, 28);
        for (uint32_t i = 0; i < 7; i++)
            if (d[4 * i + 1]) check_buffer(16 * i, d + 4 * i);
        uint32_t stride = (d[1] >> 16) & 0x3fff;
        uint64_t base = (uint64_t)(d[1] & 0xffff) << 32 | d[0];
        if (stride && stride <= 256) dump("first vertices", base + (uint64_t)stride * sh[0x4f], stride * 2);
    }
    if (sh[0x50]) set(high | sh[0x50]);
    if (sh[0x0e] && sh[0x0e] != sh[0x50]) set(high | sh[0x0e]);
}

static void report(uint32_t retired) {
    static uint32_t sh[0x300]; // the shader registers, from 0xb000
    const uint32_t *stream = g_stream;
    if (!stream || !readable((uint64_t)stream, 4ull * g_words)) return;
    memset(sh, 0, sizeof(sh));
    say("gpu report: %u words, finished through %u", g_words, retired);
    int draws = 0;
    for (uint32_t at = 0; at < g_words && draws < MOST_DRAWS;) {
        const uint32_t *p = stream + at;
        if (p[0] >> 30 == 2) { // a filler word
            at++;
            continue;
        }
        uint32_t count = ((p[0] >> 16) & 0x3fff) + 1, op = (p[0] >> 8) & 0xff;
        if (p[0] >> 30 != 3 || at + 1 + count > g_words) break;
        if (op == 0x76) { // SET_SH_REG
            uint32_t first = p[1] & 0xffff;
            for (uint32_t i = 1; i < count && first + i - 1 < 0x300; i++) sh[first + i - 1] = p[1 + i];
        }
        if ((op == 0x27 || op == 0x2d) && at + BEFORE >= retired) {
            draw(at, retired, sh, p);
            draws++;
        }
        at += 1 + count;
    }
    say("gpu report: end");
}

void __wrap_mesa_log(int level, const char *tag, const char *format, ...) {
    va_list args;
    va_start(args, format);
    mesa_log_v(level, tag, format, args);
    va_end(args);
    va_start(args, format);
    if (!strcmp(format, "orbis-drm: submit #%lu %s: %u dwords at %p")) {
        (void)va_arg(args, unsigned long);
        const char *name = va_arg(args, const char *);
        uint32_t words = va_arg(args, uint32_t);
        const uint32_t *stream = va_arg(args, const uint32_t *);
        if (!strcmp(name, "HUNG")) {
            g_words = words;
            g_stream = stream;
        }
    } else if (strstr(format, "the COMMAND PROCESSOR reached dword %u of %u")) {
        static int done; // once: the rest of the log is the same stop
        (void)va_arg(args, unsigned long);
        for (int i = 0; i < 3; i++) (void)va_arg(args, uint32_t);
        uint32_t retired = va_arg(args, uint32_t);
        if (!done) {
            done = 1;
            report(retired);
        }
    }
    va_end(args);
}

#ifndef HORIZON_GPU_REPORT_HOST_TEST
#include <stdbool.h>
#include <stdlib.h>
// How many waves of vertices the chip may start before there is room for their output, and which
// compute units may run them. HORIZON_GPU_LATE_ALLOC=0 in debug.txt asks for none and all: slower at
// worst, and it tells whether the early start is what stops the chip.
void __real_ac_compute_late_alloc(const void *info, bool ngg, bool ngg_culling, bool uses_scratch,
                                  unsigned *late_alloc, unsigned *cu_mask);
void __wrap_ac_compute_late_alloc(const void *info, bool ngg, bool ngg_culling, bool uses_scratch,
                                  unsigned *late_alloc, unsigned *cu_mask) {
    __real_ac_compute_late_alloc(info, ngg, ngg_culling, uses_scratch, late_alloc, cu_mask);
    const char *asked = getenv("HORIZON_GPU_LATE_ALLOC");
    if (asked && !strcmp(asked, "0")) {
        *late_alloc = 0;
        *cu_mask = 0xffff;
    }
}
#endif
