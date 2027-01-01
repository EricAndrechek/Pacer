//! Whose each reading is.
//!
//! Some name their account. The others have a session at best, and an account only by what
//! was once heard of that session. People sign in to another account under a session that
//! runs, and nothing says so. What does show is when the windows reset: no two logins have
//! that in common for all of them.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use pacer_domain::{
    AccountId, LimitReading, LimitScope, LoginId, SessionId, UtcMs, WindowId, WindowKind, WriterId,
};

/// Servers give the same moment a little differently each time.
pub const SAME_MOMENT_MS: u64 = 60_000;
/// Windows end by the clock of the server, and readings are dated by the one here.
const CLOCKS_APART_MS: i64 = 5 * 60_000;
/// Of a window that does not say how long it is.
const UNKNOWN_LENGTH_MS: i64 = 24 * 3_600_000;

/// Who told something without saying of which account.
pub type Teller = (WriterId, Option<LoginId>, Option<SessionId>);
/// One limit of whatever account.
pub type Limit = (WindowId, LimitScope, Option<String>);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Whose {
    Account(AccountId),
    /// A login that nobody named. There can be several: the first is the one heard last.
    Unnamed(usize),
}

impl Whose {
    pub fn account(&self) -> Option<&AccountId> {
        match self {
            Self::Account(account) => Some(account),
            Self::Unnamed(_) => None,
        }
    }
}

pub fn teller(reading: &LimitReading) -> Teller {
    let LimitReading {
        writer,
        login,
        session,
        ..
    } = reading;
    (writer.clone(), login.clone(), session.clone())
}

pub fn limit(reading: &LimitReading) -> Limit {
    let LimitReading {
        window,
        scope,
        scope_of,
        ..
    } = reading;
    (window.clone(), scope.clone(), scope_of.clone())
}

/// The same without a copy, for who compares many: in the order that [`Limit`] has.
pub type LimitOf<'a> = (&'a WindowId, &'a LimitScope, Option<&'a str>);

pub fn limit_of(reading: &LimitReading) -> LimitOf<'_> {
    let scope_of = reading.scope_of.as_deref();
    (&reading.window, &reading.scope, scope_of)
}

pub fn length(reading: &LimitReading) -> i64 {
    reading.length_ms.unwrap_or(UNKNOWN_LENGTH_MS)
}

pub fn is_same_moment(a: UtcMs, b: UtcMs) -> bool {
    a.0.abs_diff(b.0) < SAME_MOMENT_MS
}

/// The windows that are open for a teller when it says something, and how long each is.
type Word = BTreeMap<Limit, Cycle>;

#[derive(Debug, Clone, Copy)]
struct Cycle {
    begun: UtcMs,
    resets: UtcMs,
}

impl Cycle {
    /// Nothing for what has ended, or fills up again all the time.
    fn of(reading: &LimitReading) -> Option<Self> {
        let has_cycles = !matches!(reading.kind, WindowKind::Continuous | WindowKind::None);
        let resets = reading.resets.filter(|at| has_cycles && *at > reading.at)?;
        Some(Self {
            begun: UtcMs(resets.0.saturating_sub(length(reading))),
            resets,
        })
    }

    fn length(&self) -> i64 {
        self.resets.0 - self.begun.0
    }

    /// Whether it was the one that was open at that time, whatever the clocks say.
    fn was_open(&self, at: UtcMs) -> bool {
        let sure = self.begun.0 + CLOCKS_APART_MS..self.resets.0 - CLOCKS_APART_MS;
        sure.contains(&at.0)
    }
}

/// What is known of the windows of one login.
#[derive(Default)]
struct Cycles(BTreeMap<Limit, Vec<Cycle>>);

impl Cycles {
    fn learn(&mut self, limit: &Limit, cycle: Cycle) {
        let known = self.0.entry(limit.clone()).or_default();
        if !known
            .iter()
            .any(|it| is_same_moment(it.resets, cycle.resets))
        {
            known.push(cycle);
        }
    }

    fn learn_all(&mut self, word: &Word) {
        for (limit, cycle) in word {
            self.learn(limit, *cycle);
        }
    }

    /// Whether one of them is the same. Nothing when no one knows.
    fn agrees(&self, limit: &Limit, cycle: Cycle, at: UtcMs) -> Option<bool> {
        let known = self.0.get(limit)?;
        if known
            .iter()
            .any(|it| is_same_moment(it.resets, cycle.resets))
        {
            return Some(true);
        }
        known.iter().any(|it| it.was_open(at)).then_some(false)
    }

    fn speaks_against(&self, word: &Word, at: UtcMs) -> bool {
        let mut word = word.iter();
        word.any(|(limit, cycle)| self.agrees(limit, *cycle, at) == Some(false))
    }

    /// Whether a teller that was of this login still is.
    fn may_still_be_of(&self, word: &Word, at: UtcMs) -> bool {
        let mut word_of = word.iter();
        let any = word_of.any(|(limit, cycle)| self.agrees(limit, *cycle, at) == Some(true));
        (any || word.is_empty()) && !self.speaks_against(word, at)
    }

    /// Whether `word` is of this login: the longest window must agree, and none may speak
    /// against it. The short ones of two logins often reset together, as they begin with
    /// the hour or with somebody's day. A short one alone will do when neither side has
    /// another.
    fn are_of(&self, word: &Word, at: UtcMs) -> bool {
        if self.speaks_against(word, at) {
            return false;
        }
        let agree = word.iter().filter(|(limit, cycle)| {
            let agrees = self.agrees(limit, **cycle, at);
            agrees == Some(true)
        });
        let agree = agree.map(|(_, cycle)| cycle.length()).max();
        let has = word.values().map(Cycle::length).max();
        let open = self.0.values().flatten().filter(|it| it.was_open(at));
        let known = open.map(Cycle::length).max();
        agree.is_some() && agree == has && (word.len() > 1 || agree >= known)
    }
}

struct Login {
    account: Option<AccountId>,
    /// What was said with the account's name.
    said: Cycles,
    /// And what was told of it without.
    all: Cycles,
    /// When it was last heard, by something that knows when, or whose level moved since it
    /// was drawn before.
    heard: UtcMs,
    /// And when something told of it first that may have been there for long.
    met: UtcMs,
}

impl Login {
    fn new(account: Option<AccountId>) -> Self {
        Self {
            account,
            said: Cycles::default(),
            all: Cycles::default(),
            heard: UtcMs(i64::MIN),
            met: UtcMs(i64::MIN),
        }
    }

    fn is_open(&self, now: UtcMs) -> bool {
        let mut cycles = self.all.0.values().flatten();
        cycles.any(|cycle| cycle.resets > now)
    }
}

#[derive(Default)]
struct Logins(Vec<Login>);

impl Logins {
    fn named(&mut self, account: &AccountId) -> usize {
        let known = self
            .0
            .iter()
            .position(|it| it.account.as_ref() == Some(account));
        known.unwrap_or_else(|| {
            self.0.push(Login::new(Some(account.clone())));
            self.0.len() - 1
        })
    }

    /// The one account that `word` can be of.
    fn only_fit(&self, word: &Word, at: UtcMs) -> Option<usize> {
        let mut fit = (0..self.0.len())
            .filter(|nth| self.0[*nth].account.is_some() && self.0[*nth].all.are_of(word, at));
        fit.next().filter(|_| fit.next().is_none())
    }

    /// Of a session that was last heard on `account`. It is there still as long as nothing
    /// speaks against it: not the account's own windows, and no other account's.
    fn of_linked(
        &mut self,
        account: &AccountId,
        word: &Word,
        at: UtcMs,
        before: Option<usize>,
    ) -> usize {
        let linked = self.named(account);
        if self.0[linked].said.speaks_against(word, at) {
            let before = before.filter(|nth| *nth != linked);
            return self.of_nameless(word, at, before);
        }
        let login = &self.0[linked];
        let other = (!login.all.are_of(word, at)).then(|| self.only_fit(word, at));
        let whose = other.flatten().unwrap_or(linked);
        self.0[whose].all.learn_all(word);
        whose
    }

    /// `before` is the login that the same teller was found to be of last.
    fn of_nameless(&mut self, word: &Word, at: UtcMs, before: Option<usize>) -> usize {
        if let Some(account) = self.only_fit(word, at) {
            return account;
        }
        if let Some(nth) = before.filter(|nth| self.0[*nth].all.may_still_be_of(word, at)) {
            self.0[nth].all.learn_all(word);
            return nth;
        }
        let nameless = self.0.iter().enumerate();
        let nameless = nameless.filter(|(_, login)| login.account.is_none());
        let fit = nameless.filter(|(_, login)| {
            // Nothing says when any of its windows ends.
            let neither = word.is_empty() && login.all.0.is_empty();
            neither || login.all.are_of(word, at)
        });
        let fit = fit.max_by_key(|(_, login)| login.heard).map(|(nth, _)| nth);
        let whose = fit.unwrap_or_else(|| {
            self.0.push(Login::new(None));
            self.0.len() - 1
        });
        self.0[whose].all.learn_all(word);
        whose
    }

    /// What to call each. Nothing for one that has no name and no window that is open now,
    /// while another has: there is nothing to learn from it.
    fn names(&self, now: UtcMs) -> Vec<Option<Whose>> {
        let any_open = self.0.iter().any(|login| login.is_open(now));
        let nameless = self.0.iter().enumerate();
        let nameless = nameless.filter(|(_, login)| login.account.is_none());
        let mut nameless: Vec<_> = nameless
            .filter(|(_, login)| !any_open || login.is_open(now))
            .map(|(nth, login)| (Reverse((login.heard, login.met)), nth))
            .collect();
        nameless.sort_unstable();
        if !any_open {
            nameless.truncate(1);
        }
        let name = |(nth, login): (usize, &Login)| match &login.account {
            Some(account) => Some(Whose::Account(account.clone())),
            None => {
                let place = nameless.iter().position(|(_, it)| *it == nth);
                place.map(Whose::Unnamed)
            }
        };
        self.0.iter().enumerate().map(name).collect()
    }
}

fn is_nameless(reading: &LimitReading) -> bool {
    reading.account.is_none() || reading.linked
}

/// When each was said, to tell whose it is by. No window is told of before it begins. Where
/// one was, the clock was behind, and it was said no earlier than that, with all that the
/// same teller said then. By its own date one login would look like two whose windows end at
/// different times.
fn said_at(readings: &[&LimitReading], now: UtcMs) -> Vec<UtcMs> {
    let mut begun: BTreeMap<(Teller, UtcMs), UtcMs> = BTreeMap::new();
    for reading in readings {
        let is_early = |begun: &UtcMs| begun.0 > reading.at.0 + CLOCKS_APART_MS && *begun <= now;
        if let Some(at) = reading.begun().filter(is_early) {
            let last = begun.entry((teller(reading), reading.at)).or_insert(at);
            *last = at.max(*last);
        }
    }
    let as_told = readings.iter().map(|reading| reading.at);
    if begun.is_empty() {
        return as_told.collect();
    }
    let began = readings.iter().map(|it| begun.get(&(teller(it), it.at)));
    let dates = as_told.zip(began);
    dates.map(|(at, began)| *began.unwrap_or(&at)).collect()
}

/// Whose each of `readings` is, which are in the order of their time. `None` for those
/// there is nothing to learn from.
pub fn whose(readings: &[&LimitReading], now: UtcMs) -> Vec<Option<Whose>> {
    let mut logins = Logins::default();
    for reading in readings {
        if let Some(account) = reading.account.as_ref().filter(|_| !reading.linked) {
            let nth = logins.named(account);
            if let Some(cycle) = Cycle::of(reading) {
                logins.0[nth].said.learn(&limit(reading), cycle);
                logins.0[nth].all.learn(&limit(reading), cycle);
            }
        }
    }
    // One that did not move is not told again each time, so what a teller said of the
    // others is remembered for as long as those windows last. Not what it said with an
    // account's name: whatever comes without can be of another.
    let mut words: BTreeMap<(Teller, bool), (Word, Option<usize>)> = BTreeMap::new();
    // What was drawn last without a date. Drawn again it says nothing.
    let mut drawn: BTreeMap<(Teller, Limit), &LimitReading> = BTreeMap::new();
    let mut whose = vec![0; readings.len()];
    let dates = said_at(readings, now);
    let mut order: Vec<_> = (0..readings.len()).collect();
    order.sort_by_key(|place| dates[*place]);
    for places in order.chunk_by(|a, b| dates[*a] == dates[*b]) {
        let at = dates[places[0]];
        let told = || places.iter().map(|place| readings[*place]);
        for reading in told().filter(|it| is_nameless(it)) {
            let teller = teller(reading);
            let (word, _) = words.entry((teller.clone(), reading.undated)).or_default();
            word.retain(|_, cycle| cycle.resets > at);
            let (before, now) = (word.get(&limit(reading)), Cycle::of(reading));
            let is_other = before.zip(now).is_some_and(|(before, now)| {
                // One window does not end at two times.
                !is_same_moment(before.resets, now.resets)
            });
            if is_other {
                // So what it said of the others was of another login too.
                let mine = told().filter(|it| self::teller(it) == teller);
                let mine: Vec<_> = mine.map(limit).collect();
                word.retain(|limit, _| mine.contains(limit));
            }
            match now {
                Some(cycle) => word.insert(limit(reading), cycle),
                None => word.remove(&limit(reading)),
            };
        }
        for (place, reading) in places.iter().zip(told()) {
            let teller = (teller(reading), reading.undated);
            let (word, before) = words.entry(teller).or_default();
            let nth = match &reading.account {
                Some(account) if reading.linked => logins.of_linked(account, word, at, *before),
                Some(account) => logins.named(account),
                None => logins.of_nameless(word, at, *before),
            };
            *before = Some(nth);
            let login = &mut logins.0[nth];
            let drawn = reading
                .undated
                .then(|| drawn.insert((self::teller(reading), limit(reading)), reading));
            match drawn {
                Some(None) => login.met = login.met.max(at),
                Some(Some(last)) if last.amount == reading.amount => {}
                _ => login.heard = login.heard.max(at),
            }
            whose[*place] = nth;
        }
    }
    let names = logins.names(now);
    whose.into_iter().map(|nth| names[nth].clone()).collect()
}
