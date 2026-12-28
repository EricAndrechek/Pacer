//! Claude Code's own logins: whether they are the same as before, and whose they are.

use super::*;

/// So often is written down that a login is still there, if nothing else is.
const NOTED: i64 = 5 * 60 * 1000;

impl Asking {
    /// Looks at them, and tells of what is new. `is_new` if something else is.
    pub(super) fn look_at_own(
        &mut self,
        around: &Around,
        now: UtcMs,
        is_new: bool,
        round: &mut Round,
    ) {
        let is_doubtful = self.kept.is_doubtful(now) && self.is_in_doubt(around, now);
        let was_doubtful = std::mem::replace(&mut self.was_doubtful, is_doubtful);
        if was_doubtful && !is_doubtful {
            let own = self.kept.own.values_mut();
            own.for_each(|seen| seen.set_right(now));
        }
        let at = now;
        let is_new = self.compare(Now { at, is_doubtful }) || is_new;
        // After they were compared, which takes what the last look found there.
        let found = self.files.keychain.found();
        let is_new = is_new
            || found
                .as_ref()
                .is_some_and(|it| self.kept.keychain.as_ref() != Some(it));
        self.kept.keychain = found.or(self.kept.keychain.take());
        let is_new = is_new || was_doubtful != is_doubtful;
        if !is_doubtful {
            self.kept.latest = Some(now);
        }
        if is_new {
            self.tell(around, now, round);
        }
        let is_due = |saved: UtcMs| !(0..NOTED).contains(&(now.0 - saved.0));
        if is_new || self.saved.is_none_or(is_due) {
            self.save(now, round);
        }
    }

    /// Now is earlier than it was. Either the clock was ahead, or it is behind. Says whether
    /// that is still open.
    fn is_in_doubt(&self, around: &Around, now: UtcMs) -> bool {
        // It can have jumped again since then.
        let is_right = self.agreed.is_some_and(|at| is_near(at, now));
        // The store puts back what was told, and does not where it knows better.
        !is_right || self.telling.is_any_later(&(around.links)(), now)
    }

    /// Whether they are those that were there at the last look. Says whether anything is
    /// new.
    fn compare(&mut self, now: Now) -> bool {
        let Self { files, kept, .. } = self;
        let mut is_new = false;
        let mut closed: BTreeSet<_> = kept.own.keys().cloned().collect();
        let is_closed = files.keychain.is_closed() || is_turned_off(files, kept);
        for (nth, own) in files.own.iter().enumerate() {
            let name = own_name(nth, &own.folder);
            closed.remove(&name);
            let seen = kept.own.get(&name);
            // One that was renewed since is there as long as the one before it.
            let since = |login: &Login| {
                let same = seen.filter(|seen| seen.is_there() && seen.is(login));
                same.map_or(login.since, |seen| seen.since)
            };
            let look = match &own.login {
                Err(NoLogin::Unreadable) if files.is_unsure => continue,
                Err(_) if nth == 0 && is_closed => Look::Closed,
                Err(_) => Look::Gone,
                Ok(login) if nth == 0 => {
                    let token = kept.tokens.get(&login.mark.id);
                    let known = token.and_then(|token| token.account.as_ref());
                    let switched = files.switched(login, since(login), known, now.at);
                    Look::Login(login, switched)
                }
                Ok(login) => Look::Login(login, None),
            };
            let mut seen = kept.own.remove(&name);
            is_new |= Seen::look(&mut seen, look, now);
            if let Some(seen) = &mut seen
                && let Ok(login) = &own.login
                && seen.is_of(&login.mark.id)
                && seen.account.is_none()
            {
                let token = kept.tokens.get(&login.mark.id);
                let said = token.and_then(|token| token.account.clone());
                seen.account = said.or_else(|| files.account_of(login));
                is_new |= seen.account.is_some();
            }
            kept.own.extend(seen.map(|seen| (name, seen)));
        }
        for name in closed {
            let mut seen = kept.own.remove(&name);
            is_new |= Seen::look(&mut seen, Look::Closed, now);
            kept.own.extend(seen.map(|seen| (name, seen)));
        }
        is_new
    }

    /// Whose all the logins are, as far as that is known and new.
    pub(super) fn tell(&mut self, around: &Around, now: UtcMs, round: &mut Round) {
        let Self { files, kept, .. } = self;
        let folders = files.places.folders().into_iter();
        let ids = folders.map(|folder| (own_name(1, &folder), own_id(&folder)));
        let ids: BTreeMap<_, _> = ids.collect();
        let mut own = vec![];
        for (name, seen) in &kept.own {
            let login = ids.get(name).cloned();
            if login.is_none() && !name.is_empty() {
                continue;
            }
            let mut logins = files.own.iter().enumerate();
            let its = logins.find(|(nth, own)| own_name(*nth, &own.folder) == *name);
            let its = its.and_then(|(_, own)| own.login.as_ref().ok());
            let its = its.filter(|its| seen.is(its));
            own.push(Holder {
                login,
                account: seen.account.clone().filter(|_| seen.is_there()),
                plan: its.map(|login| login.plan.clone()).unwrap_or_default(),
                since: seen.since,
                nobody_from: seen.nobody_from,
                unnamed_from: match seen {
                    _ if seen.is_gone() => Some(now),
                    _ if seen.is_there() && seen.account.is_none() => Some(seen.since),
                    _ => None,
                },
                is_switched: seen.is_switched,
            });
        }
        let found = files.found(kept);
        let parked = found.iter().flat_map(|found| {
            let names = found.names.iter();
            names.filter_map(move |name| match name {
                Name::Parked(number) => Holder::parked(found, *number),
                _ => None,
            })
        });
        let all: Vec<_> = own.into_iter().chain(parked).collect();
        let links = self.telling.owners(&all, &self.files, around.links, now);
        round.facts.extend(links.into_iter().map(Fact::from));
    }
}

/// Whether the ordinary login was in a keychain at the last look, and now nobody may look
/// there. It is not gone for that.
fn is_turned_off(files: &Files, kept: &Kept) -> bool {
    let id = kept.keychain.as_ref().and_then(|it| it.id.as_deref());
    let id = id.filter(|_| files.keychain.login().is_none());
    let seen = kept.own.get(kept::ORDINARY);
    id.zip(seen).is_some_and(|(id, seen)| seen.had(id))
}

/// The server's is.
pub(super) fn is_clock_right(reply: &Reply, now: UtcMs) -> bool {
    let theirs = reply.header("date").and_then(answer::date);
    theirs.is_some_and(|theirs| is_near(theirs, now))
}

fn is_near(one: UtcMs, other: UtcMs) -> bool {
    !is_later(one, other) && !is_later(other, one)
}

/// Of a login in one of Claude Code's folders, in [`Kept::own`].
fn own_name(nth: usize, folder: &Path) -> String {
    match nth {
        0 => kept::ORDINARY.to_owned(),
        _ => kept::own_name(folder),
    }
}

fn own_id(folder: &Path) -> LoginId {
    LoginId::new(folder.display().to_string())
}
