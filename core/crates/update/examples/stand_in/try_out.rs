//! The one thing the updater needs from the platform crate, where this belongs as soon
//! as `pacer` exists: nothing here is about the stand-in.

use std::io::Read as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use pacer_ports::PlatformError;

/// Printing a version takes milliseconds. This is for a machine that is very busy.
const LIMIT: Duration = Duration::from_secs(20);

/// Runs `program --version` and gives back what it printed.
#[allow(clippy::disallowed_methods)] // how long ago, not what time it is
pub fn version_of(program: &Path) -> Result<String, PlatformError> {
    let what = "starting the new version";
    let failed = |code| PlatformError::Failed { what, code };
    let mut child = Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| failed(error.raw_os_error()))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(status)) => return Err(failed(status.code())),
            Ok(None) if started.elapsed() < LIMIT => thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(failed(None));
            }
        }
    }
    let mut says = String::new();
    if let Some(output) = child.stdout.take() {
        let read = output.take(1024).read_to_string(&mut says);
        read.map_err(|error| failed(error.raw_os_error()))?;
    }
    Ok(says)
}
