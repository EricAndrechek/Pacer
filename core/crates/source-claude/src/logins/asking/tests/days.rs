//! Random days of people who sign in, sign out and switch while the daemon runs or does
//! not, is allowed to look or is not, and hears from the server or does not.

use pacer_domain::{AccountId, AccountLinks, Zone};
use pacer_ports::{PlatformError, Views as _};

use super::*;

const NAMES: [&str; 3] = ["acme", "globex", "initech"];

struct Dice(u64);

impl Dice {
    /// The same for the same number, everywhere.
    fn throw(&mut self, sides: i64) -> i64 {
        // SplitMix64
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mixed = (self.0 ^ self.0 >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let mixed = (mixed ^ mixed >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((mixed ^ mixed >> 31) % sides as u64) as i64
    }
}

/// What can happen besides that people sign in and out and renew their logins.
#[derive(Clone, Copy)]
struct Kind {
    /// The daemon stops and starts, and limits are turned off and on.
    has_gaps: bool,
    has_refusals: bool,
    /// Not every version writes down when a sign-in ends.
    has_ends: bool,
    /// People use one for the first two accounts, and sign in by hand only while somebody
    /// looks: what its log does not have it does not know of.
    has_switcher: bool,
    /// The login is in a keychain, which is locked or slow now and then, or not to be read.
    has_keychain: bool,
    /// What the clock can be ahead by.
    jumps: &'static [i64],
}

struct Days {
    world: World,
    dice: Dice,
    kind: Kind,
    /// What it is by a right clock.
    now: i64,
    ahead: i64,
    /// Who is signed in, and the number of that.
    who: Option<(usize, i64)>,
    count: i64,
    token: String,
    /// What the switcher keeps of the first two, and its log.
    parked: [(String, i64); 2],
    switches: String,
    is_running: bool,
    /// When somebody worked by a clock that was right, and who.
    worked: Vec<(UtcMs, usize)>,
    log: Vec<String>,
}

impl Days {
    fn new(seed: u64, kind: Kind) -> Self {
        let mut days = Self {
            world: match kind.has_keychain {
                true => World::with_keychain(),
                false => World::new(),
            },
            dice: Dice(seed),
            kind,
            now: NOW,
            ahead: 0,
            who: None,
            count: 0,
            token: String::new(),
            parked: [("parked-1".into(), -1), ("parked-2".into(), -2)],
            switches: String::new(),
            is_running: true,
            worked: vec![],
            log: vec![],
        };
        if kind.has_switcher {
            days.world.put(&in_swap("sequence.json"), ROSTER_TEXT);
            for (nth, name) in NAMES.iter().take(2).enumerate() {
                days.world.server.is_of(&days.parked[nth].0, name);
                days.park(nth);
            }
        }
        days.sign_in();
        days.pass();
        days
    }

    fn says(&mut self, what: String) {
        let after = (self.now - NOW) / 1000;
        self.log.push(format!("{after:>7} {what}"));
    }

    fn set_clock(&mut self) {
        self.world.ahead = self.ahead;
        self.world.clock.set(UtcMs(self.now + self.ahead));
    }

    fn sign_in(&mut self) {
        self.count += 1;
        let who = self.dice.throw(3) as usize;
        self.says(format!("{} signs in, {}", NAMES[who], self.count));
        self.who = Some((who, self.count));
        self.write();
    }

    /// Its login with a new token, as it has after a renewal.
    fn write(&mut self) {
        let Some((who, number)) = self.who else {
            return;
        };
        self.count += 1;
        let token = format!("token-{}", self.count);
        self.token.clone_from(&token);
        if self.kind.has_refusals && self.dice.throw(2) == 0 {
            let status = [429, 403, 500, 401][self.dice.throw(4) as usize];
            self.world.server.refuses(&token, status);
            self.says(format!("{token} is refused, {status}"));
        } else {
            self.world.server.is_of(&token, NAMES[who]);
        }
        self.world.sign_in(&token, &self.end_of(number));
    }

    fn end_of(&self, number: i64) -> String {
        let ends = self.kind.has_ends.then(|| whose::sign_in_number(number));
        ends.unwrap_or_default()
    }

    fn park(&self, nth: usize) {
        let email = ["one@acme.example", "two@globex.example"][nth];
        let (token, number) = &self.parked[nth];
        let more = self.end_of(*number);
        self.world.park(nth as u64 + 1, email, token, &more);
    }

    /// The switcher keeps the login that is there, brings another, and writes it down.
    fn switch(&mut self) {
        if let Some((who @ (0 | 1), number)) = self.who {
            self.parked[who] = (self.token.clone(), number);
            self.park(who);
        }
        let to = self.dice.throw(2) as usize;
        let number;
        (self.token, number) = self.parked[to].clone();
        self.who = Some((to, number));
        self.world.sign_in(&self.token, &self.end_of(number));
        self.says(format!("switched to {}, {number}", NAMES[to]));
        if self.is_running && self.dice.throw(3) == 0 {
            self.world.round();
        }
        let now = UtcMs(self.now);
        let (day, minute) = (Zone::utc().day_of(now), Zone::utc().minute_of_day(now));
        let (hour, minute, second) = (minute / 60, minute % 60, now.0 / 1000 % 60);
        self.switches += &format!(
            "{day} {hour:02}:{minute:02}:{second:02},{:03} - INFO - Switched from account 9 to {}\n",
            now.0 % 1000,
            to + 1
        );
        let log = &self.switches;
        self.world.put(&in_swap("claude-swap.log"), log);
    }

    /// Time goes by with the daemon looking, if it runs, and people at work.
    fn pass(&mut self) {
        let step = 1 + self.dice.throw(120_000);
        for _ in 0..=self.dice.throw(12) {
            for _ in 0..self.dice.throw(3) {
                // Nobody signs in and works in one millisecond. Who did so in that of a look
                // would be taken for the one before.
                let at = self.now + 1 + self.dice.throw(step);
                if let Some((who, _)) = self.who.filter(|_| self.ahead == 0) {
                    self.worked.push((UtcMs(at), who));
                }
            }
            self.now += step;
            self.set_clock();
            if self.is_running {
                self.world.round();
            } else if self.dice.throw(4) == 0 {
                self.world.catch_up(&[]); // a command does
            }
        }
        self.says(format!("{step} ms and more pass"));
    }

    fn happens(&mut self) {
        let is_seen = self.is_running && self.world.is_online;
        match self.dice.throw(12) {
            0 | 1 | 4 if self.kind.has_switcher && !is_seen => {}
            9..=11 if self.kind.has_switcher => self.switch(),
            0 | 1 => self.sign_in(),
            2 | 3 => {
                self.says("renewed".into());
                self.write();
            }
            4 => {
                self.says("signs out".into());
                self.who = None;
                self.world.sign_out();
            }
            5 | 6 if self.kind.has_keychain && self.dice.throw(2) == 0 => {
                self.world.may_look = !self.world.may_look;
                self.says(format!("may look: {}", self.world.may_look));
            }
            5 | 6 if self.kind.has_gaps => {
                self.world.is_online = !self.world.is_online;
                self.says(format!("limits {}", self.world.is_online));
            }
            7 | 8 if self.kind.has_gaps => {
                self.is_running = !self.is_running;
                self.world.restart();
                self.says(format!("daemon {}", self.is_running));
            }
            9 | 10 if !self.kind.jumps.is_empty() => {
                let nth = self.dice.throw(self.kind.jumps.len() as i64);
                self.ahead = [0, self.kind.jumps[nth as usize]][usize::from(self.ahead == 0)];
                self.says(format!("{} s ahead", self.ahead / 1000));
                self.set_clock();
            }
            11 if self.kind.has_keychain => {
                let locked = PlatformError::Unavailable("it is locked");
                let slow = PlatformError::TooSlow;
                let (read, find) = match self.dice.throw(6) {
                    0 => (Some(locked), None),
                    1 => (Some(slow), None),
                    2 => (None, Some(slow)),
                    _ => (None, None),
                };
                self.says(format!("reading: {read:?}, finding: {find:?}"));
                let keychain = self.world.keychain.as_ref().unwrap();
                keychain.refuses(read);
                keychain.hides(find);
                self.world.touch_keychain();
            }
            _ => {}
        }
    }

    /// Of those whose work is known, all have to be right.
    fn known(&self) -> Result<usize, String> {
        let stored = self.world.store.account_links().unwrap().value;
        let links = AccountLinks::new(stored.iter().cloned());
        let mut known = 0;
        for (at, who) in &self.worked {
            let request = request(*at);
            let Some(account) = links.account_of(&request) else {
                continue;
            };
            known += 1;
            let account = account.as_str().trim_start_matches("anthropic/");
            if account != NAMES[*who] {
                let after = |at: UtcMs| (at.0 - NOW) as f64 / 1000.0;
                let stored = stored.iter().map(|link| {
                    let name = link.account.as_ref().map_or("", AccountId::as_str);
                    format!("{:>10} {name}", after(link.at))
                });
                let stored: Vec<_> = stored.collect();
                return Err(format!(
                    "{} worked after {} and not {account}\n{}\n\n{}",
                    NAMES[*who],
                    after(*at),
                    self.log.join("\n"),
                    stored.join("\n")
                ));
            }
        }
        Ok(known)
    }
}

fn in_swap(file: &str) -> String {
    format!(".local/share/claude-swap/{file}")
}

fn days(kind: Kind) -> f64 {
    let (mut known, mut all) = (0, 0);
    // `PACER_DAYS=0..5000` for more than each run needs, and `7..8` for one of them.
    let asked = std::env::var("PACER_DAYS").unwrap_or_else(|_| "0..60".into());
    let (first, end) = asked.split_once("..").unwrap();
    let [first, end]: [u64; 2] = [first, end].map(|it| it.parse().unwrap());
    for seed in first..end {
        let mut days = Days::new(seed, kind);
        for _ in 0..12 {
            days.happens();
            days.pass();
            if days.is_running && days.ahead == 0 {
                days.known()
                    .unwrap_or_else(|why| panic!("day {seed}: {why}"));
            }
        }
        // In the end all is well again.
        (days.ahead, days.is_running, days.world.is_online) = (0, true, true);
        days.world.may_look = true;
        if let Some(keychain) = &days.world.keychain {
            keychain.refuses(None);
            keychain.hides(None);
            days.world.touch_keychain();
        }
        days.set_clock();
        for _ in 0..4 {
            days.world.round();
            let now = days.known();
            known += now.unwrap_or_else(|why| panic!("day {seed}, in the end: {why}"));
            all += days.worked.len();
            days.now += 4 * MINUTE;
            days.set_clock();
        }
    }
    // Of a few days it can be anything.
    if end - first < 60 {
        1.0
    } else {
        known as f64 / all as f64
    }
}

const QUIET: Kind = Kind {
    has_gaps: false,
    has_refusals: false,
    has_ends: true,
    has_switcher: false,
    has_keychain: false,
    jumps: &[],
};

#[test]
fn nearly_all_is_known_while_somebody_looks() {
    let known = days(QUIET);
    assert!(known > 0.8, "{known}");
}

#[test]
fn nobody_gets_the_work_of_another_whatever_stops() {
    for (has_ends, has_switcher) in [(true, false), (false, false), (true, true), (false, true)] {
        let known = days(Kind {
            has_gaps: true,
            has_refusals: true,
            has_ends,
            has_switcher,
            ..QUIET
        });
        assert!(known > 0.2, "{has_ends} {has_switcher} {known}");
    }
}

#[test]
fn a_keychain_makes_no_difference_to_whose_the_work_is() {
    let of = |has_gaps| {
        days(Kind {
            has_gaps,
            has_refusals: has_gaps,
            has_keychain: true,
            ..QUIET
        })
    };
    let (quiet, all) = (of(false), of(true));
    assert!(quiet > 0.7 && all > 0.2, "{quiet} {all}");
}

#[test]
fn nobody_gets_the_work_of_another_by_a_wrong_clock() {
    const DAY: i64 = 24 * HOUR;
    for jumps in [&[10 * DAY, 400 * DAY][..], &[-3 * HOUR, -20 * 365 * DAY]] {
        let known = days(Kind {
            has_gaps: true,
            has_refusals: true,
            jumps,
            ..QUIET
        });
        assert!(known > 0.2, "{jumps:?} {known}");
    }
}
