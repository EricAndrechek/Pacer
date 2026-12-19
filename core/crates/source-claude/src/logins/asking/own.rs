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
        for (nth, (folder, login)) in files.own.iter().enumerate() {
            let name = own_name(nth, folder);
            closed.remove(&name);
            let look = match login {
                Err(NoLogin::Unreadable) if files.is_unsure => continue,
                Err(_) => Look::Gone,
                Ok(login) if nth == 0 => Look::Login(login, files.switched(login, now.at)),
                Ok(login) => Look::Login(login, None),
            };
            let mut seen = kept.own.remove(&name);
            is_new |= Seen::look(&mut seen, look, now);
            if let Some(seen) = &mut seen
                && let Ok(login) = login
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
            let its = logins.find(|(nth, (folder, _))| own_name(*nth, folder) == *name);
            let its = its.and_then(|(_, (_, login))| login.as_ref().ok());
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

/// The server's is.
pub(super) fn is_clock_right(reply: &Reply, now: UtcMs) -> bool {
    let theirs = reply.header("date").and_then(answer::date);
    theirs.is_some_and(|theirs| is_near(theirs, now))
}

fn is_near(one: UtcMs, other: UtcMs) -> bool {
    !is_later(one, other) && !is_later(other, one)
}

/// Of a login in one of Claude Code's folders, in [`Kept::own`]: the ordinary one has none,
/// and that of another does not say where somebody has it.
fn own_name(nth: usize, folder: &Path) -> String {
    match nth {
        0 => String::new(),
        _ => file::hash_of(own_id(folder).as_str()),
    }
}

fn own_id(folder: &Path) -> LoginId {
    LoginId::new(folder.display().to_string())
}
