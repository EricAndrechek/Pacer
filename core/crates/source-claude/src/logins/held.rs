//! The tokens that Pacer keeps a copy of itself (`core/docs/online.md`, "The tokens Pacer
//! keeps"): Claude Desktop's, those that somebody added by hand, and those of Claude Code and
//! claude-swap, which stay good for a while after another one takes their place. Each is one
//! turn more for its account. None of them says whose work is whose: that is told by the
//! logins that sessions use, and by nothing kept here.
//!
//! In a [`Vault`] and nowhere else, all in one text, and in memory in a [`Secret`]. Never
//! renewed or changed: whoever renews a token signs out the program that has it.

use std::io;
use std::sync::Arc;

use pacer_domain::UtcMs;
use pacer_ports::{PlatformError, Secret, Vault};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use zeroize::Zeroize;

use super::file::{Login, Mark, hash_of};
use super::files::{Found, Name};
use super::kept::Kept;
use super::plan::Plan;
use super::schedule::Lane;

mod earlier;

/// After this long a vault that could not be opened is tried again. It never asks anybody.
const AGAIN: i64 = 10 * 60 * 1000;

/// Where a token came from. Written down as its [`Source::word`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    /// Claude Code's file.
    ClaudeCode,
    /// Claude Code's item in a Mac's keychain.
    Keychain,
    ClaudeSwap,
    Desktop,
    /// Somebody added it by hand (`pacer tokens add`).
    Added,
    /// The Mac app kept it before 0.10 and did not say where from: Claude Code's item in the
    /// keychain, perhaps, or Claude Desktop's. Asked with only while the keychain's may be
    /// read (`online.keychain`): where nobody knows, privacy wins.
    Imported,
    /// A later version keeps it, from a place that this one does not know of. Never asked
    /// with, and written again as it was, so that going back to this version and on again
    /// loses nothing.
    #[serde(skip)]
    Unknown,
}

impl Source {
    pub fn word(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Keychain => "keychain",
            Self::ClaudeSwap => "claude-swap",
            Self::Desktop => "desktop",
            Self::Added => "added",
            Self::Imported => "imported",
            Self::Unknown => "unknown",
        }
    }

    /// For the log, after "the".
    pub fn describe(self) -> &'static str {
        match self {
            Self::ClaudeCode | Self::Keychain => "earlier login of Claude Code's that Pacer keeps",
            Self::ClaudeSwap => "earlier login of claude-swap's that Pacer keeps",
            Self::Desktop => "login of Claude Desktop's that Pacer keeps",
            Self::Added => "token that was added by hand",
            Self::Imported => "login that the Mac app kept, which Pacer keeps",
            Self::Unknown => "token that a later version of Pacer keeps",
        }
    }
}

/// A token that Pacer keeps. No `Debug`, as it has the token.
pub struct Held {
    pub login: Arc<Login>,
    pub source: Source,
    pub added: UtcMs,
    /// Of Claude Desktop's: its install, by a piece of the hash of its folder.
    pub install: Option<String>,
    /// What a later version wrote of it beside what this one knows.
    more: Rest,
}

/// One that a later version keeps, of a kind that this one does not know: as it was written.
/// Never asked with.
pub struct Unknown {
    id: String,
    entry: Value,
}

impl Unknown {
    /// One whose token says which it is. Anything else that this version cannot read is no
    /// token of anybody's.
    fn of(mut entry: Value) -> Option<Self> {
        let token = entry.get("token").and_then(Value::as_str);
        let id = token.filter(|token| !token.is_empty()).map(hash_of);
        let Some(id) = id else {
            wipe(&mut entry);
            return None;
        };
        Some(Self { id, entry })
    }

    pub fn id(&self) -> &str {
        &self.id
    }
}

impl Drop for Unknown {
    fn drop(&mut self) {
        wipe(&mut self.entry);
    }
}

/// What this version does not know of what a later one wrote, as it was. Wiped from memory as
/// it goes: it can have a token in it.
#[derive(Default, Deserialize)]
#[serde(transparent)]
struct Rest(Map<String, Value>);

impl Drop for Rest {
    fn drop(&mut self) {
        self.0.values_mut().for_each(wipe);
    }
}

/// Overwrites every text in `value` but the names of its fields, which are a format's.
pub fn wipe(value: &mut Value) {
    match value {
        Value::String(text) => text.zeroize(),
        Value::Array(all) => all.iter_mut().for_each(wipe),
        Value::Object(all) => all.values_mut().for_each(wipe),
        _ => {}
    }
}

/// How one is read, the token as it is. No `Debug`, and never in an error: serde quotes what
/// it did not expect.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    token: String,
    source: Source,
    added: UtcMs,
    #[serde(default)]
    until: Option<UtcMs>,
    #[serde(default)]
    ends: Option<UtcMs>,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    subscription: Option<String>,
    #[serde(default)]
    tier: Option<String>,
    #[serde(default)]
    install: Option<String>,
    #[serde(flatten)]
    more: Rest,
}

/// And how it is written: of what is held, so that the token is not copied for it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Writing<'a> {
    token: &'a str,
    source: &'static str,
    added: UtcMs,
    #[serde(skip_serializing_if = "Option::is_none")]
    until: Option<UtcMs>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ends: Option<UtcMs>,
    kind: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    subscription: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tier: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    install: Option<&'a str>,
    #[serde(flatten)]
    more: &'a Map<String, Value>,
}

/// One entry of the vault, as it is read.
enum Read {
    Known(Held),
    Unknown(Unknown),
}

impl Read {
    /// One of a place that this version knows is read, or left out where it is no token. Any
    /// other is kept as it is.
    fn of(mut entry: Value) -> Option<Self> {
        let source = entry.get("source").map(Source::deserialize);
        if !source.is_some_and(|source| source.is_ok()) {
            return Unknown::of(entry).map(Self::Unknown);
        }
        let held = Held::read(&entry);
        wipe(&mut entry);
        held.map(Self::Known)
    }
}

/// And as it is written. Those of a later version first: that version keeps the first of
/// two with one token, and its own says more.
#[derive(Serialize)]
#[serde(untagged)]
enum Out<'a> {
    Known(Writing<'a>),
    Unknown(&'a Value),
}

#[derive(Serialize)]
struct Written<'a> {
    tokens: Vec<Out<'a>>,
    #[serde(flatten)]
    more: &'a Map<String, Value>,
}

enum State {
    NotYet,
    Open,
    /// It could not be opened, and is tried again then. Meanwhile what is held is kept in
    /// memory and not written: it would take the place of what is there.
    Shut(UtcMs),
}

/// Which of the places that somebody may switch off may be read now.
#[derive(Debug, Clone, Copy, Default)]
pub struct Allowed {
    pub desktop: bool,
    pub keychain: bool,
}

pub struct Holding {
    pub held: Vec<Held>,
    /// Of a kind that a later version knows.
    pub unknown: Vec<Unknown>,
    /// What a later version wrote beside them.
    more: Rest,
    state: State,
    is_changed: bool,
}

impl Default for Holding {
    fn default() -> Self {
        Self {
            held: vec![],
            unknown: vec![],
            more: Rest::default(),
            state: State::NotYet,
            is_changed: false,
        }
    }
}

/// A copy of what `login` has, for another place.
pub fn copy(login: &Login) -> Login {
    Login {
        token: Secret::new(login.token.expose().to_owned()),
        mark: login.mark.clone(),
        until: login.until,
        may_ask: login.may_ask,
        plan: login.plan.clone(),
        since: login.since,
    }
}

impl Held {
    fn read(entry: &Value) -> Option<Self> {
        let stored = Stored::deserialize(entry).ok()?;
        let token = Secret::new(stored.token);
        let text = token.expose();
        let id = hash_of(text);
        let is_one = !text.is_empty()
            && text.len() <= 4096
            && text.bytes().all(|byte| byte.is_ascii_graphic());
        is_one.then(|| Self {
            login: Arc::new(Login {
                token,
                mark: Mark {
                    id,
                    ends: stored.ends,
                    kind: stored.kind,
                },
                until: stored.until,
                may_ask: true,
                plan: Plan {
                    subscription: stored.subscription,
                    tier: stored.tier,
                },
                since: stored.added,
            }),
            source: stored.source,
            added: stored.added,
            install: stored.install,
            more: stored.more,
        })
    }

    fn writing(&self) -> Writing<'_> {
        let login = &self.login;
        Writing {
            token: login.token.expose(),
            source: self.source.word(),
            added: self.added,
            until: login.until,
            ends: login.mark.ends,
            kind: &login.mark.kind,
            subscription: login.plan.subscription.as_deref(),
            tier: login.plan.tier.as_deref(),
            install: self.install.as_deref(),
            more: &self.more.0,
        }
    }

    pub fn id(&self) -> &str {
        &self.login.mark.id
    }

    /// Whether it may be asked with now, as far as Pacer knows.
    pub fn is_usable(&self, kept: &Kept, now: UtcMs) -> bool {
        let token = kept.tokens.get(self.id());
        let is_over = token.is_some_and(|token| token.is_over || token.is_left);
        self.login.may_ask && !is_over && self.login.until.is_none_or(|until| until > now)
    }
}

impl Holding {
    /// Opens `vault` the first time, and again after a while where that failed. What there
    /// is to say of it, if anything.
    pub fn open(&mut self, vault: &dyn Vault, now: UtcMs) -> Option<String> {
        match self.state {
            State::Open => return None,
            State::Shut(again) if again > now => return None,
            _ => {}
        }
        let opened = match vault.open() {
            Ok(text) => text,
            Err(why) => {
                self.state = State::Shut(UtcMs(now.0 + AGAIN));
                return Some(shut(vault, &why));
            }
        };
        self.state = State::Open;
        let opened_nothing = opened.is_none();
        let all = match opened.as_ref().map(|text| entries(text.expose())) {
            None => vec![],
            Some(Some((all, more))) => {
                self.more = more;
                all
            }
            // Never why: it could quote a token.
            Some(None) => {
                self.is_changed |= !self.held.is_empty();
                return Some(format!(
                    "The tokens that Pacer keeps in {} cannot be read. Pacer begins anew.",
                    vault.place()
                ));
            }
        };
        drop(opened);
        let had = std::mem::take(&mut self.held);
        for entry in all {
            match Read::of(entry) {
                Some(Read::Known(held)) => self.held.push(held),
                Some(Read::Unknown(unknown)) => self.unknown.push(unknown),
                None => {}
            }
        }
        if opened_nothing {
            let earlier = vault.earlier();
            let earlier = earlier
                .iter()
                .flat_map(|text| earlier::read(text.expose(), now));
            for held in earlier.collect::<Vec<_>>() {
                self.is_changed |= self.put(held);
            }
        }
        // What came in the meantime.
        for held in had {
            self.is_changed |= self.put(held);
        }
        None
    }

    /// Writes it all down, if anything changed and it may.
    pub fn save(&mut self, vault: &dyn Vault) -> Option<String> {
        if !self.is_changed || !matches!(self.state, State::Open) {
            return None;
        }
        self.is_changed = false;
        let unknown = self.unknown.iter().map(|it| Out::Unknown(&it.entry));
        let known = self.held.iter().map(|held| Out::Known(held.writing()));
        let written = Written {
            tokens: unknown.chain(known).collect(),
            more: &self.more.0,
        };
        let text = exactly(&written)?;
        let why = vault.keep(&text).err()?;
        Some(format!(
            "The tokens that Pacer keeps cannot be written to {} ({why}). They are kept until \
             the daemon stops.",
            vault.place()
        ))
    }

    /// Keeps a copy of `login` from now on. Whether it is a new one.
    pub fn hold(
        &mut self,
        login: &Login,
        source: Source,
        install: Option<&str>,
        now: UtcMs,
    ) -> bool {
        let held = Held {
            login: Arc::new(copy(login)),
            source,
            added: now,
            install: install.map(str::to_owned),
            more: Rest::default(),
        };
        let is_new = self.put(held);
        self.is_changed |= is_new;
        is_new
    }

    fn put(&mut self, held: Held) -> bool {
        if self.held.iter().any(|known| known.id() == held.id()) {
            return false;
        }
        self.held.push(held);
        true
    }

    /// Keeps it no more, also as a later version wrote it. Whether it was kept.
    pub fn forget(&mut self, id: &str) -> bool {
        let before = self.held.len() + self.unknown.len();
        self.held.retain(|held| held.id() != id);
        self.unknown.retain(|unknown| unknown.id() != id);
        let is_gone = self.held.len() + self.unknown.len() < before;
        self.is_changed |= is_gone;
        is_gone
    }

    /// Lets those go that cannot be asked with any more: ended, not accepted, or taken away.
    /// One that does not say when it ends is kept until the server says so.
    pub fn prune(&mut self, kept: &Kept, now: UtcMs) {
        let before = self.held.len();
        self.held.retain(|held| {
            let token = kept.tokens.get(held.id());
            let is_over = token.is_some_and(|token| token.is_over || token.is_left);
            !is_over && held.login.until.is_none_or(|until| until > now)
        });
        self.is_changed |= self.held.len() < before;
    }

    pub fn get(&self, id: &str) -> Option<&Held> {
        self.held.iter().find(|held| held.id() == id)
    }

    /// Whether one of Claude Desktop's from this install is good, so that its key need not be
    /// asked for. One that an earlier Pacer kept is of an install that nobody knows, and
    /// counts for each.
    pub fn has_usable_from(&self, install: &str, kept: &Kept, now: UtcMs) -> bool {
        let of_it = self.held.iter().filter(|held| {
            held.source == Source::Desktop && held.install.as_deref().is_none_or(|it| it == install)
        });
        of_it.into_iter().any(|held| held.is_usable(kept, now))
    }

    /// Those that are asked with: Claude Desktop's and those of the keychain only while
    /// somebody allows them to be read (`online.desktop`, `online.keychain`). They are kept
    /// meanwhile, so that turning it on again asks for Desktop's key only once they stopped
    /// working.
    fn asked_with(&self, allowed: Allowed) -> impl Iterator<Item = &Held> {
        let held = self.held.iter();
        held.filter(move |held| match held.source {
            Source::Desktop => allowed.desktop,
            Source::Keychain | Source::Imported => allowed.keychain,
            Source::Unknown => false,
            Source::ClaudeCode | Source::ClaudeSwap | Source::Added => true,
        })
    }

    /// Whether any is asked with.
    pub fn is_asking(&self, allowed: Allowed) -> bool {
        self.asked_with(allowed).next().is_some()
    }

    /// `found`, and these with it: a token that is found elsewhere too has a name more.
    pub fn with<'a>(
        &'a self,
        mut found: Vec<Found<'a>>,
        kept: &Kept,
        allowed: Allowed,
    ) -> Vec<Found<'a>> {
        for held in self.asked_with(allowed) {
            let name = Name::Held(held.source);
            if let Some(known) = found.iter_mut().find(|known| known.id == held.id()) {
                known.names.push(name);
                continue;
            }
            let token = kept.tokens.get(held.id()).cloned().unwrap_or_default();
            found.push(Found {
                id: held.id(),
                login: &held.login,
                names: vec![name],
                account: token.account,
                lane: Lane {
                    asked: token.asked,
                    cooling: token.cooling,
                    other: None,
                },
            });
        }
        found
    }
}

/// The entries of what a vault holds, and what else is in it. `None` where it is not of the
/// form.
fn entries(text: &str) -> Option<(Vec<Value>, Rest)> {
    let mut rest = match serde_json::from_str::<Value>(text).ok()? {
        Value::Object(all) => Rest(all),
        mut other => {
            wipe(&mut other);
            return None;
        }
    };
    match rest.0.remove("tokens") {
        Some(Value::Array(tokens)) => Some((tokens, rest)),
        mut other => {
            other.iter_mut().for_each(wipe);
            None
        }
    }
}

/// The text of `value`, in a buffer as long as it: one that grew would have left a copy of
/// what it had in each piece of memory that it gave back.
fn exactly(value: &impl Serialize) -> Option<Secret> {
    struct Count(usize);
    impl io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, value).ok()?;
    let mut text = Vec::with_capacity(count.0);
    serde_json::to_writer(&mut text, value).ok()?;
    String::from_utf8(text).ok().map(Secret::new)
}

fn shut(vault: &dyn Vault, why: &PlatformError) -> String {
    let place = vault.place();
    match why {
        PlatformError::Unavailable(_) | PlatformError::Denied => format!(
            "The tokens that Pacer keeps in {place} cannot be read without asking: the \
             keychain is locked, or a build of Pacer signed otherwise wrote them. Nobody is \
             asked: Pacer tries again in ten minutes, and keeps new ones until the daemon \
             stops. Where it stays so, delete that item in Keychain Access to begin anew, and \
             add again what was added with `pacer tokens add`."
        ),
        why => format!(
            "The tokens that Pacer keeps in {place} cannot be read ({why}). Pacer tries again \
             in ten minutes."
        ),
    }
}

#[cfg(test)]
mod tests;
