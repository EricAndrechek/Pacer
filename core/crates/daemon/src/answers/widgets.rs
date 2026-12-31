//! What the widgets are drawn from, all of it at once: `core/docs/widget-file.md`.

use std::collections::{BTreeMap, BTreeSet};

use pacer_api::{
    Moment, UNATTRIBUTED, WIDGET_POINTS as POINTS, WIDGETS_VERSION, WidgetAccount, WidgetDay,
    WidgetPoint, WidgetProject, WidgetSession, WidgetWindow, Widgets, percent, public_id, usd,
};
use pacer_domain::{
    AccountId, Day, LimitId, NanoUsd, ProjectId, Slot, SlotSpan, UtcMs, same_cycle,
};
use pacer_engine::limits::LimitNow;
use pacer_engine::{KnownProjects, SessionNow, last_session, sessions_now};
use pacer_ports::{Bucket, Dim, Grain, LiveNow, StoreResult, UsageQuery};

use super::Answers;
use super::accounts::label;
use crate::keep::LATE_MS;

/// As far back as a widget can be set to show.
const DAYS: i64 = 90;
/// As for the gate: what nobody read for this long can have been anything in between.
const GAP_MS: i64 = 30 * 60 * 1000;
/// Or nearly nothing. A limit only rises until it is reset, so with about the same share at both
/// ends no line gets it wrong, and a week that only sessions tell of is one and no row of dots.
const GAP_PERCENT: f64 = 2.0;
const MOST_SESSIONS: usize = 200;

/// Nobody is who made the requests that no account is known for.
type Owner = Option<AccountId>;

#[derive(Debug, Clone, Default)]
struct Used {
    cost: i64,
    tokens: u64,
    models: BTreeMap<String, i64>,
    projects: BTreeMap<String, i64>,
}

type Days = BTreeMap<Owner, BTreeMap<Day, Used>>;

/// How a window filled: the last reading of each [`POINTS`]th of it.
type Points = BTreeMap<i64, WidgetPoint>;

/// The points of every limit's window, and when that one resets.
pub type Filled = BTreeMap<LimitId, (UtcMs, Points)>;

/// What is the same all day, and slow to find out.
pub struct Past {
    /// When today began: not the date, as a computer can change its time zone.
    pub midnight: Slot,
    /// Of the days before it.
    days: Days,
    /// The last session of each, as it was then. Whoever does something today has another.
    sessions: BTreeMap<Owner, SessionNow>,
}

#[cfg(test)]
impl Past {
    /// With nothing in it: for what keeps one.
    pub(crate) fn of_nothing(midnight: Slot) -> Self {
        Self {
            midnight,
            days: Days::new(),
            sessions: BTreeMap::new(),
        }
    }
}

impl Answers<'_> {
    /// All that any widget draws.
    pub fn widgets(&self) -> StoreResult<Widgets> {
        let today = self.today();
        let known = self.keep.accounts(self.store, self.now)?;
        let mut projects = self.keep.projects(self.store, None)?;
        // Whose limits a widget shows that was not told of an account.
        let active = self.limited(None)?;
        let active = active.as_ref();

        let mut owners: Vec<Owner> = known.heard.keys().cloned().map(Some).collect();
        owners.sort_by_key(|owner| owner.as_ref() != active);
        owners.push(None);

        let midnight = self.zone.slots_of(today).from;
        let past = self.keep.past(self.store, midnight, || {
            let first = self.zone.slots_of(Day(today.0 - DAYS + 1)).from;
            let mut sessions = BTreeMap::new();
            for owner in &owners {
                if let Some(last) = self.last_of(owner, UtcMs(0))? {
                    sessions.insert(owner.clone(), last);
                }
            }
            Ok(Past {
                midnight,
                days: self.by_day(first, midnight, &projects)?,
                sessions,
            })
        })?;
        let mut now = self.by_day(midnight, Slot(i64::MAX), &projects)?;
        let limits = self.keep.limits(self.store, self.now)?;
        let shown: Vec<&LimitNow> = limits.iter().collect();
        let lives = self.lives(self.asking(&limits).as_ref(), &shown);
        let lives: BTreeMap<LimitId, LiveNow> = limits
            .iter()
            .zip(lives)
            .filter_map(|(limit, live)| Some((limit.reading.limit(), live?)))
            .collect();
        let (revision, mut before) = self.keep.take_filled(self.store)?;
        let mut filled = Filled::new();

        let mut accounts = Vec::new();
        let mut used = BTreeSet::new();
        for owner in &owners {
            let mut days = past.days.get(owner).cloned().unwrap_or_default();
            let session = match now.remove(owner) {
                Some(now) => {
                    days.extend(now);
                    self.last_of(owner, midnight.start())?
                }
                None => past.sessions.get(owner).cloned(),
            };
            used.extend(days.values().flat_map(|day| day.projects.keys().cloned()));
            let its = limits.iter().filter(|it| it.reading.account == *owner);
            let windows = self.widget_windows(its, &lives, &mut before, &mut filled)?;
            if owner.is_none() && days.is_empty() && windows.is_empty() {
                continue;
            }
            accounts.push(WidgetAccount {
                id: owner.as_ref().map_or(UNATTRIBUTED, public_id).to_owned(),
                label: label(owner.as_ref(), &known),
                windows,
                session: session.map(|it| self.widget_session(&it)).transpose()?,
                days: days
                    .into_iter()
                    .map(|(day, used)| drawn(day, used))
                    .collect(),
            });
        }
        self.keep.leave_filled(revision, filled);
        // One that is new since they were read.
        if let Some(new) = used.iter().find(|id| !projects.has(id)) {
            projects = self.keep.projects(self.store, Some(&ProjectId::new(new)))?;
        }
        let mut named: Vec<_> = used.iter().map(|id| named(&projects, id)).collect();
        named.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        Ok(Widgets {
            version: WIDGETS_VERSION,
            active_account_id: active.map(|account| public_id(account).to_owned()),
            accounts,
            projects: named,
        })
    }

    fn by_day(&self, from: Slot, to: Slot, projects: &KnownProjects) -> StoreResult<Days> {
        let rows = self.store.usage(&UsageQuery {
            span: Some(SlotSpan { from, to }),
            grain: Grain::Day,
            zone: self.zone.clone(),
            by: vec![Dim::Account, Dim::Model, Dim::Project],
            folded: projects.folded(),
            ..UsageQuery::default()
        })?;
        let mut days = Days::new();
        for row in rows.value {
            let (Bucket::Day(day), Ok([account, model, project])) =
                (row.bucket, <[_; 3]>::try_from(row.by))
            else {
                continue;
            };
            let its = days.entry(account.map(AccountId::new)).or_default();
            let used = its.entry(day).or_default();
            let cost = row.usage.cost.all().0;
            used.cost += cost;
            used.tokens += row.usage.tokens.all();
            for (id, all) in [(model, &mut used.models), (project, &mut used.projects)] {
                if let Some(id) = id {
                    *all.entry(id).or_default() += cost;
                }
            }
        }
        Ok(days)
    }

    /// The session that did something for this account last, since `since` or ever.
    fn last_of(&self, owner: &Owner, since: UtcMs) -> StoreResult<Option<SessionNow>> {
        if let Some(account) = owner {
            return last_session(self.store, Some([account.clone()].into()), self.now);
        }
        // No filter can name what is not known.
        let last = sessions_now(self.store, since, MOST_SESSIONS)?;
        Ok(last.into_iter().find(|session| session.account.is_none()))
    }

    fn widget_session(&self, session: &SessionNow) -> StoreResult<WidgetSession> {
        let place = self.place(session.project.as_ref())?;
        Ok(WidgetSession {
            project: place.map(|place| place.name),
            model: session.top_model.as_ref().map(ToString::to_string),
            cost_usd: usd(session.usage.cost.all()),
            total_tokens: session.usage.tokens.all(),
            first_active_at: Moment(session.first),
            last_active_at: Moment(session.last),
        })
    }

    fn widget_windows<'l>(
        &self,
        limits: impl Iterator<Item = &'l LimitNow>,
        lives: &BTreeMap<LimitId, LiveNow>,
        before: &mut Filled,
        filled: &mut Filled,
    ) -> StoreResult<Vec<WidgetWindow>> {
        let mut windows = Vec::new();
        for limit in limits {
            let LimitNow {
                reading, window, ..
            } = limit;
            let place = self.names.place(reading);
            let id = reading.limit();
            let live = lives.get(&id);
            let mut points = vec![];
            // Without it, it has not begun.
            if let Some(resets) = reading.resets {
                // Two readings of one window can be some seconds apart about it. The first one
                // counts, so that no reading changes places.
                let same = before.remove(&id);
                let same = same.filter(|(was, _)| same_cycle(Some(*was), resets, window.length_ms));
                let (resets, mut its) = same.unwrap_or_else(|| (resets, Points::new()));
                self.fill(&id, resets, window.length_ms, &mut its)?;
                points = its.values().cloned().collect();
                filled.insert(id, (resets, its));
            }
            let window = WidgetWindow {
                identity: reading.identity(),
                label: self.names.label(reading),
                group: self.names.group(reading),
                scoped: place.is_none(),
                is_active: reading.binding,
                length_seconds: window.length_ms / 1000,
                used_percent: window.percent,
                resets_at: reading.resets.map(Moment),
                sampled_at: Moment(self.last_said(limit).at),
                points,
                live_percentage: live.map(|live| live.percent),
                live_is_estimate: live.map(|live| live.is_estimate),
                live_until: live.map(|live| Moment(live.until)),
            };
            windows.push(((place.is_none(), place), window));
        }
        windows.sort_by(|(a, x), (b, y)| (a, &x.identity).cmp(&(b, &y.identity)));
        Ok(windows.into_iter().map(|(_, window)| window).collect())
    }

    /// Adds to `points` what was read since. There can be ten thousand readings in a week.
    fn fill(
        &self,
        limit: &LimitId,
        resets: UtcMs,
        length: i64,
        points: &mut Points,
    ) -> StoreResult<()> {
        let start = resets.0 - length;
        let each = (length / POINTS).max(1);
        // One that is told later than this is not drawn.
        let from = points.last_entry().map_or(0, |last| {
            (last.get().at.0.0 - LATE_MS - start)
                .div_euclid(each)
                .max(0)
        });
        points.split_off(&from);
        let since = UtcMs(start + from * each);
        for reading in self.store.limit_history(limit, since)?.value {
            let is_its = reading.at <= self.now && same_cycle(reading.resets, resets, length);
            let Some(used) = reading.amount.used_fraction().filter(|_| is_its) else {
                continue;
            };
            let used_percent = percent(used);
            let last = points.values().next_back();
            // It can be older than it was heard. Only a higher level is news then.
            if reading.undated && last.is_some_and(|last| used_percent <= last.used_percent) {
                continue;
            }
            let nth = (reading.at.0 - start).div_euclid(each);
            let at = Moment(reading.at);
            let after_gap = last.is_some_and(|last| is_gap(last, at, used_percent))
                || points.get(&nth).is_some_and(|point| point.after_gap);
            points.insert(
                nth,
                WidgetPoint {
                    at,
                    used_percent,
                    after_gap,
                },
            );
        }
        Ok(())
    }
}

/// The app breaks its own lines at the same places (`ReadingCoverage`).
fn is_gap(last: &WidgetPoint, at: Moment, used_percent: f64) -> bool {
    at.0.0 - last.at.0.0 > GAP_MS && (used_percent - last.used_percent).abs() >= GAP_PERCENT
}

fn drawn(date: Day, used: Used) -> WidgetDay {
    let dollars = |cost: i64| usd(NanoUsd(cost));
    let models = used.models.into_iter();
    let projects = used.projects.into_iter();
    WidgetDay {
        date,
        cost_usd: dollars(used.cost),
        total_tokens: used.tokens,
        models: models.map(|(id, cost)| (id, dollars(cost))).collect(),
        projects: projects
            .map(|(id, cost)| (number(&id), dollars(cost)))
            .collect(),
    }
}

fn named(projects: &KnownProjects, id: &str) -> WidgetProject {
    let name = super::sessions::name(projects, id);
    WidgetProject {
        id: number(id),
        // The id says where it is, which is nobody's business here.
        name: name.unwrap_or_else(|| id.rsplit(['/', '\\']).next().unwrap_or_default().to_owned()),
    }
}

/// What stands for a project in the file, the same one each time: there can be a path in its
/// id. This is FNV-1a, as the standard library does not promise that its own hash stays. It is
/// written once for each project and day, so there is no more of it than tells thousands apart.
fn number(id: &str) -> String {
    let hash = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{:012x}", (hash >> 48) ^ (hash & 0xffff_ffff_ffff))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gap_is_long_and_hides_a_rise() {
        let last = WidgetPoint {
            at: Moment(UtcMs(0)),
            used_percent: 40.0,
            after_gap: false,
        };
        let is_gap = |after_ms, percent| is_gap(&last, Moment(UtcMs(after_ms)), percent);
        assert!(is_gap(GAP_MS + 1, 42.0));
        assert!(!is_gap(GAP_MS, 42.0));
        assert!(!is_gap(GAP_MS * 48, 41.9));
        // The provider took something back.
        assert!(is_gap(GAP_MS + 1, 38.0));
    }

    #[test]
    fn a_project_has_the_same_number_in_every_pacer() {
        // From the authors of FNV-1a, folded as they say to: "foobar" is 85944171f73967e8.
        assert_eq!(number("foobar"), "4171f739e27c");
        assert_eq!(number("foobaz").len(), 12);
    }
}
