//! Answers that can be long. They are written while they are read, so that a long one takes
//! no more memory than a short one, and whoever reads slowly is in nobody's way.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io;

use pacer_api::{
    Each, LimitReadings, Moment, ReadingRow, SCHEMA_VERSION, WindowIs, percent, public_id,
};
use pacer_domain::{AccountId, LimitReading, UtcMs};
use pacer_ports::Revision;
use serde::Serialize;

use crate::answers::Answers;
use crate::answers::question::{Question, ReadingsQuestion};
use crate::door::Guest;
use crate::http::{self, Line};
use crate::hub::Hub;
use crate::routes::{Refused, Reply, pairs};

const USAGE: &str = "/v1/usage";
const READINGS: &str = "/v1/limits/readings";
pub const PATHS: [&str; 2] = [USAGE, READINGS];

/// Readings taken out of the store at once. Others can ask in between.
const PAGE: usize = 2000;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// Answers one of [`PATHS`].
pub fn answer(
    line: &mut dyn Line,
    hub: &Hub,
    guest: Guest,
    path: &str,
    query: &str,
) -> io::Result<()> {
    let asked = pairs(query);
    let refused = match path {
        USAGE => {
            let used = hub.ask(|answers| {
                let question = Question::read(asked).map_err(Refused::misasked)?;
                answers.used(question)
            });
            match used {
                Ok(used) if guest == Guest::Anybody => {
                    return send(line, hub, &used.without_names().answer());
                }
                Ok(used) => return send(line, hub, &used.answer()),
                Err(reply) => reply,
            }
        }
        _ => match Pages::begin(hub, asked) {
            Ok(pages) => return send(line, hub, &pages.answer()),
            Err(reply) => reply,
        },
    };
    http::write(line, &refused)
}

fn send(line: &mut dyn Line, hub: &Hub, answer: &impl Serialize) -> io::Result<()> {
    let sent = http::write_long(line, answer);
    if let Err(error) = &sent
        && error.kind() == io::ErrorKind::Other
    {
        hub.say(&format!("An answer broke off: {error}."));
    }
    sent
}

/// `/v1/limits/readings`, page by page.
struct Pages<'a> {
    hub: &'a Hub,
    now: UtcMs,
    revision: Revision,
    account: Option<AccountId>,
    from: UtcMs,
    to: UtcMs,
    /// Only these, unless there are none.
    wanted: BTreeSet<String>,
    /// As in the question.
    stretch: Option<i64>,
    first: Page,
    /// Of the readings so far.
    windows: RefCell<BTreeMap<String, WindowIs>>,
}

#[derive(Default)]
struct Page {
    readings: Vec<ReadingRow>,
    more_from: Option<UtcMs>,
}

impl<'a> Pages<'a> {
    /// With the first page: if that cannot be read, there is another answer.
    fn begin(hub: &'a Hub, asked: Vec<(String, String)>) -> Result<Self, Reply> {
        hub.ask(|answers| {
            let question = ReadingsQuestion::read(asked).map_err(Refused::misasked)?;
            let whose = match &question.account {
                Some(word) => Some(answers.whose(word)?.map_err(Refused::misasked)?),
                None => None,
            };
            let time = question.time.moments(answers.zone);
            let (from, to) = time.map_err(Refused::misasked)?;
            // What a clock that was ahead has told is of later.
            let tomorrow = UtcMs(answers.now.0 + 1);
            let mut pages = Self {
                hub,
                now: answers.now,
                revision: answers.keep.told(answers.store)?,
                account: answers.limited(whose.as_ref())?,
                from: from.unwrap_or(UtcMs(answers.now.0 - DAY_MS)),
                to: to.unwrap_or(tomorrow).min(tomorrow),
                wanted: question.windows.into_iter().collect(),
                stretch: question.stretch,
                first: Page::default(),
                windows: RefCell::default(),
            };
            pages.first = pages.page(answers, pages.from)?;
            Ok(pages)
        })
    }

    fn page(&self, answers: &Answers, from: UtcMs) -> Result<Page, Refused> {
        let account = self.account.as_ref();
        let page = answers.store.readings(account, from..self.to, PAGE)?.value;
        let readings = page.readings.iter();
        let mut readings: Vec<_> = readings.filter_map(|it| self.row(answers, it)).collect();
        if let Some(seconds) = self.stretch {
            drop_between(&mut readings, seconds * 1000);
        }
        Ok(Page {
            readings,
            more_from: page.more_from,
        })
    }

    fn row(&self, answers: &Answers, reading: &LimitReading) -> Option<ReadingRow> {
        let window = reading.identity();
        if !self.wanted.is_empty() && !self.wanted.contains(&window) {
            return None;
        }
        let used = reading.amount.used_fraction()?;
        // What is said of a window is what was said of it last.
        let is = WindowIs {
            identity: window.clone(),
            label: answers.names.label(reading),
            group: answers.names.group(reading),
            length_seconds: reading.length_ms.map(|length| length / 1000),
        };
        self.windows.borrow_mut().insert(window.clone(), is);
        Some(ReadingRow {
            window,
            at: Moment(reading.at),
            used_percent: percent(used),
            resets_at: reading.resets.map(Moment),
            source: reading.source.to_string(),
            undated: reading.undated,
        })
    }

    fn answer(&self) -> impl Serialize + '_ {
        let mut more_from = self.first.more_from;
        let first = self.first.readings.iter().cloned().map(Ok);
        let others = std::iter::from_fn(move || {
            let from = more_from?;
            let page = self.hub.ask(|answers| self.page(answers, from));
            Some(match page {
                Ok(page) => {
                    more_from = page.more_from;
                    page.readings.into_iter().map(Ok).collect()
                }
                Err(_) => {
                    more_from = None;
                    vec![Err("the rest could not be read")]
                }
            })
        });
        LimitReadings {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(self.now),
            revision: self.revision.0,
            account: self.account.as_ref().map(|id| public_id(id).to_owned()),
            from: Moment(self.from),
            readings: Each::of(first.chain(others.flatten())),
            windows: Windows(&self.windows),
        }
    }
}

/// Leaves out what is between two others of the same window, in height too, when all three are of
/// one stretch of `length` ms. A line through the rest has every jump, fall and gap of all.
fn drop_between(readings: &mut Vec<ReadingRow>, length: i64) {
    let mut of_window: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (nth, reading) in readings.iter().enumerate() {
        of_window.entry(&reading.window).or_default().push(nth);
    }
    let stretch = |nth: usize| readings[nth].at.0.0.div_euclid(length);
    let level = |nth: usize| readings[nth].used_percent;
    let mut is_between = vec![false; readings.len()];
    for its in of_window.values() {
        for three in its.windows(3) {
            let [before, nth, after] = [three[0], three[1], three[2]];
            is_between[nth] = stretch(before) == stretch(after)
                && (level(before)..=level(after)).contains(&level(nth));
        }
    }
    let mut is_between = is_between.into_iter();
    readings.retain(|_| !is_between.next().unwrap_or_default());
}

/// Known once all readings are written.
struct Windows<'a>(&'a RefCell<BTreeMap<String, WindowIs>>);

impl Serialize for Windows<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.borrow().values())
    }
}

#[cfg(test)]
mod tests;
