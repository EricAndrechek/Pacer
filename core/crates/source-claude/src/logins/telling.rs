//! Writing down whose a login is and since when, whenever that is new.

use pacer_domain::{AccountId, AccountLink, Evidence, Extras, LoginId, UtcMs, WriterId};

use super::files::{Files, Found, Name};
use super::kept::Kept;
use super::plan::Plan;
use crate::provider;

/// A token whose account is known.
#[derive(Debug, Clone)]
pub struct Owned {
    pub names: Vec<Name>,
    pub account: AccountId,
    pub plan: Plan,
    /// When its file was written.
    pub since: UtcMs,
}

impl Owned {
    pub fn new(found: &Found) -> Option<Self> {
        Some(Self {
            names: found.names.clone(),
            account: found.account.clone()?,
            plan: found.login.plan.clone(),
            since: found.login.since,
        })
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
            let mut link = self.link(None, account, switch.at, Evidence::Switcher);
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

    /// Whose each of `all` is, where that or the plan is not known yet.
    pub fn owners(
        &mut self,
        all: &[Owned],
        files: &mut Files,
        stored: &dyn Fn() -> Vec<AccountLink>,
        now: UtcMs,
    ) -> Vec<AccountLink> {
        if all.is_empty() {
            return vec![];
        }
        let mut known = stored();
        // What is stored by now need not be remembered.
        self.told.retain(|link| !known.contains(link));
        known.extend(self.told.iter().cloned());
        known.retain(|link| {
            let is_ours = link.writer == self.writer && link.provider == provider();
            is_ours && link.session.is_none() && link.at <= now
        });
        known.sort_by_key(|link| link.at);

        let mut links = vec![];
        for owned in all {
            for name in &owned.names {
                let since = match name {
                    Name::Ordinary => files.unnamed_since.take(),
                    _ => None,
                };
                let mut accounts = files.switcher.accounts.iter();
                let listed = accounts.find(|it| it.account.as_ref() == Some(&owned.account));
                let title = listed.and_then(|it| it.name.clone());
                let since = since.unwrap_or(owned.since);
                links.extend(self.owner(name, owned, title, since, &known, now));
            }
        }
        self.told.extend(links.iter().cloned());
        links
    }

    fn owner(
        &self,
        name: &Name,
        owned: &Owned,
        title: Option<String>,
        since: UtcMs,
        known: &[AccountLink],
        now: UtcMs,
    ) -> Option<AccountLink> {
        let login = match name {
            Name::Ordinary => None,
            Name::Folder(folder) => Some(LoginId::new(folder.display().to_string())),
            Name::Parked(number) => Some(LoginId::new(format!("claude-swap/{number}"))),
        };
        let last = known.iter().rfind(|link| link.login == login);
        let same = last.filter(|last| last.account == owned.account);
        // What changed for somebody who stays is heard of now. Another one came when the
        // file did, but after whoever was there before.
        let at = match (same, last) {
            (Some(_), _) => now,
            (None, Some(last)) => since.max(UtcMs(last.at.0 + 1)).min(now),
            (None, None) => since.min(now),
        };
        let evidence = same.map_or(Evidence::LoginFile, |same| same.evidence.clone());
        let mut link = self.link(login, owned.account.clone(), at, evidence);
        owned.plan.tell(&mut link);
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
        account: AccountId,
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
