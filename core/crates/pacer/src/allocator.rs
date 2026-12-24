//! Which allocator the program has, and how what was freed goes back to the system.
//!
//! The Linux release is built with musl, so that one file runs on every Linux. musl's own
//! allocator is small and gives memory back well, and takes one lock for every thread and
//! every size: under a soak of many asks at once about half of a daemon's time was in it and
//! in that lock, on x86-64 and on aarch64 alike (#850, #860). So that build has mimalloc, which
//! keeps free memory for each thread, and is told to keep little of it. With it and its own
//! `memcpy` on x86-64 (`pacer_platform_native`'s `copies.rs`, which is 7 of these 70 points)
//! that soak took 89% of a processor where musl's took 159% and glibc's 76%, and held 52 MB
//! afterwards where they held 41 and 130; on aarch64 102% where musl's took 154%. Half an hour
//! of one person's use, replayed with the window open, took 19 to 21% where musl's took 26 to
//! 44%, and held 56 to 64 MB afterwards where musl's held 38. Memory is what it costs, 12 to
//! 27 MB by the load, and no setting of it that was tried gives much of that back. A Mac and a
//! glibc build have the system's. What SQLite allocates stays with C's `malloc` everywhere: it
//! asks seldom.

#[cfg(all(target_os = "linux", target_env = "musl"))]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// First thing in `main`, before threads are made.
pub fn prepare() {
    // Pages that became free go back to the system at once. Left as it comes, it waits a
    // second or four and then gives them back only as a part of some later allocation, which
    // a daemon that has answered may not make for hours: a soak then left 73 MB and not 43,
    // for a tenth less of the processor, and the test of what a daemon holds (`tests/cost.rs`)
    // 50 to 66 MB and not 40.
    #[cfg(all(target_os = "linux", target_env = "musl"))]
    mimalloc::option_set(mimalloc::sys::mi_option_purge_delay, 0);
}

/// Gives the system back what the allocator keeps of the memory that was freed: the daemon
/// calls it when it has answered and nothing more is asked.
pub fn give_back() {
    // The free pages of the thread that calls, which is one of those that answered, and what
    // is free of the memory all threads share. No other thread's: mimalloc has no call for
    // that. In the test of what a daemon holds it changes nothing that can be measured: the
    // pages go back as they are freed.
    #[cfg(all(target_os = "linux", target_env = "musl"))]
    mimalloc::collect(true);
    #[cfg(not(all(target_os = "linux", target_env = "musl")))]
    pacer_platform_native::memory::give_back();
}
