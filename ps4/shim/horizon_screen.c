// Text on the screen without the graphics driver: the display reads one picture in memory, and
// this draws into it. No locks, so a crashed or stuck thread can't stop another from writing.

#include "horizon_screen.h"
#include "horizon_font.h"
#include <stddef.h>
#include <string.h>

#ifdef HORIZON_DIAG_HOST_TEST
#include "host_stubs.h"
#else
#include <orbis/SystemService.h>
#include <orbis/VideoOut.h>
#include <orbis/libkernel.h>
#endif

#define WIDTH 1920
#define HEIGHT 1080
// TVs can cut off the edges.
#define MARGIN_X 100
#define MARGIN_Y 56
#define ROWS ((HEIGHT - 2 * MARGIN_Y) / FONT_HEIGHT - 1)
#define BACKGROUND 0x80101418u

static uint32_t *g_pictures[2];
static int g_video;
static off_t g_memory;
static unsigned g_flips;
static int g_row;

// Asks for the picture to be shown. The console may copy it then rather than read it all the time,
// so nothing drawn later is sure to appear without this. Both pictures hold the same text.
void horizon_screen_show(void) {
    if (!g_pictures[0]) return;
    __builtin_ia32_sfence();
    // A full queue is fine: the watchdog asks again within a second.
    sceVideoOutSubmitFlip(g_video, (int)(__atomic_fetch_add(&g_flips, 1, __ATOMIC_RELAXED) & 1),
                          ORBIS_VIDEO_OUT_FLIP_VSYNC, 0);
}

void horizon_screen_picture(const uint32_t *pixels) {
    for (int i = 0; i < 2 && g_pictures[i]; ++i) {
        if (pixels) {
            memcpy(g_pictures[i], pixels, WIDTH * HEIGHT * 4);
        } else {
            for (int p = 0; p < WIDTH * HEIGHT; ++p) g_pictures[i][p] = BACKGROUND;
        }
    }
    horizon_screen_show();
}

int horizon_screen_open(void) {
    const size_t align = 0x200000, picture = 0x800000; // 1920 * 1080 * 4, rounded up
    int video = __real_sceVideoOutOpen(ORBIS_VIDEO_USER_MAIN, ORBIS_VIDEO_OUT_BUS_MAIN, 0, NULL);
    if (video < 0) return video;
    off_t offset = 0;
    void *memory = NULL;
    int rc = sceKernelAllocateDirectMemory(0, sceKernelGetDirectMemorySize(), 2 * picture, align,
                                           3, &offset); // 3: write-combined, for the display
    if (rc < 0) goto close;
    rc = sceKernelMapDirectMemory(&memory, 2 * picture, 0x33, 0, offset, align);
    if (rc < 0) goto release;
    uint32_t *pixels = memory;
    for (size_t i = 0; i < 2 * picture / 4; ++i) pixels[i] = BACKGROUND;
    void *pictures[2] = {pixels, (char *)memory + picture};
    OrbisVideoOutBufferAttribute attribute;
    memset(&attribute, 0, sizeof(attribute));
    sceVideoOutSetBufferAttribute(&attribute, 0x80000000u, ORBIS_VIDEO_OUT_TILING_MODE_LINEAR,
                                  ORBIS_VIDEO_OUT_ASPECT_RATIO_16_9, WIDTH, HEIGHT, WIDTH);
    rc = sceVideoOutRegisterBuffers(video, 0, pictures, 2, &attribute);
    if (rc < 0) goto release;
    sceVideoOutSetFlipRate(video, 0);
    rc = sceVideoOutSubmitFlip(video, 0, ORBIS_VIDEO_OUT_FLIP_VSYNC, 0);
    if (rc < 0) goto release;
    g_video = video;
    g_memory = offset;
    g_pictures[1] = pictures[1];
    g_pictures[0] = pixels;
    return 0;
release:
    sceKernelReleaseDirectMemory(offset, 2 * picture);
close:
    sceVideoOutClose(video);
    return rc;
}

// Gives the display up, for the game to open. Nothing may be drawing.
void horizon_screen_close(void) {
    if (!g_pictures[0]) return;
    g_pictures[0] = g_pictures[1] = NULL;
    sceVideoOutClose(g_video);
    sceKernelReleaseDirectMemory(g_memory, 0x1000000);
}

int horizon_screen_is_open(void) {
    return g_pictures[0] != NULL;
}

static int glyph(char c) {
    return c >= 32 && c < 127 ? c - 32 : '?' - 32;
}

static int word_width(const char *text) {
    int width = 0;
    for (; *text && *text != ' ' && *text != '\n'; ++text) width += font_widths[glyph(*text)];
    return width;
}

static const char *draw_row_in(uint32_t *picture, int row, uint32_t colour, const char *text) {
    uint32_t *line = picture + (MARGIN_Y + row * FONT_HEIGHT) * WIDTH;
    for (int i = 0; i < FONT_HEIGHT * WIDTH; ++i) line[i] = BACKGROUND;
    int x = MARGIN_X;
    const int right = WIDTH - MARGIN_X;
    while (*text) {
        if (*text == '\n') {
            ++text;
            break;
        }
        int g = glyph(*text), space = *text == ' ';
        // Wrap before a word that doesn't fit, unless it has the whole row.
        if (x + font_widths[g] > right) break;
        if (space && x + font_widths[g] + word_width(text + 1) > right
            && word_width(text + 1) < right - MARGIN_X) {
            ++text;
            break;
        }
        for (int y = 0; y < FONT_HEIGHT; ++y) {
            for (uint32_t bits = font_rows[g][y], px = 0; bits; bits >>= 1, ++px) {
                if (bits & 1) line[y * WIDTH + x + (int)px] = colour;
            }
        }
        x += font_widths[g];
        ++text;
    }
    return text;
}

// Draws one row from `text` and returns what is left of it.
static const char *draw_row(int row, uint32_t colour, const char *text) {
    draw_row_in(g_pictures[0], row, colour, text);
    return draw_row_in(g_pictures[1], row, colour, text);
}

int horizon_screen_text(uint32_t colour, const char *text) {
    if (!g_pictures[0]) return -1;
    int first = -1;
    do {
        int row = __atomic_fetch_add(&g_row, 1, __ATOMIC_RELAXED);
        if (first < 0) first = row;
        if (row >= ROWS) break;
        text = draw_row(row, colour, text);
    } while (*text);
    horizon_screen_show();
    return first;
}

void horizon_screen_replace(int row, uint32_t colour, const char *text) {
    if (!g_pictures[0] || row < 0 || row >= ROWS) return;
    text = draw_row(row, colour, text);
    if (*text) {
        horizon_screen_text(colour, text);
    } else {
        horizon_screen_show();
    }
}

int horizon_screen_rows(void) {
    return ROWS;
}

void horizon_screen_line(int row, uint32_t colour, const char *text) {
    if (g_pictures[0] && row >= 0 && row < ROWS) draw_row(row, colour, text);
}

void horizon_screen_status(const char *text) {
    if (!g_pictures[0]) return;
    draw_row(ROWS, COLOUR_DIM, text);
    horizon_screen_show();
}
