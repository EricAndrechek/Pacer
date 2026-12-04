// Why this is C: it has to run before any Swift or Foundation code in a test
// process, and it has to be linked into XCTest/Swift Testing bundles that
// have no main(). A constructor does both.
//
// Why the Swift side cannot just set TMPDIR: on macOS, `NSTemporaryDirectory()`
// and `FileManager.temporaryDirectory` ignore $TMPDIR (they ask confstr for the
// per-user dir), so tests ask `TestSandbox` for their temp dir instead
// (`TestSandboxLintTests` fails on a direct use). $TMPDIR is still pointed at
// the root, for child processes and C callers that do honor it.
#include "PacerTestSandbox.h"

#include <dirent.h>
#include <errno.h>
#include <ftw.h>
#include <limits.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#define PREFIX "pacer-tests-"

static char g_root[PATH_MAX];
static pid_t g_owner;

static int remove_entry(const char *path, const struct stat *sb, int flag, struct FTW *ftw) {
    (void)sb; (void)ftw;
    if (flag == FTW_DNR || flag == FTW_D) chmod(path, 0700);
    remove(path);
    return 0;
}

static void remove_tree(const char *path) {
    chmod(path, 0700);
    // FTW_DEPTH: children before their directory. FTW_PHYS: never follow symlinks out.
    nftw(path, remove_entry, 16, FTW_DEPTH | FTW_PHYS | FTW_MOUNT);
}

static void remove_own_root(void) {
    // A forked child inherits this handler; only the creator may delete.
    if (g_root[0] != '\0' && getpid() == g_owner) remove_tree(g_root);
}

/// Dead owner (kill -9, crash, Xcode's Stop) or older than a day: gone.
static void sweep_siblings(const char *base) {
    DIR *d = opendir(base);
    if (!d) return;
    time_t now = time(NULL);
    struct dirent *e;
    while ((e = readdir(d)) != NULL) {
        if (strncmp(e->d_name, PREFIX, strlen(PREFIX)) != 0) continue;
        char path[PATH_MAX];
        if (snprintf(path, sizeof path, "%s/%s", base, e->d_name) >= (int)sizeof path) continue;
        if (strcmp(path, g_root) == 0) continue;
        struct stat st;
        if (lstat(path, &st) != 0 || !S_ISDIR(st.st_mode) || st.st_uid != getuid()) continue;
        long pid = strtol(e->d_name + strlen(PREFIX), NULL, 10);
        int dead = pid > 0 && kill((pid_t)pid, 0) == -1 && errno == ESRCH;
        int old = (now - st.st_mtime) > 24 * 60 * 60;
        if (dead || old) remove_tree(path);
    }
    closedir(d);
}

__attribute__((constructor))
static void pacer_test_sandbox_init(void) {
    char base[PATH_MAX];
    // The same directory Foundation uses, so the root sits where the old
    // leftovers did and one `ls $TMPDIR` shows everything.
    size_t n = confstr(_CS_DARWIN_USER_TEMP_DIR, base, sizeof base);
    if (n == 0 || n > sizeof base) {
        const char *t = getenv("TMPDIR");
        snprintf(base, sizeof base, "%s", t && *t ? t : "/tmp");
    }
    size_t len = strlen(base);
    while (len > 1 && base[len - 1] == '/') base[--len] = '\0';

    char tmpl[PATH_MAX];
    if (snprintf(tmpl, sizeof tmpl, "%s/" PREFIX "%d-XXXXXX", base, (int)getpid()) >= (int)sizeof tmpl) return;
    if (mkdtemp(tmpl) == NULL) return;

    snprintf(g_root, sizeof g_root, "%s", tmpl);
    g_owner = getpid();
    setenv("TMPDIR", g_root, 1);
    atexit(remove_own_root);
    sweep_siblings(base);
}

const char *pacer_test_sandbox_root(void) { return g_root[0] ? g_root : NULL; }
