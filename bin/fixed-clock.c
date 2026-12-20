// Holds a program's wall clock at one moment, for the pictures of the README (#154).
//
// What the app and the engine show is worked out from "now", so a run at
// another hour drew other pictures, and the pictures' commit in every PR was
// mostly noise. Both read the clock in a few hundred places, and one missed
// call of a clock given to all of them would bring the noise back. So this
// holds it from outside, and only for the runs that ask for it.
//
// Put under the program with DYLD_INSERT_LIBRARIES (bin/fixed-clock.sh), which
// works because `make verify` and `make vendor` build without hardened
// runtime. Never linked into anything that ships.
//
// The wall clock reads PACER_FIXED_NOW (Unix seconds) for the whole run. It
// does not advance: where it did, each picture was of however many seconds the
// ones before it took ("read 11s ago" in one run, "15s ago" in the next).
// Timers, sleeps and dispatch deadlines run on the monotonic clocks, which are
// left alone. Waits by the wall clock never end, so `ReadmePictures` has none.
// The time zone is pinned separately, with TZ.
//
// Build: clang -dynamiclib -O2 -framework CoreFoundation -o libfixedclock.dylib fixed-clock.c

#include <time.h>
#include <sys/time.h>
#include <stdlib.h>
#include <stdint.h>
#include <CoreFoundation/CoreFoundation.h>

static double pinned_s;
static int ready;

// Calls from this image are not interposed, so this reaches the real clock.
static double real_unix(void) {
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    return ts.tv_sec + ts.tv_nsec / 1e9;
}

static double pinned_unix(void) {
    if (!ready) {
        const char *v = getenv("PACER_FIXED_NOW");
        pinned_s = v ? atof(v) : real_unix();
        ready = 1;
    }
    return pinned_s;
}

static int pinned_gettimeofday(struct timeval *tv, void *tz) {
    int r = gettimeofday(tv, tz);
    if (tv) {
        double f = pinned_unix();
        tv->tv_sec = (time_t)f;
        tv->tv_usec = (suseconds_t)((f - (double)(time_t)f) * 1e6);
    }
    return r;
}

static int pinned_clock_gettime(clockid_t id, struct timespec *ts) {
    int r = clock_gettime(id, ts);
    // Only the wall clock. Monotonic clocks drive timers and must stay real.
    if (r == 0 && ts && id == CLOCK_REALTIME) {
        double f = pinned_unix();
        ts->tv_sec = (time_t)f;
        ts->tv_nsec = (long)((f - (double)(time_t)f) * 1e9);
    }
    return r;
}

static uint64_t pinned_clock_gettime_nsec_np(clockid_t id) {
    if (id == CLOCK_REALTIME) return (uint64_t)(pinned_unix() * 1e9);
    return clock_gettime_nsec_np(id);
}

static time_t pinned_time(time_t *t) {
    time_t f = (time_t)pinned_unix();
    if (t) *t = f;
    return f;
}

static CFAbsoluteTime pinned_CFAbsoluteTimeGetCurrent(void) {
    return pinned_unix() - kCFAbsoluteTimeIntervalSince1970;
}

#define INTERPOSE(replacement, original) \
    __attribute__((used)) static struct { const void *r; const void *o; } \
    interpose_##original __attribute__((section("__DATA,__interpose"))) = \
    { (const void *)&replacement, (const void *)&original };

INTERPOSE(pinned_gettimeofday, gettimeofday)
INTERPOSE(pinned_clock_gettime, clock_gettime)
INTERPOSE(pinned_clock_gettime_nsec_np, clock_gettime_nsec_np)
INTERPOSE(pinned_time, time)
INTERPOSE(pinned_CFAbsoluteTimeGetCurrent, CFAbsoluteTimeGetCurrent)
