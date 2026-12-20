// PlayStation 4 (Orbis OS) POSIX + FreeBSD-12 Rust std ABI bridge and hardware services shim.
// Bridges Rust's `x86_64-orbis-freebsd` stdlib & crates onto OpenOrbis + orbis-compat + Orbis OS libkernel.

#include <orbis_prefix.h>
#include <errno.h>
#include <fcntl.h>
#include <dirent.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>

#include <orbis/AudioOut.h>
#include <orbis/CommonDialog.h>
#include <orbis/ImeDialog.h>
#include <orbis/Sysmodule.h>
#include <orbis/Net.h>
#include <orbis/Pad.h>
#include <orbis/SystemService.h>
#include <orbis/UserService.h>
#include <orbis/libkernel.h>

// ---------------------------------------------------------------------------
// 1. The heap's locks.
//
// Don't define `__error` here: Rust's std calls it for errno, and so does the SDK's
// `__errno_location`. libkernel has it, and a bridge between the two calls itself forever.
// ---------------------------------------------------------------------------

// The SDK's malloc takes its locks only when musl's thread count isn't zero, and nothing counts:
// threads come from libkernel, not from musl. Without this, two threads using the heap at once
// corrupt it. The fields are the start of musl's `struct __libc`.
extern struct {
    int can_do_threads, threaded, secure;
    volatile int threads_minus_1;
} __libc __attribute__((visibility("hidden")));

__attribute__((constructor)) void horizon_ps4_lock_malloc(void) {
    __libc.threads_minus_1 = 1;
}

// How those locks wait. The SDK's version returns at once, so a waiting thread would spin, and
// could keep the thread that holds the lock off its core.
__attribute__((visibility("hidden"))) void __wait(volatile int *address, volatile int *waiters,
                                                  int value, int private) {
    (void)waiters;
    (void)private;
    for (int i = 0; i < 100; ++i) {
        if (*address != value) return;
        __builtin_ia32_pause();
    }
    sceKernelUsleep(50);
}

// (2. What Rust expects of the system: horizon_rust_abi.c.)

// ---------------------------------------------------------------------------
// 3. Randomness, sysctl, environment, and POSIX helpers for Rust std & crates
// ---------------------------------------------------------------------------
ssize_t getrandom(void *buf, size_t buflen, unsigned int flags) {
    (void)flags;
    if (!buf) {
        errno = EFAULT;
        return -1;
    }
    uint8_t *out = (uint8_t *)buf;
    size_t done = 0;

    int fd = open("/dev/urandom", O_RDONLY);
    if (fd >= 0) {
        while (done < buflen) {
            ssize_t r = read(fd, out + done, buflen - done);
            if (r <= 0) break;
            done += (size_t)r;
        }
        close(fd);
    }

    // Fallback Mix using hardware timestamp + ASLR address if /dev/urandom returned short
    uint64_t state = (uint64_t)sceKernelGetProcessTime() ^ (uintptr_t)buf ^ 0x9E3779B97F4A7C15ULL;
    while (done < buflen) {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        uint64_t z = state * 0x2545F4914F6CDD1DULL;
        size_t chunk = (buflen - done < sizeof(z)) ? (buflen - done) : sizeof(z);
        memcpy(out + done, &z, chunk);
        done += chunk;
    }
    return (ssize_t)done;
}

int getentropy(void *buf, size_t buflen) {
    if (buflen > 256) {
        errno = EIO;
        return -1;
    }
    return getrandom(buf, buflen, 0) == (ssize_t)buflen ? 0 : -1;
}

void arc4random_buf(void *buf, size_t nbytes) {
    (void)getrandom(buf, nbytes, 0);
}

// sysctl / sysctlbyname used by Rust std (available_parallelism, current_exe, etc.)
int sysctl(const int *name, unsigned int namelen, void *oldp, size_t *oldlenp,
           const void *newp, size_t newlen) {
    (void)newp;
    (void)newlen;
    if (!name || namelen < 2) {
        errno = EINVAL;
        return -1;
    }
    // CTL_HW (6), HW_NCPU (3) -> 8 AMD Jaguar cores (6-7 game-usable, report 6)
    if (name[0] == 6 && name[1] == 3) {
        int ncpu = 6;
        if (oldp && oldlenp && *oldlenp >= sizeof(int)) {
            *(int *)oldp = ncpu;
        }
        if (oldlenp) *oldlenp = sizeof(int);
        return 0;
    }
    // CTL_KERN (1), KERN_PROC (14), KERN_PROC_PATHNAME (12) -> "/app0/eboot.bin"
    if (namelen >= 4 && name[0] == 1 && name[1] == 14 && name[2] == 12) {
        const char *exe = "/app0/eboot.bin";
        size_t len = strlen(exe) + 1;
        if (oldp && oldlenp) {
            if (*oldlenp < len) {
                errno = ENOMEM;
                return -1;
            }
            memcpy(oldp, exe, len);
        }
        if (oldlenp) *oldlenp = len;
        return 0;
    }
    // CTL_KERN (1), KERN_ARND (37) -> random bytes
    if (name[0] == 1 && name[1] == 37) {
        if (oldp && oldlenp && *oldlenp > 0) {
            (void)getrandom(oldp, *oldlenp, 0);
        }
        return 0;
    }
    errno = ENOENT;
    return -1;
}

int sysctlbyname(const char *name, void *oldp, size_t *oldlenp,
                 const void *newp, size_t newlen) {
    (void)newp;
    (void)newlen;
    if (!name) {
        errno = EINVAL;
        return -1;
    }
    if (strcmp(name, "hw.ncpu") == 0 || strcmp(name, "hw.logicalcpu") == 0) {
        int ncpu = 6;
        if (oldp && oldlenp && *oldlenp >= sizeof(int)) *(int *)oldp = ncpu;
        if (oldlenp) *oldlenp = sizeof(int);
        return 0;
    }
    if (strcmp(name, "hw.physmem") == 0 || strcmp(name, "hw.usermem") == 0) {
        uint64_t mem = 4500ULL * 1024ULL * 1024ULL;
        if (oldp && oldlenp && *oldlenp >= sizeof(uint64_t)) *(uint64_t *)oldp = mem;
        if (oldlenp) *oldlenp = sizeof(uint64_t);
        return 0;
    }
    errno = ENOENT;
    return -1;
}

// Thread naming & attributes used by Rust std::thread
void pthread_set_name_np(pthread_t tid, const char *name) {
    (void)tid;
    if (name) {
        scePthreadRename((OrbisPthread)tid, name);
    }
}

int pthread_setname_np(pthread_t tid, const char *name) {
    pthread_set_name_np(tid, name);
    return 0;
}

int cpuset_getaffinity(int level, int which, int64_t id, size_t setsize, void *mask) {
    (void)level; (void)which; (void)id;
    if (mask && setsize > 0) {
        memset(mask, 0, setsize);
        ((uint8_t *)mask)[0] = 0x3F; // 6 cores available
        return 0;
    }
    errno = EINVAL;
    return -1;
}

int getpeereid(int s, uid_t *euid, gid_t *egid) {
    (void)s;
    if (euid) *euid = 0;
    if (egid) *egid = 0;
    return 0;
}

// FreeBSD's uname(3) is an inline over __xuname(field size, buffer): five fields of that size.
int __xuname(int field_size, void *buf) {
    if (!buf || field_size <= 0) {
        errno = EINVAL;
        return -1;
    }
    size_t size = (size_t)field_size;
    char host[256] = "";
    if (gethostname(host, sizeof(host) - 1) != 0 || !host[0]) {
        snprintf(host, sizeof(host), "ps4");
    }
    const char *fields[5] = {"FreeBSD", host, "9.0", "Orbis OS", "amd64"};
    memset(buf, 0, size * 5);
    for (size_t i = 0; i < 5; ++i) {
        snprintf((char *)buf + i * size, size, "%s", fields[i]);
    }
    return 0;
}

// Process reaping control, which rustix wraps: a console game has no child processes.
int procctl(int idtype, int64_t id, int cmd, void *data) {
    (void)idtype; (void)id; (void)cmd; (void)data;
    errno = ENOSYS;
    return -1;
}

// No other program can be started. Rust's std asks for these first, with FreeBSD's 8-byte types;
// the SDK's own would write its far larger ones over the caller's stack.
int posix_spawnattr_init(void *attributes) {
    (void)attributes;
    return ENOSYS;
}

int posix_spawn_file_actions_init(void *actions) {
    (void)actions;
    return ENOSYS;
}

// Weak symbols referenced by Rust std / orbis-compat that must not remain undefined imports for create-fself
int posix_spawn_file_actions_addchdir(void *actions, const char *path) {
    (void)actions; (void)path;
    return ENOSYS;
}

int posix_spawn_file_actions_addchdir_np(void *actions, const char *path) {
    (void)actions; (void)path;
    return ENOSYS;
}

int32_t sceKernelInternalMemoryGetAvailableSize(size_t *out_size) {
    if (out_size) *out_size = 0;
    return -1;
}

// Clean PS4 application exit & notification helpers exposed to Rust
void horizon_ps4_notify(const char *msg) {
    if (!msg) return;
    OrbisNotificationRequest req;
    memset(&req, 0, sizeof(req));
    req.type = NotificationRequest;
    req.targetId = -1;
    snprintf(req.message, sizeof(req.message), "%s", msg);
    sceKernelSendNotificationRequest(0, &req, sizeof(req), 0);
}

void horizon_ps4_log(const char *line); // horizon_diag.c

__attribute__((noreturn)) void horizon_ps4_exit(int code) {
    // No message: stdout blocks the caller while nobody reads the console's log.
    (void)code;
    horizon_ps4_log("Closed normally.");
    sceSystemServiceLoadExec("exit", NULL);
    for (;;) {
        sceKernelUsleep(100000);
    }
}

// Initialize PS4 directories (/data/horizon) and user service
int horizon_ps4_early_init(int *out_user_id) {
    // The system leaves pic1.png on the screen until the program says it has started.
    sceSystemServiceHideSplashScreen();
    sceKernelMkdir("/data/horizon", 0777);
    sceKernelMkdir("/data/horizon/saves", 0777);
    sceKernelMkdir("/data/horizon/horizon-mods", 0777);
    sceKernelMkdir("/data/horizon/resourcepacks", 0777);
    sceKernelMkdir("/data/horizon/shaderpacks", 0777);
    sceKernelMkdir("/data/horizon/logs", 0777);
    sceKernelMkdir("/data/horizon/cache", 0777);
    sceKernelMkdir("/data/horizon/resources", 0777);

    int user_id = -1;
    OrbisUserServiceInitializeParams params;
    memset(&params, 0, sizeof(params));
    params.priority = 700;
    (void)sceUserServiceInitialize(&params);
    if (sceUserServiceGetInitialUser(&user_id) != 0 || user_id < 0) {
        user_id = 1;
    }
    if (out_user_id) {
        *out_user_id = user_id;
    }
    return 0;
}

// DualShock 4 pad bridge
// Both winit's event loop (touchpad pointer) and horizon-ps4 (the game's pad) ask for the pad;
// a second scePadOpen for the same user fails, so the first handle is shared.
static pthread_mutex_t g_pad_lock = PTHREAD_MUTEX_INITIALIZER;
static int g_pad_user = -1;
static int g_pad_handle = -1;

void horizon_ps4_log(const char *line);

#define PAD_INVALID_HANDLE ((int)0x80920003)
#define PAD_ALREADY_OPENED ((int)0x80920004)

static int pad_try_open(int user_id, int *failure) {
    int handle = scePadOpen(user_id, 0, 0, NULL);
    if (handle == PAD_ALREADY_OPENED) handle = scePadGetHandle(user_id, 0, 0);
    if (handle < 0) *failure = handle;
    return handle;
}

// The pad of `user_id`, or else of whoever is in front of the console or signed in. It is asked
// for on every frame until it opens, so a failure is logged only when it is a new one.
int horizon_ps4_pad_open(int user_id) {
    pthread_mutex_lock(&g_pad_lock);
    if (g_pad_handle < 0) {
        static int init_result = 0, initialized = 0, logged = 0;
        if (!initialized) {
            init_result = scePadInit();
            initialized = 1;
        }
        int users[2 + ORBIS_USER_SERVICE_MAX_LOGIN_USERS];
        int count = 0, foreground = -1, failure = 0;
        users[count++] = user_id;
        if (sceUserServiceGetForegroundUser(&foreground) == 0) users[count++] = foreground;
        OrbisUserServiceLoginUserIdList list;
        if (sceUserServiceGetLoginUserIdList(&list) == 0) {
            for (int i = 0; i < ORBIS_USER_SERVICE_MAX_LOGIN_USERS; ++i) {
                users[count++] = list.userId[i];
            }
        }
        for (int i = 0; i < count && g_pad_handle < 0; ++i) {
            if (users[i] < 0) continue;
            int handle = pad_try_open(users[i], &failure);
            if (handle >= 0) {
                g_pad_handle = handle;
                g_pad_user = users[i];
            }
        }
        int result = g_pad_handle >= 0 ? 1 : failure;
        if (result != logged) {
            char line[160];
            logged = result;
            // No user's number: it stays in a log that players share.
            snprintf(line, sizeof(line),
                     "controller: %s (init %x, open %x, handle %d, %s user)",
                     g_pad_handle >= 0 ? "opened" : "could not be opened", (unsigned)init_result,
                     (unsigned)failure, g_pad_handle,
                     g_pad_user == user_id ? "the starting" : "another");
            horizon_ps4_log(line);
        }
    }
    int result = g_pad_handle;
    pthread_mutex_unlock(&g_pad_lock);
    return result;
}

typedef struct HorizonPs4PadState {
    uint32_t buttons;
    uint8_t  lx;
    uint8_t  ly;
    uint8_t  rx;
    uint8_t  ry;
    uint8_t  l2;
    uint8_t  r2;
    uint8_t  touch_points;
    uint16_t touch_x;
    uint16_t touch_y;
    uint8_t  connected;
} HorizonPs4PadState;

int horizon_ps4_pad_read(int handle, HorizonPs4PadState *out) {
    if (handle < 0 || !out) return -1;
    static int logged_result = 1, logged_connected = -1, logged_buttons = 0;
    static uint32_t last_buttons = 0;
    char line[160];
    OrbisPadData data;
    memset(&data, 0, sizeof(data));
    // The shared handle, which may be newer than the caller's.
    int rc = g_pad_handle < 0 ? PAD_INVALID_HANDLE : scePadReadState(g_pad_handle, &data);
    if (rc != logged_result || data.connected != logged_connected) {
        logged_result = rc;
        logged_connected = data.connected;
        snprintf(line, sizeof(line),
                 "controller: read %x, connected %u, buttons %x, sticks %u %u %u %u", (unsigned)rc,
                 data.connected, data.buttons, data.leftStick.x, data.leftStick.y,
                 data.rightStick.x, data.rightStick.y);
        horizon_ps4_log(line);
    }
    if (rc == PAD_INVALID_HANDLE) {
        pthread_mutex_lock(&g_pad_lock);
        g_pad_handle = -1;
        pthread_mutex_unlock(&g_pad_lock);
        horizon_ps4_pad_open(g_pad_user);
    }
    if (rc < 0) return rc;
    // The first few presses. The top bit alone means that the system keeps the pad to itself.
    if (data.buttons != last_buttons && logged_buttons < 16) {
        ++logged_buttons;
        snprintf(line, sizeof(line), "controller: buttons %x", data.buttons);
        horizon_ps4_log(line);
    }
    last_buttons = data.buttons;
    out->buttons      = data.buttons;
    out->lx           = data.leftStick.x;
    out->ly           = data.leftStick.y;
    out->rx           = data.rightStick.x;
    out->ry           = data.rightStick.y;
    out->l2           = data.analogButtons.l2;
    out->r2           = data.analogButtons.r2;
    out->touch_points = data.touch.fingers;
    if (data.touch.fingers > 0) {
        out->touch_x  = data.touch.touch[0].x;
        out->touch_y  = data.touch.touch[0].y;
    }
    // A pressed button is proof enough of a pad.
    out->connected    = data.connected || (data.buttons & 0x7fffffff) != 0;
    return 0;
}

int horizon_ps4_pad_set_vibration(int handle, uint8_t large_motor, uint8_t small_motor) {
    if (handle < 0) return -1;
    OrbisPadVibeParam vibe;
    vibe.lgMotor = large_motor;
    vibe.smMotor = small_motor;
    return scePadSetVibration(handle, &vibe);
}

// The system's on-screen keyboard. Its texts are UTF-16, whatever wchar_t is here.
#define IME_MAX 2048
#define IME_MULTILINE 0x1
#define IME_NO_AUTO_CAPITALIZATION 0x2
static uint16_t g_ime_text[IME_MAX + 1];
static int g_ime_open = 0;
// Polls in a row that found no keyboard at all.
static int g_ime_absent = 0;

int horizon_ps4_ime_showing(void) { return g_ime_open; }

int horizon_ps4_ime_open(uint32_t user, const uint16_t *text, uint32_t max_length, int lines) {
    char line[96];
    if (g_ime_open) return -1;
    if (max_length == 0 || max_length > IME_MAX) max_length = IME_MAX;
    // Loading it again does nothing.
    int module = sceSysmoduleLoadModule(ORBIS_SYSMODULE_IME_DIALOG);
    if (module < 0) {
        snprintf(line, sizeof(line), "keyboard: no module (%x)", (unsigned)module);
        horizon_ps4_log(line);
        return module;
    }
    sceCommonDialogInitialize(); // an error when it is already
    memset(g_ime_text, 0, sizeof(g_ime_text));
    for (uint32_t i = 0; i < max_length && text[i]; ++i) g_ime_text[i] = text[i];

    OrbisImeDialogSetting setting;
    memset(&setting, 0, sizeof(setting));
    setting.userId = user;
    setting.type = ORBIS_TYPE_DEFAULT;
    setting.enterLabel = ORBIS_BUTTON_LABEL_DEFAULT;
    // Commands are lower case.
    setting.option = IME_NO_AUTO_CAPITALIZATION | (lines ? IME_MULTILINE : 0);
    setting.maxTextLength = max_length;
    setting.inputTextBuffer = (wchar_t *)g_ime_text;
    setting.posx = 960.0f;
    setting.posy = 540.0f;
    setting.horizontalAlignment = ORBIS_H_CENTER;
    setting.verticalAlignment = ORBIS_V_CENTER;
    int rc = sceImeDialogInit(&setting, NULL);
    snprintf(line, sizeof(line), "keyboard: opened (%x)", (unsigned)rc);
    horizon_ps4_log(line);
    g_ime_open = rc == 0;
    g_ime_absent = 0;
    return rc;
}

// 0 while typing, 1 with the text, -1 when it closed without one. The end takes the keyboard away,
// so there is one caller only (crates/horizon-ps4/src/keyboard.rs).
int horizon_ps4_ime_poll(const uint16_t **text) {
    if (!g_ime_open) return -1;
    OrbisDialogStatus status = sceImeDialogGetStatus();
    if (status != ORBIS_DIALOG_STATUS_STOPPED) {
        // It may not be there yet; one that stays away for two seconds isn't coming back.
        g_ime_absent = status == ORBIS_DIALOG_STATUS_RUNNING ? 0 : g_ime_absent + 1;
        if (g_ime_absent < 120) return 0;
    }
    OrbisDialogResult result;
    memset(&result, 0, sizeof(result));
    int rc = sceImeDialogGetResult(&result);
    sceImeDialogTerm();
    g_ime_open = 0;
    g_ime_text[IME_MAX] = 0;
    *text = g_ime_text;
    // How it ended and how long the text is, never the text.
    int length = 0;
    while (g_ime_text[length]) ++length;
    char line[96];
    snprintf(line, sizeof(line), "keyboard: ended (status %d, result %x, end %d, length %d)",
             (int)status, (unsigned)rc, (int)result.endstatus, length);
    horizon_ps4_log(line);
    return rc == 0 && result.endstatus == ORBIS_DIALOG_OK ? 1 : -1;
}

// The keyboard goes away over the next frames: poll until it has.
void horizon_ps4_ime_close(void) {
    if (!g_ime_open) return;
    horizon_ps4_log("keyboard: the game closes it");
    sceImeDialogAbort();
}

int horizon_ps4_pad_set_lightbar(int handle, uint8_t r, uint8_t g, uint8_t b) {
    if (handle < 0) return -1;
    OrbisPadColor col;
    col.r = r;
    col.g = g;
    col.b = b;
    col.a = 255;
    return scePadSetLightBar(handle, &col);
}

// SceAudioOut 48 kHz 16-bit stereo PCM output bridge
// Called on the thread that will feed the port.
int horizon_ps4_audio_open(int samples_per_grain) {
    sceAudioOutInit();
    // Ahead of the game's other threads (700; lower goes first), so that a busy frame doesn't
    // starve the port. The thread sleeps in sceAudioOutOutput nearly all the time.
    int set = scePthreadSetprio(scePthreadSelf(), 400), is = -1;
    scePthreadGetprio(scePthreadSelf(), &is);
    char line[96];
    snprintf(line, sizeof(line), "Sound thread: priority %d (set: %x)", is, (unsigned)set);
    horizon_ps4_log(line);
    // The main port belongs to the console, not to a player: a player's number is refused with
    // 0x809b0001.
    return sceAudioOutOpen(
        ORBIS_USER_SERVICE_USER_ID_SYSTEM,
        ORBIS_AUDIO_OUT_PORT_TYPE_MAIN,
        0,
        (uint32_t)samples_per_grain,
        48000,
        ORBIS_AUDIO_OUT_PARAM_FORMAT_S16_STEREO
    );
}

int horizon_ps4_audio_output(int handle, const int16_t *pcm_stereo) {
    if (handle < 0) return -1;
    return sceAudioOutOutput(handle, (void *)pcm_stereo);
}

void horizon_ps4_audio_close(int handle) {
    if (handle >= 0) {
        sceAudioOutClose(handle);
    }
}
