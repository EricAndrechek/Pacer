//! When the login of each account ends, how it is renewed, and whether the account is signed
//! out here (`core/docs/online.md`, "When a login ends").
//!
//! A login of Claude Code's lasts as long as its sign-in, about a month
//! (`refreshTokenExpiresAt`), and only signing in again renews it. With several accounts one
//! of them falls due about every week. What was seen of each is kept, so that it is known also
//! once no token of that login is read any more: claude-swap keeps those of the accounts that
//! are not in use in a Mac's keychain, which is not read here.

use pacer_domain::{LoginEnd, Renew};

use super::*;
use crate::logins::kept::Ending;

/// After this long an end tells nobody anything, as `limits-asked.json` forgets a token.
const FORGOTTEN_MS: i64 = 30 * 24 * 3_600_000;

impl Asking {
    /// Writes down what changed of the ends, with what claude-swap says of those that it
    /// parked where it is time to ask it. Only while the logins are read: with limits off what
    /// was seen stays as it was.
    pub(super) fn note_logins(&mut self, around: &Around, now: UtcMs, round: &mut Round) {
        let before = self.kept.logins.clone();
        self.kept.logins = self.freshest(&self.found(), now);
        let ends = self.login_ends(now);
        for (number, ends) in self.renewed(around, now, &ends) {
            let Some(account) = self.account_of_number(number) else {
                continue;
            };
            let seen = Ending {
                ends,
                swap: Some(number),
            };
            later(self.kept.logins.entry(account).or_insert(seen), seen);
        }
        self.kept
            .logins
            .retain(|_, ending| is_remembered(ending, now));
        if self.kept.logins != before {
            self.save(now, round);
        }
    }

    /// Of each account whose login ends: when its freshest does, how that is renewed, and
    /// whether the account is signed out here.
    pub fn login_ends(&self, now: UtcMs) -> Vec<LoginEnd> {
        let found = self.found();
        let freshest = self.freshest(&found, now);
        let is_refused = |it: &&Found| {
            let token = self.kept.tokens.get(it.id);
            token.is_some_and(|token| token.is_over)
        };
        let answers = |it: &&Found| !is_refused(it) && it.login.until.is_none_or(|end| end > now);
        let ends = freshest.into_iter().map(|(account, ending)| {
            let is_its = |it: &&Found| it.account.as_ref() == Some(&account) && ends(it);
            let its: Vec<&Found> = found.iter().filter(is_its).collect();
            // A token of an older login is refused once a newer one took its place, which
            // claude-swap may know of before any token of it is read here.
            let is_of_freshest = |it: &&&Found| it.login.mark.ends >= Some(ending.ends);
            let freshest: Vec<&&Found> = its.iter().filter(is_of_freshest).collect();
            let all_refused = !freshest.is_empty() && freshest.into_iter().all(is_refused);
            // Its sessions go on until the last token that it gave ends.
            let signed_out = !its.iter().any(answers) && (ending.ends <= now || all_refused);
            let swap = ending.swap.or_else(|| self.number_of(&account));
            LoginEnd {
                account,
                ends: ending.ends,
                renew: swap.map_or(Renew::Agent, Renew::Switcher),
                signed_out,
            }
        });
        ends.collect()
    }

    /// What was seen of each account's freshest login, with what is found now.
    fn freshest(&self, found: &[Found<'_>], now: UtcMs) -> BTreeMap<AccountId, Ending> {
        let mut all = self.kept.logins.clone();
        for it in found.iter().filter(|it| ends(it)) {
            let (Some(account), Some(ends)) = (&it.account, it.login.mark.ends) else {
                continue;
            };
            let swap = it.names.iter().find_map(|name| match name {
                Name::Parked(number) => Some(*number),
                _ => None,
            });
            let seen = Ending { ends, swap };
            later(all.entry(account.clone()).or_insert(seen), seen);
        }
        all.retain(|_, ending| is_remembered(ending, now));
        all
    }

    /// claude-swap's number for `account`, where it has one: its logins are renewed with it.
    fn number_of(&self, account: &AccountId) -> Option<u64> {
        let accounts = self.files.switcher.accounts.iter();
        let its = accounts.filter(|it| it.account.as_ref() == Some(account));
        its.map(|it| it.number).min()
    }
}

/// The later, and of two with one end the one that says where it is. claude-swap says an end
/// to the second and a login to the millisecond: one second is one end, or the end of a login
/// that claude-swap told of first would move when its token is read, and be another login.
fn later(known: &mut Ending, seen: Ending) {
    let second = |it: &Ending| it.ends.0.div_euclid(1000);
    match second(&seen).cmp(&second(known)) {
        std::cmp::Ordering::Greater => *known = seen,
        std::cmp::Ordering::Equal => known.swap = known.swap.or(seen.swap),
        std::cmp::Ordering::Less => {}
    }
}

/// Whether an end is still worth knowing of.
pub(in crate::logins) fn is_remembered(ending: &Ending, now: UtcMs) -> bool {
    now.0 - ending.ends.0 < FORGOTTEN_MS
}

/// Whether it is a login that ends: Claude Code's own or claude-swap's, or a copy that Pacer
/// kept of one. Claude Desktop renews its own for as long as it is signed in, a token that
/// somebody added says nothing of its sign-in, and nor does one that the Mac app kept.
fn ends(it: &Found<'_>) -> bool {
    let is_of_one = it.names.iter().any(|name| {
        matches!(
            name,
            Name::Ordinary
                | Name::Folder(_)
                | Name::Parked(_)
                | Name::Held(Source::ClaudeCode | Source::Keychain | Source::ClaudeSwap)
        )
    });
    is_of_one && it.login.mark.ends.is_some()
}
