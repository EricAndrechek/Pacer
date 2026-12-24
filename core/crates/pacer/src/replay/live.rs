//! `pacer forecast-replay --live`: the live estimate between readings, replayed on the store's
//! own history (`core/docs/live-estimate.md`, "The replay").
//!
//! Every five minutes, of each limit and source, the newest reading is taken as the last one,
//! and it is pretended that nothing came after it for a while: the estimate then is scored
//! against the first real reading of the same source and window that came at that age (within
//! a fifth more and a minute), beside the reading itself. The estimate is of that reading's own
//! moment, with what was spent by then: what the gate judges is the estimate of the moment it
//! looks (`--spend-at age` takes what was spent by the age instead, and so reads low by what was
//! spent while the reading was still to come). Rates, the record and the range use
//! only what came before each moment. Only the last 30 days of each limit's own history are
//! scored, and only moments when something was spent here since or the reading moved: when
//! neither, both are right. The stand-down of an hour is left out, so that the table shows
//! what it saves; the others hold.
//!
//! What it prints is in points of limits, added up: no account, no time and no level of any
//! one window.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, VecDeque};
use std::fmt::Write;
use std::rc::Rc;

use pacer_domain::gate::{self, names_match, reach_ms};
use pacer_domain::{AccountId, LimitReading, LimitScope, UtcMs, Zone, same_cycle};
use pacer_engine::Rules;
use pacer_engine::limits::levels_after;
use pacer_forecast::now::{self, Basis, Frozen, Meters, Reading, Rule, Spent};
use pacer_platform_native::process::Stopwatch;
use pacer_ports::{Deriver, StoreResult, Views};
use pacer_store_sqlite::SqliteStore;

use super::{ones, span};

const MINUTE_MS: i64 = 60 * 1000;
const DAY_MS: i64 = 24 * 60 * MINUTE_MS;
/// How long after a reading the estimate is scored.
const AGES_MIN: [i64; 8] = [1, 2, 5, 10, 15, 30, 60, 120];
const EVERY_MS: i64 = 5 * MINUTE_MS;
const HELD_OUT_MS: i64 = 30 * DAY_MS;
/// The shares of misses that a range is tried at; the third is the one the app says.
const HOLDS: [f64; 4] = [0.6, 0.7, 0.8, 0.9];
const SAID: usize = 2;
/// How the gate's L5 pads, by the burn in points an hour.
const BANDS: [(f64, &str); 4] = [
    (20.0, "under 20%/h"),
    (40.0, "20–40%/h"),
    (60.0, "40–60%/h"),
    (f64::MAX, "60%/h and more"),
];
const PAGE: usize = 20_000;

/// What the replay is asked to change from the product, to compare.
#[derive(Debug, Clone, Copy, Default)]
pub struct Switches {
    /// Every source's newest reading is scored, not only the one an estimate is built on.
    pub all_bases: bool,
    /// What was spent is taken at the age scored, not when the reading that scores it came.
    pub spend_at_age: bool,
    /// Each account's limits apart, by a number.
    pub by_account: bool,
}

impl Switches {
    /// `--bases` or `--spend-at`, set to `value`.
    pub fn set(&mut self, name: &str, value: &str) -> Result<(), String> {
        match (name, value) {
            ("bases", "newest") => self.all_bases = false,
            ("bases", "all") => self.all_bases = true,
            ("spend-at", "age") => self.spend_at_age = true,
            ("spend-at", "reading") => self.spend_at_age = false,
            _ => {
                return Err(format!(
                    "--{name} {value} is not one of those its help names."
                ));
            }
        }
        Ok(())
    }

    fn words(&self) -> String {
        let bases = if self.all_bases { "all" } else { "newest" };
        let spend = if self.spend_at_age { "age" } else { "reading" };
        format!("--bases {bases} --spend-at {spend}")
    }
}

/// Of a group, a source and an age.
type Place = (usize, usize, usize);
/// What waits for the next reading of each place, by serial.
type Waiting = HashMap<Place, VecDeque<(u64, Pending)>>;
/// When each is due: the target, the place and the serial.
type Due = BinaryHeap<Reverse<(i64, usize, usize, usize, u64)>>;

/// A limit of one account.
struct Group {
    /// Until it is named.
    kind: Option<String>,
    /// Of the column it is scored in.
    name: String,
    account: AccountId,
    /// The models it counts, where it is one model's: by name.
    models: Option<Vec<String>>,
    length_ms: i64,
    end: UtcMs,
}

/// A reading, as believed, of one group.
struct Read {
    at: UtcMs,
    group: usize,
    percent: f64,
    resets: Option<UtcMs>,
    source: usize,
    step: f64,
}

/// An estimate to score, from a reading frozen at a moment.
struct Pending {
    frozen: Rc<Frozen>,
    target: UtcMs,
    deadline: UtcMs,
    /// The burn the gate saw at the moment, in points an hour.
    burn: f64,
    /// What was spent by the target.
    spent: Option<Spent>,
}

#[derive(Default)]
struct Score {
    moments: usize,
    reading: (f64, usize),
    estimate: (f64, usize),
    stood_down: usize,
    /// Of each of [`HOLDS`]: how many had a range, held the reading, and their widths.
    ranges: [(usize, usize, f64); 4],
    /// Where it stood: how many, each rule's misses by [`Rule::ALL`] and the chosen one's, and
    /// how often the chosen one was over the next reading and under it.
    stood: usize,
    by_rule: [f64; 3],
    chosen: f64,
    uncarried: (f64, usize),
    sides: (usize, usize),
    /// Where it stood: the chosen rule's carry, and the next reading less the estimate and
    /// less the reading, added up.
    carry: f64,
    signed: (f64, f64),
}

/// An estimate that stood, at most 15 minutes after its reading, as the gate's L5 would judge
/// it.
struct Gated {
    /// In points an hour.
    burn: f64,
    /// How far the next reading was over the estimate, and over the reading.
    over: f64,
    over_reading: f64,
    /// Whether it went by the account's own mature rates, which L5 pads no more for.
    own: bool,
}

#[derive(Default)]
struct Kind {
    by_age: [Score; 8],
    gate: Vec<Gated>,
    rules: BTreeMap<&'static str, usize>,
    bases: BTreeMap<&'static str, usize>,
}

pub fn run(
    store: &SqliteStore,
    rules: &Rules,
    now: UtcMs,
    switches: Switches,
) -> StoreResult<String> {
    let watch = Stopwatch::start();
    let mut sources: Vec<String> = vec![];
    let mut groups: Vec<Group> = vec![];
    let mut reads: Vec<Read> = vec![];
    let mut meters: Meters<usize> = Meters::default();
    let plans = plans(store)?;
    let models = store.limit_models()?.value;
    let mut numbers: HashMap<AccountId, usize> = HashMap::new();
    for one in ones(store, now)? {
        let Some(account) = one.limit.account.clone() else {
            continue;
        };
        let next = numbers.len() + 1;
        let number = *numbers.entry(account.clone()).or_insert(next);
        let counts = match (&one.limit.scope, &one.limit.scope_of) {
            (LimitScope::Model, Some(number)) if one.numbered => {
                let seen = models.iter().filter(|it| &it.number == number);
                let seen: Vec<String> = seen.map(|it| it.model.clone()).collect();
                if seen.is_empty() {
                    continue;
                }
                Some(seen)
            }
            (LimitScope::Model, Some(name)) => Some(vec![name.clone()]),
            _ => None,
        };
        let mut history: Vec<LimitReading> = vec![];
        for part in &one.parts {
            history.extend(store.limit_history(part, UtcMs(0))?.value);
        }
        history.sort_by_key(|it| it.at);
        let Some(length_ms) = history.iter().rev().find_map(|it| it.length_ms) else {
            continue;
        };
        let refs: Vec<&LimitReading> = history.iter().collect();
        let group = groups.len();
        let mut end = UtcMs(0);
        for level in levels_after(None, &refs) {
            let told = refs.iter().rfind(|it| it.at == level.at).copied();
            let name = told.map_or("", |it| it.source.as_str());
            let source = match sources.iter().position(|it| it == name) {
                Some(at) => at,
                None => {
                    sources.push(name.to_owned());
                    sources.len() - 1
                }
            };
            let step = told.and_then(|it| it.step).map_or(1.0, |step| step * 100.0);
            end = end.max(level.at);
            reads.push(Read {
                at: level.at,
                group,
                percent: level.percent,
                resets: level.resets,
                source,
                step,
            });
        }
        let kind = format!("{} ({})", one.kind, span(length_ms));
        meters.add(
            group,
            &kind,
            plans.get(&account).map(String::as_str),
            length_ms,
        );
        let kind = match switches.by_account {
            true => Some(format!("{kind}, account {number}")),
            false => Some(kind),
        };
        groups.push(Group {
            kind,
            name: String::new(),
            account,
            models: counts,
            length_ms,
            end,
        });
    }
    reads.sort_by_key(|it| it.at);
    // A limit that ended before the last 30 days is held out on its own last 30, apart.
    let last = groups.iter().map(|it| it.end).max().unwrap_or(now);
    let named: Vec<String> = groups
        .iter_mut()
        .map(|group| {
            let kind = group.kind.take().unwrap_or_default();
            if group.end.0 >= last.0 - DAY_MS {
                return kind;
            }
            format!("{kind}, to {}", Zone::utc().day_of(group.end))
        })
        .collect();
    for (group, name) in groups.iter_mut().zip(named) {
        group.name = name;
    }
    let mut kinds: BTreeMap<String, Kind> = BTreeMap::new();
    let mut of_account: HashMap<AccountId, Vec<usize>> = HashMap::new();
    for (place, group) in groups.iter().enumerate() {
        of_account
            .entry(group.account.clone())
            .or_default()
            .push(place);
    }
    let held_from = groups
        .iter()
        .map(|it| it.end.0 - HELD_OUT_MS)
        .min()
        .unwrap_or(i64::MAX);

    // Of each group, source and age: what is waiting for its next reading.
    let mut waiting: Waiting = HashMap::new();
    let mut serials: HashMap<Place, u64> = HashMap::new();
    let mut due: Due = BinaryHeap::new();
    let mut recent: Vec<VecDeque<gate::Reading>> = groups.iter().map(|_| VecDeque::new()).collect();
    let mut counted = (0usize, 0usize);
    let mut next_read = 0;
    let mut moment = UtcMs(held_from.div_euclid(EVERY_MS) * EVERY_MS);
    let mut requests = store.counted(UtcMs(0)..now, PAGE)?.value;
    let mut next_request = 0;

    // What is due before `at`: the estimates at their targets.
    let settle = |at: i64, due: &mut Due, waiting: &mut Waiting, meters: &Meters<usize>| {
        while let Some(Reverse((target, group, source, age, serial))) = due.peek().copied()
            && target < at
        {
            due.pop();
            let Some(queue) = waiting.get_mut(&(group, source, age)) else {
                continue;
            };
            let Some(base) = queue.front().map(|(it, _)| *it) else {
                continue;
            };
            let Some((_, pending)) = serial
                .checked_sub(base)
                .and_then(|place| queue.get_mut(place as usize))
            else {
                continue;
            };
            pending.spent = meters.spent(&group);
        }
    };

    loop {
        let read_at = reads.get(next_read).map(|it| it.at);
        if next_request >= requests.requests.len()
            && let Some(from) = requests.more_from
        {
            requests = store.counted(from..now, PAGE)?.value;
            next_request = 0;
        }
        let request_at = requests.requests.get(next_request).map(|it| it.request.at);
        let event = match (read_at, request_at) {
            (Some(read), Some(request)) => Some(read.min(request)),
            (read, request) => read.or(request),
        };
        if event.is_none() && moment.0 > now.0 {
            break;
        }
        // A moment, once everything up to it is in.
        if event.is_none_or(|at| at > moment) {
            if switches.spend_at_age {
                settle(moment.0 + 1, &mut due, &mut waiting, &meters);
            }
            meters.advance(moment);
            freeze(
                moment,
                (&groups, &meters, &sources, switches.all_bases),
                &mut recent,
                &mut kinds,
                &mut waiting,
                &mut serials,
                &mut due,
            );
            moment = UtcMs(moment.0 + EVERY_MS);
            continue;
        }
        let Some(at) = event else { break };
        if switches.spend_at_age {
            settle(at.0, &mut due, &mut waiting, &meters);
        }
        if read_at == Some(at) {
            let read = &reads[next_read];
            next_read += 1;
            counted.0 += 1;
            // What waited for this source's next reading.
            for (age, _) in AGES_MIN.iter().enumerate() {
                let Some(queue) = waiting.get_mut(&(read.group, read.source, age)) else {
                    continue;
                };
                while queue.front().is_some_and(|(_, it)| it.target <= read.at) {
                    let Some((_, mut pending)) = queue.pop_front() else {
                        break;
                    };
                    if pending.spent.is_none() {
                        pending.spent = meters.spent(&read.group);
                    }
                    let length = groups[read.group].length_ms;
                    let same = match pending.frozen.resets {
                        Some(end) => end > read.at && same_cycle(read.resets, end, length),
                        None => true,
                    };
                    if read.at <= pending.deadline && same {
                        let kind = kinds.entry(groups[read.group].name.clone()).or_default();
                        score(kind, age, &pending, read.percent);
                    }
                }
            }
            let reading = Reading {
                at: read.at,
                percent: read.percent,
                resets: read.resets,
                source: &sources[read.source],
                step: read.step,
            };
            meters.read(&read.group, &reading);
            let recent = &mut recent[read.group];
            recent.push_back(gate::Reading {
                at: read.at,
                percent: read.percent,
                resets: read.resets,
            });
            let reach = reach_ms(groups[read.group].length_ms);
            while recent.front().is_some_and(|it| it.at.0 < read.at.0 - reach) {
                recent.pop_front();
            }
            continue;
        }
        let one = &requests.requests[next_request];
        next_request += 1;
        counted.1 += 1;
        let (Some(account), Some(model)) = (&one.account, &one.request.model) else {
            continue;
        };
        let Some(cost) = rules.cost(&one.request) else {
            continue;
        };
        let parts = cost.parts().map(|part| part.0 as f64 / 1e9);
        let family = now::family(model.as_str());
        for group in of_account.get(account).into_iter().flatten() {
            let counts = groups[*group]
                .models
                .as_ref()
                .is_none_or(|models| models.iter().any(|it| names_match(it, model.as_str())));
            if counts {
                meters.spend(group, at, &family, &parts);
            }
        }
    }
    let mut out = String::new();
    let _ = writeln!(
        out,
        "The live estimate, replayed: {} readings and {} counted requests in {:.1} s, with {}. \
         The last 30 days held out, and of a limit that ended before them its own last 30.",
        counted.0,
        counted.1,
        watch.time().as_secs_f64(),
        switches.words()
    );
    write(&mut out, &kinds);
    Ok(out)
}

/// The plan each account was last known to be on.
fn plans(store: &SqliteStore) -> StoreResult<HashMap<AccountId, String>> {
    let mut links = store.account_links()?.value;
    links.sort_by_key(|it| it.at);
    let mut plans = HashMap::new();
    for link in links {
        if let (Some(account), Some(plan)) = (link.account, link.plan) {
            plans.insert(account, plan);
        }
    }
    Ok(plans)
}

/// What [`freeze`] looks at: the groups, the meters, the sources and whether every source's
/// newest reading is frozen or only the one an estimate is built on.
type Looked<'a> = (&'a [Group], &'a Meters<usize>, &'a [String], bool);

fn freeze(
    moment: UtcMs,
    (groups, meters, sources, all_bases): Looked<'_>,
    recent: &mut [VecDeque<gate::Reading>],
    kinds: &mut BTreeMap<String, Kind>,
    waiting: &mut Waiting,
    serials: &mut HashMap<Place, u64>,
    due: &mut Due,
) {
    for (place, group) in groups.iter().enumerate() {
        if moment.0 < group.end.0 - HELD_OUT_MS || moment > group.end {
            continue;
        }
        let burn = burn(recent[place].make_contiguous(), moment, group.length_ms);
        let newest = meters.newest_source(&place);
        let bases = meters.sources(&place).into_iter();
        let bases = bases.filter(|(name, _)| all_bases || newest == Some(*name));
        for (name, at) in bases {
            // Nothing could come at any age in time.
            if at.0 + AGES_MIN[7] * MINUTE_MS * 6 / 5 + MINUTE_MS <= moment.0 {
                continue;
            }
            let Some(source) = sources.iter().position(|it| it == name) else {
                continue;
            };
            let Some(frozen) = meters.frozen(&place, name, &HOLDS) else {
                continue;
            };
            if let (Some(rule), Some(basis)) = (frozen.rule(), frozen.basis()) {
                let kind = kinds.entry(group.name.clone()).or_default();
                *kind.rules.entry(rule.word()).or_default() += 1;
                *kind.bases.entry(basis.word()).or_default() += 1;
            }
            let frozen = Rc::new(frozen);
            for (age, minutes) in AGES_MIN.iter().enumerate() {
                let age_ms = minutes * MINUTE_MS;
                let deadline = UtcMs(at.0 + age_ms * 6 / 5 + MINUTE_MS);
                if deadline <= moment {
                    continue;
                }
                let key = (place, source, age);
                let serial = serials.entry(key).or_default();
                let queue = waiting.entry(key).or_default();
                if queue.is_empty() {
                    // Serials count from the front of the queue.
                    *serial = 0;
                }
                let target = UtcMs(at.0 + age_ms);
                queue.push_back((
                    *serial,
                    Pending {
                        frozen: Rc::clone(&frozen),
                        target,
                        deadline,
                        burn,
                        spent: None,
                    },
                ));
                due.push(Reverse((target.0, place, source, age, *serial)));
                *serial += 1;
            }
        }
    }
}

/// The burn the gate sees at `now` (L2): the faster of B1's and B3's, and 0 where neither is
/// known.
fn burn(recent: &[gate::Reading], now: UtcMs, length_ms: i64) -> f64 {
    let burn = gate::burn(recent, now, length_ms);
    let faster = match (burn.half_hour, burn.ten_minutes) {
        (Some(long), Some(short)) => Some(long.max(short)),
        (long, short) => long.or(short),
    };
    faster.unwrap_or(0.0).max(0.0)
}

fn whole(percent: f64) -> f64 {
    (percent + 1e-9).floor()
}

fn score(kind: &mut Kind, age: usize, pending: &Pending, next: f64) {
    let Some(by_then) = &pending.spent else {
        return;
    };
    let frozen = &pending.frozen;
    let (exact, spent) = (frozen.exact(by_then), frozen.spent_since(by_then));
    let (read, next) = (whole(frozen.percent), whole(next));
    if !spent && read == next {
        return;
    }
    let said = whole(exact).min(100.0);
    let one = &mut kind.by_age[age];
    one.moments += 1;
    one.reading.0 += (next - read).abs();
    one.reading.1 += usize::from(next == read);
    one.estimate.0 += (next - said).abs();
    one.estimate.1 += usize::from(next == said);
    if !frozen.stands() {
        one.stood_down += 1;
        return;
    }
    one.stood += 1;
    one.chosen += (next - said).abs();
    one.sides.0 += usize::from(said > next);
    one.sides.1 += usize::from(said < next);
    one.carry += frozen.carry().unwrap_or(0.0);
    one.signed.0 += next - said;
    one.signed.1 += next - read;
    for (place, rule) in Rule::ALL.iter().enumerate() {
        let by = frozen
            .exact_by(*rule, by_then)
            .map_or(said, |it| whole(it).min(100.0));
        one.by_rule[place] += (next - by).abs();
    }
    let bare = frozen
        .uncarried(by_then)
        .map_or(said, |it| whole(it).min(100.0));
    one.uncarried.0 += (next - bare).abs();
    one.uncarried.1 += usize::from(next == bare);
    let age_ms = AGES_MIN[age] * MINUTE_MS;
    for (share, range) in one.ranges.iter_mut().enumerate() {
        if let Some((low, high)) = frozen.range(exact, age_ms, share) {
            range.0 += 1;
            range.1 += usize::from(low <= next && next <= high);
            range.2 += high - low;
        }
    }
    if AGES_MIN[age] <= 15 && spent {
        kind.gate.push(Gated {
            burn: pending.burn,
            over: next - said,
            over_reading: next - read,
            own: frozen.basis() == Some(Basis::Own),
        });
    }
}

fn write(out: &mut String, kinds: &BTreeMap<String, Kind>) {
    let names: Vec<&String> = kinds.keys().collect();
    let _ = writeln!(
        out,
        "\nMean miss in whole points, and how often exactly right: the reading alone, and the \
         estimate.\n"
    );
    let mut head = "| Since the reading |".to_owned();
    let mut line = "| --- |".to_owned();
    for name in &names {
        let _ = write!(head, " {name}: reading | estimate |");
        line.push_str(" --- | --- |");
    }
    let _ = writeln!(out, "{head}\n{line}");
    for (age, minutes) in AGES_MIN.iter().enumerate() {
        let mut row = format!("| {minutes} min |");
        for name in &names {
            let one = &kinds[*name].by_age[age];
            let _ = write!(
                row,
                " {} | {} |",
                mean(one.reading, one.moments),
                mean(one.estimate, one.moments)
            );
        }
        let _ = writeln!(out, "{row}");
    }
    let mut row = "| moments at 15 min (stood down) |".to_owned();
    for name in &names {
        let one = &kinds[*name].by_age[4];
        let _ = write!(row, " {} ({}) | |", one.moments, one.stood_down);
    }
    let _ = writeln!(out, "{row}");

    let _ = writeln!(
        out,
        "\nThe range, where the estimate stood: how often it held the next reading, and its mean \
         width in points, by the share of misses it was cut at ({} is the one said).\n",
        HOLDS[SAID]
    );
    let mut head = "| Since the reading |".to_owned();
    let mut line = "| --- |".to_owned();
    for name in &names {
        for holds in HOLDS {
            let _ = write!(head, " {name} at {holds} |");
            line.push_str(" --- |");
        }
    }
    let _ = writeln!(out, "{head}\n{line}");
    for (age, minutes) in AGES_MIN.iter().enumerate() {
        let mut row = format!("| {minutes} min |");
        for name in &names {
            for (n, held, width) in kinds[*name].by_age[age].ranges {
                if n == 0 {
                    row.push_str(" – |");
                } else {
                    let _ = write!(
                        row,
                        " {:.0}%, {:.1} |",
                        100.0 * held as f64 / n as f64,
                        width / n as f64
                    );
                }
            }
        }
        let _ = writeln!(out, "{row}");
    }

    let _ = writeln!(
        out,
        "\nThe gate: how far the next reading was over the estimate, 95 times in 100, by the \
         burn, at most 15 minutes after a reading; how often it was more than 1, 2 and 3 points \
         over; and the same 95 of the estimates on the account's own mature rates alone, which \
         L5 pads no more for.\n"
    );
    let _ = writeln!(
        out,
        "| Limit | Burn | Moments | Estimate | Reading alone | Over 1 | Over 2 | Over 3 | Own: \
         moments | Own: estimate |\n| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |"
    );
    let ninety_fifth = |mut over: Vec<f64>| {
        over.sort_by(f64::total_cmp);
        let n = over.len();
        over.get((n * 95 / 100).min(n.max(1) - 1)).copied()
    };
    for name in &names {
        let kind = &kinds[*name];
        let mut from = 0.0;
        for (to, band) in BANDS {
            let gated: Vec<&Gated> = kind
                .gate
                .iter()
                .filter(|it| it.burn >= from && it.burn < to)
                .collect();
            from = to;
            let n = gated.len();
            if n == 0 {
                continue;
            }
            let estimate = ninety_fifth(gated.iter().map(|it| it.over).collect());
            let reading = ninety_fifth(gated.iter().map(|it| it.over_reading).collect());
            let share = |points: f64| {
                let over = gated.iter().filter(|it| it.over > points).count();
                format!("{:.1}%", 100.0 * over as f64 / n as f64)
            };
            let own: Vec<f64> = gated.iter().filter(|it| it.own).map(|it| it.over).collect();
            let owned = own.len();
            let point = |it: Option<f64>| it.map_or("–".to_owned(), |it| format!("{it}"));
            let _ = writeln!(
                out,
                "| {name} | {band} | {n} | {} | {} | {} | {} | {} | {owned} | {} |",
                point(estimate),
                point(reading),
                share(1.0),
                share(2.0),
                share(3.0),
                point(ninety_fifth(own))
            );
        }
    }
    let _ = writeln!(
        out,
        "\nEach rule, where the estimate stood: mean miss at 5 and 15 minutes, the rule the \
         record chose, how often that one was over the next reading and under it, its mean \
         carry, and the next reading less the estimate and less the reading, on average.\n"
    );
    let mut head = "| Limit | Since the reading | Moments |".to_owned();
    for rule in Rule::ALL {
        let _ = write!(head, " `{}` |", rule.word());
    }
    let _ = writeln!(
        out,
        "{head} Chosen | Over | Under | Chosen, without the carry | Carry | Signed: estimate | \
         Signed: reading |\n| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- \
         | --- | --- |"
    );
    for name in &names {
        for age in [2, 4] {
            let one = &kinds[*name].by_age[age];
            if one.stood == 0 {
                continue;
            }
            let n = one.stood as f64;
            let mut row = format!("| {name} | {} min | {} |", AGES_MIN[age], one.stood);
            for miss in one.by_rule {
                let _ = write!(row, " {:.2} |", miss / n);
            }
            let (over, under) = one.sides;
            let _ = writeln!(
                out,
                "{row} {:.2} | {:.0}% | {:.0}% | {} | {:.2} | {:+.2} | {:+.2} |",
                one.chosen / n,
                100.0 * over as f64 / n,
                100.0 * under as f64 / n,
                mean(one.uncarried, one.stood),
                one.carry / n,
                one.signed.0 / n,
                one.signed.1 / n
            );
        }
    }
    let _ = writeln!(
        out,
        "\nThe rule each estimate went by, and whose rates, at each moment it stood:\n"
    );
    for name in &names {
        let rules = &kinds[*name].rules;
        let all: usize = rules.values().sum();
        let said: Vec<String> = rules
            .iter()
            .map(|(rule, n)| format!("{rule} {:.0}%", 100.0 * *n as f64 / all.max(1) as f64))
            .collect();
        let bases = &kinds[*name].bases;
        let based: Vec<String> = bases
            .iter()
            .map(|(basis, n)| format!("{basis} {:.0}%", 100.0 * *n as f64 / all.max(1) as f64))
            .collect();
        let _ = writeln!(
            out,
            "- {name}: {}; on {}",
            said.join(", "),
            based.join(", ")
        );
    }
}

fn mean((misses, exact): (f64, usize), n: usize) -> String {
    if n == 0 {
        return "–".to_owned();
    }
    format!(
        "{:.2}, {:.0}%",
        misses / n as f64,
        100.0 * exact as f64 / n as f64
    )
}
