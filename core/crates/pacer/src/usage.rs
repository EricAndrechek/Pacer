//! `pacer usage`.

mod json;
mod notes;
mod table;

use std::time::Duration;

use pacer_domain::{UtcMs, Zone};
use pacer_engine::missing::missing;
use pacer_engine::usage::{Question, Report, UsageError, usage};
use pacer_engine::{NEVER, Work};
use pacer_platform_native::{SystemClock, local_zone};
use pacer_ports::{Clock, Dim, Grain, WriterRole};

use crate::args::{By, UsageArgs};
use crate::open::Pacer;
use crate::span::{Span, span};
use crate::{Failure, online};
use notes::Lacks;

pub use notes::{Note, left_out};

pub use table::{fit, grouped, plain};

/// Two commands at once are usually a script's. The second is done as soon as the
/// first, and after this long it answers from what is there and says so.
pub const PATIENCE: Duration = Duration::from_secs(10);

/// For folders nobody has looked at. A question about projects is worth a wait;
/// any other is answered as well without.
const LOOKING: Duration = Duration::from_millis(500);
pub const LOOKING_FOR_PROJECTS: Duration = Duration::from_secs(5);

/// Before any agent, 2020-01-01: no change of the clocks before it is asked for.
const LONG_AGO: UtcMs = UtcMs(1_577_836_800_000);
const DAY: i64 = 24 * 60 * 60 * 1000;

/// An answer and what was asked, ready to be written out.
struct Answer<'a> {
    report: &'a Report,
    by: &'a [By],
    span: Span,
    notes: &'a [Note],
    agent_name: &'a dyn Fn(&str) -> Option<&'a str>,
}

/// This computer's, right for any day of use until a day after `now`.
pub fn zone(now: UtcMs) -> Zone {
    local_zone(LONG_AGO, UtcMs(now.0 + 2 * DAY))
}

pub fn run(asked: &UsageArgs) -> Result<String, Failure> {
    let now = SystemClock.now();
    let zone = zone(now);
    // Before anything is opened: a command that makes no sense leaves no trace.
    let today = zone.day_of(now);
    let span = span(asked, today)?;
    let by = match &asked.by[..] {
        [] => &[By::Day][..],
        by => by,
    };
    let question = question(asked, by, span, zone);
    let about_projects = question.by.contains(&Dim::Project)
        || question.only.iter().any(|(dim, _)| *dim == Dim::Project);

    let pacer = Pacer::for_usage()?;
    let fresh = pacer.catch_up(&Work {
        agents: &pacer.agents,
        writer: WriterRole::Command,
        changed: None,
        pushed: &[],
        stopping: &NEVER,
        patience: PATIENCE,
        looking: if about_projects {
            LOOKING_FOR_PROJECTS
        } else {
            LOOKING
        },
    });
    let report = usage(pacer.store.as_ref(), &question).map_err(failure)?;
    let missing = missing(pacer.store.as_ref(), question.span(), now);
    let mut missing = missing.map_err(|error| failure(error.into()))?;
    // Of one that was not asked about nothing is missing here.
    let is_of_another = |agent: &str| {
        let mut only = report.only.iter();
        only.any(|(dim, names)| *dim == Dim::Provider && names.iter().all(|it| it.id != agent))
    };
    missing
        .unknown
        .retain(|it| !is_of_another(it.agent.as_str()));
    let mut notes = notes::notes(&fresh, &missing, &pacer, &question.zone, about_projects);
    let last = span.map_or(today, |(_, last)| last.min(today));
    let checked = pacer.prices().checked();
    let can_ask = online::CAN;
    notes.extend(notes::old_prices(checked, last, today, &report, can_ask));
    let answer = Answer {
        report: &report,
        by,
        span,
        notes: &notes,
        agent_name: &|id| pacer.agent_name(id),
    };
    Ok(if asked.json {
        json::write(&answer)
    } else {
        table::write(&answer, asked.top)
    })
}

fn question(asked: &UsageArgs, by: &[By], span: Span, zone: Zone) -> Question {
    let grain = by.iter().find_map(|by| match by {
        By::Day => Some(Grain::Day),
        By::Month => Some(Grain::Month),
        By::Of(_) => None,
    });
    let dims = by.iter().filter_map(|by| match by {
        By::Of(dim) => Some(*dim),
        _ => None,
    });
    Question {
        days: span,
        grain: grain.unwrap_or(Grain::Whole),
        zone,
        by: dims.collect(),
        only: asked.only.clone(),
    }
}

/// How many names to offer when one is wrong.
const OFFERED: usize = 8;

fn failure(error: UsageError) -> Failure {
    match error {
        UsageError::Store(error) => {
            Failure::no_answer(format!("The store could not be read: {error}."))
        }
        UsageError::NoSuch { dim, word, known } => {
            let kind = By::Of(dim).word();
            let others = known.len().saturating_sub(OFFERED);
            let mut some: Vec<_> = known
                .iter()
                .take(OFFERED)
                .map(|name| table::plain(name))
                .collect();
            if others > 0 {
                some.push(format!("{others} more"));
            }
            let word = table::plain(&word);
            Failure::misused(if some.is_empty() {
                format!("There is no {kind} “{word}”, and none other: no {kind} is known yet.")
            } else {
                format!("There is no {kind} “{word}”. There is {}.", some.join(", "))
            })
        }
    }
}
