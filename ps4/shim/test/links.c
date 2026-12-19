// The links of horizon_links.c as the game uses them, on a PC. Run by ps4/shim/test/run.sh.
#include "../horizon_rust_abi.c"

static int g_failed;
#define CHECK(that) \
    do { \
        if (!(that)) { \
            printf("line %d: %s (errno %d)\n", __LINE__, #that, errno); \
            g_failed = 1; \
        } \
    } while (0)

static void put(const char *path, const char *text) {
    int fd = horizon_rs_open(path, O_WRONLY | O_CREAT | O_TRUNC, 0644);
    CHECK(fd >= 0 && write(fd, text, strlen(text)) == (ssize_t)strlen(text));
    horizon_rs_close(fd);
}

static int holds(const char *path, const char *text) {
    char bytes[64] = {0};
    int fd = horizon_rs_open(path, O_RDONLY);
    if (fd < 0) return 0;
    ssize_t got = read(fd, bytes, sizeof(bytes) - 1);
    horizon_rs_close(fd);
    return got >= 0 && !strcmp(bytes, text);
}

static int type_of(const char *path, int follow) {
    struct fbsd12_stat found;
    int rc = follow ? horizon_rs_stat(path, &found) : horizon_rs_lstat(path, &found);
    return rc ? -1 : found.st_mode & S_IFMT;
}

// Deletes a folder as Rust's remove_dir_all does.
static int remove_all(int parent, const char *name) {
    int fd = horizon_rs_openat(parent, name, O_RDONLY | RS_O_NOFOLLOW | O_DIRECTORY);
    if (fd < 0) {
        return errno == ENOTDIR || errno == ELOOP ? horizon_rs_unlinkat(parent, name, 0) : -1;
    }
    DIR *directory = fdopendir(fd);
    struct fbsd12_dirent *entry;
    int rc = 0;
    while (!rc && (entry = horizon_rs_readdir(directory))) {
        char child[256];
        strcpy(child, entry->d_name);
        if (!strcmp(child, ".") || !strcmp(child, "..")) continue;
        rc = entry->d_type == DT_DIR ? remove_all(fd, child) : horizon_rs_unlinkat(fd, child, 0);
    }
    closedir(directory);
    return rc ? rc : horizon_rs_unlinkat(parent, name, RS_AT_REMOVEDIR);
}

int main(int count, char **args) {
    char target[PATH_SIZE] = {0}, clean[PATH_SIZE];
    if (count != 2 || chdir(args[1]) || !getcwd(g_cwd, PATH_SIZE)) return 2;
    // Minecraft's files.
    horizon_rs_mkdir("base", 0777);
    horizon_rs_mkdir("base/assets", 0777);
    horizon_rs_mkdir("base/assets/stone", 0777);
    put("base/assets/stone/top.png", "stone");
    put("base/assets/names.json", "names");
    put("base/table.json", "table");
    // A mod's view of them: `assets` is real, for the mod's own file beside links to the rest.
    horizon_rs_mkdir(".horizon-cache", 0777);
    horizon_rs_mkdir(".horizon-cache/view", 0777);
    CHECK(!horizon_rs_symlink("../../base/table.json", ".horizon-cache/view/table.json"));
    CHECK(!horizon_rs_symlink("../../base/assets", ".horizon-cache/view/assets"));
    CHECK(holds(".horizon-cache/view/assets/stone/top.png", "stone"));
    CHECK(type_of(".horizon-cache/view/assets", 0) == S_IFLNK);
    CHECK(type_of(".horizon-cache/view/assets", 1) == S_IFDIR);
    CHECK(type_of(".horizon-cache/view/assets/stone", 0) == S_IFDIR);
    CHECK(!horizon_rs_unlink(".horizon-cache/view/assets"));
    CHECK(!horizon_rs_mkdir(".horizon-cache/view/assets", 0777));
    CHECK(!horizon_rs_symlink("../../../base/assets/stone", ".horizon-cache/view/assets/stone"));
    CHECK(!horizon_rs_symlink("../../../base/assets/names.json", ".horizon-cache/view/assets/names.json"));
    put(".horizon-cache/view/assets/mod.png", "mod");
    CHECK(holds(".horizon-cache/view/assets/stone/top.png", "stone"));
    CHECK(holds(".horizon-cache/view/assets/names.json", "names"));
    CHECK(holds(".horizon-cache/view/table.json", "table"));
    CHECK(type_of(".horizon-cache/view/assets/stone/none.png", 1) == -1 && errno == ENOENT);
    CHECK(type_of(".horizon-cache/view/assets/names.json/none", 1) == -1);

    // Listed as links, and through one.
    int links = 0, files = 0;
    DIR *directory = horizon_rs_opendir(".horizon-cache/view/assets");
    for (struct fbsd12_dirent *entry; (entry = horizon_rs_readdir(directory));) {
        links += entry->d_type == DT_LNK;
        files += entry->d_type == DT_REG;
    }
    closedir(directory);
    CHECK(links == 2 && files == 1);
    directory = horizon_rs_opendir(".horizon-cache/view/assets/stone");
    files = 0;
    for (struct fbsd12_dirent *entry; directory && (entry = horizon_rs_readdir(directory));) {
        files += entry->d_type == DT_REG;
        struct fbsd12_stat found;
        CHECK(!horizon_rs_fstatat(dirfd(directory), entry->d_name, &found, RS_AT_SYMLINK_NOFOLLOW));
    }
    closedir(directory);
    CHECK(files == 1);

    // A link to a link leads to the file itself.
    horizon_rs_mkdir(".horizon-cache/pack", 0777);
    CHECK(!horizon_rs_symlink("../view/assets", ".horizon-cache/pack/assets"));
    CHECK(holds(".horizon-cache/pack/assets/stone/top.png", "stone"));
    CHECK(horizon_rs_readlink(".horizon-cache/view/table.json", target, sizeof(target)) > 0);
    CHECK(strstr(target, "/base/table.json"));
    CHECK(horizon_rs_realpath(".horizon-cache/pack/assets/stone/top.png", clean) &&
          strstr(clean, "/base/assets/stone/top.png"));
    CHECK(horizon_rs_readlink("base/table.json", target, sizeof(target)) < 0 && errno == EINVAL);

    // Nothing changes Minecraft's files through a link.
    CHECK(horizon_rs_open(".horizon-cache/view/table.json", O_WRONLY | O_TRUNC) < 0);
    CHECK(horizon_rs_open(".horizon-cache/view/assets/stone/new", O_WRONLY | O_CREAT, 0644) < 0);
    CHECK(horizon_rs_unlink(".horizon-cache/view/assets/stone/top.png") < 0);
    CHECK(horizon_rs_rename(".horizon-cache/view/assets/stone/top.png", "stolen") < 0);

    // Renamed as Rust moves an old view aside, then deleted with the links in it.
    CHECK(!horizon_rs_rename(".horizon-cache/view", ".horizon-cache/old"));
    CHECK(holds(".horizon-cache/old/assets/stone/top.png", "stone"));
    CHECK(!remove_all(RS_AT_FDCWD, ".horizon-cache/old"));
    CHECK(type_of(".horizon-cache/old", 0) == -1);
    CHECK(holds("base/assets/stone/top.png", "stone"));
    CHECK(holds("base/assets/names.json", "names") && holds("base/table.json", "table"));

    // Elsewhere a link is a copy.
    CHECK(!horizon_rs_symlink("base/assets", "copy"));
    CHECK(type_of("copy", 0) == S_IFDIR && holds("copy/stone/top.png", "stone"));
    if (!g_failed) puts("links: all checks passed");
    return g_failed;
}
