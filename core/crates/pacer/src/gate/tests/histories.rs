//! Random histories of one session that asks with no `--model`: what it runs, `/model`, limits
//! that fill and end, the login that changes, spare capacity that comes and goes, and hours with
//! no request. Beside each runs what is true of it, told from the history alone.
//!
//! What has to hold: a wait does not stay silent once the pause that it or the session's file
//! knows of is over, nor beside one that it was begun for. And nobody is let go at a full limit
//! that stops what the session runs, once the request that says so has been stored.

use serde_json::{Value, json};

use super::plain::{long_limit, reading, short_limit};
use super::truth::{Dice, of_seeds};
use super::world::came_of;

const USUAL: std::ops::Range<u64> = 0..400;

const LOGINS: [&str; 2] = ["acme0001-main", "glob0002-side"];
/// The last has no limit of its own.
const MODELS: [&str; 3] = ["claude-opus-5-5", "claude-fable-5-1", "claude-haiku-5-5"];
const OWN: [&str; 2] = ["weekly_scoped|Opus|", "weekly_scoped|Fable|"];

const END: i64 = 5000;
const SLOT: i64 = 900;
/// Between two looks of a wait. Two of them, the look for a request and one for a login is what a
/// wait may take to find something out.
const INTERVAL: i64 = 60;
const SOON: i64 = 2 * INTERVAL + 12;

/// How long after it was made a request is stored, at the longest.
const LATE: i64 = 5;

struct Request {
    made: i64,
    stored: i64,
    model: usize,
}

/// A limit of a login that was full for a while.
struct Full {
    login: usize,
    /// Of one model, by its place in [`MODELS`], or of everything.
    of: Option<usize>,
    from: i64,
    /// By its reset, unless that comes later.
    until: i64,
    resets: i64,
    /// Until that is read.
    read: i64,
}

impl Full {
    fn id(&self) -> String {
        self.of.map_or_else(short_limit, |of| OWN[of].to_owned())
    }

    fn is_open(&self, at: i64) -> bool {
        (self.from..self.until).contains(&at)
    }

    fn stops(&self, models: &[usize], by: By) -> bool {
        match (self.of, models) {
            (None, _) | (_, []) => true,
            (Some(of), [one]) => of == *one,
            (Some(of), several) => by == By::AWait && several.contains(&of),
        }
    }
}

struct History {
    requests: Vec<Request>,
    full: Vec<Full>,
    /// When the login changed, and when Pacer knew that the session went along.
    switch: Option<(i64, i64)>,
    /// When there was spare capacity, and when not, in turn. `None`: nobody named the folder.
    spare: Option<Vec<i64>>,
    /// Somebody else's gates in the middle of a wait.
    gates: Vec<i64>,
    steps: Vec<Value>,
}

/// Whom a full limit stops, as far as is asked.
#[derive(Clone, Copy, PartialEq)]
enum By {
    /// Of several models none, but for a limit of everything (W4).
    AGate,
    /// Any of them, as one that is held to.
    AWait,
}

impl History {
    fn new(seed: u64) -> Self {
        let mut dice = Dice(seed);
        let mut full = vec![];
        for _ in 0..1 + dice.roll(4) {
            let from = dice.between(-600, END - 600);
            // Some between two looks.
            let longest = [60, 2400, 2400][dice.pick(3)];
            let until = from + dice.between(20, longest);
            // Some end otherwise than by the reset that was told.
            let resets = match dice.roll(10) {
                0 => until + 3 * 86_400,
                1 | 2 => until + 3600,
                _ => until,
            };
            full.push(Full {
                login: dice.pick(2),
                of: [None, Some(0), Some(1), Some(1), Some(1)][dice.pick(5)],
                from,
                until,
                resets,
                read: until + dice.between(0, 40),
            });
        }
        // One of a limit at a time.
        full.sort_by_key(|it| (it.login, it.of, it.from));
        full.dedup_by(|next, it| {
            (next.login, next.of) == (it.login, it.of) && next.from <= it.read
        });
        let switch = dice.is(40).then(|| {
            let at = dice.between(0, END);
            (at, at + [0, 0, 3, 30][dice.pick(4)])
        });
        let spare = dice.is(25).then(|| {
            let mut turns: Vec<_> = (0..dice.roll(5)).map(|_| dice.between(0, END)).collect();
            turns.sort_unstable();
            turns
        });

        // Most of what somebody does is about when something else happens.
        let mut news: Vec<i64> = full.iter().flat_map(|it| [it.from, it.until]).collect();
        news.extend(switch.map(|(at, _)| at));
        news.extend(spare.iter().flatten());
        news.retain(|at| (0..END).contains(at));
        let about = |dice: &mut Dice, news: &[i64]| match news {
            [_, ..] if dice.is(70) => news[dice.pick(news.len())] + dice.between(-30, 60),
            _ => dice.between(0, END),
        };
        let begins = about(&mut dice, &news).clamp(5, END - 600);
        let any = |dice: &mut Dice| [0, 1, 1, 2][dice.pick(4)];
        let mut chosen = vec![(i64::MIN, any(&mut dice))];
        for _ in 0..dice.roll(4) {
            let at = match dice.roll(4) {
                0 => begins + dice.between(-10, 10),
                1 => begins + dice.between(0, 900),
                _ => about(&mut dice, &news),
            };
            chosen.push((at, any(&mut dice)));
            news.push(at);
        }
        chosen.sort_unstable();
        let mut asked = vec![begins - dice.between(0, 4)];
        let mut at = dice.between(-5400, 600);
        while at < END {
            asked.push(at);
            at += match dice.is(70) {
                true => dice.between(5, 200),
                false => dice.between(900, 3600),
            };
        }
        // A model that is chosen is mostly for something to ask.
        asked.extend(chosen[1..].iter().map(|(at, _)| at + dice.between(0, 20)));
        if dice.is(50) {
            // It was quiet before that.
            asked.retain(|at| !(begins - 2000..begins - 4).contains(at));
        }
        asked.sort_unstable();
        let requests = asked.into_iter().map(|made| {
            let now = chosen.iter().rev().find(|(at, _)| *at <= made);
            Request {
                made,
                stored: made + dice.between(0, LATE + 1),
                model: match dice.is(5) {
                    true => dice.pick(3),
                    false => now.unwrap().1,
                },
            }
        });
        let requests = requests.collect();
        let gates = (0..dice.roll(5)).map(|_| about(&mut dice, &news));
        let gates = gates.filter(|at| *at > begins).collect();

        let wait = |more: &[&str]| {
            let args = [&["wait", "--interval", "60", "--end-with-parent"], more].concat();
            json!({"args": args})
        };
        let gate = json!({"args": ["gate"]});
        let through = wait(&["--through-next-pause"]);
        let mut steps = match dice.roll(5) {
            0 => vec![gate, wait(&[])],
            1 => vec![gate, wait(&["--until-pause"]), wait(&[])],
            2 => vec![gate, through],
            3 => vec![wait(&["--until-pause"]), wait(&[])],
            _ => vec![through],
        };
        steps.extend(steps.clone());
        steps[0]["at"] = json!(begins);
        Self {
            requests,
            full,
            switch,
            spare,
            gates,
            steps,
        }
    }

    fn login(&self, at: i64) -> usize {
        usize::from(self.switch.is_some_and(|(changed, _)| changed <= at))
    }

    /// The one whose limits Pacer reads for the session.
    fn known(&self, at: i64) -> usize {
        usize::from(self.switch.is_some_and(|(_, known)| known <= at))
    }

    fn has_spare(&self, at: i64) -> bool {
        let turns = self.spare.iter().flatten();
        turns.filter(|turn| **turn <= at).count() % 2 == 0
    }

    /// Of the requests that `counts`: what the session runs, or what it was last seen on, and
    /// whether it is that. As the engine tells it, for a session that is heard with each request.
    fn models(&self, at: i64, counts: impl Fn(&Request) -> bool) -> (Vec<usize>, bool) {
        let requests = self.requests.iter().filter(|it| counts(it));
        let mut requests: Vec<_> = requests.collect();
        requests.sort_by_key(|it| std::cmp::Reverse(it.made));
        let Some(last) = requests.first().map(|it| it.made.div_euclid(SLOT)) else {
            return (vec![], true);
        };
        let now = at.div_euclid(SLOT);
        let is_last = last < now - 1;
        let from = if is_last { last } else { now } - 1;
        let mut models = vec![];
        for request in requests {
            if request.made.div_euclid(SLOT) >= from && !models.contains(&request.model) {
                models.push(request.model);
            }
        }
        (models, is_last)
    }

    fn stored(&self, at: i64) -> (Vec<usize>, bool) {
        self.models(at, |it| it.stored <= at)
    }

    /// Whether a full limit of `login` stops one of `models`.
    fn is_full(&self, at: i64, login: usize, models: &[usize], by: By) -> bool {
        let mut full = self.full.iter();
        full.any(|it| it.login == login && it.is_open(at) && it.stops(models, by))
    }

    /// Whether the session is stopped, by what is stored by then.
    fn is_stopped(&self, at: i64, by: By) -> bool {
        let waits = self.spare.is_some() && !self.has_spare(at);
        waits || self.is_full(at, self.known(at), &self.stored(at).0, by)
    }

    /// The limits are of the login before still.
    fn lags(&self, at: i64) -> bool {
        self.login(at) != self.known(at)
    }

    /// Every moment that something is another way from then on.
    fn moments(&self) -> Vec<i64> {
        let mut all: Vec<i64> = (0..=END / SLOT).map(|nth| nth * SLOT).collect();
        all.extend(self.requests.iter().map(|it| it.stored));
        all.extend(self.full.iter().flat_map(|it| [it.from, it.until, it.read]));
        all.extend(self.switch.iter().flat_map(|(at, known)| [*at, *known]));
        all.extend(self.spare.iter().flatten());
        all.retain(|at| (0..=END).contains(at));
        all.sort_unstable();
        all.dedup();
        all
    }

    fn world(&self, at: i64) -> Value {
        let mut readings = vec![];
        for (nth, login) in LOGINS.into_iter().enumerate() {
            let own = OWN
                .iter()
                .enumerate()
                .map(|(of, id)| (Some(of), (*id).to_owned()));
            let all = [(None, short_limit()), (None, long_limit())];
            for (place, (of, id)) in all.into_iter().chain(own).enumerate() {
                // The short one is it that fills, of those that count everything.
                let mut full = self.full.iter();
                let full = full.find(|it| {
                    let is_it = (it.login, it.of) == (nth, of) && place != 1;
                    is_it && (it.from..it.read).contains(&at)
                });
                let is_full = full.is_some_and(|it| at < it.until || it.resets == it.until);
                let resets = full
                    .filter(|_| is_full)
                    .map_or(at + 4 * 3600, |it| it.resets);
                let used = if is_full { 99 } else { 20 };
                readings.push(reading(login, &id, used, (resets - at).max(0), json!({})));
            }
        }
        let names = |models: Vec<usize>| models.into_iter().map(|it| MODELS[it]).collect();
        let (models, is_last) = self.stored(at);
        let (now, last): (Vec<_>, Vec<_>) = match is_last {
            true => (vec![], names(models)),
            false => (names(models), vec![]),
        };
        let changed = self.switch.filter(|(changed, _)| *changed <= at);
        let ago = changed.map_or(90_000, |(changed, _)| at - changed);
        let login = LOGINS[self.login(at)];
        json!({
            "readings": readings,
            "session": {"account": LOGINS[self.known(at)], "account_since_ago": 9000,
                "models": now, "last_models": last},
            "default_login": {"account": login, "changed_ago": ago},
            "switcher": self.spare.is_some().then(|| json!({"active": &login[..8],
                "holding": true, "running": true, "targets": [], "spare": self.has_spare(at)})),
            "spare": {"folders": self.spare.iter().map(|_| "/w/acme").collect::<Vec<_>>()},
        })
    }

    fn case(&self) -> Value {
        let moments = self.moments().into_iter();
        let mut changes: Vec<_> = moments
            .map(|at| json!({"at": at, "world": self.world(at)}))
            .collect();
        let gates = self.gates.iter();
        changes.extend(gates.map(|at| json!({"at": at, "world": {}, "run": ["gate"]})));
        changes.sort_by_key(|it| it["at"].as_i64());
        json!({
            "name": "history",
            "env": {"CLAUDE_CODE_SESSION_ID": "s-acme", "PACE_FOLDER": "/w/acme/app"},
            "world": self.world(0),
            "changes": changes,
            "parent_ends_at": END,
            "steps": self.steps,
        })
    }

    /// What is wrong with what came of it.
    fn judge(&self, came: &[Value], done: &mut Done) -> Vec<String> {
        let mut wrong = vec![];
        let moments = self.moments();
        let mut began = self.steps[0]["at"].as_i64().unwrap() as f64;
        for (step, came) in self.steps.iter().zip(came) {
            let ended = came["ended"].as_f64().unwrap();
            let (from, to) = (began as i64, ended as i64);
            began = ended;
            let args = step["args"].to_string();
            let mut say =
                |what: &str, at: i64| wrong.push(format!("{args} {from}: {what} at {at}"));
            let held = self.judge_silence(&args, came, &moments, &mut say);
            if to >= END {
                break;
            }
            // At the moment of an answer something can change.
            let is = |by| [to - 1, to, to + 1].map(|at| self.is_stopped(at, by));
            match came["exit"].as_u64().unwrap() {
                0 if args.contains("--until-pause") => {}
                0 => {
                    done.let_go += 1;
                    if is(By::AGate) == [true; 3] && !self.lags(to) {
                        say("let go by what is stored", to);
                    }
                    let holds = |at| {
                        let (login, (models, _)) = (self.known(at), self.stored(at));
                        let mut full = self.full.iter();
                        full.any(|it| {
                            let is_it = it.login == login && held == Some(it.id());
                            is_it && it.is_open(at) && it.stops(&models, By::AWait)
                        })
                    };
                    let left = self
                        .switch
                        .is_some_and(|(_, known)| (from..=to).contains(&known));
                    if [to - 1, to, to + 1].into_iter().all(holds) && !left {
                        say("let go of what it was held by", to);
                    }
                    self.judge_go(from, to, &mut say, done);
                }
                10 | 20 => {
                    done.stopped += 1;
                    if is(By::AWait) == [false; 3] && !self.lags(to) {
                        say("stopped for nothing", to);
                    }
                }
                other => say(&format!("exit {other}"), to),
            }
        }
        wrong
    }

    /// By what it runs in truth: its last request, also one that was made before it asked and is
    /// not stored yet.
    fn judge_go(&self, from: i64, to: i64, say: &mut impl FnMut(&str, i64), done: &mut Done) {
        let asked = from.max(to - LATE);
        let counts = |it: &Request| it.made <= asked || it.stored <= to;
        let (made, _) = self.models(to, counts);
        let last = self.requests.iter().filter(|it| counts(it));
        let Some(last) = last.max_by_key(|it| it.made) else {
            return;
        };
        let stops = |at| self.is_full(at, self.known(at), &[last.model], By::AGate);
        // Half a second before a reset it is over, by the whole seconds that are told.
        if !stops(to + 1) || !stops(asked) || self.lags(to) || self.known(asked) != self.known(to) {
            return;
        }
        match made.len() {
            1 => say("let go at the limit of what it runs", to),
            // It ran another one too in that quarter of an hour, and W4 lets both go.
            _ => done.among_several += 1,
        }
    }

    /// Returns the limit that its file named last.
    fn judge_silence(
        &self,
        args: &str,
        came: &Value,
        moments: &[i64],
        say: &mut impl FnMut(&str, i64),
    ) -> Option<String> {
        let holds = !args.contains("--until-pause");
        // Since when its file says a pause that is over, and says none while there is one.
        let mut since = [None, None];
        let (mut before, mut held) = (None, None);
        for rest in came["rests"].as_array().unwrap() {
            let now = rest[0].as_f64().unwrap() as i64;
            held = rest[1].as_str().map(str::to_owned);
            let is_paused = held.is_some();
            let between = moments
                .iter()
                .copied()
                .filter(|at| before.is_some_and(|before| before < *at) && *at < now);
            let between: Vec<_> = between.chain([now]).collect();
            before = Some(now);
            let all =
                |is: &dyn Fn(i64) -> bool| between.iter().all(|at| !self.lags(*at) && is(*at));
            let is_over = holds && is_paused && all(&|at| !self.is_stopped(at, By::AWait));
            let is_missed = !is_paused && all(&|at| self.is_stopped(at, By::AGate));
            let what = ["silent after the pause", "silent at a pause"];
            for (nth, is_so) in [is_over, is_missed].into_iter().enumerate() {
                match since[nth] {
                    _ if !is_so => since[nth] = None,
                    None => since[nth] = Some(now),
                    Some(began) if now - began > SOON => {
                        say(what[nth], now);
                        since[nth] = None;
                    }
                    Some(_) => {}
                }
            }
        }
        held
    }
}

/// How often it came to what this is about.
#[derive(Debug, Default)]
struct Done {
    let_go: u32,
    stopped: u32,
    /// Let go at the limit of the one that asked, as another model ran beside it (W4).
    among_several: u32,
}

fn play(seed: u64) -> Result<Done, String> {
    let history = History::new(seed);
    let case = history.case();
    let came = came_of(&case);
    let mut done = Done::default();
    let wrong = history.judge(&came, &mut done);
    if wrong.is_empty() {
        return Ok(done);
    }
    let requests = history.requests.iter();
    let requests: Vec<_> = requests
        .map(|it| {
            format!(
                "{}+{} {}",
                it.made,
                it.stored - it.made,
                &MODELS[it.model][7..11]
            )
        })
        .collect();
    let full = history.full.iter();
    let full: Vec<_> = full
        .map(|it| {
            format!(
                "{} {:?} {}..{} ({})",
                it.login, it.of, it.from, it.until, it.resets
            )
        })
        .collect();
    let came: Vec<_> = came
        .iter()
        .map(|it| format!("{} {} {} {}", it["ended"], it["exit"], it["out"], it["err"]))
        .collect();
    Err(format!(
        "seed {seed}: {}\n  asked {requests:?}\n  full {full:?}\n  switch {:?}, spare {:?}, gates \
         {:?}\n  {}",
        wrong.join("; "),
        history.switch,
        history.spare,
        history.gates,
        came.join("\n  ")
    ))
}

#[test]
fn no_wait_sleeps_on_and_nobody_is_let_go_at_what_it_runs() {
    let all = of_seeds(USUAL, play);
    let wrong: Vec<_> = all.iter().filter_map(|it| it.as_ref().err()).collect();
    if let Some(shortest) = wrong.iter().min_by_key(|it| it.len()) {
        let lines: Vec<_> = wrong.iter().filter_map(|it| it.lines().next()).collect();
        let (some, count) = (lines[..lines.len().min(40)].join("\n"), all.len());
        panic!(
            "{} of {count} go wrong:\n{some}\nThe shortest:\n{shortest}",
            lines.len()
        );
    }
    let sum = |of: fn(&Done) -> u32| all.iter().flatten().map(of).sum::<u32>();
    let (let_go, stopped) = (sum(|it| it.let_go), sum(|it| it.stopped));
    let among_several = sum(|it| it.among_several);
    println!(
        "{} histories: let go {let_go}, {among_several} of them at the limit of one of several \
         models; stopped {stopped}",
        all.len()
    );
    let enough = u32::try_from(all.len()).unwrap() / 4;
    assert!(let_go.min(stopped) >= enough, "too little happens");
}
