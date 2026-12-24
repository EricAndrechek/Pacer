//! What claude-swap knows of the logins that it parked. On a Mac they are in its items in the
//! keychain, which are not read here, so a login that somebody renewed with `cswap login 2` is
//! seen only once claude-swap switched to it. It says when each ends (`cswap list --json`), and
//! is asked only when that can change an answer: while one of its accounts is shown as ending or
//! signed out, at most once an hour; soon after somebody ran one of its commands; and once while
//! this runs where it has an account whose end nobody here knows. Never otherwise, so that
//! whoever has nothing near its end never pays for it (`core/docs/online.md`, "When a login
//! ends").

use std::ffi::{OsStr, OsString};
use std::time::Duration;

use pacer_domain::{LoginEnd, Renew};

use super::*;
use crate::logins::files::Looks;

const PROGRAM: &str = "cswap";
/// Where its installers put it (uv, pipx), for a daemon whose `PATH` is the system's.
const INSTALLED: &str = ".local/bin/cswap";
const WORDS: &[&str] = &["list", "--json"];
/// It answers in a fraction of a second, from what it has.
const LIMIT: Duration = Duration::from_secs(2);
/// A few accounts are a few kilobytes.
const LONGEST: usize = 256 * 1024;

/// How far ahead an end is shown, as the screens say it.
const SHOWN_MS: i64 = 3 * 24 * 3_600_000;
/// While one is shown.
const EVERY_MS: i64 = 3_600_000;
/// A command writes more than one file, and not at once.
const SETTLED_MS: i64 = 10_000;
/// However often it writes its list.
const AT_MOST_MS: i64 = 60_000;

/// When it was asked, and what it wrote since.
#[derive(Default)]
pub(super) struct Renewals {
    /// `XDG_DATA_HOME`, where it keeps what is its own.
    xdg_data_home: Option<OsString>,
    asked: Option<UtcMs>,
    /// What its commands write, as it looked when it was asked last, or when it was first
    /// looked at.
    marks: Option<Vec<Looks>>,
    /// Since when that looks otherwise.
    changed: Option<UtcMs>,
}

impl Renewals {
    pub(super) fn new(xdg_data_home: Option<&OsString>) -> Self {
        Self {
            xdg_data_home: xdg_data_home.cloned(),
            ..Self::default()
        }
    }
}

impl Asking {
    /// What claude-swap says of when its logins end, by its number, where it is time to ask it.
    /// Nothing where it is not, or where it is not there, fails, takes too long or says
    /// something else: then what was known stays.
    pub(super) fn renewed(
        &mut self,
        around: &Around,
        now: UtcMs,
        ends: &[LoginEnd],
    ) -> Vec<(u64, UtcMs)> {
        let marks = self.files.switcher_marks();
        let renewals = &mut self.renewals;
        // What was there before is no news.
        let seen = renewals.marks.get_or_insert_with(|| marks.clone());
        renewals.changed = if *seen == marks {
            None
        } else {
            renewals.changed.or(Some(now))
        };
        let since =
            |at: Option<UtcMs>, ms: i64| at.is_none_or(|at| !(0..ms).contains(&(now.0 - at.0)));
        let is_shown = |end: &LoginEnd| end.signed_out || end.ends.0 - now.0 <= SHOWN_MS;
        let swapped = ends
            .iter()
            .filter(|end| matches!(end.renew, Renew::Switcher(_)));
        let is_near = swapped.clone().any(is_shown) && since(renewals.asked, EVERY_MS);
        let is_written = renewals
            .changed
            .is_some_and(|at| now.0 - at.0 >= SETTLED_MS)
            && since(renewals.asked, AT_MOST_MS);
        // One that it parked before Pacer saw it may end tomorrow: asked of once while this
        // runs.
        let logins = &self.kept.logins;
        let is_unknown = |it: &switcher::Account| {
            let account = it.account.as_ref();
            account.is_some_and(|account| !logins.contains_key(account))
        };
        let accounts = &self.files.switcher.accounts;
        let has_unknown = renewals.asked.is_none() && accounts.iter().any(is_unknown);
        let is_due = is_near || is_written || has_unknown;
        let Some(programs) = around.programs.filter(|_| is_due) else {
            return vec![];
        };
        renewals.asked = Some(now);
        let home = &self.files.places.home;
        let found = programs.find(PROGRAM, &[home.join(INSTALLED)]);
        let mut environment: Vec<(&str, &OsStr)> = vec![("HOME", home.as_os_str())];
        // Where Pacer reads Claude Code's and claude-swap's, it does too.
        let config = self.files.places.config_dir.as_deref();
        environment.extend(config.map(|it| ("CLAUDE_CONFIG_DIR", it)));
        let data = renewals.xdg_data_home.as_deref();
        environment.extend(data.map(|it| ("XDG_DATA_HOME", it)));
        let said = found.and_then(|program| {
            let asked = programs.ask(&program, WORDS, &environment, LIMIT, LONGEST);
            asked.ok()
        });
        // What it wrote itself as it answered is not news either.
        renewals.marks = Some(self.files.switcher_marks());
        renewals.changed = None;
        said.map(|text| switcher::listed_ends(&text))
            .unwrap_or_default()
    }

    /// The account of claude-swap's account `number`: by its list, else by what was seen of it.
    pub(super) fn account_of_number(&self, number: u64) -> Option<AccountId> {
        let listed = self
            .files
            .of_number(number)
            .and_then(|it| it.account.clone());
        let mut seen = self.kept.logins.iter();
        listed.or_else(|| {
            seen.find(|(_, it)| it.swap == Some(number))
                .map(|(account, _)| account.clone())
        })
    }
}
