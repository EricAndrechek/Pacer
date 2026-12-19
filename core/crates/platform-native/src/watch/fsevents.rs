//! macOS: FSEvents. One stream for all folders, whatever is in them.
//!
//! A file that is written to is told of when it is closed. Claude Code opens its
//! transcripts for each line; one kept open would only be found by looking.

use std::ffi::{CStr, CString, OsStr, c_char, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;

use pacer_ports::{OnChange, PlatformError, WatchGuard};

use super::{OTHER_COMPUTERS, failed};

/// The first change is told at once, the ones after it together when this long has
/// passed: the system holds them back, so nobody wakes up for each.
const JOINED_SECONDS: f64 = 0.3;

type Ref = *mut c_void;
type Callback = extern "C" fn(
    stream: Ref,
    info: *mut c_void,
    count: usize,
    paths: *mut c_void,
    flags: *const u32,
    ids: *const u64,
);

#[repr(C)]
struct Context {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    description: *const c_void,
}

const SINCE_NOW: u64 = u64::MAX;
const CREATE: u32 = NO_DEFER | WATCH_ROOT | FILE_EVENTS;
const NO_DEFER: u32 = 0x02;
const WATCH_ROOT: u32 = 0x04;
const FILE_EVENTS: u32 = 0x10;
/// Of an event: a watched folder itself was moved or removed.
const ROOT_CHANGED: u32 = 0x20;
const UTF_8: u32 = 0x0800_0100;

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn FSEventStreamCreate(
        allocator: *const c_void,
        callback: Callback,
        context: *const Context,
        paths: Ref,
        since: u64,
        latency: f64,
        flags: u32,
    ) -> Ref;
    fn FSEventStreamSetDispatchQueue(stream: Ref, queue: Ref);
    fn FSEventStreamStart(stream: Ref) -> u8;
    fn FSEventStreamStop(stream: Ref);
    fn FSEventStreamInvalidate(stream: Ref);
    fn FSEventStreamRelease(stream: Ref);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeArrayCallBacks: c_void;
    fn CFStringCreateWithCString(allocator: *const c_void, text: *const c_char, of: u32) -> Ref;
    fn CFArrayCreate(
        allocator: *const c_void,
        values: *const Ref,
        count: isize,
        callbacks: *const c_void,
    ) -> Ref;
    fn CFRelease(object: Ref);
}

unsafe extern "C" {
    fn dispatch_queue_create(label: *const c_char, attributes: *const c_void) -> Ref;
    fn dispatch_sync_f(queue: Ref, context: *mut c_void, work: extern "C" fn(*mut c_void));
    fn dispatch_release(object: Ref);
}

/// A running stream, and what it calls.
struct Stream {
    stream: Ref,
    queue: Ref,
    changed: *mut OnChange,
}

// SAFETY: FSEvents and dispatch may be called from any thread, and `OnChange` is Send.
unsafe impl Send for Stream {}

impl Stream {
    fn end(self) {
        // SAFETY: all three were made by `watch`, which gave them to no one else. After
        // the stream is invalidated nothing is added to the queue, and the empty work
        // returns when what was on it is done, so nothing can still be calling.
        unsafe {
            FSEventStreamStop(self.stream);
            FSEventStreamInvalidate(self.stream);
            FSEventStreamRelease(self.stream);
            dispatch_sync_f(self.queue, ptr::null_mut(), nothing);
            dispatch_release(self.queue);
            drop(Box::from_raw(self.changed));
        }
    }
}

extern "C" fn nothing(_: *mut c_void) {}

pub fn watch(roots: &[PathBuf], changed: OnChange) -> Result<WatchGuard, PlatformError> {
    for root in roots {
        if !is_local(root)? {
            return Err(OTHER_COMPUTERS);
        }
    }
    let paths = Paths::new(roots)?;
    let changed = Box::into_raw(Box::new(changed));
    let context = Context {
        version: 0,
        info: changed.cast(),
        retain: ptr::null(),
        release: ptr::null(),
        description: ptr::null(),
    };
    // SAFETY: the context is copied. `changed` lives until `end`, and the array of
    // paths is kept by the stream. A failure leaves nothing behind that could call.
    let running = unsafe {
        let stream = FSEventStreamCreate(
            ptr::null(),
            told,
            &raw const context,
            paths.0,
            SINCE_NOW,
            JOINED_SECONDS,
            CREATE,
        );
        let queue = dispatch_queue_create(c"pacer.watch".as_ptr(), ptr::null());
        if stream.is_null() || queue.is_null() {
            drop(Box::from_raw(changed));
            return Err(failed("watching folders"));
        }
        FSEventStreamSetDispatchQueue(stream, queue);
        let started = FSEventStreamStart(stream);
        let running = Stream {
            stream,
            queue,
            changed,
        };
        if started == 0 {
            running.end();
            return Err(failed("starting to watch folders"));
        }
        running
    };
    Ok(WatchGuard::new(move || running.end()))
}

extern "C" fn told(
    _: Ref,
    info: *mut c_void,
    count: usize,
    paths: *mut c_void,
    flags: *const u32,
    _: *const u64,
) {
    // SAFETY: `info` is the `OnChange` that `watch` leaked and `end` frees after the
    // last call. The system gives `count` C strings and as many flags, valid until this
    // returns.
    let (changed, paths, flags) = unsafe {
        (
            &*info.cast::<OnChange>(),
            std::slice::from_raw_parts(paths.cast::<*const c_char>(), count),
            std::slice::from_raw_parts(flags, count),
        )
    };
    if flags.iter().any(|flags| flags & ROOT_CHANGED != 0) {
        return changed(Err(PlatformError::Unavailable("the folder is gone")));
    }
    let path = |path: &*const c_char| {
        // SAFETY: as above.
        let path = unsafe { CStr::from_ptr(*path) };
        PathBuf::from(OsStr::from_bytes(path.to_bytes()))
    };
    let mut paths: Vec<_> = paths.iter().map(path).collect();
    paths.sort_unstable();
    paths.dedup();
    changed(Ok(&paths));
}

/// Whether what other computers do to it would go unseen.
fn is_local(root: &Path) -> Result<bool, PlatformError> {
    let root = CString::new(root.as_os_str().as_bytes());
    let root = root.map_err(|_| PlatformError::Unavailable("the folder's name"))?;
    let mut drive = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: both pointers live through the call, and the second is read only when it
    // says that it filled it in.
    let drive = unsafe {
        if libc::statfs(root.as_ptr(), drive.as_mut_ptr()) != 0 {
            return Err(failed("looking at a folder to watch"));
        }
        drive.assume_init()
    };
    Ok(drive.f_flags & libc::MNT_LOCAL as u32 != 0)
}

/// An array of the system's, with texts of the system's.
struct Paths(Ref);

impl Paths {
    fn new(roots: &[PathBuf]) -> Result<Self, PlatformError> {
        let mut texts = Vec::new();
        for root in roots {
            let text = CString::new(root.as_os_str().as_bytes());
            let text = text.map_err(|_| PlatformError::Unavailable("the folder's name"))?;
            // SAFETY: a C string that lives through the call.
            let text = unsafe { CFStringCreateWithCString(ptr::null(), text.as_ptr(), UTF_8) };
            if !text.is_null() {
                texts.push(text);
            }
        }
        // SAFETY: the array keeps the texts, so this code lets go of them.
        unsafe {
            let count = isize::try_from(texts.len()).unwrap_or(0);
            let callbacks = &raw const kCFTypeArrayCallBacks;
            let array = CFArrayCreate(ptr::null(), texts.as_ptr(), count, callbacks);
            for text in texts {
                CFRelease(text);
            }
            if array.is_null() {
                return Err(failed("naming the folders to watch"));
            }
            Ok(Self(array))
        }
    }
}

impl Drop for Paths {
    fn drop(&mut self) {
        // SAFETY: made by `new`, and the stream keeps what it needs.
        unsafe { CFRelease(self.0) };
    }
}
