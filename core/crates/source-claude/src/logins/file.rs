//! A login of Claude Code's, in a file or of the same form: the token it asks with, until
//! when that is good, and the plan it is for.
//!
//! Read, and never anything else. Whoever refreshes a login makes the copy that Claude
//! Code has worthless, and signs a person out in the middle of their work.
//!
//! The token is in a [`Secret`] and in no other type, so it cannot be printed, compared
//! into an error or stored. What else is read here may be shown.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use pacer_domain::UtcMs;
use pacer_ports::Secret;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::plan::Plan;
use crate::transcript::loose::{Object, Text};

/// Where Claude Code keeps its login on Linux, in its folder. On a Mac it does so only where
/// it cannot use the keychain.
pub const FILE: &str = ".credentials.json";
/// The same when Claude Code was told to encrypt it.
pub const SEALED: &str = ".credentials.json.sealed";

/// More than this is no login. One is below 10 KB, with those of a few MCP servers.
const LONGEST: u64 = 1 << 20;
/// Today's tokens have about a hundred characters.
const LONGEST_TOKEN: usize = 4096;

/// What a token needs to be good for, for the question about limits. A token made for
/// nothing but requests, as with `claude setup-token`, is refused, and always will be.
const PROFILE: &str = "user:profile";

pub struct Login {
    pub token: Secret,
    pub mark: Mark,
    pub until: Option<UtcMs>,
    pub may_ask: bool,
    pub plan: Plan,
    /// When the file was written, or the item in a keychain.
    pub since: UtcMs,
}

/// What tells a login from another, and is no secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    /// Names the token where it must not be written.
    pub id: String,
    /// Until when Claude Code can renew it, which is as long as the sign-in lasts: a renewal
    /// changes the token and not this. Not every version writes it down.
    pub ends: Option<UtcMs>,
    /// Names the plan and what the token is good for.
    pub kind: String,
}

impl Mark {
    /// Whether the two are of one sign-in: the same token, or one renewed. Where nothing
    /// says when it ends, nothing says that.
    pub fn is(&self, other: &Self) -> bool {
        let renewed = self.ends.is_some() && self.ends == other.ends && self.kind == other.kind;
        self.id == other.id || renewed
    }
}

/// Why there is no login to be had from where one can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoLogin {
    Missing,
    /// Claude Code encrypts it, with a key that is not ours to take.
    Sealed,
    /// A folder, or something else that is no file.
    NoFile,
    /// The system does not let this program read it.
    NotAllowed,
    /// It is there, and no login is in it: other logins, such as those of MCP servers,
    /// are in the same file.
    SignedOut,
    /// Being written just now, or in a form that this version does not know.
    Unreadable,
    /// In a keychain that is locked, and nobody can be asked to open it.
    Locked,
    /// Somebody said no to the keychain's question. It is not asked again.
    Refused,
    /// The keychain took too long, as it does where the computer is busy or a dialog waits
    /// for somebody. It is asked again soon.
    Slow,
    /// It did so again, and is asked when there is another login in it.
    StillSlow,
    /// It said something else. It is asked again as if it was slow.
    Failed,
}

impl NoLogin {
    /// Whether there can be a login that the keychain does not tell of.
    pub fn is_closed(self) -> bool {
        matches!(
            self,
            Self::Locked | Self::Refused | Self::Slow | Self::StillSlow | Self::Failed
        )
    }
}

/// The whole file. No `Debug`, as it has the token.
#[derive(Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
struct Content<'a> {
    #[serde(rename = "claudeAiOauth")]
    login: Object<Written<'a>>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", bound(deserialize = "'de: 'a"))]
struct Written<'a> {
    access_token: Text<'a>,
    expires_at: Value,
    refresh_token_expires_at: Value,
    scopes: Value,
    subscription_type: Text<'a>,
    rate_limit_tier: Text<'a>,
}

pub fn read(path: &Path) -> Result<Login, NoLogin> {
    let (text, since) = content(path)?;
    parse(&text, since)
}

/// When the login in a folder came there, if that can be later than when it was written: one
/// that was copied, moved or linked there keeps its date. Also when the folder is a link, and
/// that is another one now.
pub fn placed(folder: &Path) -> Option<UtcMs> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        let file = folder.join(FILE);
        let link = |path: &Path| fs::symlink_metadata(path).ok().filter(|it| it.is_symlink());
        let all = [fs::metadata(&file).ok(), link(&file), link(folder)];
        let all = all.into_iter().flatten();
        let dates = all.map(|it| it.ctime() * 1000 + it.ctime_nsec() / 1_000_000);
        dates.max().map(UtcMs)
    }
    #[cfg(not(unix))]
    {
        let _ = folder;
        None
    }
}

/// The login in Claude Code's folder.
pub fn of_folder(folder: &Path) -> Result<Login, NoLogin> {
    let login = read(&folder.join(FILE));
    match login {
        Err(NoLogin::Missing | NoLogin::SignedOut) if folder.join(SEALED).exists() => {
            Err(NoLogin::Sealed)
        }
        login => login,
    }
}

/// What is in a file, and since when. First whether it is one: to open a pipe waits for
/// somebody to write into it.
pub fn content(path: &Path) -> Result<(Vec<u8>, UtcMs), NoLogin> {
    let why = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => NoLogin::Missing,
        _ => NoLogin::NotAllowed,
    };
    let about = fs::metadata(path).map_err(why)?;
    if !about.is_file() {
        return Err(NoLogin::NoFile);
    }
    let file = File::open(path).map_err(why)?;
    let since = about.modified().map_or(UtcMs(0), moment);
    let mut text = Vec::new();
    let read = file.take(LONGEST + 1).read_to_end(&mut text);
    read.map_err(|_| NoLogin::NotAllowed)?;
    if text.len() as u64 > LONGEST {
        return Err(NoLogin::Unreadable);
    }
    Ok((text, since))
}

pub fn parse(text: &[u8], since: UtcMs) -> Result<Login, NoLogin> {
    // Never why it cannot be read: serde quotes what it found.
    let content: Content = serde_json::from_slice(text).map_err(|_| NoLogin::Unreadable)?;
    let login = content.login.0.get().ok_or(NoLogin::SignedOut)?;
    let token = login.access_token.get().ok_or(NoLogin::SignedOut)?;
    // It goes into a header, where nothing else can be.
    if token.len() > LONGEST_TOKEN || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(NoLogin::Unreadable);
    }
    let mut scopes = scopes(&login.scopes);
    scopes.sort_unstable();
    let plan = [&login.subscription_type, &login.rate_limit_tier];
    let plan = plan.map(|text| text.get().unwrap_or_default());
    Ok(Login {
        mark: Mark {
            id: hash_of(token),
            ends: expiry(&login.refresh_token_expires_at),
            kind: hash_of(&[&plan[..], &scopes].concat().join("\n")),
        },
        token: Secret::new(token.to_owned()),
        until: expiry(&login.expires_at),
        // One that does not say what it is good for is asked with, to find out.
        may_ask: scopes.is_empty() || scopes.contains(&PROFILE),
        plan: Plan {
            subscription: login.subscription_type.owned(),
            tier: login.rate_limit_tier.owned(),
        },
        since,
    })
}

/// Enough of a hash to tell a person's tokens apart, and of no use to find one.
pub fn hash_of(token: &str) -> String {
    let hash = Sha256::digest(token.as_bytes());
    hash.iter()
        .take(6)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn scopes(value: &Value) -> Vec<&str> {
    match value {
        Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
        Value::String(list) => {
            let list = list.split([' ', ',']);
            list.filter(|scope| !scope.is_empty()).collect()
        }
        _ => vec![],
    }
}

/// In milliseconds, as a number or as a text with one.
fn expiry(value: &Value) -> Option<UtcMs> {
    let number = match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }?;
    let is_one = (1.0..1e15).contains(&number);
    is_one.then_some(UtcMs(number as i64))
}

pub fn moment(time: SystemTime) -> UtcMs {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    UtcMs(i64::try_from(since.as_millis()).unwrap_or(0))
}

#[cfg(test)]
pub mod tests;
