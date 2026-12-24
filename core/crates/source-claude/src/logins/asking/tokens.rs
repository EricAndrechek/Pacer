//! The tokens that Pacer keeps (`held`): a copy of each that is found, Claude Desktop's when
//! they may be read, and those that somebody adds or takes away. And what a person sees of
//! all of them (`pacer tokens`, `/v1/tokens`).

use pacer_ports::{PlatformError, Secret, Vault};

use super::*;
use crate::logins::desktop;
use crate::logins::file::{self, Login};
use crate::logins::held::{self, Source};
use crate::logins::plan::Plan;

/// After a keychain that was locked, Desktop's key is asked for again no sooner than this.
/// Nobody was asked.
const LOCKED_AGAIN: i64 = 10 * 60 * 1000;
/// Of Claude Code's logins, and what the server says the other tokens are.
const LOGIN_PREFIX: &str = "sk-ant-oat01-";
/// When Desktop has nothing that Pacer can use.
const NO_LOGIN: &str = "Claude Desktop has no login here that can ask for limits, or one that \
                        its key does not open.";
/// What a token for requests only says when it is refused.
const REQUESTS_ONLY: &str = "user:profile";
/// A token that says when it ends may be good a little longer, as the clocks differ.
const LEFT_MARGIN: i64 = 24 * 3_600_000;
/// One that does not say it can be good for a year, as from `claude setup-token`.
const LONGEST_LIFE: i64 = (365 + 30) * 24 * 3_600_000;

/// Whoever may read Claude Desktop's key, and since when somebody allowed that.
pub struct DesktopKey<'a> {
    pub keychain: &'a dyn Keychain,
    /// When `online.desktop` was last turned on. A no in the keychain stands until then.
    pub since: Option<UtcMs>,
}

/// What a person sees of a token. None of it is secret: the token is named by a piece of
/// its hash, as in `limits-asked.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenRow {
    pub id: String,
    /// Where it is, or where it was found.
    pub source: Source,
    /// Pacer keeps a copy. Each that it keeps is listed, also one that is not asked with now:
    /// while limits are off, while somebody does not allow its place to be read, or one of a
    /// kind that only a later version knows.
    pub is_kept: bool,
    /// Whether `pacer tokens remove` can take it away: one that Pacer keeps and nobody else
    /// has. Claude Code's own goes when Claude Code has it no more.
    pub is_removable: bool,
    pub account: Option<AccountId>,
    pub plan: Option<String>,
    pub until: Option<UtcMs>,
    pub may_ask: bool,
    pub last: Option<Last>,
    /// When it is asked with next. `None` when not again: it is for requests only, ended, or
    /// not accepted.
    pub next: Option<UtcMs>,
    /// When an account switcher last got an answer with it: Pacer yields to it, so this can be
    /// later than `last`.
    pub switcher_answered: Option<UtcMs>,
}

/// A token that somebody added, which the server answered for.
pub struct Added {
    login: Login,
    pub account: Option<AccountId>,
    pub readings: Vec<LimitReading>,
    pub at: UtcMs,
}

impl Added {
    pub fn id(&self) -> &str {
        &self.login.mark.id
    }
}

/// What came of asking with a token that somebody wants to add.
pub enum Checked {
    Answered(Added),
    /// It is no login's: `why` says what it is.
    NoToken(&'static str),
    /// For requests only, as `claude setup-token` makes them.
    RequestsOnly,
    /// Not accepted: it ended or was signed out.
    NotAccepted,
    TooOften,
    /// Any other status.
    Refused(u16),
    NoNetwork,
    NotUnderstood,
}

/// Whether `text` looks like the token of a Claude login, before anybody is asked with it,
/// and its id if so.
pub fn id_of_token(text: &str) -> Result<String, &'static str> {
    let text = text.trim();
    if text.starts_with("sk-ant-api") {
        return Err("an API key, which has no limits of a plan to tell of");
    }
    if text.starts_with("sk-ant-sid") {
        return Err("a session cookie of claude.ai, which Pacer does not take");
    }
    let body = text.strip_prefix(LOGIN_PREFIX).unwrap_or_default();
    let is_one = body.len() >= 40
        && text.len() <= 4096
        && body
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte));
    match is_one {
        true => Ok(file::hash_of(text)),
        false => Err("no token of a Claude login, which begins with sk-ant-oat01-"),
    }
}

/// Asks the server once with `token`, as the daemon would. Only for one that somebody wants
/// to add, and only where limits may be asked for: the same rules hold for it as for every
/// other, so whoever calls this has made sure that it was not asked with in five minutes.
pub fn check(web: &dyn Web, token: &Secret, writer: &WriterId, now: UtcMs) -> Checked {
    let id = match id_of_token(token.expose()) {
        Ok(id) => id,
        Err(why) => return Checked::NoToken(why),
    };
    let token = Secret::new(token.expose().trim().to_owned());
    let reply = web.ask(&Question {
        url: URL,
        token: Some(&token),
        headers: &[BETA, ("accept", "application/json"), ("user-agent", AGENT)],
        longest: LONGEST,
        patience: PATIENCE,
    });
    let Ok(reply) = reply else {
        return Checked::NoNetwork;
    };
    match reply.status {
        200 => {}
        401 => return Checked::NotAccepted,
        // Never what it said: only whether it names the scope.
        403 if String::from_utf8_lossy(&reply.body).contains(REQUESTS_ONLY) => {
            return Checked::RequestsOnly;
        }
        429 => return Checked::TooOften,
        status => return Checked::Refused(status),
    }
    let account = reply.header(ORGANIZATION).and_then(switcher::account);
    let heard = Heard {
        writer,
        account: account.as_ref(),
        at: now,
    };
    let Some(readings) = answer::read(&reply.body, &heard) else {
        return Checked::NotUnderstood;
    };
    Checked::Answered(Added {
        login: Login {
            mark: file::Mark {
                id,
                ends: None,
                kind: String::new(),
            },
            token,
            until: None,
            may_ask: true,
            plan: Plan::default(),
            since: now,
        },
        account,
        readings,
        at: now,
    })
}

/// What came of taking one away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removed {
    Removed(String),
    /// Nothing that Pacer knows has an id that begins so.
    Unknown,
    /// More than one does.
    Unclear,
    /// It is also where it was found, and goes when it is gone from there.
    Elsewhere(Source),
}

impl Asking {
    /// Keeps a copy of each that can ask, Desktop's too where they may be read, and lets
    /// those go that cannot any more.
    pub(super) fn keep_tokens(
        &mut self,
        around: &Around,
        now: UtcMs,
        is_new: bool,
        round: &mut Round,
    ) {
        let Some(vault) = around.vault else {
            return;
        };
        if is_new {
            self.hold_what_is_found(now);
        }
        if let Some(key) = &around.desktop {
            self.look_at_desktop(key, vault, now, round);
        }
        self.holding.prune(&self.kept, now);
        if let Some(said) = self.holding.save(vault) {
            self.say(said, round);
        }
    }

    fn hold_what_is_found(&mut self, now: UtcMs) {
        let found = self.files.found(&self.kept);
        let mut copies = vec![];
        for it in &found {
            let is_left = self
                .kept
                .tokens
                .get(it.id)
                .is_some_and(|token| token.is_over || token.is_left);
            let is_good = it.login.may_ask && it.login.until.is_none_or(|until| until > now);
            if is_good && !is_left {
                copies.push((held::copy(it.login), self.source_of(&it.names)));
            }
        }
        for (login, source) in copies {
            self.holding.hold(&login, source, None, now);
        }
    }

    fn source_of(&self, names: &[Name]) -> Source {
        match names.first() {
            Some(Name::Ordinary) => match self.files.own.first().map(|own| &own.place) {
                Some(Place::Keychain) => Source::Keychain,
                _ => Source::ClaudeCode,
            },
            Some(Name::Parked(_)) => Source::ClaudeSwap,
            Some(Name::Held(source)) => *source,
            Some(Name::Folder(_)) | None => Source::ClaudeCode,
        }
    }

    /// Reads Claude Desktop's key, when one of its installs has other logins than when it was
    /// read last, and none that Pacer kept from there works. At most one dialog for all of
    /// them, and then not again until they change. The copy that the Mac app kept comes first,
    /// once while the daemon runs: it asks nobody.
    fn look_at_desktop(
        &mut self,
        key: &DesktopKey,
        vault: &dyn Vault,
        now: UtcMs,
        round: &mut Round,
    ) {
        self.desktop.look(&self.files.places);
        let mut due: Vec<usize> = (0..self.desktop.installs.len())
            .filter(|nth| {
                let install = &self.desktop.installs[*nth];
                let read = self.kept.desktop.get(&install.name);
                let is_other = read.is_none_or(|read| read.fingerprint != install.fingerprint);
                // Somebody turned it on since: once more, whatever came of the last time.
                let is_turned_on = key
                    .since
                    .is_some_and(|since| read.is_none_or(|read| since > read.at));
                (is_other || is_turned_on)
                    && !self.holding.has_usable_from(&install.name, &self.kept, now)
            })
            .collect();
        if due.is_empty() || self.desktop_again.is_some_and(|again| again > now) {
            return;
        }
        // Somebody said no: not again until somebody turns it on again. Nor with a copy of
        // the key: the no was to Pacer having it.
        if let Some(no) = self.kept.desktop_no {
            if key.since.is_none_or(|since| since <= no) {
                return;
            }
            self.kept.desktop_no = None;
        }
        if !std::mem::replace(&mut self.is_earlier_key_tried, true)
            && let Some(password) = vault.earlier_desktop_key()
        {
            let (opened, has_logins) = self.open_desktop(&due, &password, now);
            drop(password);
            // Those it was not the key to: Desktop has another one since.
            due.retain(|nth| !opened.contains(nth));
            self.were_read(&opened, now, round);
            if due.is_empty() {
                if !has_logins {
                    self.say(NO_LOGIN.to_owned(), round);
                }
                return;
            }
        }
        let found = key.keychain.find(desktop::SERVICE);
        let read = found.and_then(|item| match item {
            Some(item) => key.keychain.read(&item),
            None => Ok(None),
        });
        let sentence = match read {
            Err(PlatformError::Unavailable(_)) => {
                // Nobody was asked: the keychain is locked.
                self.desktop_again = Some(UtcMs(now.0 + LOCKED_AGAIN));
                self.say(
                    "Claude Desktop's key cannot be read while the keychain is locked. Pacer \
                     tries again in ten minutes."
                        .to_owned(),
                    round,
                );
                return;
            }
            Err(PlatformError::Denied) => {
                self.kept.desktop_no = Some(now);
                Some(
                    "The keychain did not give Claude Desktop's key, so its logins are not read. \
                     `pacer online desktop on` asks again."
                        .to_owned(),
                )
            }
            Err(PlatformError::TooSlow) => Some(
                "Claude Desktop's key in the keychain took too long to read, as when a dialog \
                 is not answered. Pacer asks again when Claude Desktop's logins change, or after \
                 `pacer online desktop on`."
                    .to_owned(),
            ),
            Err(why) => Some(format!(
                "Claude Desktop's key in the keychain cannot be read ({why})."
            )),
            Ok(None) => Some("Claude Desktop has no key in the keychain.".to_owned()),
            Ok(Some(password)) => {
                let (_, has_logins) = self.open_desktop(&due, &password, now);
                (!has_logins).then(|| NO_LOGIN.to_owned())
            }
        };
        self.were_read(&due, now, round);
        if let Some(sentence) = sentence {
            self.say(sentence, round);
        }
    }

    /// These installs' logins were read as they are now: not again until they change.
    fn were_read(&mut self, installs: &[usize], now: UtcMs, round: &mut Round) {
        for nth in installs {
            let install = &self.desktop.installs[*nth];
            let read = kept::DesktopRead {
                fingerprint: install.fingerprint.clone(),
                at: now,
            };
            self.kept.desktop.insert(install.name.clone(), read);
        }
        self.save(now, round);
    }

    /// Keeps what `password` opens of these installs. Which of them it was the key to, and
    /// whether any had a login that can ask.
    fn open_desktop(&mut self, due: &[usize], password: &Secret, now: UtcMs) -> (Vec<usize>, bool) {
        let (mut opened, mut has_logins) = (vec![], false);
        for nth in due {
            let install = &self.desktop.installs[*nth];
            let found = desktop::open(install, password, now);
            if found.is_key {
                opened.push(*nth);
            }
            has_logins |= !found.logins.is_empty();
            for login in found.logins {
                let token = self.kept.tokens.get(&login.mark.id);
                if token.is_some_and(|token| token.is_left || token.is_over) {
                    continue;
                }
                self.holding
                    .hold(&login, Source::Desktop, Some(&install.name), now);
            }
        }
        (opened, has_logins)
    }

    /// Keeps one that somebody added, with what the server said of it.
    pub fn add(&mut self, added: Added, round: &mut Round) {
        let id = added.id().to_owned();
        let token = self.kept.tokens.entry(id.clone()).or_default();
        token.asked = Some(added.at);
        (token.times, token.cooling) = (0, None);
        (token.is_over, token.is_left) = (false, false);
        token.last = Some(Last {
            outcome: Outcome::Answered,
            at: added.at,
        });
        token.left_until = None;
        token.account.clone_from(&added.account);
        self.holding.forget(&id);
        self.holding
            .hold(&added.login, Source::Added, None, added.at);
        self.save(added.at, round);
        keep(added.readings, round);
    }

    /// Takes away one that Pacer keeps, by the start of its id.
    /// Written down at once, also where limits are not asked for: then nothing else writes
    /// `vault`, and the token would be there until they are again.
    pub fn remove(
        &mut self,
        start: &str,
        vault: Option<&dyn Vault>,
        now: UtcMs,
        round: &mut Round,
    ) -> Removed {
        // Before anything is let go: what is not read now would come back with what is.
        if let Some(said) = vault.and_then(|vault| self.holding.open(vault, now)) {
            self.say(said, round);
        }
        let rows = self.tokens(now);
        let mut its = rows
            .iter()
            .filter(|row| row.id.starts_with(start) && !start.is_empty());
        let Some(row) = its.next() else {
            return Removed::Unknown;
        };
        if its.next().is_some() {
            return Removed::Unclear;
        }
        if !row.is_removable {
            return Removed::Elsewhere(row.source);
        }
        self.holding.forget(&row.id);
        let token = self.kept.tokens.entry(row.id.clone()).or_default();
        token.is_left = true;
        token.left_until = left_until(row.source, row.until, now);
        self.save(now, round);
        if let Some(said) = vault.and_then(|vault| self.holding.save(vault)) {
            self.say(said, round);
        }
        Removed::Removed(row.id.clone())
    }

    /// Those that Pacer keeps and nobody asks with now, of a place that is not read now or of a
    /// kind that a later version knows: so that somebody sees them, and can take them away.
    fn not_asked_with(&self, found: &[Found<'_>]) -> Vec<TokenRow> {
        let is_listed = |id: &str| {
            let token = self.kept.tokens.get(id);
            found.iter().any(|it| it.id == id) || token.is_some_and(|token| token.is_left)
        };
        let row = |id: &str, source: Source| {
            let token = self.kept.tokens.get(id);
            TokenRow {
                id: id.to_owned(),
                source,
                is_kept: true,
                is_removable: true,
                account: token.and_then(|token| token.account.clone()),
                plan: None,
                until: None,
                may_ask: false,
                last: token.and_then(|token| token.last),
                next: None,
                switcher_answered: None,
            }
        };
        let held = self
            .holding
            .held
            .iter()
            .filter(|held| !is_listed(held.id()));
        let mut rows: Vec<_> = held
            .map(|held| TokenRow {
                plan: held.login.plan.name(),
                until: held.login.until,
                may_ask: held.login.may_ask,
                ..row(held.id(), held.source)
            })
            .collect();
        let unknown = self.holding.unknown.iter().map(|it| it.id());
        let unknown = unknown.filter(|id| !is_listed(id) && self.holding.get(id).is_none());
        rows.extend(unknown.map(|id| row(id, Source::Unknown)));
        rows
    }

    /// The tokens asked with since `since`, by when, as `limits-asked.json` has it: also those
    /// that are gone or were taken away.
    pub fn asked_since(&self, since: UtcMs) -> BTreeMap<String, UtcMs> {
        let asked = self.kept.tokens.iter().filter_map(|(id, token)| {
            let at = token.asked.filter(|at| *at > since)?;
            Some((id.clone(), at))
        });
        asked.collect()
    }

    /// Every token there is, those of one account together, in the order they are asked with.
    pub fn tokens(&self, now: UtcMs) -> Vec<TokenRow> {
        let found = self.found();
        let mut next: BTreeMap<&str, UtcMs> = BTreeMap::new();
        for group in groups(&found, &self.kept, now).values() {
            let lanes: Vec<_> = group.iter().map(|it| it.lane).collect();
            for (it, at) in group.iter().zip(schedule::upcoming(&lanes, now)) {
                if let Some(at) = at {
                    next.insert(it.id, at);
                }
            }
        }
        let mut rows: Vec<_> = found
            .iter()
            .filter(|it| {
                !self
                    .kept
                    .tokens
                    .get(it.id)
                    .is_some_and(|token| token.is_left)
            })
            .map(|it| {
                let token = self.kept.tokens.get(it.id);
                let is_live = it.names.iter().any(|name| !matches!(name, Name::Held(_)));
                TokenRow {
                    id: it.id.to_owned(),
                    source: self.source_of(&it.names),
                    is_kept: self.holding.get(it.id).is_some(),
                    is_removable: !is_live,
                    account: it.account.clone(),
                    plan: it.login.plan.name(),
                    until: it.login.until,
                    may_ask: it.login.may_ask,
                    last: token.and_then(|token| token.last),
                    next: next.get(it.id).copied(),
                    switcher_answered: it.lane.other.and_then(|other| other.answered),
                }
            })
            .collect();
        rows.extend(self.not_asked_with(&found));
        rows.sort_by(|a, b| (&a.account, a.next, &a.id).cmp(&(&b.account, b.next, &b.id)));
        rows
    }
}

/// Until when a removal stands: as long as the token could be good. Claude Desktop renews its
/// logins without end, and reads them again whenever they change, so one of its tokens stays
/// away for good: Pacer cannot tell that it ended from Desktop having another.
fn left_until(source: Source, until: Option<UtcMs>, now: UtcMs) -> Option<UtcMs> {
    match (source, until) {
        (Source::Desktop, _) => None,
        (_, Some(until)) => Some(UtcMs(until.0.max(now.0).saturating_add(LEFT_MARGIN))),
        (_, None) => Some(UtcMs(now.0.saturating_add(LONGEST_LIFE))),
    }
}

/// Those that can be asked with, by account: they take turns. One whose account is not known
/// yet goes with those from the same place, which are most likely of one account: Claude
/// Desktop keeps two tokens of each login, and the Mac app kept several of each account. With
/// the account that one of them answered for, or with each other until one has. Each on its
/// own, they came due together and were asked a few seconds apart.
pub(super) fn groups<'a, 'b>(
    found: &'b [Found<'a>],
    kept: &Kept,
    now: UtcMs,
) -> BTreeMap<(Option<&'b AccountId>, String), Vec<&'b Found<'a>>> {
    let is_over = |id: &str| {
        let token = kept.tokens.get(id);
        token.is_some_and(|token| token.is_over || token.is_left)
    };
    let mut answered: BTreeMap<String, &AccountId> = BTreeMap::new();
    for it in found {
        if let Some(account) = &it.account {
            answered.entry(origin(it)).or_insert(account);
        }
    }
    let mut groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for it in found {
        let until = it.login.until.is_none_or(|until| until > now);
        if !it.login.may_ask || !until || is_over(it.id) {
            continue;
        }
        let key = match (&it.account, answered.get(&origin(it))) {
            (Some(account), _) | (None, Some(&account)) => (Some(account), String::new()),
            (None, None) => (None, origin(it)),
        };
        groups.entry(key).or_default().push(it);
    }
    groups
}

/// Where a token was found first: a file, one of claude-swap's, or what Pacer kept of a place.
fn origin(it: &Found<'_>) -> String {
    match it.names.first() {
        Some(Name::Ordinary) | None => "ordinary".to_owned(),
        Some(Name::Folder(folder)) => format!("folder {}", folder.display()),
        Some(Name::Parked(number)) => format!("parked {number}"),
        Some(Name::Held(source)) => format!("kept {}", source.word()),
    }
}
