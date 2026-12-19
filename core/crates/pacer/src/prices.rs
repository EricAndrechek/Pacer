//! The price list that costs are counted by: the one this program came with, and parts of a
//! newer one where that was fetched. Only the daemon fetches one. It is a file in Pacer's
//! data folder then, which every command reads.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use pacer_domain::price::{PriceFile, PriceFileError};
use pacer_domain::{Day, UtcMs, Zone};
use pacer_engine::{Rules, price_list};
use pacer_ports::{NetworkError, Question, Web};

/// A newer price list than the one this build carries, if one was saved.
pub const FILE: &str = "prices.json";

/// Our own site, and the same file where it is made, for when that does not answer.
const ADDRESSES: [&str; 2] = [
    "https://pacer.andrechek.com/price-history.json",
    "https://raw.githubusercontent.com/EricAndrechek/Pacer/main/site/public/price-history.json",
];
/// The job that looks for new prices runs as often.
pub const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// It has 70 KB in 2026.
const LONGEST: u64 = 8 << 20;
const PATIENCE: Duration = Duration::from_secs(60);

/// When it changed last and how long it is.
type Mark = Option<(Option<SystemTime>, u64)>;

pub struct Saved {
    file: PathBuf,
    seen: Mutex<Seen>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Seen {
    mark: Mark,
    checked: Option<UtcMs>,
    broken: Option<PriceFileError>,
}

impl Saved {
    /// And the rules to count by.
    pub fn read(data: &Path) -> (Self, Rules) {
        let file = data.join(FILE);
        let mark = mark(&file);
        let (prices, broken) = price_list(fs::read_to_string(&file).ok().as_deref());
        let seen = Seen {
            mark,
            checked: prices.checked(),
            broken,
        };
        let seen = Mutex::new(seen);
        (Self { file, seen }, Rules::new(&prices))
    }

    /// Whoever goes on working for days calls this before each time that something is taken
    /// in: two that count by different prices would each count anew what the other did.
    pub fn look_again(&self, rules: &Rules) {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        let mark = mark(&self.file);
        if mark == seen.mark {
            return;
        }
        let (prices, broken) = price_list(fs::read_to_string(&self.file).ok().as_deref());
        *seen = Seen {
            mark,
            checked: prices.checked(),
            broken,
        };
        rules.count_by(&prices);
    }

    fn seen(&self) -> Seen {
        *self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The day the prices were last compared with what providers publish, as the list says.
    pub fn checked(&self) -> Option<Day> {
        let at = self.seen().checked;
        at.map(|at| Zone::utc().day_of(at))
    }

    /// Why the file could not be used, if so.
    pub fn broken(&self) -> Option<PriceFileError> {
        self.seen().broken
    }
}

fn mark(file: &Path) -> Mark {
    let about = fs::metadata(file).ok()?;
    Some((about.modified().ok(), about.len()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched {
    /// There is another file now. What in it could not be used, if anything.
    New(Option<String>),
    /// What is there is the newest.
    Same,
    /// Neither place answered with one, and why the first did not.
    NoAnswer(String),
    /// As far as no server at all was there.
    NoServer(String),
    /// There is a newer one, but the file cannot be written.
    NotSaved(std::io::ErrorKind),
}

/// Gets the list from the first place that has one which can be believed, and puts it in
/// the place of the one that is there if it is newer.
pub fn fetch(web: &dyn Web, data: &Path, now: UtcMs) -> Fetched {
    let file = data.join(FILE);
    let saved_text = fs::read_to_string(&file).ok();
    let saved = saved_text.as_deref().map(PriceFile::read);
    let saved = saved.and_then(Result::ok);
    let (used, _) = price_list(saved_text.as_deref());
    let mut trouble = None;
    for url in ADDRESSES {
        let got = get(web, url).and_then(|text| {
            let new = PriceFile::read(&text).map_err(Trouble::List)?;
            let replaces = new.replaces(saved.as_ref(), &used, now);
            Ok((replaces.map_err(Trouble::List)?, new, text))
        });
        let (replaces, new, text) = match got {
            Ok(got) => got,
            Err(why) => {
                trouble.get_or_insert(why);
                continue;
            }
        };
        // One that nobody can read is in the way of every command.
        let is_broken = saved_text.is_some() && saved.is_none();
        if !replaces && !is_broken {
            return Fetched::Same;
        }
        if let Err(error) = replace(&file, &text) {
            return Fetched::NotSaved(error.kind());
        }
        let bad = new.skipped().unreadable;
        return Fetched::New((bad > 0).then(|| {
            format!("{bad} entries of the new price list could not be read and are left out.")
        }));
    }
    use NetworkError::{NotSecure, TooSlow, Unreachable};
    match trouble {
        Some(Trouble::Network(error @ (Unreachable | TooSlow | NotSecure))) => {
            Fetched::NoServer(error.to_string())
        }
        Some(Trouble::Network(error)) => Fetched::NoAnswer(error.to_string()),
        Some(Trouble::List(error)) => Fetched::NoAnswer(format!("what the server sent is {error}")),
        None => Fetched::NoAnswer(String::new()),
    }
}

enum Trouble {
    Network(NetworkError),
    List(PriceFileError),
}

fn get(web: &dyn Web, url: &str) -> Result<String, Trouble> {
    let reply = web.ask(&Question {
        url,
        token: None,
        headers: &[("accept", "application/json")],
        longest: LONGEST,
        patience: PATIENCE,
    });
    let reply = reply.map_err(Trouble::Network)?;
    if reply.status != 200 {
        return Err(Trouble::Network(NetworkError::Status(reply.status)));
    }
    let text = String::from_utf8(reply.body);
    text.map_err(|_| Trouble::List(PriceFileError::NotAPriceFile))
}

/// At once, so that no command reads half of one.
fn replace(file: &Path, text: &str) -> std::io::Result<()> {
    let new = file.with_extension("json.new");
    let written = fs::write(&new, text).and_then(|()| fs::rename(&new, file));
    if written.is_err() {
        let _ = fs::remove_file(&new);
    }
    written
}

#[cfg(test)]
mod tests;
