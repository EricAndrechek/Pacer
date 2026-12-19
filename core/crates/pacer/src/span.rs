//! The days a person means.

use pacer_domain::Day;

use crate::Failure;
use crate::args::{By, UsageArgs};

/// The first and the last day, both included. `None` is all there is.
pub type Span = Option<(Day, Day)>;

const USUAL: i64 = 7;

/// When nobody said from when on: there was no usage before 1970.
pub const BEGINNING: Day = Day(0);

pub fn span(asked: &UsageArgs, today: Day) -> Result<Span, Failure> {
    if let Some(word) = &asked.when {
        return when(word, today);
    }
    if asked.since.is_none() && asked.until.is_none() {
        let all = asked.by.contains(&By::Month);
        return Ok((!all).then_some((Day(today.0 - USUAL + 1), today)));
    }
    let bound = |word: &Option<String>| match word {
        Some(word) => when(word, today),
        None => Ok(None),
    };
    let first = bound(&asked.since)?.map_or(BEGINNING, |(first, _)| first);
    let last = bound(&asked.until)?.map_or(today, |(_, last)| last);
    if first > last {
        return Err(Failure::misused(format!(
            "That begins on {first} and ends before it, on {last}."
        )));
    }
    Ok(Some((first, last)))
}

fn when(word: &str, today: Day) -> Result<Span, Failure> {
    let days = |first, last| Ok(Some((Day(first), Day(last))));
    let word = word.trim().to_lowercase();
    match word.as_str() {
        "all" => return Ok(None),
        "today" => return days(today.0, today.0),
        "yesterday" => return days(today.0 - 1, today.0 - 1),
        _ => {}
    }
    if let Some(number) = word.strip_suffix('d').and_then(|n| n.parse::<u16>().ok())
        && number > 0
    {
        return days(today.0 - i64::from(number) + 1, today.0);
    }
    if let Some(day) = day(&word) {
        return Ok(Some((day, day)));
    }
    if let Some(first) = day(&format!("{word}-01")) {
        // The last day is the one before the first that is in another month.
        let next = (28..=31).map(|n| Day(first.0 + n));
        let last = next.take_while(|day| day.month() == first.month()).last();
        return Ok(Some((first, last.unwrap_or(Day(first.0 + 27)))));
    }
    Err(Failure::misused(format!(
        "“{word}” is no time Pacer knows. It takes today, yesterday, all, 7d, 2026-12-18 and 2026-12."
    )))
}

/// `2026-12-18`. Counted from the date by Howard Hinnant's `days_from_civil`.
fn day(text: &str) -> Option<Day> {
    let mut parts = text.split('-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let day = Day(era * 146_097 + day_of_era - 719_468);
    // Written back it must be the same text, which refuses the 31st of February and
    // every other spelling at once.
    (day.to_string() == text).then_some(day)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: Day = Day(20_805); // 2026-12-18

    fn shown(asked: &UsageArgs) -> String {
        match span(asked, TODAY) {
            Ok(Some((first, last))) => format!("{first} {last}"),
            Ok(None) => "all".into(),
            Err(failure) => {
                assert_eq!(failure.code, 1);
                "no".into()
            }
        }
    }

    #[test]
    fn a_word_means_days() {
        for (word, days) in [
            ("today", "2026-12-18 2026-12-18"),
            ("Yesterday", "2026-12-17 2026-12-17"),
            ("1d", "2026-12-18 2026-12-18"),
            ("30d", "2026-11-19 2026-12-18"),
            ("2026-02-28", "2026-02-28 2026-02-28"),
            ("2024-02", "2024-02-01 2024-02-29"),
            ("2026-02", "2026-02-01 2026-02-28"),
            ("2026-11", "2026-11-01 2026-11-30"),
            ("2026-12", "2026-12-01 2026-12-31"),
            ("all", "all"),
            ("0d", "no"),
            ("-3d", "no"),
            ("99999d", "no"),
            ("2026-02-30", "no"),
            ("2026-13", "no"),
            ("2026-1-5", "no"),
            ("12/18/2026", "no"),
            ("last week", "no"),
            ("é", "no"),
        ] {
            let asked = UsageArgs {
                when: Some(word.into()),
                ..UsageArgs::default()
            };
            assert_eq!(shown(&asked), days, "{word}");
        }
    }

    #[test]
    fn since_and_until_take_the_same_words() {
        let between = |since: &str, until: &str| {
            let word = |word: &str| (!word.is_empty()).then(|| word.to_owned());
            shown(&UsageArgs {
                since: word(since),
                until: word(until),
                ..UsageArgs::default()
            })
        };
        assert_eq!(between("2026-12-01", ""), "2026-12-01 2026-12-18");
        assert_eq!(between("7d", "yesterday"), "2026-12-12 2026-12-17");
        assert_eq!(between("", "2026-11"), "1970-01-01 2026-11-30");
        assert_eq!(between("2026-10", "2026-11"), "2026-10-01 2026-11-30");
        assert_eq!(between("today", "yesterday"), "no");
    }

    #[test]
    fn without_a_word_it_is_the_last_days_or_every_month() {
        assert_eq!(shown(&UsageArgs::default()), "2026-12-12 2026-12-18");
        let months = UsageArgs {
            by: vec![By::Month],
            ..UsageArgs::default()
        };
        assert_eq!(shown(&months), "all");
    }
}
