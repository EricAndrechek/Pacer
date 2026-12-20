//! The queue on which macOS puts work for a program's main thread. What was pressed on a
//! notice comes there and nowhere else, so a main thread that is busy with something of its
//! own never hears of it.

use std::ffi::c_void;
use std::{io, panic, ptr, thread};

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    /// Serves the main queue too, where it is called on the main thread.
    fn CFRunLoopRun();
    fn CFRunLoopGetMain() -> *mut c_void;
    fn CFRunLoopStop(of: *mut c_void);
}

unsafe extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(
        queue: *const c_void,
        context: *mut c_void,
        work: extern "C" fn(*mut c_void),
    );
}

/// Does `work` on a thread called `name`, and serves the main queue until that is done. The
/// main thread sleeps meanwhile until there is something for it.
pub fn serve_during<T: Send>(name: &str, work: impl FnOnce() -> T + Send) -> io::Result<T> {
    // SAFETY: it only says which thread this is.
    if unsafe { libc::pthread_main_np() } == 0 {
        return Ok(work()); // only the main thread can serve it
    }
    thread::scope(|scope| {
        let thread = thread::Builder::new().name(name.to_owned());
        let working = thread.spawn_scoped(scope, || {
            let _done = Done;
            work()
        })?;
        // SAFETY: this is the main thread, and what it serves borrows nothing from here.
        unsafe { CFRunLoopRun() };
        let done = working.join();
        Ok(done.unwrap_or_else(|panicked| panic::resume_unwind(panicked)))
    })
}

/// Ends the serving when the work is over, however it ended.
struct Done;

impl Drop for Done {
    fn drop(&mut self) {
        // Through the queue itself, so that it is not missed where the work was done before
        // the serving began.
        // SAFETY: the queue is the system's and always there, and `stop` takes nothing.
        unsafe { dispatch_async_f(&raw const _dispatch_main_q, ptr::null_mut(), stop) };
    }
}

extern "C" fn stop(_: *mut c_void) {
    // SAFETY: the loop is the system's and always there, and this is called from within it.
    unsafe { CFRunLoopStop(CFRunLoopGetMain()) };
}
