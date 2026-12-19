//! Starting another Pacer: a new version, before it takes the place of this one and after.

use std::io::Read as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use pacer_ports::PlatformError;

/// What is asked of it takes milliseconds. This is for a machine that is very busy.
const LIMIT: Duration = Duration::from_secs(20);

/// What `program --version` prints.
pub fn version_of(program: &Path) -> Result<String, PlatformError> {
    ask(program, &["--version"])
}

/// Runs `program` with these words and gives back what it printed. One that does not end
/// is ended.
#[allow(clippy::disallowed_methods)] // how long ago, not what time it is
pub fn ask(program: &Path, words: &[&str]) -> Result<String, PlatformError> {
    let what = "starting the new version";
    let failed = |code| PlatformError::Failed { what, code };
    let mut child = Command::new(program)
        .args(words)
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
