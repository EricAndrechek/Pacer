//! One look after the other: what changed in the files with logins, what that says of whose
//! they are, and whether it is time to ask the server about one of them.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use pacer_domain::{AccountId, AccountLink, Fact, LimitReading, LoginId, UtcMs, WriterId, Zone};
use pacer_ports::{Clock, Keychain, NetworkError, Programs, Question, Reply, Vault, Web};

use super::answer::{self, Heard};
use super::desktop::Watch;
use super::file::{Login, NoLogin};
use super::files::{Files, Found, Name, Place};
use super::held::{Allowed, Holding, Source};
use super::kept::{self, Kept, Last, Outcome};
use super::schedule::{self, Decision};
use super::seen::{Look, Now, Seen, is_later};
use super::telling::{Holder, Telling};
use super::{LoginState, state, switcher};
use crate::Places;

pub(in crate::logins) use ends::is_remembered;
pub use hindrance::Hindrance;
pub use tokens::{Added, Checked, DesktopKey, Removed, TokenRow, check, id_of_token};

const URL: &str = "https://api.anthropic.com/api/oauth/usage";
/// Without this the server does not take a login's token.
const BETA: (&str, &str) = ("anthropic-beta", "oauth-2025-04-20");
/// Who asks, said openly. The same as the Mac's, whose questions were measured.
const AGENT: &str = "pacer/1.0 (+https://github.com/ericandrechek/pacer)";
/// The server names the account in this header of each answer.
const ORGANIZATION: &str = "anthropic-organization-id";

const PATIENCE: Duration = Duration::from_secs(30);
/// An answer is about 2 KB.
const LONGEST: u64 = 1 << 20;

/// So often in a row may an account's organization say no before it is left alone for
/// longer.
const FORBIDDEN: u32 = 3;

/// What it is given to know and to use.
pub struct Around<'a> {
    pub clock: &'a dyn Clock,
    pub zone: &'a Zone,
    /// `None` when nobody is to be asked. Then Claude Code's logins are not read either, and
    /// what a switcher says is still taken in.
    pub web: Option<&'a dyn Web>,
    /// Where Claude Code has its login on a Mac. `None` when that is not to be read, or not
    /// there.
    pub keychain: Option<&'a dyn Keychain>,
    /// Every link there is. Called only when there may be a new one.
    pub links: &'a dyn Fn() -> Vec<AccountLink>,
    /// Where Pacer keeps tokens of its own. `None` where it keeps none.
    pub vault: Option<&'a dyn Vault>,
    /// Where Claude Desktop's key is, on a Mac where somebody allowed it to be read
    /// (`online.desktop`).
    pub desktop: Option<DesktopKey<'a>>,
    /// To ask claude-swap when the logins that it parked end. `None` where nothing is to be
    /// started.
    pub programs: Option<&'a dyn Programs>,
}

#[derive(Debug, Default)]
pub struct Round {
    /// To be stored.
    pub facts: Vec<Fact>,
    /// For the log: what does not work, each once.
    pub says: Vec<String>,
}

pub struct Asking {
    files: Files,
    kept: Kept,
    telling: Telling,
    writer: WriterId,
    /// The newest reading that was taken over from the switcher, by number.
    taken: BTreeMap<u64, UtcMs>,
    said: BTreeSet<String>,
    /// Whether anything was to be said of the ordinary login as it is now.
    is_explained: bool,
    /// The tokens that do not work at the moment, and whether that was said.
    trouble: BTreeMap<String, bool>,
    /// When `kept` was written last.
    saved: Option<UtcMs>,
    /// When the server's clock showed the same as the one here.
    agreed: Option<UtcMs>,
    /// Whether it looked before, and whether the clock was doubtful then.
    is_begun: bool,
    was_doubtful: bool,
    /// The tokens that Pacer keeps.
    holding: Holding,
    desktop: Watch,
    /// Not before this, as the keychain was locked.
    desktop_again: Option<UtcMs>,
    /// Which logins somebody allows to be used (`online.desktop`, `online.keychain`).
    allowed: Allowed,
    /// Whether the Mac app's copy of Desktop's key was looked for while this runs.
    is_earlier_key_tried: bool,
    /// When claude-swap was asked of the logins that it parked.
    renewals: renewed::Renewals,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refused {
    NoAnswer,
    /// And after how many seconds to ask again.
    Status(u16, Option<i64>),
    Odd,
}

impl Asking {
    /// `kept` is a file for what must outlive it. `writer` is the store's id.
    pub fn new(
        places: Places,
        xdg_data_home: Option<&OsString>,
        writer: WriterId,
        kept: PathBuf,
    ) -> Self {
        Self {
            files: Files::new(places, xdg_data_home),
            kept: Kept::load(kept),
            telling: Telling::new(writer.clone()),
            writer,
            taken: BTreeMap::new(),
            said: BTreeSet::new(),
            is_explained: false,
            trouble: BTreeMap::new(),
            saved: None,
            agreed: None,
            is_begun: false,
            was_doubtful: false,
            holding: Holding::default(),
            desktop: Watch::default(),
            desktop_again: None,
            allowed: Allowed::default(),
            is_earlier_key_tried: false,
            renewals: renewed::Renewals::new(xdg_data_home),
        }
    }

    /// One look. At most one question is asked, so that nobody who wants to end it waits
    /// for more than one.
    pub fn round(&mut self, around: &Around) -> Round {
        let mut round = Round::default();
        let now = around.clock.now();
        self.allowed = Allowed {
            desktop: around.desktop.is_some(),
            keychain: around.keychain.is_some(),
        };
        let is_new = self.files.look(around);
        if !std::mem::replace(&mut self.is_begun, true) && !self.kept.own.is_empty() {
            // What the last daemon saw, and perhaps nobody stored any more. Before anything
            // is heard of what came after it.
            self.tell(around, now, &mut round);
        }
        if is_new {
            self.heard_from_files(around, now, &mut round);
            self.is_explained = false;
        }
        self.set_right(now, &mut round);
        self.look_at_own(around, now, is_new, &mut round);
        // Whatever limits say: what Pacer keeps is listed, and can be taken away, while they
        // are off too. Opening it asks nobody, and nobody is asked with what it holds.
        if let Some(said) = around.vault.and_then(|vault| self.holding.open(vault, now)) {
            self.say(said, &mut round);
        }
        if let Some(web) = around.web {
            self.keep_tokens(around, now, is_new, &mut round);
            self.explain(now, &mut round);
            if let Some(id) = self.whose_turn(now) {
                self.ask(&id, web, around, &mut round);
            }
            self.note_logins(around, around.clock.now(), &mut round);
        }
        round
    }

    /// Nothing may wait for a time that only a wrong clock ever showed.
    fn set_right(&mut self, now: UtcMs, round: &mut Round) {
        self.files.set_right(now);
        for at in self.taken.values_mut() {
            *at = now.min(*at);
        }
        if self.kept.set_right(now) {
            self.save(now, round);
        }
    }

    /// What the files say without anybody being asked: when the switcher switched, and what
    /// it heard.
    fn heard_from_files(&mut self, around: &Around, now: UtcMs, round: &mut Round) {
        let before = self.kept.switched.clone();
        let switches = self
            .telling
            .switches(&self.files, &mut self.kept, around.links, now);
        if self.kept.switched != before {
            self.save(now, round);
        }
        round.facts.extend(switches.into_iter().map(Fact::from));

        for it in &self.files.switcher.accounts {
            let shared = it.shared.as_ref();
            let answered = shared.and_then(|shared| Some((shared, shared.other.answered?)));
            let Some((shared, at)) = answered.filter(|(_, at)| *at <= now) else {
                continue;
            };
            let before = self.taken.insert(it.number, at);
            if it.account.is_some() && before.is_none_or(|before| before < at) {
                let heard = Heard {
                    writer: &self.writer,
                    account: it.account.as_ref(),
                    at,
                };
                keep(answer::shared(&shared.windows, &heard), round);
            }
        }
    }

    /// Every token there is, each once: those in the files and those that Pacer keeps.
    fn found(&self) -> Vec<Found<'_>> {
        self.holding
            .with(self.files.found(&self.kept), &self.kept, self.allowed)
    }

    /// The token to ask with now, if it is time for one.
    fn whose_turn(&self, now: UtcMs) -> Option<String> {
        let found = self.found();
        let mut due: Vec<&Found> = vec![];
        for group in tokens::groups(&found, &self.kept, now).values() {
            let lanes: Vec<_> = group.iter().map(|it| it.lane).collect();
            if let Decision::Ask(nth) = schedule::decide(&lanes, schedule::turns(&lanes, now), now)
            {
                due.extend(group.get(nth).copied());
            }
        }
        // First the one that people work with.
        let first = due.into_iter().min_by_key(|it| {
            let is_ordinary = it.names.contains(&Name::Ordinary);
            (!is_ordinary, it.lane.asked)
        });
        first.map(|it| it.id.to_owned())
    }

    fn ask(&mut self, id: &str, web: &dyn Web, around: &Around, round: &mut Round) {
        // The file may have another by now.
        self.files.read(around);
        let now = around.clock.now();
        self.look_at_own(around, now, false, round);
        // Before it is asked: who is killed while waiting must not ask again at once.
        self.kept.tokens.entry(id.to_owned()).or_default().asked = Some(now);
        self.save(now, round);
        // Of the fields, so that the others can change meanwhile.
        let allowed = self.allowed;
        let found = self
            .holding
            .with(self.files.found(&self.kept), &self.kept, allowed);
        let Some(it) = found.iter().find(|it| it.id == id) else {
            return;
        };
        let names = it.names.clone();
        let reply = web.ask(&Question {
            url: URL,
            token: Some(&it.login.token),
            headers: &[BETA, ("accept", "application/json"), ("user-agent", AGENT)],
            longest: LONGEST,
            patience: PATIENCE,
        });
        let now = around.clock.now();
        if let Ok(reply) = &reply {
            self.agreed = own::is_clock_right(reply, now).then_some(now);
        }
        match self.understand(reply, it.account.as_ref(), now) {
            Err(why) => self.refused(id, &names, why, now, round),
            Ok((account, readings)) => {
                let token = self.kept.tokens.entry(id.to_owned()).or_default();
                (token.times, token.cooling) = (0, None);
                let outcome = Outcome::Answered;
                token.last = Some(Last { outcome, at: now });
                token.account.clone_from(&account);
                let own = self.kept.own.values_mut();
                for seen in own.filter(|seen| seen.is_of(id)) {
                    if let Some(account) = &account {
                        seen.is_said(account, now);
                    }
                }
                self.save(now, round);
                self.trouble.remove(id);
                // First whose they are.
                self.tell(around, now, round);
                keep(readings, round);
            }
        }
    }

    /// Whose the limits are and which. `known` is for a server that does not say it.
    fn understand(
        &self,
        reply: Result<Reply, NetworkError>,
        known: Option<&AccountId>,
        now: UtcMs,
    ) -> Result<(Option<AccountId>, Vec<LimitReading>), Refused> {
        let reply = reply.map_err(|_| Refused::NoAnswer)?;
        if reply.status != 200 {
            let wait = reply.header("retry-after");
            let wait = wait.and_then(|seconds| seconds.trim().parse().ok());
            return Err(Refused::Status(reply.status, wait));
        }
        let account = reply.header(ORGANIZATION).and_then(switcher::account);
        let account = account.or_else(|| known.cloned());
        let heard = Heard {
            writer: &self.writer,
            account: account.as_ref(),
            at: now,
        };
        let readings = answer::read(&reply.body, &heard).ok_or(Refused::Odd)?;
        Ok((account, readings))
    }

    fn refused(&mut self, id: &str, names: &[Name], why: Refused, now: UtcMs, round: &mut Round) {
        let token = self.kept.tokens.entry(id.to_owned()).or_default();
        let (forbidden, asked_to) = match why {
            Refused::Status(403, _) => (token.times + 1 >= FORBIDDEN, None),
            Refused::Status(_, seconds) => (false, seconds.map(|it| it.saturating_mul(1000))),
            _ => (false, None),
        };
        // Where nobody was reached nobody was bothered, and a laptop is back any minute.
        let times = match why {
            Refused::NoAnswer => 1,
            _ => {
                token.times = token.times.saturating_add(1);
                token.times
            }
        };
        token.cooling = Some(schedule::cooldown(now, times, forbidden, asked_to));
        token.is_over = matches!(why, Refused::Status(401, _));
        let outcome = match why {
            Refused::NoAnswer => Outcome::NoNetwork,
            Refused::Status(401, _) => Outcome::SignedOut,
            Refused::Status(429, _) => Outcome::TooOften,
            Refused::Status(..) => Outcome::Refused,
            Refused::Odd => Outcome::NotUnderstood,
        };
        token.last = Some(Last { outcome, at: now });
        let is_over = token.is_over;
        self.save(now, round);
        // A copy that Pacer kept of one that is not accepted any more is let go without a
        // word: an earlier login of Claude Code's ends so. Not one that somebody added: they
        // would look for it in `pacer tokens`.
        if is_over
            && self.holding.forget(id)
            && names.iter().all(|name| matches!(name, Name::Held(_)))
        {
            self.trouble.insert(id.to_owned(), true);
            if names.contains(&Name::Held(Source::Added)) {
                let short: String = id.chars().take(12).collect();
                self.say(
                    format!(
                        "The server does not accept the token {short} that somebody added any \
                         more (signed out, or ended), so Pacer let it go. `pacer tokens add` \
                         takes a new one."
                    ),
                    round,
                );
            }
            return;
        }
        // One that fails once and then works is nothing to tell.
        let was_said = self.trouble.get(id).copied();
        if was_said == Some(true) || (was_said.is_none() && !is_over) {
            self.trouble.entry(id.to_owned()).or_insert(false);
            return;
        }
        self.trouble.insert(id.to_owned(), true);
        let status;
        let why = match why {
            Refused::Status(401, _) => {
                "it is not accepted any more. Pacer goes on when Claude Code has a new one"
            }
            Refused::Status(403, _) => "its organization does not allow it",
            Refused::Status(429, _) => {
                "it was asked too often, perhaps by another program. Pacer waits longer each time"
            }
            Refused::Status(number, _) => {
                status = format!("HTTP {number}");
                &status
            }
            Refused::NoAnswer => "no answer",
            Refused::Odd => "the answer has another form than this version knows",
        };
        let whose = names.first().map(|name| self.files.describe(name));
        let whose = whose.unwrap_or_default();
        round.says.push(format!(
            "The server does not say the limits of {whose}: {why}."
        ));
    }

    fn save(&mut self, now: UtcMs, round: &mut Round) {
        self.saved = Some(now);
        if let Err(error) = self.kept.save(now) {
            let kind = error.kind();
            self.say(
                format!("When the server was asked cannot be written down ({kind})."),
                round,
            );
        }
    }

    /// Once, for as long as this runs.
    fn say(&mut self, sentence: String, round: &mut Round) {
        if self.said.insert(sentence.clone()) {
            round.says.push(sentence);
        }
    }

    /// Why nobody is asked about the ordinary login, if so.
    fn explain(&mut self, now: UtcMs, round: &mut Round) {
        if std::mem::replace(&mut self.is_explained, true) {
            return;
        }
        let Some(own) = self.files.own.first() else {
            return;
        };
        let keychain = &self.files.keychain;
        let sentence = match state(own.login.as_deref().map_err(|why| *why), now) {
            LoginState::Usable => return,
            LoginState::Not(NoLogin::Unreadable) if self.files.is_unsure => return,
            // Others are asked with: Claude Desktop's, or one that somebody added.
            LoginState::Not(NoLogin::Missing) if self.holding.is_asking(self.allowed) => {
                return;
            }
            LoginState::Not(NoLogin::Missing) if keychain.login().is_some() => {
                "No login of Claude Code's is in the keychain or in a file here, so the server is \
                 not asked for limits. Sessions on this computer still say what they hear."
                    .to_owned()
            }
            LoginState::Not(NoLogin::Missing) => {
                "No login of Claude Code's is in a file here, so the server is not asked for \
                 limits. Pacer does not look for one in a keyring. Sessions on this computer \
                 still say what they hear."
                    .to_owned()
            }
            state => {
                let why = keychain.refusal.as_ref();
                let why = why.filter(|_| own.place == Place::Keychain);
                let why = why.map_or_else(String::new, |why| format!(" ({why})"));
                format!(
                    "{} {}{why}. Until that changes, limits are what sessions on this computer \
                     hear.",
                    own.place,
                    state.sentence()
                )
            }
        };
        self.say(sentence, round);
    }
}

fn keep(readings: Vec<LimitReading>, round: &mut Round) {
    let facts = readings.into_iter().map(Fact::from);
    round
        .facts
        .extend(facts.filter(|fact| fact.check().is_ok()));
}

mod ends;
mod hindrance;
mod own;
mod renewed;
#[cfg(test)]
mod tests;
mod tokens;
