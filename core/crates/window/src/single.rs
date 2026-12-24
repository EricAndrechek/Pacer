// SPDX-License-Identifier: MIT
//! One window program at a time for one data folder: the first listens on a socket in
//! `$XDG_RUNTIME_DIR`, and a second one tells it to open its window and ends.

use std::path::{Path, PathBuf};

/// What a second start asks of the first.
pub const OPEN: &[u8] = b"open\n";

/// The socket, named after the data folder, so a scratch daemon's window is not the usual one's.
pub fn place(data: &Path) -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|it| !it.is_empty())?;
    // FNV-1a: stable between builds, unlike std's hasher.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in data.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    Some(PathBuf::from(runtime).join(format!("pacer-window-{hash:016x}.sock")))
}

#[cfg(unix)]
mod unix {
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;

    use super::OPEN;

    /// Whether another one answered, told to open its window when `open`.
    pub fn tell_other(socket: &Path, open: bool) -> bool {
        let Ok(mut line) = UnixStream::connect(socket) else {
            return false;
        };
        if open {
            let _ = line.write_all(OPEN);
        }
        true
    }

    /// Listens, calling `opened` when another start asks for the window. `None` where the
    /// socket cannot be made: then more than one may run, which does no harm but a second icon.
    pub fn listen(socket: &Path, opened: impl Fn() + Send + 'static) -> Option<()> {
        // Nobody answered at it, so whoever made it is gone.
        let _ = std::fs::remove_file(socket);
        let listener = UnixListener::bind(socket).ok()?;
        std::thread::Builder::new()
            .name("pacer-window-single".to_owned())
            .spawn(move || {
                for line in listener.incoming().flatten() {
                    let mut asked = Vec::new();
                    let _ = (&line).take(16).read_to_end(&mut asked);
                    if asked == OPEN {
                        opened();
                    }
                }
            })
            .ok()?;
        Some(())
    }
}

#[cfg(unix)]
pub use unix::{listen, tell_other};

#[cfg(not(unix))]
pub fn tell_other(_: &Path, _: bool) -> bool {
    false
}

#[cfg(not(unix))]
pub fn listen(_: &Path, _: impl Fn() + Send + 'static) -> Option<()> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_data_folder_has_its_own() {
        let a = place(Path::new("/home/a/.local/share/pacer"));
        let b = place(Path::new("/tmp/scratch"));
        if std::env::var_os("XDG_RUNTIME_DIR").is_some_and(|it| !it.is_empty()) {
            assert_ne!(a, b);
            assert!(a.is_some_and(|a| a.to_string_lossy().contains("pacer-window-")));
        }
    }
}
