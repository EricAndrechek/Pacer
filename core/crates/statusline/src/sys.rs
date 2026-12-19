//! The few calls of the system's C library that the step makes, and their numbers.
//! Declared here because the `libc` crate would be the only dependency.

use core::ffi::{c_char, c_int, c_uint, c_void};

#[cfg(not(any(
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ),
    target_os = "macos"
)))]
compile_error!("the statusline step knows the system's numbers on 64-bit Linux and macOS only");

#[cfg_attr(target_os = "macos", link(name = "System"))]
#[cfg_attr(target_os = "linux", link(name = "c"))]
unsafe extern "C" {
    pub fn recv(socket: c_int, into: *mut c_void, length: usize, flags: c_int) -> isize;
    pub fn poll(of: *mut PollFd, count: PollCount, timeout_ms: c_int) -> c_int;
    #[cfg_attr(
        all(target_os = "macos", target_arch = "x86_64"),
        link_name = "stat$INODE64"
    )]
    pub fn stat(path: *const c_char, into: *mut Stat) -> c_int;
    pub fn open(path: *const c_char, flags: c_int, ...) -> c_int;
    pub fn write(file: c_int, from: *const c_void, length: usize) -> isize;
    pub fn futimens(file: c_int, used_and_modified: *const [Time; 2]) -> c_int;
    pub fn rename(from: *const c_char, to: *const c_char) -> c_int;
    pub fn unlink(path: *const c_char) -> c_int;
    pub fn time(into: *mut i64) -> i64;
    pub fn ualarm(after_us: c_uint, then_every_us: c_uint) -> c_uint;
}

#[repr(C)]
pub struct PollFd {
    pub file: c_int,
    pub events: i16,
    pub returned: i16,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Time {
    pub seconds: i64,
    pub nanoseconds: i64,
}

/// What the system says of a file. Only one part of it is of use here.
#[repr(C)]
pub struct Stat {
    before: [u64; BEFORE_MODIFIED],
    pub modified: Time,
    after: [u64; AFTER_MODIFIED],
}

pub const MSG_PEEK: c_int = 2;
pub const POLLIN: i16 = 1;
pub const O_WRONLY: c_int = 1;

#[cfg(target_os = "linux")]
mod numbers {
    use core::ffi::{c_int, c_ulong};
    pub type PollCount = c_ulong;
    pub const MSG_DONTWAIT: c_int = 0x40;
    pub const O_CREAT: c_int = 0o100;
    pub const O_EXCL: c_int = 0o200;
    /// At byte 88 of 144 on x86-64, and of 128 on arm64.
    pub const BEFORE_MODIFIED: usize = 11;
    pub const AFTER_MODIFIED: usize = 5;
}

#[cfg(target_os = "macos")]
mod numbers {
    use core::ffi::{c_int, c_uint};
    pub type PollCount = c_uint;
    pub const MSG_DONTWAIT: c_int = 0x80;
    pub const O_CREAT: c_int = 0x200;
    pub const O_EXCL: c_int = 0x800;
    /// At byte 48 of 144.
    pub const BEFORE_MODIFIED: usize = 6;
    pub const AFTER_MODIFIED: usize = 10;
}

pub use numbers::*;
