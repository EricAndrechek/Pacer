//! The tokens that Pacer keeps a copy of itself (`core/docs/online.md`, "The tokens Pacer
//! keeps"): Claude Desktop's, those that somebody added by hand, and those of Claude Code and
//! claude-swap, which stay good for a while after another one takes their place. Each is one
//! turn more for its account. None of them says whose work is whose: that is told by the
//! logins that sessions use, and by nothing kept here.
//!
//! In a [`Vault`] and nowhere else, all in one text, and in memory in a [`Secret`]. Never
//! renewed or changed: whoever renews a token signs out the program that has it.

use std::sync::Arc;

use pacer_domain::UtcMs;
use pacer_ports::{PlatformError, Secret, Vault};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::file::{Login, Mark, hash_of};
use super::files::{Found, Name};
use super::kept::Kept;
use super::plan::Plan;
use super::schedule::Lane;

mod earlier;

/// After this long a vault that could not be opened is tried again. It never asks anybody.
const AGAIN: i64 = 10 * 60 * 1000;

/// Where a token came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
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
}

impl Source {
    pub fn word(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Keychain => "keychain",
            Self::ClaudeSwap => "claude-swap",
            Self::Desktop => "desktop",
            Self::Added => "added",
        }
    }

    /// For the log, after "the".
    pub fn describe(self) -> &'static str {
        match self {
            Self::ClaudeCode | Self::Keychain => "earlier login of Claude Code's that Pacer keeps",
            Self::ClaudeSwap => "earlier login of claude-swap's that Pacer keeps",
            Self::Desktop => "login of Claude Desktop's that Pacer keeps",
            Self::Added => "token that was added by hand",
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
}

/// How one is written down, the token as it is. No `Debug`, and never in an error: serde
/// quotes what it did not expect.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    token: String,
    source: Source,
    added: UtcMs,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    until: Option<UtcMs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ends: Option<UtcMs>,
    #[serde(default)]
    kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subscription: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    install: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Written<T> {
    tokens: Vec<T>,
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
    state: State,
    is_changed: bool,
}

impl Default for Holding {
    fn default() -> Self {
        Self {
            held: vec![],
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
    fn read(value: Value) -> Option<Self> {
        let stored: Stored = serde_json::from_value(value).ok()?;
        let id = hash_of(&stored.token);
        let is_one = !stored.token.is_empty()
            && stored.token.len() <= 4096
            && stored.token.bytes().all(|byte| byte.is_ascii_graphic());
        is_one.then(|| Self {
            login: Arc::new(Login {
                token: Secret::new(stored.token),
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
        })
    }

    fn written(&self) -> Stored {
        let login = &self.login;
        Stored {
            token: login.token.expose().to_owned(),
            source: self.source,
            added: self.added,
            until: login.until,
            ends: login.mark.ends,
            kind: login.mark.kind.clone(),
            subscription: login.plan.subscription.clone(),
            tier: login.plan.tier.clone(),
            install: self.install.clone(),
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
        let text = opened.map(|text| serde_json::from_str::<Written<Value>>(text.expose()));
        let all = match text {
            None => vec![],
            Some(Ok(written)) => written.tokens,
            // Never why: it could quote a token.
            Some(Err(_)) => {
                self.is_changed |= !self.held.is_empty();
                return Some(format!(
                    "The tokens that Pacer keeps in {} cannot be read. Pacer begins anew.",
                    vault.place()
                ));
            }
        };
        let had = std::mem::take(&mut self.held);
        self.held = all.into_iter().filter_map(Held::read).collect();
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
        let written = Written {
            tokens: self.held.iter().map(Held::written).collect(),
        };
        let text = serde_json::to_string(&written).ok()?;
        let why = vault.keep(&Secret::new(text)).err()?;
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

    /// Keeps it no more. Whether it was kept.
    pub fn forget(&mut self, id: &str) -> bool {
        let before = self.held.len();
        self.held.retain(|held| held.id() != id);
        let is_gone = self.held.len() < before;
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
            Source::Keychain => allowed.keychain,
            _ => true,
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
