#pragma once
#include <stddef.h>

#define PATH_SIZE 1024

// Whether links are kept as links at this absolute path, rather than copied.
int horizon_links_here(const char *path);
// Whether the file at this absolute path is a link; its target goes into `target`.
int horizon_link_read(const char *path, char target[PATH_SIZE]);
int horizon_link_make(const char *target, const char *path);
// Replaces each link on the way to `path` by its target, and with `last` the one `path` ends in
// too: 1 when there was one, 0 when not, -1 with errno.
int horizon_links_follow(char path[PATH_SIZE], int last);
