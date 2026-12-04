#ifndef PACER_TEST_SANDBOX_H
#define PACER_TEST_SANDBOX_H

/// The per-process scratch directory every Pacer test process writes into
/// (`<user temp dir>/pacer-tests-<pid>-XXXXXX`). Created by a constructor
/// before any Swift runs, removed by an atexit handler, and swept by the next
/// test process if this one is killed. NULL only if it could not be created.
const char *pacer_test_sandbox_root(void);

/// Remove `path` and everything under it, directories a test made read-only
/// or unreadable included. Never follows a symlink or crosses a mount.
/// Exported for the sandbox's own tests.
void pacer_test_sandbox_remove_tree(const char *path);

/// Remove each `pacer-tests-<pid>-…` directory in `base` whose creating
/// process is known to have exited; never one whose owner may be alive.
/// What the constructor runs over the shared temp dir. Exported for the
/// sandbox's own tests.
void pacer_test_sandbox_sweep(const char *base);

#endif
