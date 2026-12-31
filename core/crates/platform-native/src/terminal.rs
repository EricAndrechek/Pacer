//! What somebody types at a terminal that is not to be seen there.

use std::io::{self, BufRead, Read};
use std::os::fd::{AsRawFd, BorrowedFd};

/// One line typed at `terminal`, read from `input`, of at most `most` bytes. It is not shown as
/// it is typed, only the end of the line is, and the terminal is as it was afterwards, also
/// where reading failed. A token typed at it is then not on the screen, nor in what the
/// terminal keeps of it.
pub fn unseen_line(
    terminal: BorrowedFd<'_>,
    input: &mut dyn BufRead,
    most: u64,
) -> io::Result<String> {
    let fd = terminal.as_raw_fd();
    let mut was = std::mem::MaybeUninit::<libc::termios>::uninit();
    // SAFETY: the call fills in `was`, which lives through it, and nothing reads it if not.
    let was = unsafe {
        if libc::tcgetattr(fd, was.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        was.assume_init()
    };
    let mut unseen = was;
    unseen.c_lflag &= !libc::ECHO;
    unseen.c_lflag |= libc::ECHONL;
    // SAFETY: `unseen` lives through the call.
    if unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &raw const unseen) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let back = Back { fd, was };
    let mut line = String::new();
    let read = input.take(most).read_line(&mut line);
    drop(back);
    read.map(|_| line)
}

/// Puts the terminal back as it was, whatever came of reading.
struct Back {
    fd: i32,
    was: libc::termios,
}

impl Drop for Back {
    fn drop(&mut self) {
        // SAFETY: `was` lives through the call.
        unsafe { libc::tcsetattr(self.fd, libc::TCSANOW, &raw const self.was) };
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::disallowed_methods)] // waits for the other end, as a person would type

    use std::ffi::CStr;
    use std::fs::{File, OpenOptions};
    use std::io::{BufReader, Read, Write};
    use std::os::fd::{AsFd, FromRawFd, OwnedFd};
    use std::thread;
    use std::time::Duration;

    use super::*;

    /// A terminal as a program is given one: the end that types and shows, and the program's.
    fn terminal() -> (File, File) {
        // SAFETY: each call is given what the one before returned, and the name is copied at
        // once, before any other call could change it.
        unsafe {
            let typist = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
            assert!(typist >= 0);
            assert_eq!(libc::grantpt(typist), 0);
            assert_eq!(libc::unlockpt(typist), 0);
            let name = CStr::from_ptr(libc::ptsname(typist))
                .to_str()
                .unwrap()
                .to_owned();
            let typist = File::from(OwnedFd::from_raw_fd(typist));
            let mut program = OpenOptions::new();
            std::os::unix::fs::OpenOptionsExt::custom_flags(&mut program, libc::O_NOCTTY);
            let program = program.read(true).write(true).open(name).unwrap();
            (typist, program)
        }
    }

    fn echoes(terminal: &File) -> bool {
        let mut now = std::mem::MaybeUninit::<libc::termios>::uninit();
        // SAFETY: as above.
        let now = unsafe {
            assert_eq!(libc::tcgetattr(terminal.as_raw_fd(), now.as_mut_ptr()), 0);
            now.assume_init()
        };
        now.c_lflag & libc::ECHO != 0
    }

    #[test]
    fn what_is_typed_is_not_shown_and_the_terminal_is_as_it_was_afterwards() {
        let (mut typist, program) = terminal();
        assert!(echoes(&program));
        let reading = {
            let program = program.try_clone().unwrap();
            thread::spawn(move || {
                let mut input = BufReader::new(program.try_clone().unwrap());
                unseen_line(program.as_fd(), &mut input, 1024)
            })
        };
        // Typed once it is ready, or after two seconds all the same.
        for _ in 0..400 {
            if !echoes(&program) {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        typist.write_all(b"sk-ant-oat01-typed\n").unwrap();
        assert_eq!(reading.join().unwrap().unwrap(), "sk-ant-oat01-typed\n");
        assert!(echoes(&program));
        // What the terminal showed: the end of the line alone.
        let mut shown = [0; 64];
        let length = typist.read(&mut shown).unwrap();
        let shown = String::from_utf8_lossy(&shown[..length]);
        assert!(!shown.contains("typed"), "{shown:?}");
        assert!(shown.contains('\n'), "{shown:?}");
    }
}
