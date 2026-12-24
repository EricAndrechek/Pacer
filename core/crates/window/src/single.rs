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
    use std::io::{ErrorKind, Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;
    use std::time::Duration;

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

    /// How long a connection may sit without saying anything before the next is heard.
    const PATIENCE: Duration = Duration::from_secs(1);

    /// Binds the socket. A socket left by a program that ended is removed, but only after a
    /// connect to it was refused (nobody listens), and then bound again: two starts at once
    /// cannot delete each other's new socket, because a bound one is not refused.
    fn bind(socket: &Path) -> Option<UnixListener> {
        for _ in 0..3 {
            match UnixListener::bind(socket) {
                Ok(listener) => return Some(listener),
                Err(error) if error.kind() == ErrorKind::AddrInUse => {
                    match UnixStream::connect(socket) {
                        // Somebody is there: this is the second.
                        Ok(_) => return None,
                        Err(error) if error.kind() == ErrorKind::ConnectionRefused => {
                            let _ = std::fs::remove_file(socket);
                        }
                        // Gone since: bind again. Any other error is not ours to clear.
                        Err(error) if error.kind() == ErrorKind::NotFound => {}
                        Err(_) => return None,
                    }
                }
                Err(_) => return None,
            }
        }
        None
    }

    /// Listens, calling `opened` when another start asks for the window. `None` where the
    /// socket cannot be made: then more than one may run, which does no harm but a second icon.
    pub fn listen(socket: &Path, opened: impl Fn() + Send + 'static) -> Option<()> {
        let listener = bind(socket)?;
        std::thread::Builder::new()
            .name("pacer-window-single".to_owned())
            .spawn(move || {
                for line in listener.incoming().flatten() {
                    // One that connects and says nothing must not hold the later ones back.
                    let _ = line.set_read_timeout(Some(PATIENCE));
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
#[allow(clippy::disallowed_methods, clippy::expect_used)] // tests wait and may panic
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

    #[cfg(unix)]
    #[test]
    fn a_second_start_leaves_the_first_one_s_socket_and_a_silent_one_blocks_nobody() {
        let folder =
            std::env::temp_dir().join(format!("pacer-window-single-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("folder");
        let socket = folder.join("a.sock");
        let (sender, receiver) = std::sync::mpsc::channel();
        let sender = std::sync::Mutex::new(sender);
        assert!(
            listen(&socket, move || {
                let _ = sender.lock().map(|sender| sender.send(()));
            })
            .is_some()
        );
        // A second one finds the first and does not take its socket.
        assert!(listen(&socket, || {}).is_none());
        // One connection that never speaks.
        let _silent = std::os::unix::net::UnixStream::connect(&socket).expect("silent");
        assert!(tell_other(&socket, true));
        assert!(
            receiver
                .recv_timeout(std::time::Duration::from_secs(5))
                .is_ok()
        );
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[cfg(unix)]
    #[test]
    fn a_socket_nobody_listens_at_is_replaced() {
        let folder =
            std::env::temp_dir().join(format!("pacer-window-stale-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("folder");
        let socket = folder.join("a.sock");
        drop(std::os::unix::net::UnixListener::bind(&socket).expect("bind"));
        assert!(socket.exists());
        assert!(listen(&socket, || {}).is_some());
        assert!(tell_other(&socket, false));
        let _ = std::fs::remove_dir_all(&folder);
    }
}
