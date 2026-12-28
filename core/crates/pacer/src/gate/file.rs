//! The verdict on file, in the form the Mac app's `pacer` gives it, so that each reads
//! what the other wrote (S1, S2, S5, S7).
//!
//! It is JSON with one key to a line, and is read line by line: what other programs
//! take from it with `grep` is what is taken here, and a file that was cut short or
//! comes from an older Pacer still says what it can.

use std::fs::{self, File, TryLockError};
use std::io::{self, ErrorKind, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use pacer_domain::UtcMs;
use pacer_domain::gate::{CLOCK_SKEW, Cap, Outlook, Recorded, Status, Unread};
use pacer_platform_native::files::{open_plain, read_plain};

use super::known::unread_word;
use super::not_gating;
use super::options::Points;
use super::words::{moment, stamp};

/// What a gate writes down. Text as it goes into the file.
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub status: &'static str,
    pub model: String,
    pub auto_model: bool,
    /// `None` is the safe limit.
    pub cap: Option<String>,
    pub margin: i64,
    pub eta: i64,
    pub window: String,
    pub headroom: Option<i64>,
    pub trip: Option<Trip>,
    pub resets_in: Option<i64>,
    pub go_until: Option<UtcMs>,
    /// The logins it judged.
    pub accounts: String,
    pub account_flag: String,
    pub login: String,
    pub follows_login: bool,
    pub switch: &'static str,
    /// A pause for a session that nothing is known of. It can be on another login than the
    /// one that was judged, and only its first answer tells.
    pub new_session: bool,
    /// The limit is of the login that the session used before it was resumed, and nothing
    /// tells whether it has that one now.
    pub from_before: bool,
    pub note: String,
    /// Of a pause: the file that it can be waited out on, where a daemon keeps that.
    pub room_file: Option<String>,
    /// Of work in a folder that somebody named for it only (H1).
    pub for_spare: Option<ForSpare>,
}

/// What a verdict says of work that runs only while another login has spare capacity.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ForSpare {
    /// The file that says whether there is some.
    pub heartbeat: String,
    /// It waits for that, and this is the pause of no limit.
    pub waits: bool,
    pub expected: Option<UtcMs>,
    pub beneath: Option<Beneath>,
}

/// The pause of a limit that stands while the work waits for spare capacity.
#[derive(Debug, Clone, PartialEq)]
pub struct Beneath {
    pub trip: Trip,
    pub resets: Option<UtcMs>,
}

/// The window a pause is for.
#[derive(Debug, Clone, PartialEq)]
pub struct Trip {
    pub label: String,
    pub id: String,
    pub account: String,
    pub used: String,
    pub limit: String,
}

/// After this long a verdict is dropped, and so are the files of a session.
const LIFE: i64 = 7 * 86_400;
const OPENING: &str = "  \"verdicts\": {";

/// What a pause waits for, where that is no limit, and the only such thing there is.
const WAITS_FOR: &str = "waitsFor";
const SPARE: &str = "spare";
/// Says that the work runs only while there is spare capacity, and where that is read.
const SPARE_FILE: &str = "spareFile";

impl Verdict {
    fn key(&self) -> String {
        key(&self.model, self.auto_model, &self.account_flag)
    }

    fn members(&self, now: UtcMs) -> Vec<String> {
        let trip = |of: fn(&Trip) -> &String| text(self.trip.as_ref().map_or("", |trip| of(trip)));
        let bare = |of: Option<String>| of.unwrap_or_else(|| "null".to_owned());
        let trip_number = |of: fn(&Trip) -> &String| bare(self.trip.as_ref().map(of).cloned());
        let number = |of: Option<i64>| of.map(|number| number.to_string());
        let until = self.go_until.map(|until| text(&stamp(until)));
        let mut members = vec![
            ("status", text(self.status)),
            ("tripWindow", trip(|trip| &trip.label)),
            ("model", text(&self.model)),
            ("cap", self.cap.clone().unwrap_or_else(|| text("safe"))),
            ("eta", self.eta.to_string()),
            ("window", text(&self.window)),
            ("autoModel", self.auto_model.to_string()),
            ("margin", self.margin.to_string()),
            (
                "resumeHeadroom",
                number(self.headroom).unwrap_or_else(|| text("auto")),
            ),
            ("usedPercent", trip_number(|trip| &trip.used)),
            ("resetsInSeconds", bare(number(self.resets_in))),
            ("tripIdentity", trip(|trip| &trip.id)),
            ("tripAccount", trip(|trip| &trip.account)),
            ("tripLimit", trip_number(|trip| &trip.limit)),
            ("goUntil", bare(until)),
            ("account", text(&self.accounts)),
            ("accountFlag", text(&self.account_flag)),
            ("login", text(&self.login)),
            ("followsLogin", self.follows_login.to_string()),
            ("switch", text(self.switch)),
            ("note", text(&self.note)),
            ("updatedAt", text(&stamp(now))),
        ];
        if self.new_session {
            members.push(("newSession", "true".to_owned()));
        }
        if self.from_before {
            members.push(("loginFromBefore", "true".to_owned()));
        }
        // Only as it is: a path that would not go into the file whole is none.
        let room = self
            .room_file
            .as_deref()
            .filter(|path| plain(path) == *path);
        if let Some(path) = room {
            members.push(("roomFile", text(path)));
        }
        if let Some(spare) = &self.for_spare {
            members.extend(spare.members());
        }
        let members = members.into_iter();
        members
            .map(|(key, value)| format!("\"{key}\": {value}"))
            .collect()
    }
}

impl ForSpare {
    fn members(&self) -> Vec<(&'static str, String)> {
        let mut members = vec![];
        if self.waits {
            members.push((WAITS_FOR, text(SPARE)));
        }
        if let Some(at) = self.expected {
            members.push(("nextSpareAt", text(&stamp(at))));
        }
        if plain(&self.heartbeat) == self.heartbeat {
            members.push((SPARE_FILE, text(&self.heartbeat)));
        }
        if let Some(Beneath { trip, resets }) = &self.beneath {
            let resets = resets.map(|resets| text(&stamp(resets)));
            members.extend([
                ("heldWindow", text(&trip.label)),
                ("heldIdentity", text(&trip.id)),
                ("heldAccount", text(&trip.account)),
                ("heldPercent", trip.used.clone()),
                ("heldLimit", trip.limit.clone()),
                ("heldResetsAt", resets.unwrap_or_else(|| "null".to_owned())),
            ]);
        }
        members
    }
}

/// How a verdict has it, what a switch of login would do for its pause.
pub fn outlook_word(outlook: Outlook) -> &'static str {
    match outlook {
        Outlook::Expected => "expected",
        Outlook::Later => "later",
        Outlook::Possible => "possible",
        Outlook::Pending => "pending",
        Outlook::None => "none",
    }
}

/// A verdict's name in the file: its model, and the account it was told to judge.
pub fn key(model: &str, auto: bool, account_flag: &str) -> String {
    let model = if auto { "auto" } else { model };
    let at = if account_flag.is_empty() { "" } else { "@" };
    plain(&format!("{model}{at}{account_flag}"))
}

/// In quotes, without what would end them or the line.
fn text(value: &str) -> String {
    format!("\"{}\"", plain(value))
}

/// Without what would end the quotes or the line, and without what a shell does something with
/// inside double quotes (`$` and `` ` ``): somebody can name any file for a verdict, as one that
/// a shell reads as it starts, and a model or a window is any words. Then reading that file runs
/// nothing; no name of a model, a window or a login has them.
fn plain(value: &str) -> String {
    let kept = value.chars();
    kept.filter(|c| !matches!(c, '"' | '\\' | '$' | '`') && *c >= ' ')
        .collect()
}

/// What a verdict that a daemon writes for the small program is held against (`stands`).
#[derive(Debug, Clone, Copy)]
pub struct Since<'a> {
    /// The moment that the verdict is about.
    pub judged: UtcMs,
    /// The file as it was when the command began.
    pub began: &'a Contents,
}

#[derive(Debug, Clone)]
pub struct StateFile {
    pub path: PathBuf,
    /// Named after a session rather than by anyone.
    pub of_session: bool,
}

/// The first eight letters of a session's id, as files are named after it.
pub fn session_tag(id: Option<&str>) -> Option<String> {
    let safe = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    let tag: String = id?.chars().filter(safe).take(8).collect();
    (!tag.is_empty()).then_some(tag)
}

impl StateFile {
    /// What is in it, if it is a file: not through a link, which a gate would replace with the
    /// file at its next verdict, and not a pipe, which nobody writes.
    pub fn read(&self) -> Option<Contents> {
        let bytes = read_plain(&self.path).ok()?;
        Some(Contents(String::from_utf8_lossy(&bytes).into_owned()))
    }

    pub fn lock(&self) -> Lock {
        let mut path = self.path.clone().into_os_string();
        path.push(".lock");
        Lock {
            path: path.into(),
            file: None,
            held: false,
        }
    }

    /// `false` when the disk would not take it. The one before then stays as it was.
    /// Whoever calls holds the lock, or could not get it. Where `since` is given, one that was
    /// written meanwhile, after the moment that this one is about, stays (see [`stands`]).
    /// `true` then too, as what is on file is newer.
    #[must_use]
    pub fn write(&self, verdict: &Verdict, now: UtcMs, since: Option<Since<'_>>) -> bool {
        let before = self.read().unwrap_or_else(Contents::none);
        let mine = verdict.key();
        let mut kept = before.verdicts();
        let latest = before.latest_lines();
        let latest_stands = latest.is_some() && stands(&before.latest(), since, now);
        // An older Pacer wrote only the latest one. It keeps its place beside the others,
        // so that gating one model does not take the verdict of another away.
        if let Some(latest) = &latest {
            let key = Entry(latest.join("\n")).key();
            if !kept.iter().any(|(other, _)| *other == key) {
                kept.insert(0, (key, latest.clone()));
            }
        }
        kept.retain(|(key, lines)| {
            let age = Entry(lines.join("\n")).recorded().age(now);
            *key == mine || age.is_none_or(|age| age <= LIFE)
        });
        let members = verdict.members(now);
        let mut mine_stands = false;
        match kept.iter_mut().find(|(key, _)| *key == mine) {
            Some((_, lines)) if stands(&Entry(lines.join("\n")), since, now) => {
                mine_stands = true;
            }
            Some((_, lines)) => lines.clone_from(&members),
            None => kept.push((mine, members.clone())),
        }
        if latest_stands && mine_stands {
            return true;
        }
        let members = match latest {
            Some(latest) if latest_stands => latest,
            _ => members,
        };

        let block = |lines: &[String], indent: &str| -> String {
            let lines: Vec<_> = lines
                .iter()
                .map(|line| format!("{indent}{}", line.trim_start()))
                .collect();
            lines.join(",\n")
        };
        let verdicts: Vec<_> = kept
            .iter()
            .map(|(key, lines)| format!("    \"{key}\": {{\n{}\n    }}", block(lines, "      ")))
            .collect();
        let whole = format!(
            "{{\n{},\n{OPENING}\n{}\n  }}\n}}\n",
            block(&members, "  "),
            verdicts.join(",\n")
        );
        self.replace(&whole)
    }

    fn replace(&self, whole: &str) -> bool {
        write_beside(&self.path, whole).is_ok()
    }

    /// Removes what sessions that are long over left beside this file: their verdict,
    /// their pacing mode and what Pacer 0.9.19 kept for them.
    pub fn prune_sessions(&self, now: UtcMs) {
        let Some(entries) = self.path.parent().and_then(|dir| fs::read_dir(dir).ok()) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            if !is_of_a_session(&name.to_string_lossy()) || path == self.path {
                continue;
            }
            let modified = entry.metadata().and_then(|data| data.modified()).ok();
            let modified = modified.and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
            let age = |since: Duration| now.0 / 1000 - since.as_secs() as i64;
            if modified.is_some_and(|modified| age(modified) > LIFE) {
                let mut lock = path.clone().into_os_string();
                lock.push(".lock");
                let _ = fs::remove_file(path);
                let _ = fs::remove_file(lock);
            }
        }
    }
}

/// Whether `entry` was written since the command began and after the moment it judged, by a
/// clock that is not ahead of this one by more than status allows (S3): then it stays. A daemon
/// that runs a command for the small program can be slow to end it, and the small program then
/// runs it again by itself (after 30 s at most), which writes a verdict of a later moment; the
/// late one must not take its place (`Gate::write`). One that was there when the command began
/// is no newer, whatever its time says: a clock that was set back dates it ahead of now. One
/// with no time that can be read is replaced, as status gates again for it anyway, and so is one
/// dated further ahead than status reads, and an `unknown`, which says nothing of the limits. To
/// the second, as the file has it: a verdict written in the second it was judged in is replaced,
/// as ever.
fn stands(entry: &Entry, since: Option<Since<'_>>, now: UtcMs) -> bool {
    let Some(Since { judged, began }) = since else {
        return false;
    };
    let recorded = entry.recorded();
    let is_later = recorded.age(judged).is_some_and(|age| age < 0);
    is_later
        && recorded.age(now).is_some_and(|age| age >= -CLOCK_SKEW)
        && recorded.status != Status::Unknown
        && !began.has(entry)
}

/// Whether `path` is a verdict file of the pace folder `folder`, by a name that sessions give
/// theirs: that folder and a plain name, as the words say it, so that what is opened is in that
/// folder whatever links it has. `state.json`, or `state-` and letters, digits, `-`, `_` and
/// `.`, never two of those together, and `.json` last. The default ones are such names, and so
/// is the one that the plugin for agents names (`state-session-<id>-<model>.json`). No other
/// file of that folder is one: a switcher's heartbeat is there too, a session's pacing mode, and
/// what programs that are not Pacer's keep.
pub fn is_in(path: &Path, folder: &Path) -> bool {
    let bytes = path.as_os_str().as_bytes();
    let Some(at) = bytes.iter().rposition(|byte| *byte == b'/') else {
        return false;
    };
    let (head, name) = (&bytes[..at], &bytes[at + 1..]);
    let is_plain = name.len() <= 255
        && (name == b"state.json" || name.starts_with(b"state-") && name.ends_with(b".json"))
        && !name.windows(2).any(|two| two == b"..")
        && name
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'));
    is_plain && Path::new(std::ffi::OsStr::from_bytes(head)) == folder
}

/// Beside it and then in its place, so that nobody reads half a file. Beside it by a name of this
/// process's own that nothing has yet: a daemon writes for the commands that it runs for others
/// (`handed.rs`), whose numbers are not its own, and a process of another namespace can have
/// the same number as this one. What somebody put there by that name, a link too, is left as
/// it is, and the next name is tried.
pub fn write_beside(path: &Path, whole: &str) -> io::Result<()> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    const TRIES: u32 = 8;
    let mut tried = 0;
    let (beside, mut file) = loop {
        let mut beside = path.to_owned().into_os_string();
        let nth = NEXT.fetch_add(1, Ordering::Relaxed);
        beside.push(format!(".tmp.{}.{nth}", std::process::id()));
        let mut how = File::options();
        how.write(true).create_new(true).mode(0o600);
        match open_plain(Path::new(&beside), &mut how) {
            Ok(file) => break (beside, file),
            Err(error) if error.kind() == ErrorKind::AlreadyExists && tried + 1 < TRIES => {
                tried += 1;
            }
            Err(error) => return Err(error),
        }
    };
    let written = file
        .write_all(whole.as_bytes())
        .and_then(|()| fs::rename(&beside, path));
    if written.is_err() {
        let _ = fs::remove_file(&beside);
    }
    written
}

fn is_of_a_session(name: &str) -> bool {
    let json = name.ends_with(".json");
    if name.starts_with("state-session-") || name.starts_with("mode-session-") {
        return json;
    }
    let numbered =
        |(_, pid): (&str, &str)| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit());
    name.starts_with("tool-gate-session-")
        && (json || name.ends_with(".cache") || name.rsplit_once(".cache.").is_some_and(numbered))
}

/// A whole file.
#[derive(Debug, Clone)]
pub struct Contents(String);

impl Contents {
    /// The verdict that was written last.
    pub fn latest(&self) -> Entry {
        let end = self.0.find(&format!("\n{OPENING}"));
        Entry(self.0[..end.unwrap_or(self.0.len())].to_owned())
    }

    /// A file that is not there, or has nothing in it.
    pub fn none() -> Self {
        Self(String::new())
    }

    /// Whether `entry` was in it: the verdict of that key, written then.
    fn has(&self, entry: &Entry) -> bool {
        let is_it = |other: &Entry| {
            other.key() == entry.key() && other.text("updatedAt") == entry.text("updatedAt")
        };
        is_it(&self.latest()) || self.entries().iter().any(|(_, other)| is_it(other))
    }

    /// Every verdict that is kept, by its key.
    pub fn entries(&self) -> Vec<(String, Entry)> {
        let verdicts = self.verdicts().into_iter();
        verdicts
            .map(|(key, lines)| (key, Entry(lines.join("\n"))))
            .collect()
    }

    fn verdicts(&self) -> Vec<(String, Vec<String>)> {
        let mut all: Vec<(String, Vec<String>)> = vec![];
        let mut open = false;
        let lines = self.0.lines().skip_while(|line| !line.starts_with(OPENING));
        for line in lines.skip(1) {
            if open {
                if line.starts_with("    }") {
                    open = false;
                } else if let Some((_, lines)) = all.last_mut() {
                    lines.push(line.strip_suffix(',').unwrap_or(line).to_owned());
                }
            } else if let Some(key) = line
                .strip_prefix("    \"")
                .and_then(|rest| rest.strip_suffix("\": {"))
            {
                all.push((key.to_owned(), vec![]));
                open = true;
            } else if line.starts_with("  }") {
                break;
            }
        }
        all
    }

    fn latest_lines(&self) -> Option<Vec<String>> {
        let lines = self.0.lines().take_while(|line| !line.starts_with(OPENING));
        let lines: Vec<_> = lines
            .filter(|line| line.starts_with("  \""))
            .map(|line| line.strip_suffix(',').unwrap_or(line).to_owned())
            .collect();
        let is_verdict = lines.iter().any(|line| line.contains("\"status\""));
        is_verdict.then_some(lines)
    }
}

/// One verdict of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry(String);

impl Entry {
    /// What stands in quotes after a key: empty when the value has none.
    pub fn quoted(&self, key: &str) -> Option<&str> {
        let line = self.line(key)?;
        Some(line.split('"').nth(3).unwrap_or_default())
    }

    /// The value of a key, quotes and all.
    pub fn bare(&self, key: &str) -> Option<&str> {
        let value = self.line(key)?.split(": ").nth(1).unwrap_or_default();
        Some(value.trim_matches([' ', ',', '\r']))
    }

    fn line(&self, key: &str) -> Option<&str> {
        let key = format!("\"{key}\"");
        self.0.lines().find(|line| line.contains(&key))
    }

    pub fn number(&self, key: &str) -> Option<i64> {
        self.bare(key)?.parse().ok()
    }

    pub fn text(&self, key: &str) -> &str {
        self.quoted(key).unwrap_or_default()
    }

    fn key(&self) -> String {
        key(self.text("model"), self.is_auto(), self.text("accountFlag"))
    }

    pub fn is_auto(&self) -> bool {
        self.bare("autoModel") == Some("true")
    }

    /// A pause for want of spare capacity, and of no limit (H1).
    pub fn waits_for_spare(&self) -> bool {
        self.text("status") == "paused" && self.text(WAITS_FOR) == SPARE
    }

    /// Of work that runs only while there is some.
    pub fn is_for_spare(&self) -> bool {
        self.line(SPARE_FILE).is_some() || self.waits_for_spare()
    }

    /// The cap as it was given, without quotes.
    pub fn cap(&self) -> String {
        self.bare("cap").unwrap_or("safe").replace('"', "")
    }

    pub fn headroom(&self) -> Option<Points> {
        match self.bare("resumeHeadroom")? {
            text if text.contains("auto") => Some(Points::Auto),
            text => {
                let points = text.parse().ok().filter(|points| *points >= 0);
                points.map(Points::Fixed)
            }
        }
    }

    /// What decides whether it holds.
    /// The gate did not take what it was asked, such as an account nobody knows.
    pub fn was_refused(&self) -> bool {
        let note = not_gating(unread_word(Unread::Refused));
        self.recorded().status == Status::Unknown && self.text("note").starts_with(&note)
    }

    pub fn recorded(&self) -> Recorded {
        let cap = match self.cap().as_str() {
            "safe" => Cap::Safe,
            cap => cap.parse().map_or(Cap::Unreadable, Cap::At),
        };
        Recorded {
            status: match self.text("status") {
                "go" => Status::Go,
                "paused" => Status::Paused,
                _ => Status::Unknown,
            },
            written: moment(self.text("updatedAt")),
            go_until: moment(self.text("goUntil")),
            resets_in: self.number("resetsInSeconds").filter(|n| *n >= 0),
            model: self.text("model").to_owned(),
            auto_model: self.is_auto(),
            cap,
            margin: self.number("margin").unwrap_or(0),
            account_flag: self.text("accountFlag").to_owned(),
            login: self.text("login").to_owned(),
            follows_login: self.bare("followsLogin") != Some("false"),
            for_spare: self.waits_for_spare(),
        }
    }
}

/// Held by one process at a time, with the lock the Mac app's `pacer` takes. The
/// system lets go of it when the process ends, however that happens.
pub struct Lock {
    path: PathBuf,
    file: Option<File>,
    held: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locked {
    Mine,
    Anothers,
    /// There is nowhere to put it.
    Impossible,
}

impl Lock {
    pub fn acquire(&mut self) -> Locked {
        if self.held {
            return Locked::Mine;
        }
        if self.file.is_none() {
            self.file = open_lock(&self.path);
        }
        let Some(file) = &self.file else {
            return Locked::Impossible;
        };
        match file.try_lock() {
            Ok(()) => {
                self.held = true;
                Locked::Mine
            }
            Err(TryLockError::WouldBlock) => Locked::Anothers,
            Err(TryLockError::Error(_)) => Locked::Impossible,
        }
    }
}

fn open_lock(path: &Path) -> Option<File> {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let mut how = File::options();
    // For the person alone, as what is in it says where their limits stand. Not through a
    // link, which somebody else put there.
    how.create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600);
    open_plain(path, &mut how).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: UtcMs = UtcMs(1_772_366_400_000);

    fn at(seconds: i64) -> UtcMs {
        UtcMs(T.0 + seconds * 1000)
    }

    fn verdict(status: &'static str, model: &str) -> Verdict {
        Verdict {
            status,
            model: model.to_owned(),
            auto_model: false,
            cap: None,
            margin: 0,
            eta: 0,
            window: "5h".to_owned(),
            headroom: None,
            trip: None,
            resets_in: None,
            go_until: None,
            accounts: String::new(),
            account_flag: String::new(),
            login: String::new(),
            follows_login: false,
            switch: "none",
            new_session: false,
            from_before: false,
            note: String::new(),
            room_file: None,
            for_spare: None,
        }
    }

    /// A file of its own, in a folder that is removed when the test is done.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let folder =
                std::env::temp_dir().join(format!("pacer-file-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        fn file(&self) -> StateFile {
            StateFile {
                path: self.0.join("state.json"),
                of_session: false,
            }
        }

        fn text(&self) -> String {
            fs::read_to_string(self.0.join("state.json")).unwrap()
        }

        /// The status of the verdict written last, and of each one kept.
        fn statuses(&self) -> (String, Vec<(String, String)>) {
            let contents = self.file().read().unwrap();
            let status = |entry: &Entry| {
                let line = entry
                    .0
                    .lines()
                    .find(|line| line.contains("\"status\""))
                    .unwrap();
                line.split('"').nth(3).unwrap().to_owned()
            };
            let kept = contents.entries().into_iter();
            let kept = kept.map(|(key, entry)| (key, status(&entry)));
            (status(&contents.latest()), kept.collect())
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// What a command that began when `file` was as it is now, and judged at `judged`, writes.
    fn began(file: &StateFile) -> Contents {
        file.read().unwrap_or_else(Contents::none)
    }

    fn since(judged: UtcMs, began: &Contents) -> Option<Since<'_>> {
        Some(Since { judged, began })
    }

    /// A daemon that is slow to come to its write keeps one written after the moment it judged
    /// (the small program ran it again meanwhile), of its own model and as the one written last.
    /// The whole program replaces it, as ever.
    #[test]
    fn a_verdict_judged_before_the_one_on_file_was_written_does_not_replace_it() {
        let scratch = Scratch::new("late");
        let file = scratch.file();
        let statuses = || {
            let (latest, kept) = scratch.statuses();
            let kept = kept.into_iter().map(|(_, status)| status);
            (latest, kept.collect::<Vec<_>>())
        };
        let none = began(&file);
        assert!(file.write(&verdict("go", "opus"), at(10), None));
        // Began and judged at 0, written at 12: the one on file is of a later moment.
        let before = scratch.text();
        assert!(file.write(&verdict("paused", "opus"), at(12), since(at(0), &none)));
        assert_eq!(scratch.text(), before);
        assert_eq!(statuses(), ("go".to_owned(), vec!["go".to_owned()]));
        // Judged in the second it was written, or after it: it is replaced.
        assert!(file.write(&verdict("paused", "opus"), at(12), since(at(10), &none)));
        assert_eq!(statuses(), ("paused".to_owned(), vec!["paused".to_owned()]));
        // As the whole program writes.
        let then = began(&file);
        assert!(file.write(&verdict("go", "opus"), at(13), since(at(13), &then)));
        assert!(file.write(&verdict("paused", "opus"), at(14), None));
        assert_eq!(statuses().0, "paused");
    }

    /// The clock was set back since the one on file was written, which is dated ahead of now
    /// then: it was there when the command began, so it is no newer, and a pause takes the place
    /// of its go. One that is written after that, by the same clock, stays.
    #[test]
    fn a_clock_that_was_set_back_keeps_no_verdict_from_before() {
        let scratch = Scratch::new("back");
        let file = scratch.file();
        assert!(file.write(&verdict("go", "opus"), at(50), None));
        assert!(file.write(&verdict("go", "sonnet"), at(50), None));
        let then = began(&file);
        assert!(file.write(&verdict("paused", "opus"), at(21), since(at(20), &then)));
        assert!(file.write(&verdict("paused", "sonnet"), at(22), since(at(20), &then)));
        let (latest, kept) = scratch.statuses();
        assert_eq!(latest, "paused");
        assert!(
            kept.iter().all(|(_, status)| status == "paused"),
            "{kept:?}"
        );
        // Began with the others, and judged before they were written.
        assert!(file.write(&verdict("go", "opus"), at(23), since(at(20), &then)));
        assert_eq!(scratch.statuses().0, "paused");
        // The one written last was in no list of an older Pacer's file.
        fs::write(
            scratch.0.join("state.json"),
            format!(
                "{{\n  \"status\": \"go\",\n  \"model\": \"opus\",\n  \"updatedAt\": \"{}\"\n}}\n",
                stamp(at(50))
            ),
        )
        .unwrap();
        let then = began(&file);
        assert!(file.write(&verdict("paused", "opus"), at(21), since(at(20), &then)));
        let (latest, kept) = scratch.statuses();
        assert_eq!(latest, "paused");
        assert!(
            kept.iter().all(|(_, status)| status == "paused"),
            "{kept:?}"
        );
    }

    /// One dated further ahead than status reads is no later moment: it is replaced.
    #[test]
    fn a_verdict_dated_ahead_of_what_status_reads_is_replaced() {
        let scratch = Scratch::new("ahead");
        let file = scratch.file();
        let none = began(&file);
        assert!(file.write(&verdict("go", "opus"), at(100), None));
        assert!(file.write(&verdict("paused", "opus"), at(39), since(at(30), &none)));
        assert_eq!(scratch.statuses().0, "paused");
        // Within the minute that clocks may differ by, it stays.
        assert!(file.write(&verdict("go", "opus"), at(100), None));
        assert!(file.write(&verdict("paused", "opus"), at(40), since(at(30), &none)));
        assert_eq!(scratch.statuses().0, "go");
    }

    /// An `unknown` is no word on the limits: a go or a pause that was judged before it was
    /// written takes its place, and it does not take the place of one written since it began.
    #[test]
    fn an_unknown_does_not_stand_in_the_way_of_a_verdict() {
        let scratch = Scratch::new("unknown");
        let file = scratch.file();
        let none = began(&file);
        assert!(file.write(&verdict("unknown", "opus"), at(10), None));
        assert!(file.write(&verdict("paused", "opus"), at(12), since(at(5), &none)));
        assert_eq!(scratch.statuses().0, "paused");
        assert!(file.write(&verdict("unknown", "opus"), at(14), since(at(5), &none)));
        assert_eq!(scratch.statuses().0, "paused");
    }

    /// Of another model, the one written last stays in front, and the late one of its own model
    /// goes in beside it.
    #[test]
    fn a_late_verdict_of_another_model_goes_beside_the_one_written_last() {
        let scratch = Scratch::new("beside");
        let file = scratch.file();
        let none = began(&file);
        assert!(file.write(&verdict("go", "sonnet"), at(10), None));
        assert!(file.write(&verdict("paused", "opus"), at(12), since(at(0), &none)));
        let (latest, kept) = scratch.statuses();
        assert_eq!(latest, "go");
        let statuses: Vec<_> = kept.into_iter().map(|(_, status)| status).collect();
        assert_eq!(statuses, ["go", "paused"]);
        assert!(
            scratch.text().starts_with("{\n  \"status\": \"go\""),
            "{}",
            scratch.text()
        );
    }

    /// A model is any words: what a shell does something with inside double quotes is not
    /// written, so that a file named for a verdict that a shell reads runs nothing.
    #[test]
    fn what_a_shell_would_run_is_not_written() {
        let scratch = Scratch::new("shell");
        let file = scratch.file();
        assert!(file.write(&verdict("go", "$(touch pwned)`id`\"x\\"), T, None));
        let text = scratch.text();
        assert!(!text.contains(['$', '`']), "{text}");
        assert!(text.contains("\"model\": \"(touch pwned)idx\""), "{text}");
    }

    #[test]
    fn a_file_of_the_pace_folder_is_one_by_a_plain_name_in_it() {
        let pace = Path::new("/home/sam/.claude/pace");
        let is = |path: &str| is_in(Path::new(path), pace);
        assert!(is("/home/sam/.claude/pace/state.json"));
        assert!(is(
            "/home/sam/.claude/pace//state-session-0a1b-claude-opus-4-5.json"
        ));
        assert!(is("/home/sam/.claude/pace/./state-night.json"));
        assert!(is("/home/sam//.claude/pace/state.json"));
        for not in [
            "",
            "state.json",
            "/home/sam/.claude/pace",
            "/home/sam/.claude/pace/",
            "/home/sam/.claude/pace/.json",
            "/home/sam/.claude/pace/.state.json",
            "/home/sam/.claude/pace/state..json",
            "/home/sam/.claude/pace/state.sh",
            "/home/sam/.claude/pace/st ate.json",
            "/home/sam/.claude/pace/state$.json",
            "/home/sam/.claude/pace/sub/state.json",
            "/home/sam/.claude/pace/../pace/state.json",
            "/home/sam/.claude/pace/../../.bashrc.json",
            "/home/other/.claude/pace/state.json",
            "/home/sam/.claude/pace.json",
            // Other files of the pace folder, which no gate writes a verdict in.
            "/home/sam/.claude/pace/rotation.json",
            "/home/sam/.claude/pace/mode-session-0a1b2c3d.json",
            "/home/sam/.claude/pace/state.json.json",
            "/home/sam/.claude/pace/state-night.json.lock",
            "/home/sam/.claude/pace/resume-night.json",
            "/home/sam/.claude/pace/a.json",
        ] {
            assert!(!is(not), "{not}");
        }
        let named = |letters| format!("{}/state-{}.json", pace.display(), "a".repeat(letters));
        assert!(is(&named(244)));
        assert!(!is(&named(245)));
    }
}
