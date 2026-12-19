// Text on the screen without the graphics driver (horizon_screen.c).
#pragma once
#include <stdint.h>

#define COLOUR_TEXT 0x80f0f2f4u
#define COLOUR_DIM 0x809aa4aeu
#define COLOUR_GOOD 0x805fd38du
#define COLOUR_BAD 0x80ff7a6bu

// 0, or the system's error.
int horizon_screen_open(void);
int horizon_screen_is_open(void);
void horizon_screen_close(void);
void horizon_screen_show(void);
// A whole picture of 1920 x 1080 pixels; NULL clears the screen.
void horizon_screen_picture(const uint32_t *pixels);
int horizon_screen_rows(void);
// One row, cut off at the edge, seen after horizon_screen_show.
void horizon_screen_line(int row, uint32_t colour, const char *text);
// The system's function: ps4/orbis-ld.sh sends everyone else's calls to horizon_diag.c.
int32_t __real_sceVideoOutOpen(int32_t user, int32_t bus, int32_t index, const void *param);
// Adds lines, wrapped, and returns the first one's row. Lines past the bottom are dropped.
int horizon_screen_text(uint32_t colour, const char *text);
void horizon_screen_replace(int row, uint32_t colour, const char *text);
// The bottom line, replaced each time.
void horizon_screen_status(const char *text);
