// What Rust expects of the system. Its std and libc crate are built for FreeBSD 12; under them are
// a FreeBSD 9 kernel and the SDK's libc, with other layouts and numbers, and with functions that
// only fail. Mesa and libc++ need those as they are, so ps4/orbis-ld.sh renames the functions in
// rust_abi.syms in Rust's objects alone, to the ones here.

#include <errno.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "horizon_links.h"

#ifdef HORIZON_ABI_HOST_TEST
#include "abi_host.h"
#else
#include <orbis_prefix.h>
#include <arpa/inet.h>
#include <dirent.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <poll.h>
#include <pthread.h>
#include <sys/file.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/uio.h>
#include <time.h>
#include <unistd.h>
#include <orbis/Net.h>
#include <orbis/libkernel.h>
// The SDK defines this as d_ino, which its struct doesn't have.
#undef d_fileno
#define HOME "/data/horizon"
#endif

// FreeBSD's numbers, as Rust passes them.
#define RS_AT_FDCWD (-100)
#define RS_AT_SYMLINK_NOFOLLOW 0x200
#define RS_AT_REMOVEDIR 0x800
#define RS_O_NOFOLLOW 0x100
#define RS_O_DIRECTORY 0x20000
#define RS_F_DUPFD_CLOEXEC 17
#define RS_SOCK_CLOEXEC 0x10000000
#define RS_SOCK_NONBLOCK 0x20000000

static int fail(int error) {
    errno = error;
    return -1;
}

// ---------------------------------------------------------------------------
// Paths. The console refuses chdir, and libkernel has none of the calls that take a directory's
// descriptor, so paths are made absolute here: the working directory is kept in g_cwd, and the
// path of every directory Rust opens by its descriptor.
// ---------------------------------------------------------------------------
#define DIRECTORIES 1024
static char *g_directories[DIRECTORIES];
static char g_cwd[PATH_SIZE] = HOME;
static pthread_mutex_t g_directories_lock = PTHREAD_MUTEX_INITIALIZER; // for both

static void remember_directory(int fd, const char *path) {
    if (fd < 0 || fd >= DIRECTORIES) return;
    char *copy = strdup(path);
    pthread_mutex_lock(&g_directories_lock);
    char *old = g_directories[fd];
    g_directories[fd] = copy;
    pthread_mutex_unlock(&g_directories_lock);
    free(old);
}

// Writes the absolute path into `out`: 0, or -1 with errno.
static int absolute(int dirfd, const char *path, char out[PATH_SIZE]) {
    if (!path) return fail(EFAULT);
    if (!*path) return fail(ENOENT);
    int length;
    if (*path == '/') {
        length = snprintf(out, PATH_SIZE, "%s", path);
    } else if (dirfd == RS_AT_FDCWD) {
        pthread_mutex_lock(&g_directories_lock);
        length = snprintf(out, PATH_SIZE, "%s/%s", g_cwd, path);
        pthread_mutex_unlock(&g_directories_lock);
    } else {
        length = -1;
        pthread_mutex_lock(&g_directories_lock);
        if (dirfd >= 0 && dirfd < DIRECTORIES && g_directories[dirfd]) {
            length = snprintf(out, PATH_SIZE, "%s/%s", g_directories[dirfd], path);
        }
        pthread_mutex_unlock(&g_directories_lock);
        if (length < 0) return fail(ENOTDIR);
    }
    return length < PATH_SIZE ? 0 : fail(ENAMETOOLONG);
}

// The path to read: past every link.
static int to_read(int dirfd, const char *path, char out[PATH_SIZE]) {
    return absolute(dirfd, path, out) || horizon_links_follow(out, 1) < 0 ? -1 : 0;
}

// The path to change. What a link leads to is Minecraft's own file, which the game only reads: a
// change through one is refused, rather than trusted not to happen.
static int to_change(int dirfd, const char *path, char out[PATH_SIZE], int last) {
    if (absolute(dirfd, path, out)) return -1;
    int followed = horizon_links_follow(out, last);
    return followed > 0 ? fail(EACCES) : followed;
}

static int open_path(int dirfd, const char *path, int flags, int mode) {
    char full[PATH_SIZE], target[PATH_SIZE];
    int change = (flags & O_ACCMODE) != O_RDONLY || (flags & (O_CREAT | O_TRUNC));
    if (change) {
        if (to_change(dirfd, path, full, 1)) return -1;
    } else if (flags & RS_O_NOFOLLOW) {
        // How Rust removes a folder without entering what its links lead to.
        if (absolute(dirfd, path, full) || horizon_links_follow(full, 0) < 0) return -1;
        if (horizon_link_read(full, target)) return fail(ELOOP);
    } else if (to_read(dirfd, path, full)) {
        return -1;
    }
    // Later FreeBSDs' O_PATH and O_RESOLVE_BENEATH. Without the first it is an ordinary open.
    int fd = open(full, flags & ~0xc00000, mode);
    struct stat found;
    // Rust also opens directories without O_DIRECTORY.
    if (fd >= 0 && (flags & O_ACCMODE) == O_RDONLY && !fstat(fd, &found) &&
        S_ISDIR(found.st_mode)) {
        remember_directory(fd, full);
    }
    return fd;
}

// The mode is only there with O_CREAT.
#define OPTIONAL_MODE(last)                \
    int mode = 0;                          \
    if (flags & O_CREAT) {                 \
        va_list args;                      \
        va_start(args, last);              \
        mode = va_arg(args, int);          \
        va_end(args);                      \
    }

int horizon_rs_open(const char *path, int flags, ...) {
    OPTIONAL_MODE(flags)
    return open_path(RS_AT_FDCWD, path, flags, mode);
}

int horizon_rs_openat(int dirfd, const char *path, int flags, ...) {
    OPTIONAL_MODE(flags)
    return open_path(dirfd, path, flags, mode);
}

int horizon_rs_mkdirat(int dirfd, const char *path, mode_t mode) {
    char full[PATH_SIZE];
    return to_change(dirfd, path, full, 0) ? -1 : mkdir(full, mode);
}

int horizon_rs_mkdir(const char *path, mode_t mode) {
    return horizon_rs_mkdirat(RS_AT_FDCWD, path, mode);
}

int horizon_rs_unlinkat(int dirfd, const char *path, int flags) {
    char full[PATH_SIZE];
    if (to_change(dirfd, path, full, 0)) return -1;
    return flags & RS_AT_REMOVEDIR ? rmdir(full) : unlink(full);
}

int horizon_rs_unlink(const char *path) {
    return horizon_rs_unlinkat(RS_AT_FDCWD, path, 0);
}

int horizon_rs_rmdir(const char *path) {
    return horizon_rs_unlinkat(RS_AT_FDCWD, path, RS_AT_REMOVEDIR);
}

int horizon_rs_renameat(int from_dir, const char *from, int to_dir, const char *to) {
    char full_from[PATH_SIZE], full_to[PATH_SIZE];
    if (to_change(from_dir, from, full_from, 0) || to_change(to_dir, to, full_to, 0)) return -1;
    return rename(full_from, full_to);
}

int horizon_rs_rename(const char *from, const char *to) {
    return horizon_rs_renameat(RS_AT_FDCWD, from, RS_AT_FDCWD, to);
}

int horizon_rs_faccessat(int dirfd, const char *path, int mode, int flags) {
    char full[PATH_SIZE];
    (void)flags;
    return to_read(dirfd, path, full) ? -1 : access(full, mode);
}

int horizon_rs_access(const char *path, int mode) {
    return horizon_rs_faccessat(RS_AT_FDCWD, path, mode, 0);
}

int horizon_rs_fchmodat(int dirfd, const char *path, mode_t mode, int flags) {
    char full[PATH_SIZE];
    (void)flags;
    return to_change(dirfd, path, full, 1) ? -1 : chmod(full, mode);
}

int horizon_rs_chmod(const char *path, mode_t mode) {
    return horizon_rs_fchmodat(RS_AT_FDCWD, path, mode, 0);
}

char *horizon_rs_getcwd(char *out, size_t size) {
    char cwd[PATH_SIZE];
    pthread_mutex_lock(&g_directories_lock);
    strcpy(cwd, g_cwd);
    pthread_mutex_unlock(&g_directories_lock);
    if (!out) return strdup(cwd);
    if (size <= strlen(cwd)) {
        errno = size ? ERANGE : EINVAL;
        return NULL;
    }
    return strcpy(out, cwd);
}

// Without links outside the cache folder: `.`, `..` and repeated slashes to take out first.
char *horizon_rs_realpath(const char *path, char *out) {
    char full[PATH_SIZE], clean[PATH_SIZE];
    if (absolute(RS_AT_FDCWD, path, full)) return NULL;
    size_t length = 0;
    for (const char *part = full; *part;) {
        while (*part == '/') ++part;
        size_t size = strcspn(part, "/");
        if (size == 2 && part[0] == '.' && part[1] == '.') {
            while (length && clean[--length] != '/') {}
        } else if (size && !(size == 1 && part[0] == '.')) {
            clean[length++] = '/';
            memcpy(clean + length, part, size);
            length += size;
        }
        part += size;
    }
    if (!length) clean[length++] = '/';
    clean[length] = 0;
    struct stat found;
    if (horizon_links_follow(clean, 1) < 0 || stat(clean, &found)) return NULL;
    length = strlen(clean);
    if (!out) return strdup(clean);
    return memcpy(out, clean, length + 1);
}

int horizon_rs_chdir(const char *path) {
    char clean[PATH_SIZE];
    struct stat found;
    if (!horizon_rs_realpath(path, clean) || stat(clean, &found)) return -1;
    if (!S_ISDIR(found.st_mode)) return fail(ENOTDIR);
    pthread_mutex_lock(&g_directories_lock);
    strcpy(g_cwd, clean);
    pthread_mutex_unlock(&g_directories_lock);
    return 0;
}

int horizon_rs_fchdir(int fd) {
    char full[PATH_SIZE];
    return absolute(fd, ".", full) ? -1 : horizon_rs_chdir(full);
}

// ---------------------------------------------------------------------------
// Links. The console has none. In the game's cache folder horizon_links.c stands in for them;
// elsewhere a new one is a copy, as a hard link always is. The game links what it then only reads.
// ---------------------------------------------------------------------------
static int copy_file(const char *from, const char *to) {
    int in = open(from, O_RDONLY);
    if (in < 0) return -1;
    int out = open(to, O_WRONLY | O_CREAT | O_EXCL, 0666);
    size_t size = 256 * 1024;
    char *buffer = out < 0 ? NULL : malloc(size);
    ssize_t got = out < 0 || !buffer ? -1 : 1;
    while (got > 0 && (got = read(in, buffer, size)) > 0) {
        for (ssize_t done = 0, wrote; done < got; done += wrote) {
            wrote = write(out, buffer + done, (size_t)(got - done));
            if (wrote <= 0) {
                if (wrote == 0) errno = EIO;
                got = -1;
                break;
            }
        }
    }
    if (got == 0 && fsync(out)) got = -1;
    int error = errno;
    free(buffer);
    close(in);
    if (out >= 0) close(out);
    if (out >= 0 && got < 0) unlink(to);
    errno = error;
    return got < 0 ? -1 : 0;
}

// The console's kernel also lists names that were deleted or renamed away, with file number 0.
// FreeBSD's readdir passes over them; the SDK's does not.
static struct dirent *next_entry(DIR *directory) {
    struct dirent *entry;
    do {
        entry = readdir(directory);
    } while (entry && !entry->d_fileno);
    return entry;
}

static int copy_tree(const char *from, const char *to) {
    struct stat found;
    if (stat(from, &found)) return -1;
    if (!S_ISDIR(found.st_mode)) return copy_file(from, to);
    // Copying a folder into itself would not end.
    size_t length = strlen(from);
    if (!strncmp(from, to, length) && (to[length] == '/' || !to[length])) return fail(EINVAL);
    DIR *directory = opendir(from);
    if (!directory) return -1;
    int rc = mkdir(to, 0777);
    char *paths = rc ? NULL : malloc(2 * PATH_SIZE);
    if (!rc && !paths) rc = -1;
    for (struct dirent *entry; !rc && (entry = next_entry(directory));) {
        if (!strcmp(entry->d_name, ".") || !strcmp(entry->d_name, "..")) continue;
        int a = snprintf(paths, PATH_SIZE, "%s/%s", from, entry->d_name);
        int b = snprintf(paths + PATH_SIZE, PATH_SIZE, "%s/%s", to, entry->d_name);
        rc = a >= PATH_SIZE || b >= PATH_SIZE ? fail(ENAMETOOLONG)
                                              : copy_tree(paths, paths + PATH_SIZE);
    }
    int error = errno;
    free(paths);
    closedir(directory);
    errno = error;
    return rc;
}

int horizon_rs_linkat(int from_dir, const char *from, int to_dir, const char *to, int flags) {
    char full_from[PATH_SIZE], full_to[PATH_SIZE];
    struct stat found;
    (void)flags;
    if (to_read(from_dir, from, full_from) || to_change(to_dir, to, full_to, 0)) return -1;
    if (stat(full_from, &found)) return -1;
    return S_ISDIR(found.st_mode) ? fail(EPERM) : copy_file(full_from, full_to);
}

int horizon_rs_link(const char *from, const char *to) {
    return horizon_rs_linkat(RS_AT_FDCWD, from, RS_AT_FDCWD, to, 0);
}

int horizon_rs_symlinkat(const char *target, int dirfd, const char *at) {
    char from[PATH_SIZE], to[PATH_SIZE], clean[PATH_SIZE];
    if (to_change(dirfd, at, to, 0)) return -1;
    if (!target || !*target) return fail(ENOENT);
    // A relative target starts in the link's own folder.
    int length = (int)(strrchr(to, '/') - to);
    length = *target == '/' ? snprintf(from, PATH_SIZE, "%s", target)
                            : snprintf(from, PATH_SIZE, "%.*s/%s", length, to, target);
    if (length >= PATH_SIZE) return fail(ENAMETOOLONG);
    if (!horizon_rs_realpath(from, clean)) return -1;
    return horizon_links_here(to) ? horizon_link_make(clean, to) : copy_tree(clean, to);
}

int horizon_rs_symlink(const char *target, const char *at) {
    return horizon_rs_symlinkat(target, RS_AT_FDCWD, at);
}

ssize_t horizon_rs_readlinkat(int dirfd, const char *path, char *out, size_t size) {
    char full[PATH_SIZE], target[PATH_SIZE];
    struct stat found;
    if (absolute(dirfd, path, full) || horizon_links_follow(full, 0) < 0 || stat(full, &found)) {
        return -1;
    }
    if (!horizon_link_read(full, target)) return fail(EINVAL); // there, but not a link
    size_t length = strlen(target);
    if (length > size) length = size;
    memcpy(out, target, length);
    return (ssize_t)length;
}

ssize_t horizon_rs_readlink(const char *path, char *out, size_t size) {
    return horizon_rs_readlinkat(RS_AT_FDCWD, path, out, size);
}

// A folder's names can't be synced by themselves here: the file system does that.
int horizon_rs_fsync(int fd) {
    struct stat found;
    if (fsync(fd) == 0) return 0;
    int error = errno;
    if (!fstat(fd, &found) && S_ISDIR(found.st_mode)) return 0;
    return fail(error);
}

// ---------------------------------------------------------------------------
// File information
// ---------------------------------------------------------------------------
struct fbsd12_timespec {
    int64_t tv_sec;
    int64_t tv_nsec;
};

struct fbsd12_stat {
    uint64_t st_dev;
    uint64_t st_ino;
    uint64_t st_nlink;
    uint16_t st_mode;
    int16_t  st_padding0;
    uint32_t st_uid;
    uint32_t st_gid;
    int32_t  st_padding1;
    uint64_t st_rdev;
    struct fbsd12_timespec st_atim;
    struct fbsd12_timespec st_mtim;
    struct fbsd12_timespec st_ctim;
    struct fbsd12_timespec st_birthtim;
    int64_t  st_size;
    int64_t  st_blocks;
    int32_t  st_blksize;
    uint32_t st_flags;
    uint64_t st_gen;
    int64_t  st_spare[10];
};

_Static_assert(sizeof(struct fbsd12_stat) == 224, "size of FreeBSD 12's stat");
_Static_assert(offsetof(struct fbsd12_stat, st_size) == 112, "place of FreeBSD 12's st_size");

static void translate_stat_to_fbsd12(const struct stat *src, struct fbsd12_stat *dst) {
    memset(dst, 0, sizeof(*dst));
    dst->st_dev       = (uint64_t)src->st_dev;
    dst->st_ino       = (uint64_t)src->st_ino;
    dst->st_nlink     = (uint64_t)src->st_nlink;
    dst->st_mode      = (uint16_t)(src->st_mode & 0xFFFFu);
    dst->st_uid       = (uint32_t)src->st_uid;
    dst->st_gid       = (uint32_t)src->st_gid;
    dst->st_rdev      = (uint64_t)src->st_rdev;
    dst->st_atim.tv_sec  = (int64_t)src->st_atim.tv_sec;
    dst->st_atim.tv_nsec = (int64_t)src->st_atim.tv_nsec;
    dst->st_mtim.tv_sec  = (int64_t)src->st_mtim.tv_sec;
    dst->st_mtim.tv_nsec = (int64_t)src->st_mtim.tv_nsec;
    dst->st_ctim.tv_sec  = (int64_t)src->st_ctim.tv_sec;
    dst->st_ctim.tv_nsec = (int64_t)src->st_ctim.tv_nsec;
    dst->st_birthtim.tv_sec  = (int64_t)src->st_birthtim.tv_sec;
    dst->st_birthtim.tv_nsec = (int64_t)src->st_birthtim.tv_nsec;
    dst->st_size      = (int64_t)src->st_size;
    dst->st_blocks    = (int64_t)src->st_blocks;
    dst->st_blksize   = (int32_t)src->st_blksize;
    dst->st_flags     = (uint32_t)src->st_flags;
    dst->st_gen       = (uint64_t)src->st_gen;
}

int horizon_rs_fstatat(int dirfd, const char *path, struct fbsd12_stat *out, int flags) {
    char full[PATH_SIZE], target[PATH_SIZE];
    struct stat found;
    int follow = !(flags & RS_AT_SYMLINK_NOFOLLOW);
    if (absolute(dirfd, path, full) || horizon_links_follow(full, follow) < 0 ||
        stat(full, &found)) {
        return -1;
    }
    translate_stat_to_fbsd12(&found, out);
    if (!follow && horizon_link_read(full, target)) {
        out->st_mode = (uint16_t)((out->st_mode & ~S_IFMT) | S_IFLNK);
        out->st_size = (int64_t)strlen(target);
    }
    return 0;
}

int horizon_rs_stat(const char *path, struct fbsd12_stat *out) {
    return horizon_rs_fstatat(RS_AT_FDCWD, path, out, 0);
}

int horizon_rs_lstat(const char *path, struct fbsd12_stat *out) {
    return horizon_rs_fstatat(RS_AT_FDCWD, path, out, RS_AT_SYMLINK_NOFOLLOW);
}

// Rust's times (UTIME_NOW is -1 and UTIME_OMIT -2 here) as the ones the console can set.
static void console_times(const struct fbsd12_timespec *times, const struct stat *found,
                          struct timeval out[2]) {
    struct timeval now;
    gettimeofday(&now, NULL);
    const struct timespec old[2] = {found->st_atim, found->st_mtim};
    for (int i = 0; i < 2; ++i) {
        out[i] = now;
        if (times && times[i].tv_nsec == -2) {
            out[i].tv_sec = old[i].tv_sec;
            out[i].tv_usec = old[i].tv_nsec / 1000;
        } else if (times && times[i].tv_nsec != -1) {
            out[i].tv_sec = times[i].tv_sec;
            out[i].tv_usec = times[i].tv_nsec / 1000;
        }
    }
}

int horizon_rs_utimensat(int dirfd, const char *path, const struct fbsd12_timespec *times,
                         int flags) {
    char full[PATH_SIZE];
    struct stat found;
    struct timeval set[2];
    (void)flags;
    if (to_change(dirfd, path, full, 1) || stat(full, &found)) return -1;
    console_times(times, &found, set);
    return utimes(full, set);
}

int horizon_rs_futimens(int fd, const struct fbsd12_timespec *times) {
    struct stat found;
    struct timeval set[2];
    if (fstat(fd, &found)) return -1;
    console_times(times, &found, set);
    return futimes(fd, set);
}

int horizon_rs_fstat(int fd, struct fbsd12_stat *out) {
    struct stat found;
    if (fstat(fd, &found)) return -1;
    translate_stat_to_fbsd12(&found, out);
    return 0;
}

// The SDK's struct is larger than Rust's and in another order. Nobody needs these enough to trust
// its numbers: callers take an error as "not known".
int horizon_rs_statvfs(const char *path, void *out) {
    (void)path;
    (void)out;
    return fail(ENOSYS);
}

int horizon_rs_fstatvfs(int fd, void *out) {
    (void)fd;
    (void)out;
    return fail(ENOSYS);
}

int horizon_rs_fstatfs(int fd, void *out) {
    (void)fd;
    (void)out;
    return fail(ENOSYS);
}

struct fbsd12_dirent {
    uint64_t d_fileno;
    int64_t  d_off;
    uint16_t d_reclen;
    uint8_t  d_type;
    uint8_t  d_pad0;
    uint16_t d_namlen;
    uint16_t d_pad1;
    char     d_name[256];
};

_Static_assert(sizeof(struct fbsd12_dirent) == 280, "size of FreeBSD 12's dirent");
_Static_assert(offsetof(struct fbsd12_dirent, d_name) == 24, "place of FreeBSD 12's d_name");

DIR *horizon_rs_opendir(const char *path) {
    char full[PATH_SIZE];
    if (to_read(RS_AT_FDCWD, path, full)) return NULL;
    DIR *directory = opendir(full);
    if (directory) remember_directory(dirfd(directory), full);
    return directory;
}

// Good until this thread's next call: Rust copies the entry at once.
struct fbsd12_dirent *horizon_rs_readdir(DIR *directory) {
    static __thread struct fbsd12_dirent entry;
    struct dirent *found = next_entry(directory);
    if (!found) return NULL;
    memset(&entry, 0, sizeof(entry));
    size_t length = strnlen(found->d_name, sizeof(entry.d_name) - 1);
    entry.d_fileno = found->d_fileno;
    entry.d_reclen = sizeof(entry);
    entry.d_type = found->d_type;
    entry.d_namlen = (uint16_t)length;
    memcpy(entry.d_name, found->d_name, length);
    char full[PATH_SIZE], target[PATH_SIZE];
    if (found->d_type == DT_REG && !absolute(dirfd(directory), entry.d_name, full) &&
        horizon_link_read(full, target)) {
        entry.d_type = DT_LNK;
    }
    return &entry;
}

// ---------------------------------------------------------------------------
// Descriptors and sockets. Setting a flag while opening came after FreeBSD 9.
// ---------------------------------------------------------------------------

// The console's own way to make a socket non-blocking (WebKit's PlayStation port uses it too): it
// refuses FIONBIO with EACCES.
static int set_socket_nonblocking(int fd, int on) {
    return setsockopt(fd, 0xffff /* SOL_SOCKET */, 0x1200 /* SO_NBIO */, &on, sizeof(on));
}

static int set_nonblocking(int fd, int on) {
    if (set_socket_nonblocking(fd, on) == 0) return 0;
    int status = fcntl(fd, F_GETFL, 0);
    if (status < 0) return -1;
    int wanted = on ? status | O_NONBLOCK : status & ~O_NONBLOCK;
    return wanted == status ? 0 : fcntl(fd, F_SETFL, wanted);
}

int horizon_rs_ioctl(int fd, unsigned long request, ...) {
    va_list args;
    va_start(args, request);
    void *argument = va_arg(args, void *);
    va_end(args);
    if ((uint32_t)request == 0x8004667eu /* FIONBIO */) {
        return set_nonblocking(fd, *(const int *)argument != 0);
    }
    return ioctl(fd, request, argument);
}

// The console refuses every way to duplicate a descriptor (dup is EPERM, F_DUPFD EINVAL). A copy
// is therefore the same number, and Rust's close only closes it once each copy has been closed.
// As with real copies, they share the position, the flags and the connection.
#define DESCRIPTORS 4096
static int g_copies[DESCRIPTORS];
static pthread_mutex_t g_copies_lock = PTHREAD_MUTEX_INITIALIZER;

int horizon_rs_dup(int fd) {
    if (fcntl(fd, F_GETFD, 0) < 0 && errno == EBADF) return -1;
    if (fd < 0 || fd >= DESCRIPTORS) return fail(EMFILE);
    pthread_mutex_lock(&g_copies_lock);
    ++g_copies[fd];
    pthread_mutex_unlock(&g_copies_lock);
    return fd;
}

int horizon_rs_close(int fd) {
    if (fd >= 0 && fd < DESCRIPTORS) {
        pthread_mutex_lock(&g_copies_lock);
        int copied = g_copies[fd] > 0;
        if (copied) --g_copies[fd];
        pthread_mutex_unlock(&g_copies_lock);
        if (copied) return 0;
    }
    return close(fd);
}

// Where Rust's stdout and stderr go, once horizon_diag.c has opened the game's log.
int horizon_ps4_output = -1;

static int output(int fd) {
    return (fd == 1 || fd == 2) && horizon_ps4_output >= 0 ? horizon_ps4_output : fd;
}

ssize_t horizon_rs_write(int fd, const void *data, size_t size) {
    return write(output(fd), data, size);
}

ssize_t horizon_rs_writev(int fd, const struct iovec *parts, int count) {
    return writev(output(fd), parts, count);
}

// The same for what C prints, such as the graphics driver's messages: the C library's streams end in
// these two, and opening the log as 1 and 2 (horizon_diag.c) didn't catch them.
ssize_t __real__write(int fd, const void *data, size_t size);
ssize_t __real__writev(int fd, const struct iovec *parts, int count);

ssize_t __wrap__write(int fd, const void *data, size_t size) {
    return __real__write(output(fd), data, size);
}

ssize_t __wrap__writev(int fd, const struct iovec *parts, int count) {
    return __real__writev(output(fd), parts, count);
}

int horizon_rs_fcntl(int fd, int command, ...) {
    va_list args;
    va_start(args, command);
    long argument = va_arg(args, long);
    va_end(args);
    if (command == F_DUPFD || command == RS_F_DUPFD_CLOEXEC) return horizon_rs_dup(fd);
    // Whether a descriptor is closed when the process runs another program: it never can here, and
    // the console may refuse to change it. mio gives up on its event queue if this fails.
    if (command == F_SETFD) {
        return fcntl(fd, F_SETFD, argument) < 0 && errno == EBADF ? -1 : 0;
    }
    if (command == F_SETFL && set_socket_nonblocking(fd, (argument & O_NONBLOCK) != 0) == 0) {
        return 0;
    }
    return fcntl(fd, command, argument);
}

static int with_socket_flags(int fd, int flags, int accepted) {
    if (fd < 0) return fd;
    if (flags & RS_SOCK_CLOEXEC) fcntl(fd, F_SETFD, FD_CLOEXEC);
    // An accepted socket has its listener's setting, so it's set either way.
    if (accepted || (flags & RS_SOCK_NONBLOCK)) {
        set_nonblocking(fd, (flags & RS_SOCK_NONBLOCK) != 0);
    }
    return fd;
}

int horizon_rs_socket(int family, int type, int protocol) {
    int flags = type & (RS_SOCK_CLOEXEC | RS_SOCK_NONBLOCK);
    return with_socket_flags(socket(family, type & ~flags, protocol), flags, 0);
}

int horizon_rs_accept4(int fd, struct sockaddr *address, socklen_t *length, int flags) {
    return with_socket_flags(accept(fd, address, length), flags, 1);
}

int horizon_rs_ppoll(struct pollfd *fds, unsigned count, const struct timespec *timeout,
                     const void *signals) {
    (void)signals;
    int64_t wait = -1;
    if (timeout) wait = (int64_t)timeout->tv_sec * 1000 + (timeout->tv_nsec + 999999) / 1000000;
    return poll(fds, count, wait > INT32_MAX ? INT32_MAX : (int)wait);
}

// FreeBSD 12 kevent (64 bytes, with int64_t ext[4]) vs FreeBSD 9/11 kevent (32 bytes)
struct fbsd9_kevent {
    uintptr_t ident;
    int16_t   filter;
    uint16_t  flags;
    uint32_t  fflags;
    intptr_t  data;
    void     *udata;
};

struct fbsd12_kevent {
    uintptr_t ident;
    int16_t   filter;
    uint16_t  flags;
    uint32_t  fflags;
    int64_t   data;
    void     *udata;
    uint64_t  ext[4];
};

#define RS_EV_RECEIPT 0x0040
#define RS_EV_ERROR 0x4000

extern int kevent(int kq, const struct fbsd9_kevent *changelist, int nchanges,
                  struct fbsd9_kevent *eventlist, int nevents, const struct timespec *timeout);

int horizon_rs_kevent(int kq, const struct fbsd12_kevent *changelist, int nchanges,
                       struct fbsd12_kevent *eventlist, int nevents,
                       const struct timespec *timeout) {
    // EV_RECEIPT asks for each change's own result instead of events. Done here one change at a
    // time, so it doesn't depend on the console knowing the flag.
    int receipts = nchanges > 0 && changelist && eventlist && nevents >= nchanges;
    for (int i = 0; receipts && i < nchanges; ++i) {
        receipts = (changelist[i].flags & RS_EV_RECEIPT) != 0;
    }
    if (receipts) {
        for (int i = 0; i < nchanges; ++i) {
            struct fbsd12_kevent change = changelist[i]; // eventlist may be the same memory
            struct fbsd9_kevent one = {change.ident,  change.filter,         change.flags & ~RS_EV_RECEIPT,
                                       change.fflags, (intptr_t)change.data, change.udata};
            const struct timespec now = {0, 0};
            int result = kevent(kq, &one, 1, NULL, 0, &now) < 0 ? errno : 0;
            if (result == EBADF) return -1;
            change.flags |= RS_EV_ERROR;
            change.data = result;
            eventlist[i] = change;
        }
        return nchanges;
    }

    struct fbsd9_kevent stack_chg[16];
    struct fbsd9_kevent stack_ev[16];
    struct fbsd9_kevent *chg = NULL;
    struct fbsd9_kevent *ev  = NULL;

    if (nchanges > 0 && changelist) {
        chg = (nchanges <= 16) ? stack_chg : (struct fbsd9_kevent *)malloc((size_t)nchanges * sizeof(*chg));
        if (!chg) { errno = ENOMEM; return -1; }
        for (int i = 0; i < nchanges; ++i) {
            chg[i].ident  = changelist[i].ident;
            chg[i].filter = changelist[i].filter;
            chg[i].flags  = changelist[i].flags;
            chg[i].fflags = changelist[i].fflags;
            chg[i].data   = (intptr_t)changelist[i].data;
            chg[i].udata  = changelist[i].udata;
        }
    }
    if (nevents > 0 && eventlist) {
        ev = (nevents <= 16) ? stack_ev : (struct fbsd9_kevent *)malloc((size_t)nevents * sizeof(*ev));
        if (!ev) {
            if (chg && chg != stack_chg) free(chg);
            errno = ENOMEM;
            return -1;
        }
    }

    int rc = kevent(kq, chg, nchanges, ev, nevents, timeout);
    if (rc > 0 && ev && eventlist) {
        for (int i = 0; i < rc; ++i) {
            memset(&eventlist[i], 0, sizeof(eventlist[i]));
            eventlist[i].ident  = ev[i].ident;
            eventlist[i].filter = ev[i].filter;
            eventlist[i].flags  = ev[i].flags;
            eventlist[i].fflags = ev[i].fflags;
            eventlist[i].data   = (int64_t)ev[i].data;
            eventlist[i].udata  = ev[i].udata;
        }
    }

    if (chg && chg != stack_chg) free(chg);
    if (ev  && ev  != stack_ev)  free(ev);
    return rc;
}

// A console runs one Horizon, so where its file system has no locks nothing else can hold one.
int horizon_rs_flock(int fd, int operation) {
    if (flock(fd, operation) == 0) return 0;
    return errno == EWOULDBLOCK || errno == EINTR || errno == EBADF ? -1 : 0;
}

// ---------------------------------------------------------------------------
// Names to addresses. The SDK's version asks the server in /etc/resolv.conf, which isn't there, and
// returns another layout.
// ---------------------------------------------------------------------------
struct rs_sockaddr_in {
    uint8_t length, family;
    uint16_t port;
    uint8_t address[4], zero[8];
};

struct rs_sockaddr_in6 {
    uint8_t length, family;
    uint16_t port;
    uint32_t flow;
    uint8_t address[16];
    uint32_t scope;
};

struct rs_addrinfo {
    int flags, family, type, protocol;
    uint32_t address_length;
    char *name;
    void *address;
    struct rs_addrinfo *next;
};

_Static_assert(sizeof(struct rs_addrinfo) == 48, "size of FreeBSD's addrinfo");
_Static_assert(offsetof(struct rs_addrinfo, address) == 32, "place of FreeBSD's ai_addr");

enum { RS_INET = 2, RS_INET6 = 28, RS_PASSIVE = 1, RS_NUMERICHOST = 4 };
enum { RS_AGAIN = 2, RS_FAMILY = 5, RS_MEMORY = 6, RS_NONAME = 8, RS_SERVICE = 9 };

static int g_dns_error;

// The system's last error from looking a name up.
int horizon_ps4_dns_error(void) {
    return g_dns_error;
}

static int look_up(const char *name, uint8_t address[4]) {
    static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
    static int pool = -1;
    pthread_mutex_lock(&lock);
    if (pool < 0) {
        sceNetInit(); // an error if it's already up, which is fine
        pool = sceNetPoolCreate("horizon-dns", 64 * 1024, 0);
    }
    int shared = pool;
    pthread_mutex_unlock(&lock);
    if (shared < 0) {
        g_dns_error = shared;
        return RS_MEMORY;
    }
    int resolver = sceNetResolverCreate("horizon-dns", shared, 0);
    if (resolver < 0) {
        g_dns_error = resolver;
        return RS_MEMORY;
    }
    OrbisNetInAddr found;
    memset(&found, 0, sizeof(found));
    int rc = sceNetResolverStartNtoa(resolver, name, &found, 0, 0, 0);
    sceNetResolverDestroy(resolver);
    if (rc < 0) {
        g_dns_error = rc;
        return RS_AGAIN;
    }
    memcpy(address, &found.s_addr, 4);
    return 0;
}

int horizon_rs_getaddrinfo(const char *name, const char *service, const struct rs_addrinfo *hints,
                           struct rs_addrinfo **out) {
    struct rs_addrinfo none;
    memset(&none, 0, sizeof(none));
    if (!hints) hints = &none;
    if (!name && !service) return RS_NONAME;
    if (hints->family && hints->family != RS_INET && hints->family != RS_INET6) return RS_FAMILY;
    unsigned long port = 0;
    if (service && *service) {
        char *end;
        port = strtoul(service, &end, 10);
        if (*end || port > 65535) return RS_SERVICE;
    }
    uint8_t v4[4] = {127, 0, 0, 1}, v6[16] = {0};
    int family = RS_INET;
    if (!name) {
        if (hints->flags & RS_PASSIVE) memset(v4, 0, sizeof(v4));
    } else if (strchr(name, ':')) {
        family = RS_INET6;
        if (inet_pton(AF_INET6, name, v6) != 1) return RS_NONAME;
    } else if (inet_pton(AF_INET, name, v4) != 1 && strcmp(name, "localhost") != 0) {
        if (hints->flags & RS_NUMERICHOST) return RS_NONAME;
        int error = look_up(name, v4);
        if (error) return error;
    }
    if (hints->family && hints->family != family) return RS_NONAME;

    struct {
        struct rs_addrinfo info;
        union {
            struct rs_sockaddr_in v4;
            struct rs_sockaddr_in6 v6;
        } address;
    } *result = calloc(1, sizeof(*result));
    if (!result) return RS_MEMORY;
    uint16_t network_port = (uint16_t)(port << 8 | port >> 8);
    if (family == RS_INET) {
        result->address.v4.length = sizeof(result->address.v4);
        result->address.v4.family = RS_INET;
        result->address.v4.port = network_port;
        memcpy(result->address.v4.address, v4, sizeof(v4));
        result->info.address_length = sizeof(result->address.v4);
    } else {
        result->address.v6.length = sizeof(result->address.v6);
        result->address.v6.family = RS_INET6;
        result->address.v6.port = network_port;
        memcpy(result->address.v6.address, v6, sizeof(v6));
        result->info.address_length = sizeof(result->address.v6);
    }
    result->info.family = family;
    result->info.type = hints->type ? hints->type : SOCK_STREAM;
    result->info.protocol = hints->protocol;
    result->info.address = &result->address;
    *out = &result->info;
    return 0;
}

void horizon_rs_freeaddrinfo(struct rs_addrinfo *list) {
    while (list) {
        struct rs_addrinfo *next = list->next;
        free(list);
        list = next;
    }
}

const char *horizon_rs_gai_strerror(int error) {
    switch (error) {
    case RS_AGAIN: return "the name could not be looked up";
    case RS_FAMILY: return "unknown address family";
    case RS_MEMORY: return "the network is not available";
    case RS_NONAME: return "no such address";
    case RS_SERVICE: return "unknown service";
    default: return "unknown error";
    }
}

// For the smoke test: the error of each way to a non-blocking socket, and of a plain connection to
// `port` on this machine.
void horizon_ps4_socket_probe(int port, char *out, size_t size) {
    int on = 1, results[4];
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    results[0] = ioctl(fd, 0x8004667eul, &on) ? errno : 0;
    close(fd);
    fd = socket(AF_INET, SOCK_STREAM, 0);
    results[1] = set_socket_nonblocking(fd, 1) ? errno : 0;
    close(fd);
    fd = socket(AF_INET, SOCK_STREAM, 0);
    results[2] = fcntl(fd, F_SETFL, O_NONBLOCK) ? errno : 0;
    close(fd);
    fd = socket(AF_INET, SOCK_STREAM, 0);
    struct rs_sockaddr_in address = {sizeof(address), RS_INET, 0, {127, 0, 0, 1}, {0}};
    address.port = (uint16_t)(port << 8 | port >> 8);
    results[3] = connect(fd, (const struct sockaddr *)&address, sizeof(address)) ? errno : 0;
    close(fd);
    snprintf(out, size, "ioctl %d, nbio %d, setfl %d, connect %d", results[0], results[1],
             results[2], results[3]);
}

// ---------------------------------------------------------------------------
// sysconf: FreeBSD's numbers mean other things to the SDK.
// ---------------------------------------------------------------------------
long horizon_rs_sysconf(int name) {
    switch (name) {
    case 5: // _SC_OPEN_MAX
    case 56: // _SC_IOV_MAX
        return 1024;
    case 47: // _SC_PAGESIZE
        return 0x4000;
    case 57: // _SC_NPROCESSORS_CONF
    case 58: // _SC_NPROCESSORS_ONLN
        return 6; // what the system leaves to games
    case 121: // _SC_PHYS_PAGES
        return (long)(sceKernelGetDirectMemorySize() / 0x4000);
    default:
        return fail(EINVAL);
    }
}
