// What horizon_rust_abi.c needs of the console, on a PC: for links.c.
#pragma once
#include <arpa/inet.h>
#include <dirent.h>
#include <fcntl.h>
#include <netdb.h>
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

// FreeBSD's struct, with the fields Linux lacks.
struct host_stat {
    uint64_t st_dev, st_ino, st_nlink, st_rdev, st_gen;
    uint32_t st_mode, st_uid, st_gid, st_flags, st_blksize;
    struct timespec st_atim, st_mtim, st_ctim, st_birthtim;
    off_t st_size, st_blocks;
};

static void host_fields(const struct stat *from, struct host_stat *to) {
    *to = (struct host_stat){.st_ino = from->st_ino, .st_mode = from->st_mode,
                             .st_size = from->st_size, .st_atim = from->st_atim,
                             .st_mtim = from->st_mtim};
}

static int host_stat(const char *path, struct host_stat *out) {
    struct stat found;
    int rc = stat(path, &found);
    if (!rc) host_fields(&found, out);
    return rc;
}

static int host_fstat(int fd, struct host_stat *out) {
    struct stat found;
    int rc = fstat(fd, &found);
    if (!rc) host_fields(&found, out);
    return rc;
}

#define stat host_stat
#define fstat host_fstat
#define HOME "/"

// Named by the parts that aren't run.
typedef struct in_addr OrbisNetInAddr;
int sceNetInit(void);
int sceNetPoolCreate(const char *, int, int);
int sceNetResolverCreate(const char *, int, int);
int sceNetResolverStartNtoa(int, const char *, OrbisNetInAddr *, int, int, int);
int sceNetResolverDestroy(int);
size_t sceKernelGetDirectMemorySize(void);
