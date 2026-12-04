#ifndef PACER_TEST_SANDBOX_H
#define PACER_TEST_SANDBOX_H

/// The per-process scratch directory every Pacer test process writes into
/// (`<user temp dir>/pacer-tests-<pid>-XXXXXX`). Created by a constructor
/// before any Swift runs, removed by an atexit handler, and swept by the next
/// test process if this one is killed. NULL only if it could not be created.
const char *pacer_test_sandbox_root(void);

#endif
