// Links for the game's cache folder. The console has no symbolic links. The game builds a mod's
// view of Minecraft's 28,000 files out of them, so copying instead would cost minutes and 600 MB
// for each set of mods. Here a link is a small file naming its target, which the functions in
// horizon_rust_abi.c follow. Only below CACHE: every other path costs nothing extra.
#include "horizon_links.h"

#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#define CACHE "/.horizon-cache/"
static const char MAGIC[16] = "HORIZON-LINK-1\n";
// A length no ordinary file is likely to have, so that a stat rules out nearly every one.
#define LINK_SIZE (sizeof(MAGIC) + PATH_SIZE + 13)
#define MAX_LINKS 16

int horizon_links_here(const char *path) {
    return strstr(path, CACHE) != NULL;
}

int horizon_link_read(const char *path, char target[PATH_SIZE]) {
    struct stat found;
    char bytes[LINK_SIZE];
    if (!horizon_links_here(path) || stat(path, &found) || !S_ISREG(found.st_mode) ||
        found.st_size != (off_t)LINK_SIZE) {
        return 0;
    }
    int fd = open(path, O_RDONLY);
    if (fd < 0) return 0;
    ssize_t got = read(fd, bytes, sizeof(bytes));
    close(fd);
    if (got != (ssize_t)LINK_SIZE || memcmp(bytes, MAGIC, sizeof(MAGIC))) return 0;
    memcpy(target, bytes + sizeof(MAGIC), PATH_SIZE);
    target[PATH_SIZE - 1] = 0;
    return *target == '/';
}

int horizon_link_make(const char *target, const char *path) {
    char bytes[LINK_SIZE] = {0};
    size_t length = strlen(target);
    if (*target != '/' || length >= PATH_SIZE) {
        errno = *target == '/' ? ENAMETOOLONG : EINVAL;
        return -1;
    }
    memcpy(bytes, MAGIC, sizeof(MAGIC));
    memcpy(bytes + sizeof(MAGIC), target, length);
    int fd = open(path, O_WRONLY | O_CREAT | O_EXCL, 0666);
    if (fd < 0) return -1;
    ssize_t wrote = write(fd, bytes, sizeof(bytes));
    int error = wrote < 0 ? errno : ENOSPC;
    if (close(fd) == 0 && wrote == (ssize_t)sizeof(bytes)) return 0;
    unlink(path);
    errno = error;
    return -1;
}

int horizon_links_follow(char path[PATH_SIZE], int last) {
    char target[PATH_SIZE], next[PATH_SIZE];
    int followed = 0;
    struct stat found;
    while (horizon_links_here(path)) {
        // A link is a file, so nothing is found beyond one: a path that is there has none before
        // its end.
        if (!stat(path, &found) && (!last || !S_ISREG(found.st_mode) ||
                                    found.st_size != (off_t)LINK_SIZE)) {
            return followed;
        }
        char *end = strstr(path, CACHE) + strlen(CACHE);
        int link = 0;
        while (!link) {
            end += strcspn(end, "/");
            size_t rest = strspn(end, "/");
            if (!end[rest] && !last) return followed;
            char kept = *end;
            *end = 0;
            link = horizon_link_read(path, target);
            int there = link || !stat(path, &found);
            *end = kept;
            if (!link && (!there || !end[rest])) return followed;
            if (!link) end += rest;
        }
        if (++followed > MAX_LINKS) {
            errno = ELOOP;
            return -1;
        }
        if (snprintf(next, PATH_SIZE, "%s%s", target, end) >= PATH_SIZE) {
            errno = ENAMETOOLONG;
            return -1;
        }
        strcpy(path, next);
    }
    return followed;
}
