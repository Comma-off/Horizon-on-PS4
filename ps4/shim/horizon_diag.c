// Says where a program died or hung, on a console with no debugger: on the screen
// (horizon_screen.c) and in a file, synchronously. Notifications stand in for a screen that can't
// be opened. Nothing here writes to stdout or klog, which block the caller for seconds when nobody
// reads them.
//
// The smoke test names its stages (horizon_ps4_diag_start). The game (horizon_ps4_game_start) has
// what it prints shown until it opens the display, and again if it crashes or ends with an error.
//
// Addresses are printed as offsets into eboot.bin, which is linked at 0, so
// `llvm-symbolizer --obj=<the ELF> 0x<offset>` names the function.

#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "horizon_screen.h"

#ifdef HORIZON_DIAG_HOST_TEST
#include "host_stubs.h"
#else
#include <orbis_prefix.h>
#include <orbis_log.h>
#include <pthread.h>
#include <signal.h>
#include <orbis/SystemService.h>
#include <orbis/VideoOut.h>
#include <unistd.h>
#include <orbis/libkernel.h>
extern char __text_start[], __eh_frame_start[];
#define TEXT_START ((uintptr_t)__text_start)
#define TEXT_END ((uintptr_t)__eh_frame_start)
#define STUCK_AFTER 30
void orbis_install_crash_handlers(void) __asm__("_ZN5orbis20installCrashHandlersEv");
void orbis_report_heap(const char *when) __asm__("_ZN5orbis16mmapDirectReportEPKc");
#endif

void horizon_ps4_notify(const char *msg);
void horizon_ps4_lock_malloc(void);
void horizon_ps4_exit(int code) __attribute__((noreturn));

static int g_log = -1;
static char g_stage[128] = "start";
static volatile unsigned g_stage_count;
static int g_stage_row = -1;
static volatile int g_ended;
static pthread_t g_main;
// About where the main thread's stack begins: nothing above it is read.
static uintptr_t g_stack_top;

void horizon_ps4_log(const char *line) {
    if (g_log < 0) return;
    sceKernelWrite(g_log, line, strlen(line));
    sceKernelWrite(g_log, "\n", 1);
    sceKernelFsync(g_log);
}

static void tell(uint32_t colour, const char *message) {
    horizon_ps4_log(message);
    if (horizon_screen_is_open()) {
        horizon_screen_text(colour, message);
    } else {
        horizon_ps4_notify(message);
    }
}

// The end: the text stays for as long as the player wants, and without a screen the app closes.
static void stay(void) {
    g_ended = 1;
    if (horizon_screen_is_open()) {
        horizon_screen_status("Finished. Take a photo, then close the app from the PS button menu.");
        for (;;) sceKernelUsleep(1000000);
    }
    sceKernelUsleep(10000000);
    horizon_ps4_exit(0);
}

// Names what runs next. The watchdog gives each stage STUCK_AFTER seconds.
void horizon_ps4_stage(const char *name) {
    char line[160];
    snprintf(g_stage, sizeof(g_stage), "%s", name);
    ++g_stage_count;
    snprintf(line, sizeof(line), "> %s", name);
    horizon_ps4_log(line);
    g_stage_row = horizon_screen_text(COLOUR_TEXT, line);
}

// How the stage went, in its place on the screen.
void horizon_ps4_stage_result(const char *text, int ok) {
    horizon_ps4_log(text);
    horizon_screen_replace(g_stage_row, ok ? COLOUR_GOOD : COLOUR_BAD, text);
}

void horizon_ps4_finish(const char *text, int ok) {
    tell(ok ? COLOUR_GOOD : COLOUR_BAD, text);
    stay();
}

extern int horizon_ps4_output; // horizon_rust_abi.c
#define GAME_LOG "/data/horizon/logs/game.txt"
static int g_game;
static int g_game_video = -1;
static unsigned long long g_crash_at;
static pthread_mutex_t g_screen_lock = PTHREAD_MUTEX_INITIALIZER;

// The end of the game's log under `title`. The caller holds the screen.
static void draw_log(uint32_t colour, const char *title) {
    static char text[8192];
    int rows = horizon_screen_rows() - 2, size = 0;
    int fd = sceKernelOpen(GAME_LOG, 0, 0);
    if (fd >= 0) {
        int64_t end = sceKernelLseek(fd, 0, 2);
        int64_t from = end > (int64_t)sizeof(text) - 1 ? end - ((int64_t)sizeof(text) - 1) : 0;
        sceKernelLseek(fd, from, 0);
        size = (int)sceKernelRead(fd, text, sizeof(text) - 1);
        sceKernelClose(fd);
    }
    if (size < 0) size = 0;
    text[size] = 0;
    while (size && text[size - 1] == '\n') text[--size] = 0;
    char *line = text + size;
    for (int kept = 0; line > text; --line) {
        if (line[-1] == '\n' && ++kept == rows) break;
    }
    horizon_screen_line(0, colour, title);
    for (int row = 0; row < rows; ++row) {
        char *next = strchr(line, '\n');
        if (next) *next = 0;
        for (char *c = line; *c; ++c) {
            if (*c == '\t' || *c == '\r') *c = ' ';
        }
        horizon_screen_line(row + 2, COLOUR_TEXT, line);
        line = next ? next + 1 : line + strlen(line);
    }
}

// What the first start shows instead of the log (crates/horizon-ps4/src/setup/first_start.rs).
static char g_page_title[128], g_page[2048];

static void draw_page(void) {
    int rows = horizon_screen_rows() - 2;
    const char *from = g_page;
    horizon_screen_line(0, COLOUR_GOOD, g_page_title);
    horizon_screen_line(1, COLOUR_TEXT, "");
    for (int row = 0; row < rows; ++row) {
        char line[256];
        size_t length = strcspn(from, "\n"), kept = length < sizeof(line) ? length : sizeof(line) - 1;
        memcpy(line, from, kept);
        line[kept] = 0;
        horizon_screen_line(row + 2, COLOUR_TEXT, line);
        from += length + (from[length] == '\n');
    }
    horizon_screen_status("");
}

void horizon_ps4_page(const char *title, const char *text) {
    pthread_mutex_lock(&g_screen_lock);
    snprintf(g_page_title, sizeof(g_page_title), "%s", title);
    snprintf(g_page, sizeof(g_page), "%s", text);
    if (!g_ended && horizon_screen_is_open()) draw_page();
    pthread_mutex_unlock(&g_screen_lock);
}

static void *show_start(void *unused) {
    (void)unused;
    for (int half_seconds = 0;; ++half_seconds) {
        pthread_mutex_lock(&g_screen_lock);
        int showing = !g_ended && horizon_screen_is_open();
        if (showing && g_page[0]) {
            draw_page();
        } else if (showing) {
            char status[64];
            draw_log(COLOUR_GOOD, "Horizon is starting");
            snprintf(status, sizeof(status), "%d s", half_seconds / 2);
            horizon_screen_status(status);
        }
        pthread_mutex_unlock(&g_screen_lock);
        if (!showing) return NULL;
        sceKernelUsleep(500000);
    }
}

// The game has stopped: takes the display from it and shows why.
static void game_over(const char *title) {
    g_ended = 1;
    horizon_ps4_log(title);
    // The thread that stopped may have been holding it.
    for (int i = 0; i < 20 && pthread_mutex_trylock(&g_screen_lock); ++i) sceKernelUsleep(100000);
    if (!horizon_screen_is_open()) {
        if (g_game_video >= 0) sceVideoOutClose(g_game_video);
        int rc = horizon_screen_open();
        if (rc < 0) {
            char line[64];
            snprintf(line, sizeof(line), "no screen: %x", (unsigned)rc);
            horizon_ps4_log(line);
        }
    }
    if (horizon_screen_is_open()) {
        draw_log(COLOUR_BAD, title);
    } else {
        horizon_ps4_notify(title);
    }
    stay();
}

int32_t __wrap_sceVideoOutOpen(int32_t user, int32_t bus, int32_t index, const void *param) {
    if (!g_game) return __real_sceVideoOutOpen(user, bus, index, param);
    horizon_ps4_log("The game opens the display.");
    pthread_mutex_lock(&g_screen_lock);
    if (!g_ended) horizon_screen_close();
    int32_t handle = __real_sceVideoOutOpen(user, bus, index, param);
    g_game_video = handle;
    pthread_mutex_unlock(&g_screen_lock);
    char line[64];
    snprintf(line, sizeof(line), "The display: %x", (unsigned)handle);
    horizon_ps4_log(line);
    return handle;
}

void __real_exit(int code) __attribute__((noreturn));
__attribute__((noreturn)) void __wrap_exit(int code) {
    if (!g_game) __real_exit(code);
    if (code == 0) horizon_ps4_exit(0); // returning to the system any other way counts as a crash
    char title[64];
    snprintf(title, sizeof(title), "Horizon closed with an error (code %d)", code);
    game_over(title);
    __builtin_unreachable();
}

// The mapped, readable range `address` is in. Returns whether there is one.
static int readable(uintptr_t address, uintptr_t *start, uintptr_t *end) {
    OrbisKernelVirtualQueryInfo info;
    memset(&info, 0, sizeof(info));
    if (sceKernelVirtualQuery((const void *)address, 0, &info, sizeof(info)) != 0) return 0;
    *start = (uintptr_t)info.unk01; // the SDK's names; orbis_boot.cpp checked what they are
    *end = (uintptr_t)info.unk02;
    return (info.unk04 & 1) && address >= *start && address < *end;
}

// Whether `word` is where some call in our code returns to: just after a call instruction.
static int follows_call(uint64_t word) {
    static uintptr_t start, end; // the part of the code looked at last
    if (word < TEXT_START + 8 || word >= TEXT_END) return 0;
    if ((word - 7 < start || word > end) && (!readable(word - 7, &start, &end) || word > end)) {
        start = end = 0;
        return 0;
    }
    const uint8_t *at = (const uint8_t *)word;
    if (at[-5] == 0xe8) return 1;
    // ff /2, 2 to 7 bytes long: a call through a register or a pointer.
    for (int length = 2; length <= 7; ++length) {
        if (at[-length] == 0xff && (at[1 - length] & 0x38) == 0x10) return 1;
    }
    return 0;
}

// The registers the kernel saved when the thread stopped at `rip` and `rsp`. They are on the stack this
// handler runs on, above it, in FreeBSD's order (see horizon_diag_registers).
static void log_registers(uint64_t rip, uint64_t rsp) {
    // Volatile, as the compiler may assume that nobody reads beyond this function's own variables.
    const volatile uint64_t *words = __builtin_frame_address(0);
    uintptr_t start, end;
    if (!readable((uintptr_t)words, &start, &end)) return;
    for (int i = 21; i < 0x1000 && (uintptr_t)(words + i + 4) <= end; ++i) {
        if (words[i] != 0x43 || words[i + 3] != 0x3b || words[i - 1] != rip
            || words[i + 2] != rsp) {
            continue;
        }
        const volatile uint64_t *r = words + i - 21;
        char line[400];
        snprintf(line, sizeof(line),
                 "registers: rdi %llx rsi %llx rdx %llx rcx %llx r8 %llx r9 %llx rax %llx rbx %llx "
                 "rbp %llx r10 %llx r11 %llx r12 %llx r13 %llx r14 %llx r15 %llx",
                 (unsigned long long)r[1], (unsigned long long)r[2], (unsigned long long)r[3],
                 (unsigned long long)r[4], (unsigned long long)r[5], (unsigned long long)r[6],
                 (unsigned long long)r[7], (unsigned long long)r[8], (unsigned long long)r[9],
                 (unsigned long long)r[10], (unsigned long long)r[11], (unsigned long long)r[12],
                 (unsigned long long)r[13], (unsigned long long)r[14], (unsigned long long)r[15]);
        horizon_ps4_log(line);
        return;
    }
    horizon_ps4_log("registers: not found");
}

// Which thread crashed, and how it got there: every place in our code its stack says a call
// returns to, nearest first. Some are left over from calls that had already ended.
static void log_callers(uint64_t rsp) {
    char line[200];
    char name[64] = "";
    scePthreadGetname((OrbisPthread)pthread_self(), name);
    name[sizeof(name) - 1] = 0;
    snprintf(line, sizeof(line), "crashed thread: \"%s\"%s", name,
             pthread_equal(pthread_self(), g_main) ? " (main)" : "");
    horizon_ps4_log(line);
    uintptr_t start, end;
    rsp &= ~(uint64_t)7;
    if (!readable(rsp, &start, &end)) {
        horizon_ps4_log("called from: its stack can't be read");
        return;
    }
    const uint64_t *stack = (const uint64_t *)rsp;
    size_t words = (end - rsp) / 8;
    if (words > 0x4000) words = 0x4000;
    int found = 0, used = 0;
    for (size_t i = 0; i < words && found < 64; ++i) {
        if (!follows_call(stack[i])) continue;
        if (used == 0) used = snprintf(line, sizeof(line), "called from:");
        used += snprintf(line + used, sizeof(line) - (size_t)used, " %llx",
                         (unsigned long long)(stack[i] - TEXT_START));
        if (++found % 8 == 0) {
            horizon_ps4_log(line);
            used = 0;
        }
    }
    if (used) horizon_ps4_log(line);
    if (!found) horizon_ps4_log("called from: nothing on its stack is our code");
}

static void log_fatal(const char *format, va_list args) {
    char line[512];
    vsnprintf(line, sizeof(line), format, args);
    horizon_ps4_log(line);
    // The one line that says where: shown too, for whoever can't fetch the file.
    const char *rip = strstr(line, "fatal: rip ");
    unsigned long long at, stack;
    if (rip && sscanf(rip, "fatal: rip %llx rsp %llx", &at, &stack) == 2) {
        char message[256];
        snprintf(message, sizeof(message), "CRASHED in: %s\nat %llx", g_stage,
                 at - (unsigned long long)TEXT_START);
        g_crash_at = at - (unsigned long long)TEXT_START;
        if (!g_game) tell(COLOUR_BAD, message);
        log_registers(at, stack);
        log_callers(stack);
    } else if (!g_game && (strstr(line, "fatal: signal") || strstr(line, "fatal: frame"))) {
        horizon_screen_text(COLOUR_DIM, line);
    }
}

static void after_crash(const char *what) {
    char message[256];
    if (g_game) {
        orbis_report_heap("crash"); // atomic counters only
        snprintf(message, sizeof(message), "Horizon crashed (%s) at %llx, code at %llx", what,
                 g_crash_at, (unsigned long long)TEXT_START);
        game_over(message);
    }
    snprintf(message, sizeof(message), "CRASHED (%s) in: %s\nOur code starts at %llx", what,
             g_stage, (unsigned long long)TEXT_START);
    tell(COLOUR_BAD, message);
    stay();
}

// The kernel passes FreeBSD's ucontext, which the SDK's headers don't describe. A user thread's
// cs is 0x43 and ss 0x3b, three words apart, with rip just before cs and rsp just before ss (as
// orbis-compat's orbis_boot.cpp measured). Returns whether it found them.
int horizon_diag_registers(const uint64_t *words, int count, uint64_t *rip, uint64_t *rsp) {
    for (int i = 1; i + 3 < count; ++i) {
        if (words[i] == 0x43 && words[i + 3] == 0x3b) {
            *rip = words[i - 1];
            *rsp = words[i + 2];
            return 1;
        }
    }
    return 0;
}

#define CALLERS 24
static uint64_t g_rip, g_callers[CALLERS];
static int g_caller_count;
static volatile int g_captured;

// Runs on the stuck thread: its place, and whatever on its stack points into our code.
static void capture(int sig, void *info, void *context) {
    (void)sig; (void)info;
    uint64_t rsp = 0;
    if (horizon_diag_registers(context, 96, &g_rip, &rsp)) {
        const uint64_t *stack = (const uint64_t *)rsp;
        const uint64_t *end = (const uint64_t *)g_stack_top;
        for (int i = 0; stack + i < end && i < 0x2000 && g_caller_count < CALLERS; ++i) {
            if (stack[i] > TEXT_START && stack[i] < TEXT_END) {
                g_callers[g_caller_count++] = stack[i];
            }
        }
        g_captured = 1;
    } else {
        g_captured = -1;
    }
}

static void report_stuck(void) {
    char message[256];
    snprintf(message, sizeof(message), "STUCK in: %s", g_stage);
    horizon_ps4_log(message);
    int rc = pthread_kill(g_main, 30); // FreeBSD's SIGUSR1; the SDK's headers have Linux's
    for (int i = 0; i < 30 && !g_captured; ++i) sceKernelUsleep(100000);
    if (g_captured == 1) {
        uint64_t near = g_rip;
        // Inside a system library, our own last call says more.
        if ((near < TEXT_START || near >= TEXT_END) && g_caller_count) near = g_callers[0];
        snprintf(message, sizeof(message), "STUCK in: %s\nat %llx", g_stage,
                 (unsigned long long)(near - TEXT_START));
        tell(COLOUR_BAD, message);
        char line[320];
        int used = snprintf(line, sizeof(line), "Exactly at %llx, called from:",
                            (unsigned long long)(g_rip - TEXT_START));
        for (int i = 0; i < g_caller_count; ++i) {
            used += snprintf(line + used, sizeof(line) - (size_t)used, " %llx",
                             (unsigned long long)(g_callers[i] - TEXT_START));
        }
        horizon_ps4_log(line);
        horizon_screen_text(COLOUR_DIM, line);
    } else {
        snprintf(message, sizeof(message), "STUCK in: %s\n(no address: %d, %d)", g_stage, rc,
                 g_captured);
        tell(COLOUR_BAD, message);
    }
}

static void *watchdog(void *unused) {
    (void)unused;
    unsigned seen = g_stage_count;
    for (int seconds = 0;; ++seconds) {
        sceKernelUsleep(1000000);
        if (g_ended) return NULL;
        char status[192];
        snprintf(status, sizeof(status), "Working on: %s (%d s)", g_stage, seconds + 1);
        horizon_screen_status(status);
        if (g_stage_count != seen) {
            seen = g_stage_count;
            seconds = 0;
        } else if (seconds >= STUCK_AFTER) {
            report_stuck();
            stay();
        }
    }
    return NULL;
}

// Settings for the graphics driver and the game, read before either starts, so that a test on the
// console needs no new build: lines of NAME=VALUE in /data/horizon/debug.txt. An empty value turns
// a default below off.
#define DEBUG_FILE "/data/horizon/debug.txt"

static void debug_setting(char *line) {
    static const char *const ours[] = {"ORBIS_", "RADV_", "MESA_", "HORIZON_"};
    while (*line == ' ' || *line == '\t') line++;
    size_t end = strlen(line);
    while (end && (line[end - 1] == ' ' || line[end - 1] == '\t' || line[end - 1] == '\r')) line[--end] = 0;
    char *value = strchr(line, '=');
    if (!*line || *line == '#' || !value) return;
    *value++ = 0;
    for (size_t i = 0; i < sizeof(ours) / sizeof(*ours); i++) {
        if (strncmp(line, ours[i], strlen(ours[i]))) continue;
        setenv(line, value, 1);
        char said[160];
        snprintf(said, sizeof(said), "debug.txt: %s=%s", line, value);
        horizon_ps4_log(said);
        return;
    }
}

// What the player's last game saved; the game itself logs later changes.
static void log_saved_graphics(void) {
    int fd = sceKernelOpen("/data/horizon/horizon-graphics.txt", 0, 0);
    if (fd < 0) return;
    static char text[4096];
    ssize_t got = sceKernelRead(fd, text, sizeof(text) - 1);
    sceKernelClose(fd);
    if (got <= 0) return;
    for (ssize_t i = 0; i < got; i++)
        if (text[i] == '\n' || text[i] == '\r') text[i] = ' ';
    text[got] = 0;
    horizon_ps4_log("Saved graphics settings:");
    horizon_ps4_log(text);
}

static void debug_settings(void) {
    // If the graphics chip stops, the driver's report names the command it stopped at: a mark at
    // most every 256 words of commands, and one for the work that finished.
    setenv("ORBIS_PROGRESS_MARKS", "256", 0);
    setenv("ORBIS_PROGRESS_EOP", "1", 0);
    // The graphics memory. The driver's own 1 GiB ran out on the higher graphics presets.
    setenv("ORBIS_ARENA_MIB", "2048", 0);
    int fd = sceKernelOpen(DEBUG_FILE, 0, 0);
    if (fd < 0) return;
    static char text[4096];
    ssize_t got = sceKernelRead(fd, text, sizeof(text) - 1);
    sceKernelClose(fd);
    if (got <= 0) return;
    text[got] = 0;
    char *line = strncmp(text, "\xef\xbb\xbf", 3) ? text : text + 3; // Windows' Notepad
    while (line) {
        char *next = strchr(line, '\n');
        if (next) *next++ = 0;
        debug_setting(line);
        line = next;
    }
}

// FreeBSD's struct sigaction, which the kernel reads.
struct kernel_sigaction {
    void (*handler)(int, void *, void *);
    int flags;
    uint32_t mask[4];
};

// Call first, on the main thread; it may run before main.
void horizon_ps4_diag_start(const char *title, const char *path) {
    horizon_ps4_lock_malloc(); // may be ahead of its constructor
    int screen = horizon_screen_open();
    sceSystemServiceHideSplashScreen();
    sceKernelMkdir("/data/horizon", 0777);
    sceKernelMkdir("/data/horizon/logs", 0777);
    g_log = sceKernelOpen(path, 0x601, 0666); // FreeBSD's O_WRONLY | O_CREAT | O_TRUNC
    char message[128];
    tell(COLOUR_TEXT, title);
    if (screen < 0) {
        snprintf(message, sizeof(message), "No screen: %x", (unsigned)screen);
        tell(COLOUR_BAD, message);
    }
    if (g_log < 0) {
        snprintf(message, sizeof(message), "No log file: %x", (unsigned)g_log);
        tell(COLOUR_BAD, message);
    }
    horizon_ps4_stage("crash reporter");
    g_main = pthread_self();
    g_stack_top = (uintptr_t)__builtin_frame_address(0);
    struct kernel_sigaction action;
    memset(&action, 0, sizeof(action));
    action.handler = capture;
    action.flags = 0x0040 | 0x0002; // FreeBSD's SA_SIGINFO | SA_RESTART
    int signal_rc = sigaction(30, (const void *)&action, NULL);
    // Straight from the system: the SDK's pthread_create uses the heap and a signal stack first, and
    // the watchdog has to outlive a hang in those.
    OrbisPthread thread;
    int thread_rc = scePthreadCreate(&thread, NULL, watchdog, NULL, "watchdog");
    snprintf(message, sizeof(message), "watchdog: signal %d, thread %d", signal_rc, thread_rc);
    horizon_ps4_stage_result(message, signal_rc == 0 && thread_rc == 0);
    horizon_ps4_stage("heap");
    void *volatile block = malloc(0x10000);
    horizon_ps4_stage_result(block ? "heap: ok" : "heap: FAILED", block != NULL);
    free(block);
    horizon_ps4_stage("crash handlers");
    orbis_set_log_fatal(log_fatal);
    orbis_set_fatal_action(after_crash);
    orbis_install_crash_handlers();
    horizon_ps4_stage_result("crash handlers: ok", 1);
    horizon_ps4_stage("Rust startup");
}

static void log_sdk(const char *format, va_list args) {
    char line[512];
    vsnprintf(line, sizeof(line), format, args);
    horizon_ps4_log(line);
}

// For the game: call first, before main.
void horizon_ps4_game_start(void) {
    horizon_ps4_lock_malloc(); // may be ahead of its constructor
    g_game = 1;
    sceKernelMkdir("/data/horizon", 0777);
    sceKernelMkdir("/data/horizon/logs", 0777);
    sceKernelRename(GAME_LOG, "/data/horizon/logs/game-before.txt");
    g_log = sceKernelOpen(GAME_LOG, 0x609, 0666); // O_WRONLY | O_APPEND | O_CREAT | O_TRUNC
    // Rust prints here too. The system's own stdout blocks while nobody reads the console's log.
    horizon_ps4_output = g_log;
    // For C, the log is opened as 1 and 2, as dup2 is refused: a new file gets the lowest free number.
    if (g_log > 2) {
        close(1);
        close(2);
        int fd;
        while ((fd = sceKernelOpen(GAME_LOG, 0x9, 0)) >= 0 && fd <= 2) {} // O_WRONLY | O_APPEND
        if (fd > 2) sceKernelClose(fd);
    }
    int screen = horizon_screen_open();
    sceSystemServiceHideSplashScreen();
    if (screen < 0) {
        char line[64];
        snprintf(line, sizeof(line), "no screen: %x", (unsigned)screen);
        tell(COLOUR_BAD, line);
    }
    g_main = pthread_self();
    horizon_ps4_log("Starting");
    sceKernelMkdir("/data/horizon/tmp", 0777); // there is no /tmp
    setenv("TMPDIR", "/data/horizon/tmp", 0);
    setenv("HOME", "/data/horizon", 0);
    log_saved_graphics();
    debug_settings();
    orbis_set_log(log_sdk);
    orbis_set_log_fatal(log_fatal);
    orbis_set_fatal_action(after_crash);
    orbis_install_crash_handlers();
    OrbisPthread thread;
    scePthreadCreate(&thread, NULL, show_start, NULL, "start screen");
}
