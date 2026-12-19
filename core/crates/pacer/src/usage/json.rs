//! The answer for programs, as `docs/usage-json.md` describes it. A name there never
//! changes its meaning.

use std::collections::BTreeMap;

use pacer_domain::Usage;
use pacer_engine::usage::Row;
use pacer_ports::{Bucket, Dim};
use serde::Serialize;

use super::{Answer, Lacks};
use crate::args::By;

#[derive(Serialize)]
struct Out<'a> {
    schema: u32,
    from: Option<String>,
    to: Option<String>,
    by: Vec<&'static str>,
    only: BTreeMap<&'static str, Vec<&'a str>>,
    rows: Vec<RowOut>,
    total: UsageOut,
    unpriced_models: Vec<Unpriced<'a>>,
    up_to_date: bool,
    all_understood: bool,
    notes: Vec<NoteOut<'a>>,
}

#[derive(Serialize)]
struct RowOut {
    /// What the row is about, under the names of `by`.
    #[serde(flatten)]
    about: BTreeMap<&'static str, Option<String>>,
    #[serde(flatten)]
    usage: UsageOut,
}

#[derive(Serialize)]
struct UsageOut {
    requests: u64,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
    cache_write_5m_tokens: Option<u64>,
    cache_write_1h_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    input_mixed_tokens: Option<u64>,
    thinking_tokens: Option<u64>,
    cost_usd: Option<f64>,
    unpriced_requests: u64,
}

#[derive(Serialize)]
struct Unpriced<'a> {
    model: Option<&'a str>,
    requests: u64,
}

#[derive(Serialize)]
struct NoteOut<'a> {
    code: &'static str,
    text: &'a str,
}

impl From<&Usage> for UsageOut {
    fn from(usage: &Usage) -> Self {
        let tokens = &usage.tokens;
        Self {
            requests: usage.requests,
            input_tokens: tokens.input.known(),
            output_tokens: tokens.output.known(),
            cache_read_tokens: tokens.cache_read.known(),
            cache_write_5m_tokens: tokens.cache_write_5m.known(),
            cache_write_1h_tokens: tokens.cache_write_1h.known(),
            input_mixed_tokens: tokens.input_mixed.known(),
            thinking_tokens: tokens.thinking.known(),
            cost_usd: (!no_price(usage)).then(|| usage.cost.0 as f64 / 1e9),
            unpriced_requests: usage.unpriced,
        }
    }
}

/// Whether no request in it has a known price: that is no cost, and not one of zero.
pub fn no_price(usage: &Usage) -> bool {
    usage.unpriced > 0 && usage.unpriced >= usage.requests
}

/// Each thing has its id under its own word, and what people call it under
/// `<word>_name`, if that is ever something else.
fn about(answer: &Answer, row: &Row) -> BTreeMap<&'static str, Option<String>> {
    let mut about = BTreeMap::new();
    let mut ids = row.by.iter();
    for by in answer.by {
        let By::Of(dim) = by else {
            about.insert(by.word(), time(row.bucket));
            continue;
        };
        let name = ids.next().and_then(Option::as_ref);
        about.insert(by.word(), name.map(|name| name.id.clone()));
        let called = match dim {
            Dim::Project => "project_name",
            Dim::Session => "session_name",
            Dim::Provider => "provider_name",
            Dim::Model | Dim::Account => continue,
        };
        let called_so = name.and_then(|name| match dim {
            Dim::Provider => (answer.agent_name)(&name.id).map(str::to_owned),
            _ => name.name.clone(),
        });
        about.insert(called, called_so);
    }
    about
}

fn time(bucket: Bucket) -> Option<String> {
    match bucket {
        Bucket::Day(day) => Some(day.to_string()),
        Bucket::Month(month) => Some(month.to_string()),
        Bucket::Slot(_) | Bucket::Whole => None,
    }
}

pub fn write(answer: &Answer) -> String {
    let report = answer.report;
    let lacks = |what| answer.notes.iter().any(|note| note.lacks == what);
    let out = Out {
        schema: 1,
        from: answer.span.map(|(first, _)| first.to_string()),
        to: answer.span.map(|(_, last)| last.to_string()),
        by: answer.by.iter().map(|by| by.word()).collect(),
        only: report
            .only
            .iter()
            .map(|(dim, names)| {
                let ids = names.iter().map(|name| name.id.as_str());
                (By::Of(*dim).word(), ids.collect())
            })
            .collect(),
        rows: report
            .rows
            .iter()
            .map(|row| RowOut {
                about: about(answer, row),
                usage: (&row.usage).into(),
            })
            .collect(),
        total: (&report.total).into(),
        unpriced_models: report
            .unpriced
            .iter()
            .map(|(model, requests)| Unpriced {
                model: model.as_deref(),
                requests: *requests,
            })
            .collect(),
        up_to_date: !lacks(Lacks::Unread),
        all_understood: !lacks(Lacks::Understanding),
        notes: answer
            .notes
            .iter()
            .map(|note| NoteOut {
                code: note.code,
                text: &note.text,
            })
            .collect(),
    };
    // Numbers and texts always become JSON.
    serde_json::to_string_pretty(&out).unwrap_or_default() + "\n"
}
