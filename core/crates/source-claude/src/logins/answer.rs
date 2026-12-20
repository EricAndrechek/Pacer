//! What the server says of an account's limits when it is asked, and what claude-swap
//! wrote down of its own answers, as readings.
//!
//! The answer has the account's windows by name, `{"utilization": 39, "resets_at": …}`,
//! and beside them a list `limits`, which has the same ones and those of single models.
//! Nothing of it is documented. So whatever looks like a limit is one, also by a name that
//! nobody has seen, and what is not understood is kept beside the first reading.

use pacer_domain::{
    AccountId, Amount, AtEnd, Extras, LimitReading, LimitScope, SourceId, UtcMs, WriterId,
};
use serde_json::{Map, Value};

use super::switcher::Told;
use crate::provider;
use crate::readings::windows::Window;
use crate::transcript::time;

/// How our own questions are called in what they brought.
const ASKED: &str = "usage-endpoint";
const SWITCHER: &str = "claude-swap";

/// What is paid for beyond the plan. It looks like a limit and is none to pace by: a
/// budget of which much is used stops nobody who has room in their plan.
const EXTRA: &str = "extra_usage";
const LIST: &str = "limits";

/// The same windows under the names that the list has for them.
const IN_LIST: [(&str, &str); 2] = [("session", "five_hour"), ("weekly_all", "seven_day")];

const LONGEST_WORD: usize = 40;
/// Of what is kept without being understood.
const LONGEST_KEPT: usize = 400;
const MOST_KEPT: usize = 20;

/// Of whom, and by whom it was read.
pub struct Heard<'a> {
    pub writer: &'a WriterId,
    pub account: Option<&'a AccountId>,
    pub at: UtcMs,
}

/// `None` for an answer in which nothing is as it should be.
pub fn read(body: &[u8], heard: &Heard) -> Option<Vec<LimitReading>> {
    let answer: Map<String, Value> = serde_json::from_slice(body).ok()?;
    let is_about_limits = |name: &str| name == LIST || IN_LIST.iter().any(|(_, it)| *it == name);
    if !answer.keys().any(|name| is_about_limits(name)) {
        return None;
    }
    let mut readings = vec![];
    let mut beside = Extras::default();
    let mut kept = 0;
    for (name, value) in &answer {
        match value {
            Value::Object(window) if name != EXTRA && window.contains_key("utilization") => {
                let window = Window::from_words(name, None);
                let level = level(value, "utilization");
                readings.extend(level.map(|level| heard.reading(ASKED, window, level)));
            }
            Value::Null => {}
            _ if name == LIST => {}
            value if kept < MOST_KEPT && keep(&mut beside, name, value) => kept += 1,
            _ => {}
        }
    }
    let listed = answer.get(LIST).and_then(Value::as_array);
    for item in listed.into_iter().flatten() {
        let Some(reading) = heard.listed(item) else {
            continue;
        };
        match readings
            .iter_mut()
            .find(|known| known.limit() == reading.limit())
        {
            // Said twice. The list says a little more.
            Some(known) => {
                known.extras = reading.extras;
                (known.binding, known.severity) = (reading.binding, reading.severity);
            }
            None => readings.push(reading),
        }
    }
    let extra = answer.get(EXTRA).and_then(|extra| extra.get("is_enabled"));
    let at_end = match extra.and_then(Value::as_bool) {
        Some(true) => vec![AtEnd::Budget, AtEnd::Blocked],
        Some(false) => vec![AtEnd::Blocked],
        None => vec![],
    };
    for reading in &mut readings {
        reading.at_end.clone_from(&at_end);
    }
    if let Some(first) = readings.first_mut() {
        beside.append(&mut first.extras);
        first.extras = beside;
    }
    Some(readings)
}

/// What claude-swap heard, as of when it heard it.
pub fn shared(windows: &[Told], heard: &Heard) -> Vec<LimitReading> {
    let readings = windows.iter().filter_map(|told| {
        let window = match told.is_model {
            true => Window::of_model(&told.name, &told.name),
            // It has its own names beside the server's, for what is no window.
            false => {
                Some(Window::from_words(&told.name, None)).filter(|it| it.length_ms.is_some())?
            }
        };
        let level = (share(told.percent)?, told.resets);
        Some(heard.reading(SWITCHER, window, level))
    });
    readings.collect()
}

type Level = (f64, Option<UtcMs>);

impl Heard<'_> {
    fn listed(&self, item: &Value) -> Option<LimitReading> {
        let kind = text(item.get("kind"))?;
        let level = level(item, "percent")?;
        let scope = item.get("scope");
        let model = scope.and_then(|scope| scope.get("model"));
        let model = |name: &str| text(model.and_then(|model| model.get(name)));
        let (id, name) = (model("id"), model("display_name"));
        let surface = text(scope.and_then(|scope| scope.get("surface")));
        let known = IN_LIST.iter().find(|(listed, _)| *listed == kind);
        let mut window = match (known, id.or(name)) {
            (_, Some(of)) => Window {
                id: pacer_domain::WindowId::new(kind),
                ..Window::of_model(of, name.unwrap_or(of))
            },
            (Some((_, name)), None) => Window::from_words(name, None),
            (None, None) => Window::from_words(kind, None),
        };
        // One more way to count less than everything. Two of them must not become one limit.
        if let Some(surface) = surface {
            window.scope_of = Some(match window.scope_of {
                Some(of) => format!("{of} · {surface}"),
                None => surface.to_owned(),
            });
            if window.scope == LimitScope::Account {
                window.scope = LimitScope::Group;
            }
        }
        if !Window::is_weekly_of_model(kind) && known.is_none() {
            window.length_ms = None;
            window.kind = pacer_domain::WindowKind::Unknown;
        }
        let mut reading = self.reading(ASKED, window, level);
        reading.binding = item.get("is_active").and_then(Value::as_bool);
        let severity = text(item.get("severity")).filter(|word| word.len() <= LONGEST_WORD);
        reading.severity = severity.map(str::to_owned);
        for (name, value) in item.as_object().into_iter().flatten().take(MOST_KEPT) {
            match (name.as_str(), value) {
                ("kind" | "group" | "percent" | "resets_at" | "scope", _)
                | ("is_active" | "severity", _)
                | (_, Value::Null | Value::Bool(false)) => {}
                (name, value) => {
                    keep(&mut reading.extras, name, value);
                }
            }
        }
        Some(reading)
    }

    fn reading(&self, source: &str, window: Window, (share, resets): Level) -> LimitReading {
        LimitReading {
            provider: provider(),
            writer: self.writer.clone(),
            other_writers: vec![],
            at: self.at,
            undated: false,
            source: SourceId::new(source),
            account: self.account.cloned(),
            linked: false,
            session: None,
            unheard: false,
            login: None,
            window: window.id,
            label: window.label,
            kind: window.kind,
            length_ms: window.length_ms,
            scope: window.scope,
            scope_of: window.scope_of,
            scope_is_number: window.is_numbered,
            amount: Amount::share(share),
            step: Some(0.01),
            low_by: None,
            starts: None,
            resets,
            at_end: vec![],
            refusing: None,
            binding: None,
            severity: None,
            extras: Extras::default(),
        }
    }
}

fn text(value: Option<&Value>) -> Option<&str> {
    value?.as_str().filter(|text| !text.is_empty())
}

fn level(value: &Value, name: &str) -> Option<Level> {
    let resets = value.get("resets_at").and_then(Value::as_str);
    Some((
        share(value.get(name)?.as_f64()?)?,
        resets.and_then(time::parse),
    ))
}

fn share(percent: f64) -> Option<f64> {
    (percent.is_finite() && (0.0..=1e6).contains(&percent)).then_some(percent / 100.0)
}

fn keep(extras: &mut Extras, name: &str, value: &Value) -> bool {
    let fits = name.len() <= 100 && value.to_string().len() <= LONGEST_KEPT;
    if fits {
        extras.set(&provider(), name, value.clone());
    }
    fits
}

/// Of the only form that servers send: `Fri, 18 Dec 2026 12:00:00 GMT`.
pub fn date(text: &str) -> Option<UtcMs> {
    const MONTHS: &str = "JanFebMarAprMayJunJulAugSepOctNovDec";
    let mut parts = text.split_once(", ")?.1.split(' ');
    let (day, month, year, clock) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let is_one = |at: &usize| month.len() == 3 && at.is_multiple_of(3);
    let month = MONTHS.find(month).filter(is_one)? / 3 + 1;
    time::parse(&format!("{year}-{month:02}-{day}T{clock}Z"))
}

#[cfg(test)]
pub mod tests;
