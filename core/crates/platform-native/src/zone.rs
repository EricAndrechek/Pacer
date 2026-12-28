//! The computer's time zone, as the times its offset from UTC changed.
//!
//! The system is asked for the offset at many moments, and not for its zone
//! database: that has several formats and places, and `TZ` can name a rule that is
//! in no file.

use pacer_domain::{UtcMs, Zone};

const DAY: i64 = 24 * 60 * 60;

/// Where a C library finds the computer's zone when `TZ` does not say one.
#[cfg(target_env = "musl")]
const LOCALTIME: &str = "/etc/localtime";

/// What that file was when the C library first read it, where it never reads it again.
#[cfg(target_env = "musl")]
static FIRST: std::sync::OnceLock<Option<Seen>> = std::sync::OnceLock::new();

/// The local zone, with every change between `from` and `to`. Outside of them the
/// first and the last offset go on. UTC on a system that does not know its zone.
pub fn local_zone(from: UtcMs, to: UtcMs) -> Zone {
    // Before the C library reads that file: one that changes in between is then another than
    // this says, and a command is not run here, where the other way round nobody would know.
    #[cfg(target_env = "musl")]
    FIRST.get_or_init(|| Seen::of(std::path::Path::new(LOCALTIME)));
    look_again();
    between(from, to, local_minutes)
}

/// Whether the zone that [`local_zone`] gives is still the computer's, as far as can be told.
/// glibc and a Mac's C library read `/etc/localtime` again at `tzset`. musl, which Pacer's
/// Linux builds link, reads it once: again only for another `TZ`, never at `tzset`. There, a
/// process that read it before the computer moved to another zone keeps the old one, and this
/// says so once that file is another than it was then.
pub fn zone_is_current() -> bool {
    #[cfg(target_env = "musl")]
    return std::env::var_os("TZ").is_some()
        || FIRST
            .get()
            .is_none_or(|first| *first == Seen::of(std::path::Path::new(LOCALTIME)));
    #[cfg(not(target_env = "musl"))]
    true
}

/// A file as far as telling that it is another is concerned: where a link at its path leads,
/// and which file it is, of what length, last written when.
#[cfg(any(target_env = "musl", test))]
#[derive(Debug, PartialEq, Eq)]
struct Seen {
    leads_to: Option<std::path::PathBuf>,
    file: Option<(u64, u64, u64, i64, i64)>,
}

#[cfg(any(target_env = "musl", test))]
impl Seen {
    fn of(path: &std::path::Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let leads_to = std::fs::read_link(path).ok();
        let file = std::fs::metadata(path).ok().map(|meta| {
            let modified = (meta.mtime(), meta.mtime_nsec());
            (meta.dev(), meta.ino(), meta.len(), modified.0, modified.1)
        });
        (leads_to.is_some() || file.is_some()).then_some(Self { leads_to, file })
    }
}

/// The C library reads which zone the computer is in once, and `localtime_r` never looks again:
/// glibc reads `/etc/localtime` anew only at `tzset`, when it changed. A daemon runs for weeks,
/// and makes its zone again every few minutes and for every command that it runs for the small
/// program: without this it kept the zone of the day it started, after the computer had moved
/// to another. A `stat` of that file when nothing changed.
#[cfg(unix)]
fn look_again() {
    unsafe extern "C" {
        // In every C library of Linux and in a Mac's: `<time.h>`, with nothing to say.
        fn tzset();
    }
    // SAFETY: takes nothing, and the C library takes its own lock for the zone it keeps. It
    // reads the variable `TZ`, which nothing changes meanwhile: no crate here sets or removes a
    // variable of its own process (`clippy.toml` refuses it).
    unsafe { tzset() }
}

#[cfg(not(unix))]
fn look_again() {}

/// `minutes_at` gives the minutes east of UTC at a time in seconds since 1970.
fn between(from: UtcMs, to: UtcMs, minutes_at: impl Fn(i64) -> i32) -> Zone {
    let (mut at, to) = (from.0.div_euclid(1000), to.0.div_euclid(1000));
    let first = minutes_at(at);
    let mut minutes = first;
    let mut changes = Vec::new();
    // Day by day: the two changes of a year can be only weeks apart.
    while at < to {
        let next = (at + DAY).min(to);
        let then = minutes_at(next);
        if then != minutes {
            let (mut before, mut after) = (at, next);
            while after - before > 1 {
                let middle = before + (after - before) / 2;
                if minutes_at(middle) == minutes {
                    before = middle;
                } else {
                    after = middle;
                }
            }
            changes.push((UtcMs(after * 1000), then));
            minutes = then;
        }
        at = next;
    }
    Zone::with_changes(first, changes)
}

#[cfg(unix)]
fn local_minutes(at: i64) -> i32 {
    // The `libc` crate marks musl's `time_t` as one that becomes 64-bit; it is already on every
    // 64-bit system, which are those that this runs on.
    #[allow(deprecated)]
    let at = at as libc::time_t;
    let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: both pointers are to values that live through the call, and the second
    // is read only when the call says that it filled it in.
    let local = unsafe {
        if libc::localtime_r(&raw const at, local.as_mut_ptr()).is_null() {
            return 0;
        }
        local.assume_init()
    };
    i32::try_from(local.tm_gmtoff / 60).unwrap_or(0)
}

#[cfg(not(unix))]
fn local_minutes(_: i64) -> i32 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_change_is_found_to_the_second() {
        // Kathmandu's offset, with a summer time it does not have: 45 minutes are
        // there to see that nothing assumes whole hours.
        let changes = [(1_772_953_200, 405), (1_774_000_001, 345)];
        let minutes_at = |at: i64| {
            let past = changes.iter().rev().find(|(from, _)| *from <= at);
            past.map_or(345, |(_, minutes)| *minutes)
        };
        let span = |from: i64, to: i64| between(UtcMs(from), UtcMs(to), minutes_at);
        let all = changes.map(|(at, minutes)| (UtcMs(at * 1000), minutes));
        assert_eq!(
            span(1_700_000_000_123, 1_800_000_000_000),
            Zone::with_changes(345, all)
        );
        assert_eq!(span(1_772_953_200_000, 1_774_000_000_000), Zone::fixed(405));
        assert_eq!(span(5, 5), Zone::fixed(345));
    }

    /// As a computer moves to another zone: the link is made to lead to another file, or the
    /// file is written anew.
    #[cfg(unix)]
    #[test]
    fn a_zone_file_that_changed_is_another() {
        let folder = std::env::temp_dir().join(format!("pacer-zone-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (paris, tokyo, local) = (
            folder.join("Paris"),
            folder.join("Tokyo"),
            folder.join("localtime"),
        );
        std::fs::write(&paris, "TZif paris").unwrap();
        std::fs::write(&tokyo, "TZif tokyo").unwrap();
        std::os::unix::fs::symlink(&paris, &local).unwrap();
        let first = Seen::of(&local);
        assert!(first.is_some());
        assert_eq!(Seen::of(&local), first);
        std::fs::remove_file(&local).unwrap();
        std::os::unix::fs::symlink(&tokyo, &local).unwrap();
        assert_ne!(Seen::of(&local), first, "it leads elsewhere");
        let first = Seen::of(&paris);
        std::fs::write(folder.join("new"), "TZif paris, of another year").unwrap();
        std::fs::rename(folder.join("new"), &paris).unwrap();
        assert_ne!(Seen::of(&paris), first, "it was written anew");
        assert_eq!(Seen::of(&folder.join("none")), None);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_system_knows_its_offset() {
        // No place is further than this from UTC.
        assert!((-12 * 60..=14 * 60).contains(&local_minutes(1_797_595_200)));
    }
}
