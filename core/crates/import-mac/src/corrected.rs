//! What an earlier import stored of who was logged in, and the app has taken back since.
//!
//! The app finds out late that a login was another one, and then changes what it wrote about
//! the time before. A stored link stays, so the right word is said a millisecond after it: the
//! later of two counts from then on.

use std::collections::BTreeMap;

use pacer_domain::{AccountLink, UtcMs, WriterId};
use pacer_source_claude::provider;

use crate::logins::{Links, nobody};
use crate::{is_marked, mark, say};

/// The links that are missing beside those that are `here`, so that all of them together say
/// what the file does. None once these were stored.
pub fn corrections(here: &[AccountLink], there: &Links, writer: &WriterId) -> Vec<AccountLink> {
    let Some((first, last)) = there.covers else {
        return vec![];
    };
    let is_login = |link: &&AccountLink| {
        link.provider == provider()
            && link.writer == *writer
            && link.session.is_none()
            && link.login.is_none()
    };
    let here: BTreeMap<UtcMs, &AccountLink> =
        here.iter().filter(is_login).map(|it| (it.at, it)).collect();
    let told = || there.login.iter().map(|link| (link.at, link));
    let file: BTreeMap<_, _> = told().collect();
    // What would hold if nothing wrong had ever been stored. This Pacer may have seen a login by
    // itself since, and that is no news of the app's.
    let seen = here.iter().filter(|(_, link)| !is_marked(&link.extras));
    let right: BTreeMap<_, _> = told().chain(seen.map(|(at, link)| (*at, *link))).collect();

    let marked = here
        .range(first..=last)
        .filter(|(_, link)| is_marked(&link.extras));
    let wrong = marked.filter(|(at, link)| {
        // With another one right after it, it says nothing of any request.
        let is_over = here.contains_key(&after(**at));
        let mut said = [&file, &right].into_iter().map(|all| at_time(all, **at));
        !is_over
            && said.all(|said| said.and_then(|it| it.account.as_ref()) != link.account.as_ref())
    });
    let corrections = wrong.map(|(at, _)| {
        let next = after(*at);
        let mut link = match at_time(&right, *at) {
            Some(holds) => AccountLink {
                at: next,
                ..holds.clone()
            },
            None => nobody(next, writer),
        };
        mark(&mut link.extras);
        say(&mut link.extras, "corrects", true.into());
        link
    });
    corrections.collect()
}

fn after(at: UtcMs) -> UtcMs {
    UtcMs(at.0 + 1)
}

fn at_time<'a>(links: &BTreeMap<UtcMs, &'a AccountLink>, at: UtcMs) -> Option<&'a AccountLink> {
    links.range(..=at).next_back().map(|(_, link)| *link)
}
