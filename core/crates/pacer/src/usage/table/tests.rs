use pacer_domain::{Cost, Day, Tally, TokenTotals};
use pacer_engine::usage::Row;

use super::super::notes::{Lacks, Note};
use super::*;

fn used(requests: u64, dollars: f64) -> Usage {
    let tally = |sum| Tally {
        sum,
        reported: requests,
    };
    Usage {
        requests,
        tokens: TokenTotals {
            input: tally(requests * 1_234),
            output: tally(requests * 56),
            cache_read: tally(requests * 98_765),
            cache_write_5m: tally(requests * 10),
            cache_write_1h: tally(requests * 5),
            ..TokenTotals::default()
        },
        cost: paid((dollars * 1e9) as i64),
        unpriced: 0,
    }
}

fn paid(nanos: i64) -> Cost {
    Cost {
        output: NanoUsd(nanos),
        ..Cost::default()
    }
}

fn row(day: Option<i64>, names: &[&str], usage: Usage) -> Row {
    Row {
        bucket: day.map_or(Bucket::Whole, |day| Bucket::Day(Day(day))),
        by: names
            .iter()
            .map(|id| {
                (*id != "?").then(|| Name {
                    id: (*id).to_owned(),
                    name: None,
                })
            })
            .collect(),
        usage,
    }
}

fn text(by: &[By], rows: Vec<Row>, top: Option<usize>, notes: &[Note]) -> String {
    let mut total = Usage::default();
    rows.iter().for_each(|row| total.add(&row.usage));
    let unpriced = rows.iter().filter(|row| row.usage.unpriced > 0);
    let unpriced = unpriced
        .map(|row| {
            let model = row.by.last().cloned().flatten();
            (model.map(|model| model.id), row.usage.unpriced)
        })
        .collect();
    let report = pacer_engine::usage::Report {
        rows,
        total,
        unpriced,
        as_of: pacer_ports::Revision::default(),
        only: vec![],
    };
    write(
        &Answer {
            report: &report,
            by,
            span: Some((Day(20_799), Day(20_805))),
            notes,
            agent_name: &|_| None,
        },
        top,
    )
}

#[test]
fn days_and_the_models_within_them() {
    let mut unknown = used(3, 0.0);
    unknown.unpriced = 3;
    let rows = vec![
        row(Some(20_804), &["model-a"], used(1_200, 12.5)),
        row(Some(20_805), &["model-a"], used(90, 1.0)),
        row(Some(20_805), &["model-b"], used(12_000, 1_234.567)),
        row(Some(20_805), &["model-x"], unknown),
    ];
    let out = text(&[By::Day, By::Of(Dim::Model)], rows, None, &[]);
    assert_eq!(
        out,
        "\
Usage from 2026-12-12 to 2026-12-18

                                     Cache  Cache
Day, model  Requests  Input  Output   read  write        Cost
2026-12-17     1,200  1.48M   67.2k   119M  18.0k      $12.50
  model-a      1,200  1.48M   67.2k   119M  18.0k      $12.50
2026-12-18    12,093  14.9M    677k  1.19B   181k  $1,235.57+
  model-b     12,000  14.8M    672k  1.19B   180k   $1,234.57
  model-a         90   111k   5.04k  8.89M  1.35k       $1.00
  model-x          3  3.70k     168   296k     45    no price
Total         13,293  16.4M    744k  1.31B   199k  $1,248.07+

No price is known for model-x (3 requests), so the costs leave that out.
"
    );
}

#[test]
fn a_login_has_the_name_that_every_other_command_gives_it() {
    let id = "0b6dd5d2-1111-4222-8333-123456789abc";
    let shown = text(
        &[By::Of(Dim::Account)],
        vec![
            row(None, &[id], used(1, 1.0)),
            row(None, &["?"], used(2, 2.0)),
        ],
        None,
        &[],
    );
    let has = |name: &str| {
        shown
            .lines()
            .any(|line| line.split("  ").next() == Some(name))
    };
    assert!(has("0b6dd5d2") && has("(not known)"), "{shown}");
    assert!(!shown.contains("0b6dd5d2-"), "{shown}");
}

#[test]
fn it_stays_within_80_columns_whatever_the_names_are() {
    let long = "a-very-long-name-".repeat(9);
    let mut huge = used(9_999_999_999, 123_456_789.12);
    huge.unpriced = 1;
    let rows = vec![
        row(None, &[&long], huge),
        row(None, &["evil\u{1b}[2Jname\r\nwith lines"], used(1, 0.001)),
        row(None, &["?"], used(1, 0.0)),
    ];
    let note = Note {
        code: "x",
        text: "word ".repeat(40).trim_end().to_owned(),
        lacks: Lacks::Unread,
    };
    let out = text(&[By::Of(Dim::Project)], rows, None, &[note]);
    for line in out.lines() {
        assert!(line.chars().count() <= 80, "{line}");
        assert!(!line.contains(char::is_control), "{line:?}");
    }
    assert!(out.contains("a-very-long"), "{out}");
    assert!(out.contains("evil [2Jname wit…"), "{out}");
    assert!(out.contains("(folder not know…"), "{out}");
    assert!(out.contains("<$0.01"), "{out}");
}

#[test]
fn the_smallest_are_added_up_unless_it_is_only_one() {
    let some = |count: u64| -> Vec<Row> {
        (1..=count)
            .map(|n| row(None, &[&format!("p{n}")], used(n, n as f64)))
            .collect()
    };
    let out = text(&[By::Of(Dim::Project)], some(5), Some(2), &[]);
    let names: Vec<_> = out
        .lines()
        .skip(4)
        .map(|line| line.split("  ").next().unwrap())
        .collect();
    assert_eq!(names, ["p5", "p4", "3 others", "Total"]);
    assert!(text(&[By::Of(Dim::Project)], some(3), Some(2), &[]).contains("p1"));
}

#[test]
fn numbers_people_can_read() {
    let short_ones = [
        (0, "0"),
        (999, "999"),
        (1_000, "1.00k"),
        (9_994, "9.99k"),
        (9_999, "10.0k"),
        (99_949, "99.9k"),
        (99_960, "100k"),
        (999_499, "999k"),
        (999_999, "1.00M"),
        (30_338_169_614, "30.3B"),
    ];
    for (number, expected) in short_ones {
        assert_eq!(short(number), expected);
    }
    for (number, expected) in [
        (0, "0"),
        (999, "999"),
        (1_000, "1,000"),
        (1_234_567, "1,234,567"),
    ] {
        assert_eq!(grouped(number), expected);
    }
    let of = |nanos, unpriced| {
        cost(&Usage {
            requests: 2,
            cost: paid(nanos),
            unpriced,
            ..Usage::default()
        })
    };
    assert_eq!(of(0, 0), "$0.00");
    assert_eq!(of(4_999_999, 0), "<$0.01");
    assert_eq!(of(5_000_000, 0), "$0.01");
    assert_eq!(of(1_999_000_000, 1), "$2.00+");
    assert_eq!(of(0, 2), "no price");
}

#[test]
fn a_name_cannot_turn_the_text_around_or_hide_in_it() {
    assert_eq!(plain("gpj.\u{202e}exe\u{200b}x"), "gpj.exex");
}
