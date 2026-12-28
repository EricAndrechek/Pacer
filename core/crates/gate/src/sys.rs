//! The calls of the system's C library that the small program makes, the numbers they take and
//! the shapes of what they fill in, each behind a function that cannot be called wrongly: all
//! of the program's `unsafe` but the one place in `main.rs` that takes its memory. Declared here
//! because the `libc` crate would be the only dependency.
//!
//! Every number, shape and name is as the `libc` crate has it (0.2.191, which the standard
//! library calls through) for 64-bit Linux with glibc or musl and for macOS, and as the macOS
//! SDK's headers declare it. The sizes and the places of the fields that are read are checked
//! as this is compiled.

use core::ffi::{CStr, c_char, c_int, c_void};
use core::mem::{offset_of, size_of};
use core::ptr::null;

#[cfg(not(any(
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ),
    target_os = "macos"
)))]
compile_error!("pacer-gate knows the system's numbers on 64-bit Linux and macOS only");

#[cfg_attr(target_os = "macos", link(name = "System"))]
#[cfg_attr(target_os = "linux", link(name = "c"))]
unsafe extern "C" {
    fn socket(domain: c_int, kind: c_int, protocol: c_int) -> c_int;
    fn connect(socket: c_int, address: *const Address, length: u32) -> c_int;
    fn setsockopt(
        socket: c_int,
        level: c_int,
        name: c_int,
        value: *const c_void,
        length: u32,
    ) -> c_int;
    fn read(file: c_int, into: *mut c_void, length: usize) -> isize;
    fn write(file: c_int, from: *const c_void, length: usize) -> isize;
    #[cfg_attr(
        all(target_os = "macos", target_arch = "x86_64"),
        link_name = "close$NOCANCEL"
    )]
    fn close(file: c_int) -> c_int;
    #[cfg_attr(
        all(target_os = "macos", target_arch = "x86_64"),
        link_name = "stat$INODE64"
    )]
    fn stat(path: *const c_char, into: *mut Stat) -> c_int;
    #[cfg_attr(target_os = "macos", link_name = "realpath$DARWIN_EXTSN")]
    fn realpath(path: *const c_char, into: *mut c_char) -> *mut c_char;
    fn getcwd(into: *mut c_char, length: usize) -> *mut c_char;
    fn getpid() -> c_int;
    fn getppid() -> c_int;
    fn execvp(file: *const c_char, words: *const *const c_char) -> c_int;
    fn setenv(name: *const c_char, value: *const c_char, overwrite: c_int) -> c_int;
    fn clock_gettime(clock: Clock, into: *mut Moment) -> c_int;
    fn signal(number: c_int, handler: usize) -> usize;
    fn strerror(number: c_int) -> *const c_char;
    #[cfg(target_os = "linux")]
    fn __errno_location() -> *mut c_int;
    #[cfg(target_os = "macos")]
    fn __error() -> *mut c_int;
    #[cfg(target_os = "macos")]
    fn _NSGetExecutablePath(into: *mut c_char, length: *mut u32) -> c_int;
    #[cfg(debug_assertions)]
    fn open(path: *const c_char, flags: c_int, ...) -> c_int;
}

/// What a call that failed says of why: the C library's `errno`.
pub type Errno = c_int;

pub const EINTR: Errno = 4;
pub const ERANGE: Errno = 34;
const AF_UNIX: c_int = 1;
const SOCK_STREAM: c_int = 1;
const SIGPIPE: c_int = 13;
const SIG_IGN: usize = 1;
const SIG_ERR: usize = usize::MAX;
/// The longest path the system makes (`PATH_MAX` is 4096 on Linux, 1024 on macOS).
pub const PATH: usize = 4096;

/// `struct timespec`, on 64-bit Linux and on a Mac.
#[repr(C)]
struct Moment {
    seconds: i64,
    nanoseconds: i64,
}

#[cfg(target_os = "linux")]
mod numbers {
    use core::ffi::c_int;
    /// `clockid_t`, and the clock that only goes on, whatever the time of day is set to.
    pub type Clock = c_int;
    pub const CLOCK_MONOTONIC: Clock = 1;
    pub const EAGAIN: c_int = 11;
    pub const ECONNRESET: c_int = 104;
    pub const ETIMEDOUT: c_int = 110;
    pub const SOL_SOCKET: c_int = 1;
    pub const SO_RCVTIMEO: c_int = 20;
    pub const SO_SNDTIMEO: c_int = 21;
    #[cfg(debug_assertions)]
    pub const O_WRONLY_CREAT_APPEND: c_int = 0o1 | 0o100 | 0o2000;
    pub const S_IFMT: u32 = 0o170_000;
    pub const S_IFREG: u32 = 0o100_000;

    /// `sockaddr_un`.
    #[repr(C)]
    pub struct Address {
        pub family: u16,
        pub path: [u8; 108],
    }

    impl Address {
        pub const fn new() -> Self {
            Self {
                family: super::AF_UNIX as u16,
                path: [0; 108],
            }
        }
    }

    /// `timeval`.
    #[repr(C)]
    pub struct Wait {
        pub seconds: i64,
        pub microseconds: i64,
    }

    /// `struct stat`, of which only the first fields are read: the device, the file's number and
    /// its kind. 144 bytes on x86-64, where `st_nlink` comes before `st_mode`.
    #[cfg(target_arch = "x86_64")]
    #[repr(C)]
    pub struct Stat {
        pub device: u64,
        pub file: u64,
        _links: u64,
        pub mode: u32,
        _rest: [u32; 29],
    }

    /// 128 bytes on arm64, which has the kernel's generic one.
    #[cfg(target_arch = "aarch64")]
    #[repr(C)]
    pub struct Stat {
        pub device: u64,
        pub file: u64,
        pub mode: u32,
        _rest: [u32; 27],
    }

    #[cfg(target_arch = "x86_64")]
    pub const STAT: (usize, usize, usize, usize) = (144, 0, 8, 24);
    #[cfg(target_arch = "aarch64")]
    pub const STAT: (usize, usize, usize, usize) = (128, 0, 8, 16);
}

#[cfg(target_os = "macos")]
mod numbers {
    use core::ffi::{c_int, c_uint};
    pub type Clock = c_uint;
    pub const CLOCK_MONOTONIC: Clock = 6;
    pub const EAGAIN: c_int = 35;
    pub const ECONNRESET: c_int = 54;
    pub const ETIMEDOUT: c_int = 60;
    pub const SOL_SOCKET: c_int = 0xffff;
    pub const SO_RCVTIMEO: c_int = 0x1006;
    pub const SO_SNDTIMEO: c_int = 0x1005;
    #[cfg(debug_assertions)]
    pub const O_WRONLY_CREAT_APPEND: c_int = 0x1 | 0x200 | 0x8;
    /// A `mode_t` is 16 bits here.
    pub const S_IFMT: u16 = 0o170_000;
    pub const S_IFREG: u16 = 0o100_000;

    /// `sockaddr_un`, with the length in front as on every BSD. The system fills that in from
    /// the length it is given, which the standard library leaves at zero too.
    #[repr(C)]
    pub struct Address {
        _length: u8,
        pub family: u8,
        pub path: [u8; 104],
    }

    impl Address {
        pub const fn new() -> Self {
            Self {
                _length: 0,
                family: super::AF_UNIX as u8,
                path: [0; 104],
            }
        }
    }

    /// `timeval`: the microseconds are an `int` here, and padded to 16 bytes.
    #[repr(C)]
    pub struct Wait {
        pub seconds: i64,
        pub microseconds: i32,
    }

    /// `struct stat` with 64-bit file numbers (`stat$INODE64` on Intel, the only one on Apple
    /// silicon): 144 bytes, of which the first are read. The device is an `int`.
    #[repr(C)]
    pub struct Stat {
        pub device: i32,
        pub mode: u16,
        _links: u16,
        pub file: u64,
        _rest: [u64; 16],
    }

    pub const STAT: (usize, usize, usize, usize) = (144, 0, 8, 4);
}

use numbers::{
    Address, CLOCK_MONOTONIC, Clock, S_IFMT, S_IFREG, SO_RCVTIMEO, SO_SNDTIMEO, SOL_SOCKET, STAT,
    Stat, Wait,
};
pub use numbers::{EAGAIN, ECONNRESET, ETIMEDOUT};

// The shapes, as the headers have them: a wrong one would be read in the wrong places.
const _: () = {
    let (size, device, file, mode) = STAT;
    assert!(size_of::<Stat>() == size);
    assert!(offset_of!(Stat, device) == device);
    assert!(offset_of!(Stat, file) == file);
    assert!(offset_of!(Stat, mode) == mode);
    assert!(size_of::<Wait>() == 16);
    assert!(size_of::<Moment>() == 16);
    assert!(offset_of!(Address, path) == 2);
};

/// Milliseconds since some moment, by a clock that nobody sets, so that it never goes back: what
/// a wait is measured by. It can go a little faster or slower while the system corrects its time.
pub fn now_ms() -> u64 {
    let mut now = Moment {
        seconds: 0,
        nanoseconds: 0,
    };
    // SAFETY: `now` is a whole `struct timespec`. The clock is one that every Linux and every
    // Mac has, so this does not fail; where it did, `now` would stay at 0, and no wait would
    // end before its time.
    unsafe { clock_gettime(CLOCK_MONOTONIC, &mut now) };
    let seconds = u64::try_from(now.seconds).unwrap_or_default();
    let ms = u64::try_from(now.nanoseconds / 1_000_000).unwrap_or_default();
    seconds.saturating_mul(1000).saturating_add(ms)
}

fn errno() -> Errno {
    // SAFETY: the C library's own place for the error of this thread, which it always has.
    #[cfg(target_os = "linux")]
    let at = unsafe { __errno_location() };
    // SAFETY: the same, by the name it has on a Mac.
    #[cfg(target_os = "macos")]
    let at = unsafe { __error() };
    // SAFETY: valid for this thread for as long as it runs, and only read.
    unsafe { *at }
}

/// What the system started this program with: C strings that live as long as it does, in a
/// list that ends with a null pointer.
#[derive(Clone, Copy)]
struct List(*const *const c_char);

impl List {
    fn iter(self) -> impl Iterator<Item = &'static CStr> {
        (0..).map_while(move |nth| {
            // SAFETY: `List::0` ends with a null pointer, which is not read past: `map_while`
            // ends there.
            let at = unsafe { *self.0.add(nth) };
            // SAFETY: each pointer before the null one is a C string that the system gave this
            // program, which nothing changes and which lives as long as it.
            (!at.is_null()).then(|| unsafe { CStr::from_ptr(at) })
        })
    }
}

/// The words this program was started with, its own name first (`argv`).
#[derive(Clone, Copy)]
pub struct Words(*mut *const c_char);

impl Words {
    /// # Safety
    ///
    /// `words` is the `argv` that `main` was given.
    pub unsafe fn given(words: *mut *const c_char) -> Self {
        Self(words)
    }

    pub fn iter(self) -> impl Iterator<Item = &'static [u8]> {
        List(self.0.cast_const()).iter().map(CStr::to_bytes)
    }

    /// The name it was started by.
    pub fn name(self) -> Option<&'static CStr> {
        List(self.0.cast_const()).iter().next()
    }
}

/// Its variables (`envp`), `NAME=value` each.
#[derive(Clone, Copy)]
pub struct Variables(*const *const c_char);

impl Variables {
    /// # Safety
    ///
    /// `variables` is the `envp` that `main` was given.
    pub unsafe fn given(variables: *const *const c_char) -> Self {
        Self(variables)
    }

    /// Each name and value, as the standard library reads them (`env::vars_os`): split at the
    /// first `=` after the first byte, and none without one.
    pub fn iter(self) -> impl Iterator<Item = (&'static [u8], &'static CStr)> {
        List(self.0).iter().filter_map(|entry| {
            let whole = entry.to_bytes_with_nul();
            let at = 1 + whole.get(1..)?.iter().position(|byte| *byte == b'=')?;
            // What follows the `=` ends with the entry's zero, and has no other.
            let value = CStr::from_bytes_with_nul(whole.get(at + 1..)?).ok()?;
            Some((whole.get(..at)?, value))
        })
    }

    /// The first that is named `name`, as the standard library finds it.
    pub fn get(self, name: &[u8]) -> Option<&'static CStr> {
        let mut all = self.iter();
        all.find(|(known, _)| *known == name)
            .map(|(_, value)| value)
    }
}

/// What SIGPIPE did before it was ignored.
#[derive(Clone, Copy)]
pub struct Pipes(usize);

/// A write to a socket or to a pipe that nobody reads then fails, as for the standard library,
/// which ignores the signal as it starts: the command ends as it does, not by the signal.
pub fn ignore_broken_pipes() -> Pipes {
    // SAFETY: changes what SIGPIPE does to "nothing", which needs no handler.
    Pipes(unsafe { signal(SIGPIPE, SIG_IGN) })
}

/// Back to what it was, for a program that starts in this one's place.
fn restore_broken_pipes(pipes: Pipes) {
    if pipes.0 != SIG_ERR {
        // SAFETY: what `signal` said it was, which a program is started with: the default or
        // "nothing", neither of which is a handler of this program's.
        unsafe { signal(SIGPIPE, pipes.0) };
    }
}

/// A connection to a socket of this computer's, closed when dropped.
pub struct Socket(c_int);

impl Socket {
    /// To the socket at `path`, as the standard library connects (`UnixStream::connect`), in
    /// `ms` at most: why not, where there is none, the path is not one that fits ([`ERANGE`]),
    /// or the time was up ([`EAGAIN`]). A daemon that has more connections waiting than it
    /// takes keeps a new one waiting on Linux, for as long as a send may wait, and for ever
    /// where nothing says how long that is; a Mac takes it, and the answer is waited for.
    pub fn connect(path: &[u8], ms: u64) -> Result<Self, Errno> {
        let mut address = Address::new();
        // With the zero after it, which the length counts.
        if path.contains(&0) || path.len() >= address.path.len() {
            return Err(ERANGE);
        }
        address
            .path
            .get_mut(..path.len())
            .ok_or(ERANGE)?
            .copy_from_slice(path);
        let length = offset_of!(Address, path) + path.len() + 1;
        // SAFETY: asks for a new socket and passes no memory.
        let socket = Self(unsafe { socket(AF_UNIX, SOCK_STREAM, 0) });
        if socket.0 < 0 {
            return Err(errno());
        }
        if ms == 0 {
            return Err(EAGAIN);
        }
        if !socket.wait(true, ms) {
            return Err(errno());
        }
        // SAFETY: `address` is a whole `sockaddr_un`, and `length` is no more than its size.
        let connected = unsafe { connect(socket.0, &address, length as u32) };
        match connected == 0 {
            true => Ok(socket),
            // Nothing here has a handler that a signal could run; one that broke it off would
            // leave the connection being made, which is not waited for.
            false if errno() == EINTR => Err(EAGAIN),
            false => Err(errno()),
        }
    }

    /// Waits for at most `ms` to send (`sending`) or to receive: `false` where the system
    /// would not, or `ms` is 0, which the standard library refuses too.
    pub fn wait(&self, sending: bool, ms: u64) -> bool {
        if ms == 0 {
            return false;
        }
        let wait = Wait {
            // As the standard library: no longer than the most there is.
            seconds: i64::try_from(ms / 1000).unwrap_or(i64::MAX),
            microseconds: ((ms % 1000) * 1000) as _,
        };
        let name = if sending { SO_SNDTIMEO } else { SO_RCVTIMEO };
        let size = size_of::<Wait>() as u32;
        // SAFETY: `wait` is a whole `timeval`, read for as long as the call takes.
        let set = unsafe { setsockopt(self.0, SOL_SOCKET, name, (&raw const wait).cast(), size) };
        set == 0
    }

    /// All of `bytes` by the moment `by` ([`now_ms`]), or `false`.
    pub fn send(&self, mut bytes: &[u8], by: u64) -> bool {
        while !bytes.is_empty() {
            if !self.wait(true, by.saturating_sub(now_ms())) {
                return false;
            }
            // SAFETY: reads at most `bytes.len()` bytes of `bytes`.
            let wrote = unsafe { write(self.0, bytes.as_ptr().cast(), bytes.len()) };
            match usize::try_from(wrote) {
                Ok(0) => return false,
                Ok(wrote) => bytes = bytes.get(wrote..).unwrap_or_default(),
                Err(_) if errno() == EINTR => {}
                Err(_) => return false,
            }
        }
        true
    }

    /// What comes next, into `into`: 0 at the end.
    pub fn receive(&self, into: &mut [u8]) -> Result<usize, Errno> {
        loop {
            // SAFETY: at most `into.len()` bytes go into `into`, which nothing else uses meanwhile.
            let got = unsafe { read(self.0, into.as_mut_ptr().cast(), into.len()) };
            match usize::try_from(got) {
                Ok(got) => return Ok(got.min(into.len())),
                Err(_) if errno() == EINTR => {}
                Err(_) => return Err(errno()),
            }
        }
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        // SAFETY: this socket's own, which nothing uses after this.
        unsafe { close(self.0) };
    }
}

/// All of `bytes` to `file`, again where a signal broke it off.
fn write_all(file: c_int, mut bytes: &[u8]) -> Result<(), Errno> {
    while !bytes.is_empty() {
        // SAFETY: reads at most `bytes.len()` bytes of `bytes`.
        let wrote = unsafe { write(file, bytes.as_ptr().cast(), bytes.len()) };
        match usize::try_from(wrote) {
            // As the standard library's `write_all`: a write of nothing is no write.
            Ok(0) => return Err(0),
            Ok(wrote) => bytes = bytes.get(wrote..).unwrap_or_default(),
            Err(_) if errno() == EINTR => {}
            Err(_) => return Err(errno()),
        }
    }
    Ok(())
}

/// To stdout (1) or stderr (2). Where nobody reads any more, the command ends as it does: it does
/// not see that.
pub fn put(file: c_int, bytes: &[u8]) {
    let _ = write_all(file, bytes);
}

/// The file of this program, with every link followed (`env::current_exe`, `canonicalize`), in
/// `into`; `scratch` for where the system says it is on a Mac.
pub fn this_program<'a>(into: &'a mut [u8; PATH], scratch: &mut [u8; PATH]) -> Option<&'a [u8]> {
    #[cfg(target_os = "linux")]
    let found = {
        let _ = scratch;
        c"/proc/self/exe"
    };
    #[cfg(target_os = "macos")]
    let found = {
        let mut length = PATH as u32;
        // SAFETY: at most `length` bytes go into `scratch`, which is that long.
        let said = unsafe { _NSGetExecutablePath(scratch.as_mut_ptr().cast(), &mut length) };
        if said != 0 {
            return None;
        }
        CStr::from_bytes_until_nul(&scratch[..]).ok()?
    };
    real(found, into)
}

/// The file at `path` with every link followed (`canonicalize`), in `into`.
pub fn real<'a>(path: &CStr, into: &'a mut [u8; PATH]) -> Option<&'a [u8]> {
    // SAFETY: `path` ends with a zero, and `into` has the `PATH_MAX` bytes that `realpath`
    // may write.
    let real = unsafe { realpath(path.as_ptr(), into.as_mut_ptr().cast()) };
    if real.is_null() {
        return None;
    }
    let into: &'a [u8] = into;
    Some(CStr::from_bytes_until_nul(into).ok()?.to_bytes())
}

/// The device and number of the file at `path`, if it is a file and not a folder or anything
/// else, through links (`Path::is_file`, `MetadataExt::dev`).
pub fn file_at(path: &CStr) -> Option<(u64, u64)> {
    // SAFETY: a `struct stat` is numbers, for which zero is a value.
    let mut about: Stat = unsafe { core::mem::zeroed() };
    // SAFETY: `path` ends with a zero, and `about` is a whole `struct stat`.
    if unsafe { stat(path.as_ptr(), &mut about) } != 0 {
        return None;
    }
    // An `int` on a Mac, which the standard library widens as a number with a sign.
    #[cfg(target_os = "macos")]
    let device = i64::from(about.device) as u64;
    #[cfg(target_os = "linux")]
    let device = about.device;
    (about.mode & S_IFMT == S_IFREG).then_some((device, about.file))
}

/// The folder this program was started in, into `into` with a zero after it: its length.
/// [`ERANGE`] where it does not fit.
pub fn folder(into: &mut [u8]) -> Result<usize, Errno> {
    if into.is_empty() {
        return Err(ERANGE);
    }
    // SAFETY: at most `into.len()` bytes go into `into`.
    let got = unsafe { getcwd(into.as_mut_ptr().cast(), into.len()) };
    if got.is_null() {
        return Err(errno());
    }
    let folder = CStr::from_bytes_until_nul(&into[..]).map_err(|_| ERANGE)?;
    Ok(folder.to_bytes().len())
}

pub fn process() -> u32 {
    // SAFETY: takes nothing.
    unsafe { getpid() as u32 }
}

pub fn parent() -> u32 {
    // SAFETY: takes nothing.
    unsafe { getppid() as u32 }
}

/// Runs `program` in this one's place (`Command::exec`), with the words that this one was given
/// but its own name, which is the path of that one in their place, and with SIGPIPE as it was.
/// It comes back only where that could not be started: why.
pub fn exec(program: &CStr, words: Words, pipes: Pipes) -> Errno {
    restore_broken_pipes(pipes);
    let path = program.as_ptr();
    let alone = [path, null()];
    let words = match words.iter().next() {
        Some(_) => {
            // SAFETY: there is a first word, so `words.0` points at a place of the list that
            // the system wrote for this program, on its own stack, before the null that ends
            // it. Nothing else reads the list, and the C standard has it be the program's to
            // change.
            unsafe { *words.0 = path };
            words.0.cast_const()
        }
        // No name at all: a list of its own.
        None => alone.as_ptr(),
    };
    // SAFETY: `path` ends with a zero, and `words` is a list of such that ends with a null,
    // which lives until the call returns, if it does.
    unsafe { execvp(path, words) };
    let why = errno();
    ignore_broken_pipes();
    why
}

/// Sets the variable `name` to `value`, for a program that starts in this one's place: whether
/// that worked, as it does unless there is no memory left.
pub fn set(name: &CStr, value: &CStr) -> bool {
    // SAFETY: both end with a zero, and the C library copies them. This program has one
    // thread, and nothing reads the variables while this changes them.
    unsafe { setenv(name.as_ptr(), value.as_ptr(), 1) == 0 }
}

/// What the system calls `number`, as the standard library says it (`strerror_r`), in `into`.
pub fn error_text(number: Errno, into: &mut [u8; 128]) -> &[u8] {
    // SAFETY: takes a number, and says a C string that is read at once, before anything else
    // could call it again: this program has one thread.
    let text = unsafe { CStr::from_ptr(strerror(number)) }.to_bytes();
    let length = text.len().min(into.len());
    into[..length].copy_from_slice(&text[..length]);
    &into[..length]
}

/// Appends `bytes` to the file at `path`, made if it is not there (for tests).
#[cfg(debug_assertions)]
pub fn append(path: &CStr, bytes: &[u8]) {
    // SAFETY: `path` ends with a zero; the mode is what `OpenOptions` gives a new file.
    let file = unsafe {
        open(
            path.as_ptr(),
            numbers::O_WRONLY_CREAT_APPEND,
            0o666 as c_int,
        )
    };
    if file >= 0 {
        let _ = write_all(file, bytes);
        // SAFETY: the file this opened, which nothing uses after this.
        unsafe { close(file) };
    }
}

/// As much of the file at `path` as fits into `into`, for tests.
#[cfg(debug_assertions)]
pub fn read_file<'a>(path: &CStr, into: &'a mut [u8]) -> &'a [u8] {
    // SAFETY: `path` ends with a zero.
    let file = unsafe { open(path.as_ptr(), 0) };
    if file < 0 {
        return &[];
    }
    let mut length = 0;
    while let Some(rest) = into.get_mut(length..).filter(|rest| !rest.is_empty()) {
        // SAFETY: at most `rest.len()` bytes go into `rest`.
        let got = unsafe { read(file, rest.as_mut_ptr().cast(), rest.len()) };
        match usize::try_from(got) {
            Ok(0) => break,
            Ok(got) => length += got.min(rest.len()),
            Err(_) if errno() == EINTR => {}
            Err(_) => break,
        }
    }
    // SAFETY: the file this opened, which nothing uses after this.
    unsafe { close(file) };
    into.get(..length).unwrap_or_default()
}
