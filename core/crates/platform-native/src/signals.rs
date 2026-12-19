//! Being asked to end.

use std::thread;

use pacer_ports::PlatformError;

/// Calls `asked` on a thread of its own when the person or the system wants this
/// process to end: SIGTERM, SIGINT (Ctrl-C) and SIGHUP (its terminal is gone).
///
/// Called before any other thread is started, as each one takes over which signals it
/// leaves to this one. Programs that are started do not.
#[cfg(unix)]
pub fn on_end(asked: impl Fn() + Send + 'static) -> Result<(), PlatformError> {
    let mut signals = std::mem::MaybeUninit::<libc::sigset_t>::uninit();
    // SAFETY: the set is filled in by the first call before anything reads it.
    let signals = unsafe {
        libc::sigemptyset(signals.as_mut_ptr());
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(signals.as_mut_ptr(), signal);
        }
        let code = libc::pthread_sigmask(libc::SIG_BLOCK, signals.as_ptr(), std::ptr::null_mut());
        if code != 0 {
            return Err(failed(Some(code)));
        }
        signals.assume_init()
    };
    let wait = move || {
        loop {
            let mut signal = 0;
            // SAFETY: both live through the call.
            if unsafe { libc::sigwait(&raw const signals, &raw mut signal) } == 0 {
                asked();
            }
        }
    };
    let thread = thread::Builder::new().name("signals".to_owned());
    let started = thread.spawn(wait);
    started.map_err(|error| failed(error.raw_os_error()))?;
    Ok(())
}

#[cfg(unix)]
fn failed(code: Option<i32>) -> PlatformError {
    PlatformError::Failed {
        what: "waiting for signals",
        code,
    }
}

#[cfg(not(unix))]
pub fn on_end(_: impl Fn() + Send + 'static) -> Result<(), PlatformError> {
    Ok(())
}

/// Ends this process as a kill does, for a test that plays "ended right here". Not
/// `abort`: that leaves a crash report on a Mac, which looks like a crash of the program.
#[cfg(unix)]
pub fn kill_self() -> ! {
    // SAFETY: a signal to this very process; nothing is read or written through it.
    unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
    // Delivered before the call returns or soon after; nothing runs on meanwhile.
    loop {
        std::thread::park();
    }
}
