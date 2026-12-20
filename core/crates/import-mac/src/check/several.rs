//! Requests that this store has several copies of. What counts of them is what
//! [`pacer_domain::settle`] made of it, and that is what the store counts by as well. So it is
//! held here against what the copies and the rows say, by nothing but their numbers: no less
//! than the app had, and no more than anybody said.

use pacer_domain::{Request, TRANSCRIPT};

use super::days::Counts;
use crate::SOURCE;
use crate::known::number;

/// Whether this copy of a transcript's is the last word.
pub fn is_end(copy: &Request) -> bool {
    copy.source.as_str() == TRANSCRIPT && copy.finished && !copy.tokens.is_only_zeros()
}

/// What was written in one request, by all of its messages.
pub struct Several {
    here: i64,
    /// By the rows of the old file.
    there: i64,
    /// Of the messages that a transcript saw the end of.
    ends: Vec<(u64, i64)>,
}

impl Several {
    pub fn of(copies: &[Request], settled: &[Request]) -> Self {
        let written = |copy: &Request| Counts::from(&copy.tokens).written();
        let ends = copies.iter().filter(|copy| is_end(copy));
        Self {
            here: settled.iter().map(written).sum(),
            there: 0,
            ends: ends.map(|copy| (number(copy), written(copy))).collect(),
        }
    }

    pub fn see(&mut self, row: u64, counts: &Counts) {
        let end = self.ends.iter().find(|(of, _)| *of == row);
        let written = counts.written();
        self.there += end.map_or(written, |(_, end)| written.min(*end));
    }

    pub fn counts_less(&self) -> bool {
        self.here < self.there
    }
}

/// Whether more is counted of any kind of token than is said by those who know the messages,
/// of each whoever says the most, and than a push says, which is about all of them.
pub fn counts_more(copies: &[Request], settled: &[Request]) -> bool {
    (0..5).any(|kind| {
        let of = |copy: &Request| Counts::from(&copy.tokens).tokens()[kind];
        let pushes = copies.iter().filter(|copy| copy.id.message().is_none());
        let pushed = pushes.map(of).max().unwrap_or(0);
        let mut told: Vec<(u64, i64)> = vec![];
        for copy in copies.iter().filter(|copy| copy.id.message().is_some()) {
            let name = number(copy);
            match told.iter_mut().find(|(of, _)| *of == name) {
                Some((_, most)) => *most = of(copy).max(*most),
                None => told.push((name, of(copy))),
            }
        }
        let told = told.iter().map(|(_, most)| most).sum::<i64>();
        settled.iter().map(of).sum::<i64>() > told.max(pushed)
    })
}

/// Whether what counts of it is still what the old store says.
pub fn is_the_old_stores(settled: &Request, copies: &[Request]) -> bool {
    copies.iter().any(|it| {
        it.source.as_str() == SOURCE && it.id == settled.id && it.tokens == settled.tokens
    })
}

#[cfg(test)]
mod tests {
    use pacer_domain::{Extras, RequestId, SourceId, Tokens, UtcMs, WriterId, settle};
    use pacer_source_claude::provider;

    use super::*;

    fn copy(source: &str, message: Option<&str>, finished: bool, output: u64) -> Request {
        let id = RequestId::new("req_1", message.map(str::to_owned));
        Request {
            provider: provider(),
            writer: WriterId::new("w1"),
            other_writers: vec![],
            source: SourceId::new(source),
            reader: 1,
            at: UtcMs(0),
            id,
            session: None,
            other_sessions: vec![],
            turn: None,
            model: None,
            folder: None,
            other_folders: vec![],
            login: None,
            client: None,
            finished,
            tokens: Tokens {
                output: Some(output),
                ..Tokens::default()
            },
            speed: None,
            region: None,
            cost: None,
            extras: Extras::default(),
        }
    }

    /// What was once counted of two messages that no transcript has any more, with a push:
    /// the one that the push was given to had all of the request, beside the other one.
    #[test]
    fn more_than_anybody_says_is_found() {
        let [one, other] = [("m1", 100), ("m2", 200)]
            .map(|(message, output)| copy(SOURCE, Some(message), false, output));
        let pushed = copy("telemetry", None, true, 200);
        let counted = copy(SOURCE, Some("m1"), true, 200);
        let copies = [one, other.clone(), pushed];
        assert!(counts_more(&copies, &[counted, other]));
        assert!(!counts_more(&copies, &settle(copies.to_vec())));
    }

    #[test]
    fn less_than_the_app_had_is_found_unless_a_transcript_saw_the_end() {
        let row = copy(SOURCE, Some("m1"), false, 900);
        let less = |copies: &[Request], settled: &[Request]| {
            let mut several = Several::of(copies, settled);
            several.see(number(&row), &Counts::from(&row.tokens));
            several.counts_less()
        };
        let cut = copy(TRANSCRIPT, Some("m1"), false, 500);
        let end = copy(TRANSCRIPT, Some("m1"), true, 500);
        let copies = [cut.clone(), row.clone()];
        assert!(less(&copies, &[cut]));
        assert!(!less(&copies, std::slice::from_ref(&row)));
        assert!(!less(&[end.clone(), row.clone()], &[end]));
        // The end of another message says nothing of this one.
        let other = copy(TRANSCRIPT, Some("m2"), true, 500);
        assert!(less(&[other.clone(), row.clone()], &[other]));
    }
}
