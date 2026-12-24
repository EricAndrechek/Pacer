//! Which allocator the program has, and how what was freed goes back to the system.
//!
//! The Linux release is built with musl, so that one file runs on every Linux. musl's own
//! allocator is small and gives memory back well, and takes one lock for every thread and
//! every size: a busy daemon spent a sixth of its time in it, and a `pacer wait` more (#850).
//! So that build has mimalloc, which keeps free memory for each thread, and is told to keep
//! little of it: with that and its own `memcpy` on x86-64 (`pacer_platform_native`'s
//! `copies.rs`) the same soak took 21% of a core where musl's took 31% and glibc's 20%, and
//! held 43 MB afterwards where they held 29 and 89. A Mac and a glibc build have the system's.
//! What SQLite allocates stays with C's `malloc` everywhere: it asks seldom.

#[cfg(all(target_os = "linux", target_env = "musl"))]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// First thing in `main`, before threads are made.
pub fn prepare() {
    // Pages that became free go back to the system at once. Left as it comes, it waits a
    // second or four and then gives them back only as a part of some later allocation, which
    // a daemon that has answered may not make for hours: the soak then left 73 MB and not
    // 43, for a tenth less of the processor.
    #[cfg(all(target_os = "linux", target_env = "musl"))]
    mimalloc::option_set(mimalloc::sys::mi_option_purge_delay, 0);
}

/// Gives the system back what the allocator keeps of the memory that was freed: the daemon
/// calls it when it has answered and nothing more is asked.
pub fn give_back() {
    // The free pages of the thread that calls, which is one of those that answered.
    #[cfg(all(target_os = "linux", target_env = "musl"))]
    mimalloc::collect(true);
    #[cfg(not(all(target_os = "linux", target_env = "musl")))]
    pacer_platform_native::memory::give_back();
}
