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
#include <fcntl.h>
#include <ftw.h>
#include <libproc.h>
#include <limits.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/proc_info.h>
#include <sys/stat.h>
#include <unistd.h>

#define PREFIX "pacer-tests-"

/// How much later than a root a live process with its pid must have started
/// to count as a reused pid: room for a wall clock stepped back between a
/// process starting and its constructor making the root. Erring this way only
/// keeps a dead root until its pid's new process exits too.
#define PID_REUSE_MARGIN_SECONDS 2

static char g_root[PATH_MAX];
static pid_t g_owner;

/// Nested walks under way on this thread (see `open_up`). Thread-local: tests
/// call the removal from parallel threads.
static _Thread_local int t_open_depth;

// The first pass, in pre-order: every directory is made 0700 before its
// entries are read, so the walk can list them and the removal pass unlink
// them. Under FTW_DEPTH alone a directory arrives only after its entries (as
// FTW_DP), which is too late: a read-only directory's entries could not be
// unlinked, an unreadable one's were never listed, and the root leaked.
//
// A readable directory arrives as FTW_D, before it is read. An unreadable one
// arrives as FTW_DNR with nothing under it walked (macOS's fts reports it so
// without an FTW_D first), so it is opened up and walked on its own. Capped,
// in case one stays unreadable at 0700 (an ACL): left, not retried forever.
//
// AT_SYMLINK_NOFOLLOW: a directory swapped for a link since it was read is
// never followed out of the tree.
static int open_up(const char *path, const struct stat *sb, int flag, struct FTW *ftw) {
    (void)sb; (void)ftw;
    if (flag == FTW_D) {
        fchmodat(AT_FDCWD, path, 0700, AT_SYMLINK_NOFOLLOW);
    } else if (flag == FTW_DNR && t_open_depth < 32
               && fchmodat(AT_FDCWD, path, 0700, AT_SYMLINK_NOFOLLOW) == 0) {
        t_open_depth++;
        nftw(path, open_up, 16, FTW_PHYS | FTW_MOUNT);
        t_open_depth--;
    }
    return 0;
}

static int remove_entry(const char *path, const struct stat *sb, int flag, struct FTW *ftw) {
    (void)sb; (void)flag; (void)ftw;
    remove(path);
    return 0;
}

static void remove_tree(const char *path) {
    // FTW_PHYS: never follow symlinks out. FTW_MOUNT: never cross a mount.
    nftw(path, open_up, 16, FTW_PHYS | FTW_MOUNT);
    // FTW_DEPTH: entries before their directory.
    nftw(path, remove_entry, 16, FTW_DEPTH | FTW_PHYS | FTW_MOUNT);
}

static void remove_own_root(void) {
    // A forked child inherits this handler; only the creator may delete.
    if (g_root[0] != '\0' && getpid() == g_owner) remove_tree(g_root);
}

/// Whether the process that made the root `name` (`pacer-tests-<pid>-…`),
/// whose newest timestamp is `latest`, is known to have exited. Unsure is no.
///
/// Never by age: a test process can run for days (a soak, a probe left
/// running), and an age limit swept a live process's root from under it.
static int owner_is_gone(const char *name, time_t latest) {
    const char *digits = name + strlen(PREFIX);
    char *end = NULL;
    errno = 0;
    long pid = strtol(digits, &end, 10);
    if (errno != 0 || end == digits || *end != '-' || pid <= 0 || pid > INT_MAX) return 0;
    if (kill((pid_t)pid, 0) == -1 && errno == ESRCH) return 1;
    // A process holds the pid, but pids are reused. The owner made its root
    // after it started, so a holder that started after the root was made (and
    // last written) is another process, and the owner is gone.
    struct proc_bsdinfo info;
    if (proc_pidinfo((int)pid, PROC_PIDTBSDINFO, 0, &info, (int)sizeof info) != (int)sizeof info) return 0;
    return (long long)info.pbi_start_tvsec > (long long)latest + PID_REUSE_MARGIN_SECONDS;
}

/// A root whose owner is gone (kill -9, crash, Xcode's Stop): removed. One whose
/// owner may be alive: never.
static void sweep_siblings(const char *base) {
    DIR *d = opendir(base);
    if (!d) return;
    struct dirent *e;
    while ((e = readdir(d)) != NULL) {
        if (strncmp(e->d_name, PREFIX, strlen(PREFIX)) != 0) continue;
        char path[PATH_MAX];
        if (snprintf(path, sizeof path, "%s/%s", base, e->d_name) >= (int)sizeof path) continue;
        if (strcmp(path, g_root) == 0) continue;
        struct stat st;
        if (lstat(path, &st) != 0 || !S_ISDIR(st.st_mode) || st.st_uid != getuid()) continue;
        // Made, or its entries last changed if later: both come after its owner started.
        time_t latest = st.st_birthtimespec.tv_sec > st.st_mtimespec.tv_sec
            ? st.st_birthtimespec.tv_sec : st.st_mtimespec.tv_sec;
        if (owner_is_gone(e->d_name, latest)) remove_tree(path);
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
void pacer_test_sandbox_remove_tree(const char *path) { remove_tree(path); }
void pacer_test_sandbox_sweep(const char *base) { sweep_siblings(base); }
