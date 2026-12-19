//! Writing down whose a login is and since when, whenever that is new.

use std::collections::BTreeMap;

use pacer_domain::{AccountId, AccountLink, Evidence, Extras, LoginId, UtcMs, WriterId};

use super::files::{Files, Found};
use super::kept::Kept;
use super::plan::Plan;
use super::seen::{is_later, just_after};
use crate::provider;

/// What is to be told of one login.
#[derive(Debug, Clone)]
pub struct Holder {
    /// `None` is the ordinary one.
    pub login: Option<LoginId>,
    /// Whose it is, if that is known.
    pub account: Option<AccountId>,
    pub plan: Plan,
    /// Since when.
    pub since: UtcMs,
    /// From when on nobody is known: at first, and then.
    pub nobody_from: Option<UtcMs>,
    pub unnamed_from: Option<UtcMs>,
    /// Whether a switcher put it there.
    pub is_switched: bool,
}

impl Holder {
    /// Of one that a switcher keeps, by its number.
    pub fn parked(found: &Found, number: u64) -> Option<Self> {
        Some(Self {
            login: Some(LoginId::new(format!("claude-swap/{number}"))),
            account: Some(found.account.clone()?),
            plan: found.login.plan.clone(),
            since: found.login.since,
            nobody_from: None,
            unnamed_from: None,
            is_switched: false,
        })
    }

    /// Where nobody is known any more.
    fn ends(&self, its: &[AccountLink], files: &Files) -> Vec<UtcMs> {
        let mut ends: Vec<_> = self.nobody_from.into_iter().collect();
        if let Some(from) = self.nobody_from {
            // A look gave the names, and from here on there was none until this login came. So
            // what has one is from a look by a clock that was wrong, and has another date now.
            // The switcher's log has the others.
            let until = Some(self.since).filter(|since| *since >= from);
            let switches = &files.switcher.switches;
            let is_told = |at: UtcMs| switches.iter().any(|it| it.at == at);
            let names = its.iter().filter(|link| {
                let is_between = link.at >= from && until.is_none_or(|until| link.at < until);
                is_between && link.account.is_some() && !is_told(link.at)
            });
            ends.extend(names.map(|link| just_after(link.at)));
        }
        ends.extend(self.unnamed_from);
        ends
    }

    fn evidence(&self) -> Evidence {
        if self.is_switched {
            Evidence::Switcher
        } else {
            Evidence::LoginFile
        }
    }
}

pub struct Telling {
    writer: WriterId,
    /// What was told and may not be in the store yet.
    told: Vec<AccountLink>,
}

impl Telling {
    pub fn new(writer: WriterId) -> Self {
        Self {
            writer,
            told: vec![],
        }
    }

    /// Who was signed in from when on, as the switcher's log has it. Sessions that were
    /// running went along: on Linux they read the login again when its file changes.
    /// Nothing when the log has no line that was not told of before.
    pub fn switches(
        &mut self,
        files: &Files,
        kept: &mut Kept,
        stored: &dyn Fn() -> Vec<AccountLink>,
        now: UtcMs,
    ) -> Vec<AccountLink> {
        let switches = &files.switcher.switches;
        // By its line and not by its time, which is another one in another zone.
        let last = kept.switched.as_ref();
        let seen = last.and_then(|(line, _)| switches.iter().rposition(|it| it.line == *line));
        let since = last.filter(|_| seen.is_none()).map(|(_, at)| *at);
        let new = switches.iter().skip(seen.map_or(0, |nth| nth + 1));
        let new = new.filter(|it| it.at <= now && since.is_none_or(|since| it.at > since));
        let new: Vec<_> = new.collect();
        let Some(newest) = new.last() else {
            return vec![];
        };
        let newest = (newest.line.clone(), newest.at);
        let stored = stored();
        let mut links = vec![];
        for switch in new {
            let to = files.of_number(switch.to);
            let Some((to, account)) = to.and_then(|to| Some((to, to.account.clone()?))) else {
                continue;
            };
            let mut link = self.link(None, Some(account), switch.at, Evidence::Switcher);
            link.name.clone_from(&to.name);
            if let Ok(login) = &to.login {
                login.plan.tell(&mut link);
            }
            let is_it = |it: &AccountLink| (it.at, &it.account) == (link.at, &link.account);
            if !stored.iter().any(is_it) {
                self.told.push(link.clone());
                links.push(link);
            }
        }
        kept.switched = Some(newest);
        links
    }

    /// Whose each of `all` is, where that or the plan is not known yet, and from when on
    /// nobody knows it.
    pub fn owners(
        &mut self,
        all: &[Holder],
        files: &Files,
        stored: &dyn Fn() -> Vec<AccountLink>,
        now: UtcMs,
    ) -> Vec<AccountLink> {
        if all.is_empty() {
            return vec![];
        }
        let known = self.known(stored(), now);
        let mut links = vec![];
        for holder in all {
            let its = known.iter().filter(|link| link.login == holder.login);
            let mut its: Vec<_> = its.cloned().collect();
            for from in holder.ends(&its, files) {
                // A clock can go back by a moment, and a look can have been just now.
                let from = Some(from).filter(|from| !is_later(*from, now));
                let nobody = from.and_then(|from| self.nobody(holder, &its, from));
                its.extend(nobody.iter().cloned());
                its.sort_by_key(|link| (link.at, link.account.is_some()));
                links.extend(nobody);
            }
            // Of one that came later than now nobody can say anything yet.
            let is_dated = !is_later(holder.since, now);
            let Some(account) = holder.account.as_ref().filter(|_| is_dated) else {
                continue;
            };
            let mut accounts = files.switcher.accounts.iter();
            let listed = accounts.find(|it| it.account.as_ref() == Some(account));
            let title = listed.and_then(|it| it.name.clone());
            let mut named = self.named(holder, account, &its);
            for link in &mut named {
                holder.plan.tell(link);
                link.name.clone_from(&title);
            }
            its.extend(named.iter().cloned());
            its.sort_by_key(|link| (link.at, link.account.is_some()));
            links.extend(named);
            links.extend(self.owner(holder, account, title, &its, now));
        }
        self.told.extend(links.iter().cloned());
        links
    }

    fn is_ours(&self, link: &AccountLink) -> bool {
        let is_ours = link.writer == self.writer && link.provider == provider();
        is_ours && link.session.is_none()
    }

    /// What was told of the logins here until now, the oldest first.
    fn known(&mut self, stored: Vec<AccountLink>, now: UtcMs) -> Vec<AccountLink> {
        let name = |link: &AccountLink| (link.at, link.login.clone());
        // A name comes after none at the same place, and takes it.
        let of = |links: Vec<AccountLink>| -> BTreeMap<_, _> {
            let named = |link: &&AccountLink| link.account.is_some();
            let (named, unnamed): (Vec<_>, Vec<_>) = links.iter().partition(named);
            let links = unnamed.into_iter().chain(named);
            links.map(|link| (name(link), link.clone())).collect()
        };
        let stored = of(stored.into_iter().filter(|it| self.is_ours(it)).collect());
        // What is stored by now need not be remembered, nor what has another date there.
        self.told.retain(|told| {
            let same = stored.get(&name(told));
            told.at <= now && same.is_none_or(|it| it.account.is_none() && told.account.is_some())
        });
        let told = self.told.iter().cloned();
        let all = of(stored.into_values().chain(told).collect());
        all.into_values().filter(|link| link.at <= now).collect()
    }

    /// Whether something counts from later than now.
    pub fn is_any_later(&self, links: &[AccountLink], now: UtcMs) -> bool {
        let mut later = links.iter().filter(|link| is_later(link.at, now));
        later.any(|link| self.is_ours(link))
    }

    /// Where the work of whoever was known before ends.
    fn nobody(&self, holder: &Holder, its: &[AccountLink], from: UtcMs) -> Option<AccountLink> {
        let last = its.iter().rfind(|link| link.at <= from)?;
        let ends = last.account.is_some() && last.at < from;
        ends.then(|| self.link(holder.login.clone(), None, from, Evidence::LoginFile))
    }

    /// The name in the place of each link without one since this login is there.
    fn named(&self, holder: &Holder, account: &AccountId, its: &[AccountLink]) -> Vec<AccountLink> {
        let unnamed = its.iter().filter(|link| link.account.is_none());
        let unnamed = unnamed.filter(|link| link.at >= holder.since);
        let named = unnamed.map(|link| {
            let account = Some(account.clone());
            self.link(holder.login.clone(), account, link.at, holder.evidence())
        });
        named.collect()
    }

    fn owner(
        &self,
        holder: &Holder,
        account: &AccountId,
        title: Option<String>,
        its: &[AccountLink],
        now: UtcMs,
    ) -> Option<AccountLink> {
        let last = its.last();
        let same = last.filter(|last| last.account.as_ref() == Some(account));
        // What changed for somebody who stays is heard of now. Another one came when the
        // file did, but after whoever was there before.
        let at = match (same, last) {
            (Some(_), _) => now,
            (None, Some(last)) if last.account.is_some() => {
                holder.since.max(UtcMs(last.at.0 + 1)).min(now)
            }
            (None, _) => holder.since.min(now),
        };
        let evidence = same.map_or(holder.evidence(), |same| same.evidence.clone());
        let account = Some(account.clone());
        let mut link = self.link(holder.login.clone(), account, at, evidence);
        holder.plan.tell(&mut link);
        link.name = title;
        if let Some(same) = same {
            let is_new = |new: &Option<String>, old| new.is_some() && new != old;
            if !is_new(&link.plan, &same.plan) && !is_new(&link.name, &same.name) {
                return None;
            }
            link.plan = link.plan.or_else(|| same.plan.clone());
            link.name = link.name.or_else(|| same.name.clone());
        }
        Some(link)
    }

    fn link(
        &self,
        login: Option<LoginId>,
        account: Option<AccountId>,
        at: UtcMs,
        evidence: Evidence,
    ) -> AccountLink {
        AccountLink {
            provider: provider(),
            writer: self.writer.clone(),
            at,
            account,
            session: None,
            login,
            evidence,
            plan: None,
            name: None,
            extras: Extras::default(),
        }
    }
}
