//! Going on as another build of Pacer in the same process: a wait does, after an update.

use std::ffi::CString;
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

/// Goes on as `program` in this very process, with the words that this one was started with, its
/// variables, and `name` set to `value`. Returns only if that cannot be done, and nothing has
/// changed then.
///
/// By the system's own call: [`Command`](std::process::Command) first sets the signals to what a child is given, and
/// leaves them so where the start fails. What this program opened is closed, as Rust and SQLite
/// open everything (`O_CLOEXEC`). What it was started with stays open.
pub fn go_on_as(program: &Path, (name, value): (&str, &str)) -> io::Error {
    let start = || -> io::Result<io::Error> {
        let path = CString::new(program.as_os_str().as_bytes())?;
        let mut words = vec![];
        for word in std::env::args_os() {
            words.push(CString::new(word.as_bytes())?);
        }
        let mut variables = vec![CString::new(format!("{name}={value}"))?];
        for (known, value) in std::env::vars_os().filter(|(known, _)| known != name) {
            variables.push(CString::new(
                [known.as_bytes(), b"=", value.as_bytes()].concat(),
            )?);
        }
        let all = |texts: &[CString]| -> Vec<*const libc::c_char> {
            let texts = texts.iter().map(|text| text.as_ptr());
            texts.chain([std::ptr::null()]).collect()
        };
        let (words_at, variables_at) = (all(&words), all(&variables));
        // SAFETY: three texts and lists that end in a null pointer, and all of them live until
        // it returns.
        unsafe { libc::execve(path.as_ptr(), words_at.as_ptr(), variables_at.as_ptr()) };
        Ok(io::Error::last_os_error())
    };
    start().unwrap_or_else(|error| error)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (That it goes on is shown with real processes: `core/crates/pacer/tests/goes_on.rs`.)
    #[test]
    fn what_cannot_be_started_leaves_this_one_as_it_was() {
        let ignores = || {
            let mut now = std::mem::MaybeUninit::<libc::sigaction>::uninit();
            // SAFETY: it only reads what is set, into a whole `sigaction`.
            let now = unsafe {
                assert_eq!(
                    libc::sigaction(libc::SIGPIPE, std::ptr::null(), now.as_mut_ptr()),
                    0
                );
                now.assume_init()
            };
            now.sa_sigaction == libc::SIG_IGN
        };
        assert!(ignores(), "Rust's own start does that");
        let nowhere = Path::new("/nowhere/pacer");
        let why = go_on_as(nowhere, ("PACER_TEST_GOES_ON", "1"));
        assert_eq!(why.kind(), io::ErrorKind::NotFound);
        assert!(std::env::var_os("PACER_TEST_GOES_ON").is_none());
        assert!(ignores());
        // Not a text that the system could be handed.
        let why = go_on_as(nowhere, ("PACER_TEST_GOES_ON", "1\0"));
        assert_eq!(why.kind(), io::ErrorKind::InvalidInput);
    }
}
