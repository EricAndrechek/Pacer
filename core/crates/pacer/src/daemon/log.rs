//! The daemon's log: every line it writes to stderr goes through `say`, and starts with
//! the time, as the Mac app's log does. Where something else already times the lines, or
//! somebody reads them live, they stay plain.

use std::io::{self, IsTerminal, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt;
use std::sync::{Arc, OnceLock};

use pacer_domain::{UtcMs, Zone};
use pacer_ports::Clock;

/// What the log is written to, decided once at the start: a terminal changes, and a pipe
/// to the journal could be told from a file only by looking, which is not worth doing per
/// line.
struct Log {
    timed: bool,
    clock: Arc<dyn Clock>,
}

static LOG: OnceLock<Log> = OnceLock::new();

/// Looks at where stderr goes. Called once, after a background daemon has pointed stderr at
/// its file.
pub fn begin() {
    LOG.get_or_init(|| {
        let own = io::stderr().as_fd().try_clone_to_owned();
        let own = own.and_then(|fd| std::fs::File::from(fd).metadata());
        let stream = std::env::var("JOURNAL_STREAM").ok();
        let journal = own
            .as_ref()
            .is_ok_and(|own| is_journal(stream.as_deref(), (own.dev(), own.ino())));
        Log {
            // The journal times each line itself, so a time of our own would be there twice.
            // A person who runs the daemon by hand reads plain lines.
            timed: !journal && !io::stderr().is_terminal(),
            // The program's clock, which a test of the whole program can fix.
            clock: crate::clock::clock(),
        }
    });
}

/// `JOURNAL_STREAM` is `<device>:<inode>` of the stream systemd made for the service; it is
/// the journal where stderr is that same file (systemd.exec(5)).
fn is_journal(variable: Option<&str>, own: (u64, u64)) -> bool {
    let Some((device, inode)) = variable.and_then(|text| text.split_once(':')) else {
        return false;
    };
    (device.parse(), inode.parse()) == (Ok(own.0), Ok(own.1))
}

/// To whoever reads the log: systemd and launchd keep what is written here. The one place
/// where the daemon writes a line, so none is missed.
pub fn say(sentence: &str) {
    begin();
    let log = LOG.get();
    let line = match log {
        Some(log) if log.timed => format!("{} {sentence}\n", utc(log.clock.now())),
        _ => format!("{sentence}\n"),
    };
    // One write, so that what another process says at the same moment is not put into the
    // middle of it: `writeln!` writes the end of the line by itself. Nobody may be reading it
    // any more.
    let _ = io::stderr().write_all(line.as_bytes());
}

/// How long the time that starts a line is, with the space after it.
pub const TIME_LEN: usize = "2026-12-23T17:49:10.073Z ".len();

/// A line of the log without the time that starts it, for what reads the log for what it says
/// (`setup::trouble`). A line of a log from before there were times, or of the journal, stays as
/// it is.
pub fn untimed(line: &str) -> &str {
    let bytes = line.as_bytes();
    let is_time = bytes.len() >= TIME_LEN
        && bytes[4] == b'-'
        && bytes[10] == b'T'
        && bytes[23] == b'Z'
        && bytes[24] == b' '
        && bytes[..4].iter().all(u8::is_ascii_digit);
    let rest = line.get(TIME_LEN..).filter(|_| is_time);
    rest.unwrap_or(line)
}

/// `2026-12-23T17:49:10.073Z`
fn utc(at: UtcMs) -> String {
    let day = Zone::utc().day_of(at);
    let ms = at.0.rem_euclid(24 * 60 * 60 * 1000);
    let (seconds, ms) = (ms / 1000, ms % 1000);
    let (hour, minute, second) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    format!("{day}T{hour:02}:{minute:02}:{second:02}.{ms:03}Z")
}

/// Whether `line` is the last one of a log that ends in `tail`, with or without the time that
/// starts it. `whole` says that the log is no longer than `tail`.
pub fn is_last(line: &str, tail: &str, whole: bool) -> bool {
    let before = tail.strip_suffix('\n').and_then(|it| it.strip_suffix(line));
    before.is_some_and(|before| {
        let (is_there, start) = match before.rsplit_once('\n') {
            Some((_, start)) => (true, start),
            None => (whole, before),
        };
        is_there && untimed(start).is_empty()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_line_is_known_with_its_time_and_without() {
        let time = "2026-12-23T18:31:00.002Z ";
        for start in ["", time] {
            let last = format!("{start}It runs.\n");
            assert!(is_last("It runs.", &last, true));
            assert!(is_last("It runs.", &format!("\n{last}"), false));
            assert!(is_last("It runs.", &format!("so.\n{last}"), false));
            // More of that line is before what was read of the log.
            assert!(!is_last("It runs.", &last, false));
            assert!(!is_last("It runs.", &format!("{last}Something.\n"), true));
            assert!(!is_last("It runs.", last.trim_end(), true));
        }
        assert!(!is_last("It runs.", "\nHere It runs.\n", true));
        assert!(!is_last(
            "It runs.",
            &format!("\n{time}Here It runs.\n"),
            true
        ));
        assert!(!is_last("It runs.", "", true));
    }

    #[test]
    fn a_time_is_written_to_the_millisecond() {
        assert_eq!(utc(UtcMs(0)), "1970-01-01T00:00:00.000Z");
        assert_eq!(utc(UtcMs(1_798_160_523_004)), "2026-12-25T01:02:03.004Z");
        assert_eq!(utc(UtcMs(0)).len() + 1, TIME_LEN);
    }

    #[test]
    fn what_a_line_says_is_after_its_time() {
        assert_eq!(
            untimed("2026-12-23T18:31:00.002Z Answering at x."),
            "Answering at x."
        );
        assert_eq!(
            untimed(&format!("{} pacer: Gone.", utc(UtcMs(0)))),
            "pacer: Gone."
        );
        // Of a log from before there were times, or the journal's.
        assert_eq!(untimed("Answering at x."), "Answering at x.");
        assert_eq!(untimed("2026-12-23 was a day"), "2026-12-23 was a day");
        assert_eq!(untimed("é"), "é");
    }

    #[test]
    fn the_journal_is_where_the_variable_names_this_very_file() {
        assert!(is_journal(Some("12:345"), (12, 345)));
        assert!(!is_journal(Some("12:346"), (12, 345)));
        assert!(!is_journal(Some("13:345"), (12, 345)));
        assert!(!is_journal(Some("nonsense"), (12, 345)));
        assert!(!is_journal(None, (12, 345)));
    }
}
