//! The answer for people: a table that fits into 80 columns.

use std::cmp::Reverse;

use pacer_domain::{NanoUsd, Usage};
use pacer_engine::usage::{Name, Row, weight};
use pacer_ports::{Bucket, Dim};

use super::{Answer, Lacks};
use crate::args::By;
use crate::gate;
use crate::span::BEGINNING;

const WIDTH: usize = 80;
/// Lines of one group, unless another number was asked for. Days and months are
/// always all there.
const USUAL_TOP: usize = 20;
/// A name within a sentence.
const LONGEST: usize = 60;
/// Names of one filter in the line that says what was counted.
const NAMED: usize = 3;

const NUMBERS: usize = 6;
const HEAD: [[&str; NUMBERS]; 2] = [
    ["", "", "", "Cache", "Cache", ""],
    ["Requests", "Input", "Output", "read", "write", "Cost"],
];

struct Line {
    name: String,
    numbers: [String; NUMBERS],
}

pub fn write(answer: &Answer, top: Option<usize>) -> String {
    let report = answer.report;
    let mut out = title(answer);
    if report.rows.is_empty() {
        out += "\nNothing was used then, as far as Pacer knows.\n";
    } else {
        let rows: Vec<_> = report.rows.iter().collect();
        let mut lines = Vec::new();
        groups(answer, &rows, 0, top.unwrap_or(USUAL_TOP), &mut lines);
        out.push('\n');
        out += &table(answer.by, &lines, &report.total);
    }
    if !report.unpriced.is_empty() {
        let mut lacks = answer.notes.iter().map(|note| note.lacks);
        // Of a model that has a price, nobody may know what was used.
        let what = match lacks.any(|it| it == Lacks::Understanding) {
            true => "cost",
            false => "price",
        };
        out += &wrapped(&no_prices(&report.unpriced, what));
    }
    for note in answer.notes {
        out += &wrapped(&note.text);
    }
    out
}

/// Costs with a `+` are explained here.
fn no_prices(unpriced: &[(Option<String>, u64)], what: &str) -> String {
    let models: Vec<_> = unpriced
        .iter()
        .map(|(model, requests)| {
            let model = model.as_deref().map(|model| cut(&plain(model), LONGEST));
            let model = model.unwrap_or("requests that name no model".to_owned());
            let s = if *requests == 1 { "" } else { "s" };
            format!("{model} ({} request{s})", grouped(*requests))
        })
        .collect();
    format!(
        "No {what} is known for {}, so the costs leave that out.",
        models.join(", ")
    )
}

fn title(answer: &Answer) -> String {
    let days = match answer.span {
        None => "All usage".to_owned(),
        Some((first, last)) if first == last => format!("Usage on {first}"),
        Some((first, last)) if first == BEGINNING => format!("Usage up to {last}"),
        Some((first, last)) => format!("Usage from {first} to {last}"),
    };
    let only: Vec<_> = answer
        .report
        .only
        .iter()
        .map(|(dim, names)| {
            let some = names.iter().take(NAMED);
            let mut some: Vec<_> = some
                .map(|name| cut(&shown(answer, *dim, Some(name)), LONGEST))
                .collect();
            if names.len() > NAMED {
                some.push(format!("{} more", names.len() - NAMED));
            }
            format!("{} {}", By::Of(*dim).word(), some.join(", "))
        })
        .collect();
    if only.is_empty() {
        days + "\n"
    } else {
        fit(&format!("{days}, only {}", only.join("; "))) + "\n"
    }
}

/// The lines of each group, and within it those of the next thing asked for.
fn groups(answer: &Answer, rows: &[&Row], level: usize, top: usize, lines: &mut Vec<Line>) {
    let Some(by) = answer.by.get(level) else {
        return;
    };
    // What each row is about, without the time that is not in its list.
    let dims = answer.by[..level].iter().filter(|by| !by.is_time()).count();
    let about = |row: &Row| match by {
        By::Of(_) => (None, row.by.get(dims).cloned().flatten()),
        _ => (Some(row.bucket), None),
    };
    let mut groups: Vec<(_, Usage, Vec<&Row>)> = Vec::new();
    let mut sorted = rows.to_vec();
    sorted.sort_by_key(|row| about(row));
    for row in sorted {
        let about = about(row);
        match groups.last_mut() {
            Some((same, usage, rows)) if *same == about => {
                usage.add(&row.usage);
                rows.push(row);
            }
            _ => groups.push((about, row.usage, vec![row])),
        }
    }
    let mut rest = 0;
    if !by.is_time() {
        groups.sort_by_key(|(_, usage, _)| Reverse(weight(usage)));
        // One more line is no longer than the line that says it is missing.
        if groups.len() > top + 1 {
            rest = groups.len() - top;
        }
    }
    let indent = "  ".repeat(level);
    let kept = groups.len() - rest;
    for ((bucket, name), usage, rows) in &groups[..kept] {
        let name = match (by, bucket) {
            (By::Of(dim), _) => shown(answer, *dim, name.as_ref()),
            (_, Some(Bucket::Day(day))) => day.to_string(),
            (_, Some(Bucket::Month(month))) => month.to_string(),
            _ => String::new(),
        };
        lines.push(line(format!("{indent}{name}"), usage));
        self::groups(answer, rows, level + 1, top, lines);
    }
    if rest > 0 {
        let mut usage = Usage::default();
        groups[kept..]
            .iter()
            .for_each(|(_, more, _)| usage.add(more));
        lines.push(line(format!("{indent}{rest} others"), &usage));
    }
}

fn shown(answer: &Answer, dim: Dim, name: Option<&Name>) -> String {
    let Some(name) = name else {
        return match dim {
            Dim::Project => "(folder not known)",
            Dim::Model => "(model not named)",
            _ => "(not known)",
        }
        .to_owned();
    };
    plain(match dim {
        Dim::Provider => (answer.agent_name)(&name.id).unwrap_or(&name.id),
        // As every other command has them.
        Dim::Account => gate::short(&name.id),
        _ => name.shown(),
    })
}

fn line(name: String, usage: &Usage) -> Line {
    let tokens = &usage.tokens;
    let sum = |kinds: [pacer_domain::Tally; 2]| {
        let reported = kinds.iter().any(|kind| kind.reported > 0);
        if reported {
            short(kinds[0].sum + kinds[1].sum)
        } else {
            "-".to_owned() // nobody said, which is not zero
        }
    };
    let none = pacer_domain::Tally::default();
    Line {
        name,
        numbers: [
            grouped(usage.requests),
            sum([tokens.input, tokens.input_mixed]),
            sum([tokens.output, none]),
            sum([tokens.cache_read, none]),
            sum([tokens.cache_write_5m, tokens.cache_write_1h]),
            cost(usage),
        ],
    }
}

fn table(by: &[By], lines: &[Line], total: &Usage) -> String {
    let words: Vec<_> = by.iter().map(|by| by.word()).collect();
    let head = HEAD.map(|head| Line {
        name: String::new(),
        numbers: head.map(str::to_owned),
    });
    let [above, mut below] = head;
    below.name = capital(&words.join(", "));
    let total = (lines.len() > 1).then(|| line("Total".to_owned(), total));

    let all = || [&above, &below].into_iter().chain(lines).chain(&total);
    let widths: [usize; NUMBERS] =
        std::array::from_fn(|n| all().map(|it| width(&it.numbers[n])).max().unwrap_or(0));
    let room = WIDTH.saturating_sub(widths.iter().map(|width| width + 2).sum());
    let names = all().map(|it| width(&it.name)).max().unwrap_or(0).min(room);

    let write = |it: &Line| {
        let name = cut(&it.name, names);
        let mut text = format!("{name}{}", " ".repeat(names - width(&name)));
        for (number, width) in std::iter::zip(&it.numbers, widths) {
            text += &format!("  {number:>width$}");
        }
        text.trim_end().to_owned() + "\n"
    };
    let mut out = write(&above) + &write(&below);
    lines.iter().for_each(|line| out += &write(line));
    if let Some(total) = &total {
        out += &write(total);
    }
    out
}

fn cost(usage: &Usage) -> String {
    let Some(cost) = usage.known_cost() else {
        return "no price".to_owned();
    };
    let NanoUsd(nanos) = cost.all();
    let cents = (nanos + 5_000_000) / 10_000_000;
    let amount = if cents == 0 && nanos > 0 {
        "<$0.01".to_owned()
    } else {
        format!("${}.{:02}", grouped(cents as u64 / 100), cents % 100)
    };
    // There was more than that.
    let more = if usage.unpriced > 0 { "+" } else { "" };
    amount + more
}

/// `1,234,567`
pub fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Three digits and a unit: `987`, `12.3k`, `1.23M`. Nobody reads more in a table,
/// and `--json` has every one.
fn short(number: u64) -> String {
    let mut scaled = number as f64;
    let mut unit = 0;
    const UNITS: [&str; 6] = ["", "k", "M", "B", "T", "P"];
    // 999.5 would be written as 1000.
    while scaled >= 999.5 && unit + 1 < UNITS.len() {
        scaled /= 1000.0;
        unit += 1;
    }
    let places = match scaled {
        _ if unit == 0 => 0,
        it if it < 9.995 => 2,
        it if it < 99.95 => 1,
        _ => 0,
    };
    format!("{scaled:.places$}{}", UNITS[unit])
}

/// A name as a terminal may have it. Somebody else chose it, so it can hold codes
/// that move the cursor, or several lines.
pub fn plain(name: &str) -> String {
    let words = name.split(|c: char| c.is_control() || c.is_whitespace());
    // Characters that show nothing or turn the text around are not a space: they go.
    let words = words.map(|word| {
        word.chars()
            .filter(|c| !crate::safe::is_hidden(*c))
            .collect()
    });
    let words: Vec<String> = words.filter(|word: &String| !word.is_empty()).collect();
    words.join(" ")
}

fn width(text: &str) -> usize {
    text.chars().count()
}

fn cut(text: &str, most: usize) -> String {
    if width(text) <= most {
        return text.to_owned();
    }
    let kept: String = text.chars().take(most.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

fn capital(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map_or(String::new(), |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// A blank line and the text, in lines of at most 80 columns.
fn wrapped(text: &str) -> String {
    format!("\n{}\n", fit(text))
}

/// In lines that fit a terminal.
pub fn fit(text: &str) -> String {
    let mut lines = vec![String::new()];
    for word in text.split(' ') {
        let last = lines.len() - 1;
        let line = &mut lines[last];
        if !line.is_empty() && width(line) + 1 + width(word) > WIDTH {
            lines.push(word.to_owned());
        } else {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests;
