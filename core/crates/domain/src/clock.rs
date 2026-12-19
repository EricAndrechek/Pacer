//! When the clock of a machine was wrong. Whatever is measured here has its time from that
//! clock, so for a while everything got a date that was too late, and once the clock is
//! right again what is true now looks older than it. What tells the two apart is which
//! came first, and that the store knows.

use std::collections::BTreeMap;

use crate::{AccountLink, Extras, FactKey, LimitReading, UtcMs};

/// How far into the future a date is no sign of a wrong clock: two processes, or two
/// machines that share a folder, do not agree to the second.
pub const CLOCK_SLACK_MS: i64 = 2 * 60_000;

/// Where to put what nothing else came before. Messages do not wait for longer than that
/// where anybody asks about limits.
const A_DAY_MS: i64 = 24 * 3_600_000;

/// Something that this machine said and that is stored with a date after now.
#[derive(Debug, Clone, PartialEq)]
pub struct FromLater {
    pub key: FactKey,
    /// Its date so far, which can be one that [`put_back`] gave it.
    pub at: UtcMs,
    /// For a limit: when its window began at the earliest, by the provider's clock.
    pub begun: Option<UtcMs>,
}

/// New dates for what was said by a clock that was ahead, given all of that kind: right
/// after `before`, the last thing that this machine said and that is not from later, in the
/// order it had, and together what was said together. So whatever is said from now on is
/// newer, and so is what was said and has not been taken in yet. No limit was told of before
/// its window began, so it is no earlier than that. Empty when there is nothing to put right.
///
/// It can also be that this clock is behind. The provider knows: no window begins after
/// now. Then what is stored is right and stays, or weeks of history would end up in one
/// moment because a machine without a battery woke up in 1970.
pub fn put_back(
    mut later: Vec<FromLater>,
    before: Option<UtcMs>,
    now: UtcMs,
) -> Vec<(FactKey, UtcMs)> {
    let is_later = |at: UtcMs| at.0 > now.0.saturating_add(CLOCK_SLACK_MS);
    let is_behind = later.iter().filter_map(|it| it.begun).any(is_later);
    if is_behind || !later.iter().any(|it| is_later(it.at)) {
        return vec![];
    }
    later.sort_by(|a, b| (a.at, &a.key).cmp(&(b.at, &b.key)));
    let mut last = before.map_or(now.0 - A_DAY_MS, |at| at.0);
    let mut dates = Vec::with_capacity(later.len());
    for together in later.chunk_by(|a, b| a.at == b.at) {
        let begun = together.iter().filter_map(|it| it.begun).max();
        last = begun.map_or(last + 1, |begun| begun.0.max(last + 1));
        let at = UtcMs(last.min(now.0));
        dates.extend(together.iter().map(|it| (it.key.clone(), at)));
    }
    dates
}

/// What to say besides when links were [`put_back`]. `links` have their new dates, and `last`
/// is the latest that anything got.
///
/// Where a link was put it may be too early by weeks: nothing was said for so long, and
/// whoever was there before worked on. So the one who came is known for what was said
/// together with the link, and from then on nobody is, until somebody looks again. A session
/// is left alone. It says whose it is with nearly all that it says.
pub fn nobody_after(links: &[AccountLink], last: UtcMs) -> Vec<AccountLink> {
    let mut latest = BTreeMap::new();
    let logins = links.iter().filter(|link| link.session.is_none());
    for link in logins {
        let of = latest.entry((&link.provider, &link.login)).or_insert(link);
        if (of.at, of.account.is_some()) < (link.at, link.account.is_some()) {
            *of = link;
        }
    }
    let known = latest.into_values().filter(|link| link.account.is_some());
    let ends = known.map(|link| AccountLink {
        at: UtcMs(last.0.saturating_add(1)),
        account: None,
        plan: None,
        name: None,
        extras: Extras::default(),
        ..link.clone()
    });
    ends.collect()
}

impl LimitReading {
    /// When the window began at the earliest, by the clock of the provider that says when
    /// it ends.
    pub fn begun(&self) -> Option<UtcMs> {
        Some(UtcMs(self.resets?.0.checked_sub(self.length_ms?)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AccountId, Evidence, LoginId, ProviderId, SessionId, WriterId};

    const HOUR: i64 = 3_600_000;
    const NOW: UtcMs = UtcMs(1_000 * HOUR);

    fn later(all: &[(&str, i64, Option<i64>)]) -> Vec<FromLater> {
        let all = all.iter().map(|(key, hours, begun)| FromLater {
            key: FactKey::join(&[key]),
            at: UtcMs(NOW.0 + hours * HOUR),
            begun: begun.map(|hours| UtcMs(NOW.0 + hours * HOUR)),
        });
        all.collect()
    }

    fn put(later: Vec<FromLater>, before: Option<UtcMs>) -> Vec<(String, i64)> {
        let put = put_back(later, before, NOW).into_iter();
        put.map(|(key, at)| (key.to_string(), at.0 - NOW.0))
            .collect()
    }

    #[test]
    fn what_a_clock_that_was_ahead_said_comes_after_what_was_said_before() {
        let two = later(&[("b", 72, Some(-30)), ("a", 71, None)]);
        let before = Some(UtcMs(NOW.0 - 1_000));
        let expected = [("a".to_owned(), -999), ("b".to_owned(), -998)];
        assert_eq!(put(two.clone(), before), expected);
        // Nothing was said before.
        let day = -24 * HOUR;
        let expected = [("a".to_owned(), day + 1), ("b".to_owned(), day + 2)];
        assert_eq!(put(two, None), expected);
        // It never ends up in the future itself.
        let many = later(&[("a", 1, None), ("b", 2, None), ("c", 3, None)]);
        let at: Vec<_> = put(many, Some(UtcMs(NOW.0 - 1))).into_iter().collect();
        assert!(at.iter().all(|(_, at)| *at <= 0), "{at:?}");
    }

    #[test]
    fn nobody_is_known_after_a_login_that_was_put_back() {
        let link = |at: i64, whose: Option<&str>, login: Option<&str>, session: Option<&str>| {
            let account = whose.map(|whose| AccountId::in_realm("acme", whose));
            AccountLink {
                provider: ProviderId::new("agent"),
                writer: WriterId::new("w"),
                at: UtcMs(at),
                account,
                session: session.map(SessionId::new),
                login: login.map(LoginId::new),
                evidence: Evidence::Response,
                plan: whose.map(|_| "Small".to_owned()),
                name: None,
                extras: Extras::default(),
            }
        };
        let links = [
            link(5, Some("one"), None, None),
            link(6, Some("two"), None, None),
            link(7, Some("two"), None, Some("s1")),
            link(3, Some("one"), Some("work"), None),
            // Nobody was known there before, either.
            link(3, Some("one"), Some("other"), None),
            link(4, None, Some("other"), None),
        ];
        let after = nobody_after(&links, UtcMs(9));
        assert_eq!(
            after,
            [
                link(10, None, None, None),
                link(10, None, Some("work"), None)
            ]
        );
        assert_eq!(nobody_after(&[], UtcMs(9)), []);
    }

    /// A session's 5 hours and its week are one word, from the same login.
    #[test]
    fn what_was_said_together_stays_together_and_after_its_window_began() {
        let said = later(&[
            ("first", 70, Some(-9)),
            ("5h", 72, Some(-2)),
            ("week", 72, Some(-100)),
            ("next", 73, Some(-3)),
        ]);
        let before = Some(UtcMs(NOW.0 - 5 * HOUR));
        let expected = [
            ("first".to_owned(), -5 * HOUR + 1),
            ("5h".to_owned(), -2 * HOUR),
            ("week".to_owned(), -2 * HOUR),
            ("next".to_owned(), -2 * HOUR + 1),
        ];
        assert_eq!(put(said, before), expected);
    }

    #[test]
    fn a_clock_that_is_behind_puts_nothing_back() {
        let right = later(&[("a", 30 * 24, Some(25 * 24)), ("b", 29 * 24, None)]);
        assert_eq!(put(right, Some(NOW)), []);
    }

    #[test]
    fn a_moment_is_no_wrong_clock() {
        let mut soon = later(&[("a", 0, None)]);
        soon[0].at = UtcMs(NOW.0 + CLOCK_SLACK_MS);
        assert_eq!(put(soon, None), []);
        assert_eq!(put(vec![], None), []);
    }
}
