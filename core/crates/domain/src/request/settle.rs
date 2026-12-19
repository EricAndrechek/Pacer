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
/// that was filled from it. Telemetry never does. Of several messages of one request, the copy
/// that names none belongs to one, and which is unknown. It goes to the first finished
/// one, the same everywhere: an unfinished message would take its numbers, which are
/// then counted beside the finished one's.
///
/// What is left has the key of the copy it was made from.
pub fn settle(mut copies: Vec<Request>) -> Vec<Request> {
    if copies.len() < 2 {
        return copies;
    }
    let pushed = |source: &SourceId| source.as_str() != TRANSCRIPT;
    copies.sort_by_cached_key(|copy| {
        let source = (pushed(&copy.source), copy.source.clone());
        (copy.id.message.clone(), copy.id.part, source)
    });
    let mut settled: Vec<Request> = Vec::with_capacity(copies.len());
    for copy in copies {
        match settled.last_mut() {
            Some(last) if last.id == copy.id => last.absorb(copy),
            _ => settled.push(copy),
        }
    }
    let whole = |copy: &Request| copy.id.part.is_none();
    // No message sorts before any.
    if settled.len() > 1 && settled[0].id.message.is_none() && whole(&settled[0]) {
        let pushed = settled.remove(0);
        let home = settled
            .iter()
            .position(|copy| whole(copy) && copy.finished)
            .or_else(|| settled.iter().position(whole))
            .unwrap_or(0);
        settled[home].absorb(pushed);
    }
    settled
}

impl Request {
    /// Takes what only `pushed` knows. What this copy says of its tokens counts, unless
    /// it is unfinished: the transcript is the record, a push is only sooner. Readers'
    /// versions say nothing here: they are those of two different sources.
    fn absorb(&mut self, mut pushed: Self) {
        share_writers(self, &mut pushed);
        let better = |copy: &Self| (copy.finished, copy.tokens.output);
        if !self.finished && better(&pushed) > better(self) {
            self.finished = pushed.finished;
            std::mem::swap(&mut self.tokens, &mut pushed.tokens);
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
        } = pushed;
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
