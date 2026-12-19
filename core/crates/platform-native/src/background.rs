//! What launchd does for a service by its file, for a program that has to do it itself: an
//! app's own file cannot name a folder of the person's, nor start anything but the program.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// From now on everything this process says, a panic included, is added to `log`, which is
/// for the person alone.
pub fn say_into(log: &Path) -> io::Result<()> {
    let file = File::options()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(log)?;
    for out in [libc::STDOUT_FILENO, libc::STDERR_FILENO] {
        // SAFETY: both are open, and it takes no pointer.
        if unsafe { libc::dup2(file.as_raw_fd(), out) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Starts this program once more in its own place, with these words, so that all of it makes
/// way for what the person works with. It is the same process to whoever started it. Returns
/// only if that cannot be done.
///
/// With what `pacer setup` has launchd start, so that both run alike. A process cannot lower
/// itself but to what macOS calls the background, which keeps it to the slow cores.
#[cfg(target_os = "macos")]
#[allow(clippy::disallowed_methods)] // this crate is where programs are started
pub fn make_way(words: &[&OsStr]) -> io::Error {
    use std::os::unix::process::CommandExt;

    let program = match std::env::current_exe() {
        Ok(program) => program,
        Err(error) => return error,
    };
    std::process::Command::new("/usr/sbin/taskpolicy")
        .args(["-c", "utility"])
        .arg(program)
        .args(words)
        .exec()
}

/// Elsewhere whoever starts a service says how important it is.
#[cfg(not(target_os = "macos"))]
pub fn make_way(_: &[&OsStr]) -> io::Error {
    io::ErrorKind::Unsupported.into()
}
