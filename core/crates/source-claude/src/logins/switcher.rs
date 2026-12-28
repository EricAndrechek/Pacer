//! What the account switcher [claude-swap](https://github.com/realiti4/claude-swap)
//! (`cswap`) leaves on disk: which accounts there are, the logins of those that are not in
//! use, when it switched, and what it heard itself of their limits.
//!
//! It keeps several logins of one person and puts one of them where Claude Code looks for
//! its own. All of it is in one folder, whose form is described in its source (`paths.py`,
//! `credentials.py`, `usage_store.py`, `tokens.py`). On Linux a login is a file with the
//! same text as Claude Code's, in base64. On a Mac it is in the keychain, which is not read
//! here. Nothing here is ever written: it is another program's.
//!
//! It asks the same server with the same tokens, so its questions count like ours, and its
//! answers are worth as much ([`Shared`]).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use pacer_domain::{AccountId, Switcher, UtcMs, Zone};
use serde::Deserialize;

use super::file::{self, Login, NoLogin};
use super::schedule::Other;
use crate::readings::REALM;
use crate::transcript::loose::{Amount, Count, List, Object, Text};
use crate::transcript::time;

const ROSTER: &str = "sequence.json";
const USAGE: &str = "cache/usage.json";
const LOG: &str = "claude-swap.log";
/// The folder with the logins that are not in use.
const PARKED: &str = "credentials";
/// The folder with the config folders that it gave sessions.
const SESSIONS: &str = "sessions";

/// Of its log, which goes back for weeks.
const LOG_END: usize = 128 * 1024;

/// What is read of its usage file. Another number is another form.
const FORM: u64 = 2;

/// All there is to know from it at one moment.
#[derive(Default)]
pub struct Seen {
    pub accounts: Vec<Account>,
    /// The number of the one in use.
    pub active: Option<u64>,
    /// Oldest first.
    pub switches: Vec<Switch>,
}

pub struct Account {
    pub number: u64,
    pub account: Option<AccountId>,
    /// What the organization is called.
    pub name: Option<String>,
    pub login: Result<Login, NoLogin>,
    pub shared: Option<Shared>,
}

/// What it heard of an account's limits, and when it asks again.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shared {
    pub other: Other,
    pub windows: Vec<Told>,
}

/// One limit, in its words: `five_hour`, or a model's name for the week of one.
#[derive(Debug, Clone, PartialEq)]
pub struct Told {
    pub name: String,
    pub is_model: bool,
    pub percent: f64,
    pub resets: Option<UtcMs>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switch {
    pub at: UtcMs,
    pub to: u64,
    /// Whether the login that was there until then was the one of its account before.
    pub is_from_its: bool,
    /// How its line begins: the time, as a clock on the wall showed it.
    pub line: String,
}

/// Where its folder can be: on Linux, and on others.
pub fn folders(home: &Path, xdg_data_home: Option<&OsString>) -> [PathBuf; 2] {
    let given = xdg_data_home.map(PathBuf::from);
    let data = given.filter(|folder| folder.is_absolute());
    let data = data.unwrap_or_else(|| home.join(".local/share"));
    [data.join("claude-swap"), home.join(".claude-swap-backup")]
}

/// What says something, to notice when it changes. A login in the folder is replaced when
/// it is renewed, which changes the folder.
pub fn files(folder: &Path) -> [PathBuf; 4] {
    [ROSTER, USAGE, LOG, PARKED].map(|name| folder.join(name))
}

/// What its commands write that change a login: `cswap login`, `add` and `switch` write the
/// list of accounts again, and on Linux the folder of logins. Not what it writes as it asks for
/// limits by itself.
pub fn written_by_commands(folder: &Path) -> [PathBuf; 2] {
    [ROSTER, PARKED].map(|name| folder.join(name))
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", bound(deserialize = "'de: 'a"))]
struct Roster<'a> {
    active_account_number: Count,
    accounts: BTreeMap<String, Object<Member<'a>>>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", bound(deserialize = "'de: 'a"))]
struct Member<'a> {
    email: Text<'a>,
    organization_uuid: Text<'a>,
    organization_name: Text<'a>,
    alias: Text<'a>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", bound(deserialize = "'de: 'a"))]
struct Cache<'a> {
    schema_version: Count,
    accounts: BTreeMap<String, Object<Row<'a>>>,
}

/// Times are seconds since 1970, with a fraction.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", bound(deserialize = "'de: 'a"))]
struct Row<'a> {
    organization_uuid: Text<'a>,
    fetched_at: Amount,
    last_attempt_at: Amount,
    next_poll_at: Amount,
    last_good: Object<Good<'a>>,
}

#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
struct Good<'a> {
    scoped: List<Level<'a>>,
    #[serde(flatten)]
    windows: BTreeMap<String, Object<Level<'a>>>,
}

#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
struct Level<'a> {
    name: Text<'a>,
    pct: Amount,
    resets_at: Text<'a>,
}

/// `None` where it was never used. What cannot be read of it is left out: the rest is
/// still right.
pub fn read(folder: &Path, zone: &Zone) -> Option<Seen> {
    let (text, _) = file::content(&folder.join(ROSTER)).ok()?;
    let roster: Roster = serde_json::from_slice(&text).ok()?;
    let usage = file::content(&folder.join(USAGE)).ok();
    let usage = usage.as_ref();
    let usage: Cache = usage
        .and_then(|(text, _)| serde_json::from_slice(text).ok())
        .unwrap_or_default();
    let is_known = usage.schema_version.get() == Some(FORM);
    let numbered = roster.accounts.iter().filter_map(|(number, member)| {
        let digits: u64 = number.parse().ok()?;
        Some((digits, number, member.0.get()?))
    });
    let mut accounts: Vec<_> = numbered
        .map(|(digits, number, member)| {
            let organization = member.organization_uuid.get();
            let row = usage.accounts.get(number).filter(|_| is_known);
            let row = row.and_then(|row| row.0.get());
            // Its own rule: a number can be another account's now.
            let row = row.filter(|row| row.organization_uuid.get() == organization);
            Account {
                number: digits,
                account: organization.and_then(account),
                name: member.organization_name.owned(),
                login: parked(folder, number, member.email.get()),
                shared: row.map(Row::shared),
            }
        })
        .collect();
    accounts.sort_by_key(|account| account.number);
    Some(Seen {
        accounts,
        active: roster.active_account_number.get(),
        switches: switches(&folder.join(LOG), zone),
    })
}

/// What it says of the accounts of this computer, for whoever lists them. The first of the two
/// folders that has a list of them counts, as for [`read`].
pub fn now(home: &Path, xdg_data_home: Option<&OsString>) -> Switcher {
    let folders = folders(home, xdg_data_home);
    Switcher {
        numbers: folders
            .iter()
            .find_map(|it| numbers(it))
            .unwrap_or_default(),
        has_sessions_apart: folders.iter().any(|it| has_sessions_apart(it)),
    }
}

fn numbers(folder: &Path) -> Option<BTreeMap<AccountId, u64>> {
    let (text, _) = file::content(&folder.join(ROSTER)).ok()?;
    let roster: Roster = serde_json::from_slice(&text).ok()?;
    let mut numbers = BTreeMap::new();
    for (number, member) in &roster.accounts {
        let organization = member.0.get().and_then(|it| it.organization_uuid.get());
        let its = organization.and_then(account).zip(number.parse().ok());
        // An account can be there with two logins.
        if let Some((account, number)) = its {
            let first: &mut u64 = numbers.entry(account).or_insert(number);
            *first = number.min(*first);
        }
    }
    Some(numbers)
}

/// `cswap run 2` gives a session a config folder of its own, with that account's login in it,
/// beside what the others do. One in which nothing was ever done has no transcripts.
fn has_sessions_apart(folder: &Path) -> bool {
    let sessions = std::fs::read_dir(folder.join(SESSIONS));
    let mut sessions = sessions.into_iter().flatten().flatten();
    sessions.any(|session| {
        let is_hidden = session.file_name().as_encoded_bytes().starts_with(b".");
        !is_hidden && session.path().join("projects").is_dir()
    })
}

/// What `cswap alias` named its accounts, each by its organization. It is no name for an account
/// here: it is what the Mac app took for one where nobody had typed any.
pub fn aliases(folder: &Path) -> Vec<(String, String)> {
    let Ok((text, _)) = file::content(&folder.join(ROSTER)) else {
        return vec![];
    };
    let roster: Roster = serde_json::from_slice(&text).unwrap_or_default();
    let members = roster.accounts.values().filter_map(|member| {
        let member = member.0.get()?;
        Some((member.organization_uuid.owned()?, member.alias.owned()?))
    });
    members.collect()
}

/// The id of an organization, as the server writes it into each answer.
pub fn account(organization: &str) -> Option<AccountId> {
    let is_one = organization.len() <= 100 && organization.bytes().all(|b| b.is_ascii_graphic());
    (is_one && !organization.is_empty()).then(|| AccountId::in_realm(REALM, organization))
}

fn parked(folder: &Path, number: &str, email: Option<&str>) -> Result<Login, NoLogin> {
    // It names a file, which is in that folder and nowhere else.
    let email = email.filter(|email| !email.contains(['/', '\\', '\0']));
    let name = format!(".creds-{number}-{}.enc", email.ok_or(NoLogin::Missing)?);
    let (text, since) = file::content(&folder.join(PARKED).join(name))?;
    file::parse(&from_base64(&text).ok_or(NoLogin::Unreadable)?, since)
}

impl Row<'_> {
    fn shared(&self) -> Shared {
        let Some(good) = self.last_good.0.get() else {
            return Shared {
                other: self.other(),
                windows: vec![],
            };
        };
        let account_wide = good.windows.iter().filter_map(|(name, level)| {
            let level = level.0.get()?;
            level.told(name, false)
        });
        let scoped = good.scoped.0.get().into_iter().flatten();
        let scoped = scoped.filter_map(|level| {
            let level = level.0.get()?;
            level.told(level.name.get()?, true)
        });
        Shared {
            other: self.other(),
            windows: account_wide.chain(scoped).collect(),
        }
    }

    fn other(&self) -> Other {
        let answered = moment(self.fetched_at);
        Other {
            asked: moment(self.last_attempt_at).max(answered),
            answered,
            next: moment(self.next_poll_at),
        }
    }
}

impl Level<'_> {
    fn told(&self, name: &str, is_model: bool) -> Option<Told> {
        let percent = self.pct.0.filter(|pct| pct.is_finite() && *pct >= 0.0)?;
        Some(Told {
            name: name.to_owned(),
            is_model,
            percent,
            resets: self.resets_at.get().and_then(time::parse),
        })
    }
}

/// What `cswap list --json` says of when each of its logins ends, by its number, those that
/// it parked included: on a Mac only it can read them, in its items in the keychain. Nothing
/// else of what it prints is read, as its rows name people and their organizations too. A row
/// that cannot be read is left out, and so is all of it where it is not JSON of this form.
pub fn listed_ends(text: &str) -> Vec<(u64, UtcMs)> {
    let listed: Listed = serde_json::from_str(text).unwrap_or_default();
    let rows = listed.accounts.0.given().unwrap_or_default();
    let rows = rows.into_iter().filter_map(|row| row.0.given());
    let ends =
        rows.filter_map(|row| Some((row.number.get()?, time::parse(row.login_expires_at.get()?)?)));
    ends.collect()
}

#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
struct Listed<'a> {
    accounts: List<Listing<'a>>,
}

/// Only these of a row: serde leaves the others where they are, in the text.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", bound(deserialize = "'de: 'a"))]
struct Listing<'a> {
    number: Count,
    login_expires_at: Text<'a>,
}

fn moment(seconds: Amount) -> Option<UtcMs> {
    let seconds = seconds.0.filter(|at| (1.0..1e12).contains(at))?;
    Some(UtcMs((seconds * 1000.0) as i64))
}

/// When it put a login there, from its log:
/// `2026-11-24 09:15:02,123 - INFO - Switched from account 1 to 2`, or `Activated account 2 (…)`
/// where it did not keep the one before: nobody was signed in, it was told to do it all the same,
/// or somebody signed in anew to the one in use.
fn switches(log: &Path, zone: &Zone) -> Vec<Switch> {
    let Ok((text, _)) = file::content(log) else {
        return vec![];
    };
    let end = &text[text.len().saturating_sub(LOG_END)..];
    let lines = String::from_utf8_lossy(end);
    let lines = lines.lines().filter_map(|line| switch(line, zone));
    lines.collect()
}

fn switch(line: &str, zone: &Zone) -> Option<Switch> {
    let from = line.split_once("Switched from account ");
    let to = match from {
        Some((_, numbers)) => numbers.split_once(" to ")?.1,
        None => line.split_once(" - Activated account ")?.1,
    };
    let digits = to.find(|c: char| !c.is_ascii_digit()).unwrap_or(to.len());
    let part = line
        .get(20..23)
        .filter(|part| part.bytes().all(|it| it.is_ascii_digit()));
    let part = part.unwrap_or("0");
    let local = format!("{}T{}.{part}Z", line.get(..10)?, line.get(11..19)?);
    Some(Switch {
        at: utc(time::parse(&local)?, zone),
        to: to[..digits].parse().ok()?,
        is_from_its: from.is_some(),
        line: line.get(..23).unwrap_or(line).to_owned(),
    })
}

/// What a clock on the wall showed, as if it were UTC, to UTC. Of an hour that comes twice
/// the first is taken.
fn utc(wall: UtcMs, zone: &Zone) -> UtcMs {
    const MINUTE: i64 = 60_000;
    let shown = |at: i64| {
        let at = UtcMs(at);
        (zone.day_of(at).0 * 24 * 60 + zone.minute_of_day(at)) * MINUTE + at.0.rem_euclid(MINUTE)
    };
    // No zone is further from UTC. The offset that fits is one from around then.
    let around = [wall.0 - 14 * 60 * MINUTE, wall.0, wall.0 + 14 * 60 * MINUTE];
    let candidates = around.map(|at| wall.0 - (shown(at) - at));
    let fits = candidates.into_iter().filter(|at| shown(*at) == wall.0);
    UtcMs(fits.min().unwrap_or(candidates[1]))
}

pub(super) fn from_base64(text: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut held) = (0_u32, 0);
    for byte in text.trim_ascii().iter().filter(|byte| **byte != b'\n') {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        held += 6;
        if held >= 8 {
            held -= 8;
            bytes.push((bits >> held & 0xff) as u8);
        }
    }
    Some(bytes)
}

#[cfg(test)]
pub mod tests;
