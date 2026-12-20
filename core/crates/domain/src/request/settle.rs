//! One request out of what several sources stored about it.

use super::{Request, TRANSCRIPT};
use crate::fact::share_writers;
use crate::{SourceId, Tokens};

/// The requests to count, given every stored copy of one [`Request::group`].
///
/// Sources know different things: the transcript has the folder and the session's
/// work in order, telemetry how long an answer took. So each one's copy is stored
/// whole, under a key of its own, and what they come to together is worked out here,
/// where a better rule can still change it. The transcript's copy is the one that
/// counts, else that of the first source by name: its time, folder and session are the
/// request's. It is completed with what the others know, and its tokens are replaced
/// only while it is unfinished, or where it says nothing of them.
///
/// Only what came from a transcript knows the message: the transcript itself, and a store
/// that was filled from it. These are the record, and telemetry is a push: it names no
/// message and has all of the request or less. So where the record has several messages of
/// one request, or several calls of one answer, a push is held against all of them
/// together ([`complete`]).
///
/// What is left has the key of the copy it was made from.
pub fn settle(mut copies: Vec<Request>) -> Vec<Request> {
    if copies.len() < 2 {
        return copies;
    }
    let pushed = |source: &SourceId| source.as_str() != TRANSCRIPT;
    copies.sort_by_cached_key(|copy| {
        // Of those that know the message, one of a session that was forked may know nothing
        // else: another one has the time and the place of the work.
        let is_empty = copy.id.message.is_some() && copy.tokens.is_only_zeros();
        let source = (is_empty, pushed(&copy.source), copy.source.clone());
        (copy.id.message.clone(), copy.id.part, source)
    });
    let mut settled: Vec<Request> = Vec::with_capacity(copies.len());
    for copy in copies {
        match settled.last_mut() {
            Some(last) if last.id == copy.id => last.absorb(copy),
            _ => settled.push(copy),
        }
    }
    // No message sorts before any.
    if settled.len() > 1 && settled[0].id.message.is_none() && settled[0].is_whole() {
        let pushed = settled.remove(0);
        complete(&mut settled, pushed);
    }
    settled
}

/// Completes what is known of the messages of one request with a push, of which nobody
/// knows what message it means. It goes to the first finished one, the same everywhere: an
/// unfinished message would take its numbers, which are then counted beside the finished
/// one's.
///
/// Its numbers count for all of the request or not at all, so that no more is counted than
/// the one says that says more. The old store of the Mac's app says of no message that it
/// was finished, and a push has more than it only when it has more than all messages.
fn complete(record: &mut [Request], mut pushed: Request) {
    let whole = |of: fn(&Request) -> bool| {
        let mut found = record.iter();
        found.position(|copy| copy.is_whole() && of(copy))
    };
    let home = whole(Request::knows_the_end).or_else(|| whole(|_| true));
    let home = home.unwrap_or(0);
    if record.len() > 1 {
        let written = record.iter().filter_map(|copy| copy.tokens.output).sum();
        let is_more = pushed.tokens.says_input() && pushed.tokens.output > Some(written);
        if is_more && !record[home].knows_the_end() {
            // How much of it was whose nobody can tell.
            let others = record.iter_mut().enumerate();
            for (_, other) in others.filter(|(index, _)| *index != home) {
                other.tokens = Tokens::default();
            }
        } else {
            pushed.tokens = Tokens::default();
            pushed.finished = false;
        }
    }
    record[home].absorb(pushed);
}

impl Request {
    /// Not one of the calls before the last of an answer.
    fn is_whole(&self) -> bool {
        self.id.part.is_none()
    }

    /// Whether what it says of its tokens is the last word.
    fn knows_the_end(&self) -> bool {
        self.finished && !self.tokens.is_only_zeros()
    }

    /// Takes what only `other` knows. What this copy says of its tokens counts, unless
    /// nobody saw its end and the other one has more. Readers' versions say nothing here:
    /// they are those of two different sources.
    fn absorb(&mut self, mut other: Self) {
        share_writers(self, &mut other);
        let amount = |copy: &Self| (!copy.tokens.is_only_zeros(), copy.tokens.output);
        if !self.knows_the_end() && amount(&other) > amount(self) {
            self.finished = other.finished;
            std::mem::swap(&mut self.tokens, &mut other.tokens);
        } else if amount(&other) == amount(self) {
            self.finished |= other.finished;
        }
        let Self {
            session,
            turn,
            model,
            folder,
            login,
            client,
            speed,
            region,
            cost,
            tokens,
            extras,
            ..
        } = other;
        fill(&mut self.session, session);
        fill(&mut self.turn, turn);
        fill(&mut self.model, model);
        fill(&mut self.folder, folder);
        fill(&mut self.login, login);
        fill(&mut self.client, client);
        fill(&mut self.speed, speed);
        fill(&mut self.region, region);
        fill(&mut self.cost, cost);
        // The kinds of input all together or none of them: sources cut it up differently,
        // and one filled in beside another could count the same tokens twice.
        if !self.tokens.says_input() {
            self.tokens = Tokens {
                output: self.tokens.output,
                thinking: self.tokens.thinking,
                ..tokens
            };
        }
        fill(&mut self.tokens.output, tokens.output);
        fill(&mut self.tokens.thinking, tokens.thinking);
        self.extras.fill(&extras);
    }
}

fn fill<T>(known: &mut Option<T>, other: Option<T>) {
    if known.is_none() {
        *known = other;
    }
}
