//! That there is one daemon for a data folder, and how often one ended that nobody had asked
//! to. What starts it again cannot say that: launchd and systemd count each end alike, also one
//! for a new version, after which the next start is the new one.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Seek, Write};
use std::path::Path;
use std::process;
use std::sync::OnceLock;

use pacer_domain::UtcMs;

/// A line for each run that did not say that it ends: when it began, and its process. The last
/// is of the one that runs, if one does.
const FILE: &str = "daemon.running";
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// Held by the daemon of a data folder for as long as it runs, however it ends.
pub struct OnlyOne {
    file: File,
    /// How long the file was without the line of this run.
    before: OnceLock<u64>,
}

/// `None` when another daemon runs for this folder.
///
/// Not the store's lock: that is for a moment, whenever something is written.
pub fn only_one(folder: &Path) -> io::Result<Option<OnlyOne>> {
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(folder.join(FILE))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(OnlyOne {
            file,
            before: OnceLock::new(),
        })),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Whether a daemon keeps this folder now, for somebody who only looks.
pub fn is_running(folder: &Path) -> bool {
    folder.join(FILE).is_file() && only_one(folder).is_ok_and(|only| only.is_none())
}

/// The process that keeps it.
pub fn kept_by(folder: &Path) -> Option<u32> {
    let text = fs::read_to_string(folder.join(FILE)).ok()?;
    let process = text.lines().last()?.split(' ').nth(1)?.parse().ok()?;
    is_running(folder).then_some(process)
}

impl OnlyOne {
    /// A run that falls over, is killed or loses its power says nothing any more, so each says
    /// it first. It goes on if that fails.
    pub fn begins(&self, now: UtcMs) {
        let _ = self.begin(now);
    }

    fn begin(&self, now: UtcMs) -> io::Result<()> {
        let mut file = &self.file;
        let mut text = String::new();
        // What is no text is nothing of ours.
        let _ = file.read_to_string(&mut text);
        let earlier: String = of_a_day(&text, now).flat_map(|line| [line, "\n"]).collect();
        file.set_len(0)?;
        file.rewind()?;
        file.write_all(format!("{earlier}{} {}\n", now.0, process::id()).as_bytes())?;
        let _ = self.before.set(earlier.len() as u64);
        Ok(())
    }

    /// It was asked to end, or does so for another that takes its place.
    pub fn ends_as_meant(&self) {
        if let Some(before) = self.before.get() {
            let _ = self.file.set_len(*before);
        }
    }
}

/// How many runs of the last day ended that nobody had asked to.
pub fn fell_over(folder: &Path, now: UtcMs) -> usize {
    let text = fs::read_to_string(folder.join(FILE)).unwrap_or_default();
    let that_runs = usize::from(is_running(folder));
    of_a_day(&text, now).count().saturating_sub(that_runs)
}

fn of_a_day(text: &str, now: UtcMs) -> impl Iterator<Item = &str> {
    let began = |line: &str| line.split(' ').next()?.parse::<i64>().ok();
    text.lines()
        .filter(move |line| began(line).is_some_and(|at| (now.0 - DAY_MS..=now.0).contains(&at)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_772_884_800_000;

    #[test]
    fn only_ends_that_nobody_meant_are_counted_and_for_a_day() {
        let folder = std::env::temp_dir().join(format!("pacer-runs-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let begin = |at| {
            let only = only_one(&folder).unwrap().unwrap();
            only.begins(UtcMs(at));
            only
        };
        let fell_over = |runs, at| {
            assert_eq!(is_running(&folder), runs);
            fell_over(&folder, UtcMs(at))
        };
        assert_eq!(fell_over(false, NOW), 0);
        // As with each new version.
        for at in NOW..NOW + 9 {
            let only = begin(at);
            assert_eq!(fell_over(true, at), 0);
            only.ends_as_meant();
            drop(only);
            assert_eq!(fell_over(false, at), 0);
        }
        // Killed, and it is known at once and while the next one runs.
        for killed in 0..3 {
            drop(begin(NOW + 10));
            assert_eq!(fell_over(false, NOW + 10), killed + 1);
        }
        assert_eq!(kept_by(&folder), None);
        let only = begin(NOW + 11);
        assert_eq!(kept_by(&folder), Some(process::id()));
        assert_eq!(fell_over(true, NOW + 11), 3);
        only.ends_as_meant();
        only.ends_as_meant();
        drop(only);
        assert_eq!(fell_over(false, NOW + 11), 3);

        assert_eq!(fell_over(false, NOW + 2 * DAY_MS), 0);
        // Nor does the file grow.
        drop(begin(NOW + 2 * DAY_MS));
        assert_eq!(
            fs::read_to_string(folder.join(FILE))
                .unwrap()
                .lines()
                .count(),
            1
        );
        fs::write(folder.join(FILE), [0xff, b'\n']).unwrap();
        drop(begin(NOW));
        assert_eq!(fell_over(false, NOW), 1);
        fs::remove_dir_all(folder).unwrap();
    }
}
