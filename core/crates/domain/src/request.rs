//! One request to a model, and which copy of it counts.

use std::cmp::Reverse;

use serde::{Deserialize, Serialize};

use crate::fact::{FactKey, Invalid, Kind, amount, in_order, named, share_writers, spelled};
use crate::{
    Extras, LoginId, ModelId, ProviderId, SessionId, Tokens, TurnId, Unit, UtcMs, WriterId,
};

/// One call to a model. Holds only what cannot change: no cost of ours, no
/// project, no account and no local date, which are all worked out later.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub provider: ProviderId,
    pub writer: WriterId,
    /// The other stores that have it, sorted, when it was merged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_writers: Vec<WriterId>,
    pub at: UtcMs,
    #[serde(flatten)]
    pub id: RequestId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelId>,
    /// The folder it ran in, exactly as the provider wrote it. `None` when the
    /// source does not carry one, which makes the project provisional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// Which of the machine's logins made it, when the source can tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<LoginId>,
    /// The version of the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    /// Whether the answer was complete, not a snapshot of one still arriving.
    #[serde(rename = "done")]
    pub finished: bool,
    #[serde(flatten)]
    pub tokens: Tokens,
    /// A speed or a region that has its own price, as the provider named it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    /// What the provider said this request cost. Kept beside, never instead of,
    /// the cost Pacer works out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<ReportedCost>,
    #[serde(flatten)]
    pub extras: Extras,
}

/// A cost as the provider reported it, in the provider's unit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReportedCost {
    pub amount: f64,
    pub unit: Unit,
    #[serde(flatten)]
    pub extras: Extras,
}

/// What tells one request from every other.
///
/// Every source must name a request the same way, or it counts twice. Only the
/// transcript sets the message: what another source takes for its id may not be
/// the same one. Telemetry that names no request is dropped and not given a local
/// id, because the transcript has that request too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestId {
    /// The provider's id. Missing on a few old or foreign records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request: Option<String>,
    /// The id of the message it produced, when the source knows it: a handful of
    /// request ids in a real history carry two messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    /// Set on every model call but the last when one response took several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    part: Option<u32>,
    /// In place of `request`: an id this machine made, the same each time it
    /// reads the same record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    local: Option<String>,
}

impl RequestId {
    pub fn new(request: impl Into<String>, message: Option<String>) -> Self {
        Self {
            request: Some(request.into()),
            message,
            part: None,
            local: None,
        }
    }

    /// For a request the provider gave no id. It cannot be recognised on another
    /// machine, so it is counted here and never sent elsewhere.
    pub fn local(id: impl Into<String>) -> Self {
        Self {
            request: None,
            message: None,
            part: None,
            local: Some(id.into()),
        }
    }

    #[must_use]
    pub fn part(mut self, index: u32) -> Self {
        self.part = Some(index);
        self
    }

    pub fn is_local(&self) -> bool {
        self.request.is_none()
    }

    pub fn request(&self) -> Option<&str> {
        self.request.as_deref()
    }

    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }
}

impl Kind for Request {
    fn key(&self) -> FactKey {
        let provider = self.provider.as_str();
        let RequestId {
            request,
            message,
            part,
            local,
        } = &self.id;
        let Some(request) = request else {
            return FactKey::join(&[
                "request-local",
                provider,
                self.writer.as_str(),
                local.as_deref().unwrap_or_default(),
            ]);
        };
        let message = message.as_deref().unwrap_or_default();
        match part {
            Some(part) => {
                FactKey::join(&["request", provider, request, message, &part.to_string()])
            }
            None => FactKey::join(&["request", provider, request, message]),
        }
    }

    fn writers(&mut self) -> Option<(&mut WriterId, &mut Vec<WriterId>)> {
        Some((&mut self.writer, &mut self.other_writers))
    }

    fn check(&self) -> Result<(), Invalid> {
        in_order(&self.writer, &self.other_writers)?;
        let RequestId {
            request,
            message,
            part: _,
            local,
        } = &self.id;
        match (request, local) {
            (Some(request), None) => named("request", request)?,
            (None, Some(local)) => named("local", local)?,
            _ => {
                return Err(Invalid {
                    field: "request",
                    problem: "needs either the provider's id or a local one",
                });
            }
        }
        if let Some(message) = message {
            named("message", message)?;
        }
        if let Some(cost) = &self.cost {
            amount("cost", Some(cost.amount))?;
            named("cost unit", cost.unit.as_str())?;
        }
        self.tokens.check()
    }

    /// A streamed answer is written down several times while it grows, and a
    /// resumed session writes old ones again. The finished copy is kept, else
    /// the larger output (a later snapshot always is), else the earliest.
    fn beats(&self, other: &Self) -> bool {
        let rank = |copy: &Self| (copy.finished, copy.tokens.output, Reverse(copy.at));
        rank(self)
            .cmp(&rank(other))
            .then_with(|| spelled(other).cmp(&spelled(self)))
            .is_gt()
    }
}

impl Request {
    /// Every machine that has it. What is known only to one of them, the account
    /// of a login or what git said about a folder, is looked for in this order.
    pub fn writers(&self) -> impl Iterator<Item = &WriterId> {
        std::iter::once(&self.writer).chain(&self.other_writers)
    }

    /// The same for every copy of one request, with or without a message id:
    /// what [`settle`] must be given together.
    pub fn group(&self) -> FactKey {
        match self.id.request() {
            Some(request) => FactKey::join(&["request", self.provider.as_str(), request]),
            None => Kind::key(self),
        }
    }

    /// Takes what only `pushed` knows. Its numbers are used only while this copy
    /// is unfinished: the transcript is the record, a push is only sooner.
    fn absorb(&mut self, mut pushed: Self) {
        share_writers(self, &mut pushed);
        if !self.finished && pushed.beats(self) {
            pushed.id = self.id.clone();
            std::mem::swap(self, &mut pushed);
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
        // Not the other kinds: filling one in could count the same tokens twice.
        fill(&mut self.tokens.thinking, tokens.thinking);
        self.extras.fill(&extras);
    }
}

fn fill<T>(known: &mut Option<T>, other: Option<T>) {
    if known.is_none() {
        *known = other;
    }
}

/// The requests to count, given every stored copy of one [`Request::group`].
///
/// A source that does not know the message id (telemetry) and one that does (the
/// transcript) store the same request under two keys. Counting both would double
/// it, so the one without a message id only stands in until the other arrives,
/// and then adds what the other does not know. Both stay stored, which is what
/// makes the result independent of the order they came in.
///
/// Of several messages, the one without an id belongs to one, and which is unknown.
/// It goes to the first finished one, the same everywhere: an unfinished message
/// would take its numbers, which are then counted beside the finished one's.
pub fn settle(mut copies: Vec<Request>) -> Vec<Request> {
    copies.sort_by_cached_key(Kind::key);
    let unnamed =
        |copy: &Request| !copy.id.is_local() && copy.id.message.is_none() && copy.id.part.is_none();
    let Some(position) = copies.iter().position(unnamed) else {
        return copies;
    };
    if copies.len() == 1 {
        return copies;
    }
    let pushed = copies.remove(position);
    let whole = |copy: &Request| copy.id.part.is_none();
    let home = copies
        .iter()
        .position(|copy| whole(copy) && copy.finished)
        .or_else(|| copies.iter().position(whole))
        .unwrap_or(0);
    copies[home].absorb(pushed);
    copies
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use proptest::prelude::*;

    use super::*;
    use crate::Fact;

    fn request(message: Option<&str>, at: i64, finished: bool, output: u64) -> Request {
        Request {
            provider: ProviderId::new("claude-code"),
            writer: WriterId::new("w1"),
            other_writers: vec![],
            at: UtcMs(at),
            id: RequestId::new("req_1", message.map(String::from)),
            session: Some(SessionId::new("s1")),
            turn: None,
            model: Some(ModelId::new("model-a")),
            folder: None,
            login: None,
            client: None,
            finished,
            tokens: Tokens {
                input: Some(3),
                output: Some(output),
                ..Tokens::default()
            },
            speed: None,
            region: None,
            cost: None,
            extras: Extras::default(),
        }
    }

    fn kept(copies: &[Request]) -> Request {
        let merged = copies.iter().cloned().map(Fact::from).reduce(Fact::merge);
        let Some(Fact::Request(kept)) = merged else {
            panic!("a request stays a request")
        };
        kept
    }

    #[test]
    fn a_stream_keeps_its_finished_copy() {
        // The shape Claude Code writes: output 1, 1, then 289 with a stop reason.
        let stream = [
            request(Some("m"), 10, false, 1),
            request(Some("m"), 12, false, 1),
            request(Some("m"), 13, true, 289),
        ];
        assert_eq!(kept(&stream), stream[2]);
        // Finished beats a larger output, and the larger output beats the earlier.
        assert_eq!(
            kept(&[request(Some("m"), 1, false, 900), stream[2].clone()]),
            stream[2]
        );
        assert_eq!(
            kept(&[
                request(Some("m"), 1, false, 1),
                request(Some("m"), 2, false, 5)
            ])
            .tokens
            .output,
            Some(5)
        );
    }

    #[test]
    fn a_replay_keeps_the_earliest_copy() {
        let first = request(Some("m"), 10, true, 289);
        let replay = Request {
            session: Some(SessionId::new("s0")),
            ..request(Some("m"), 20, true, 289)
        };
        assert_eq!(kept(&[replay, first.clone()]), first);
    }

    #[test]
    fn telemetry_stands_in_until_the_transcript_arrives() {
        let mut pushed = request(None, 10, true, 289);
        pushed.cost = Some(ReportedCost {
            amount: 0.25,
            unit: Unit::usd(),
            extras: Extras::default(),
        });
        assert_eq!(settle(vec![pushed.clone()]), vec![pushed.clone()]);

        let mut written = request(Some("m"), 11, true, 289);
        written.folder = Some("/w/acme".into());
        written.writer = WriterId::new("w2");
        let settled = settle(vec![pushed.clone(), written.clone()]);
        assert_eq!(settled.len(), 1);
        assert_eq!(settled[0].at, written.at);
        assert_eq!(settled[0].folder, written.folder);
        assert_eq!(settled[0].cost, pushed.cost);
        // Whichever machine knows the account or the folder is asked.
        assert!(settled[0].writers().map(WriterId::as_str).eq(["w1", "w2"]));

        // A transcript whose last line never came: the push has the real output,
        // the transcript still has the folder.
        let cut = Request {
            finished: false,
            tokens: Tokens {
                output: Some(1),
                ..Tokens::default()
            },
            ..written
        };
        let settled = settle(vec![cut.clone(), pushed]);
        assert_eq!(
            (settled[0].tokens.output, settled[0].finished),
            (Some(289), true)
        );
        assert_eq!((&settled[0].folder, &settled[0].id), (&cut.folder, &cut.id));
    }

    #[test]
    fn two_messages_of_one_request_both_count() {
        let copies = vec![
            request(Some("m2"), 2, true, 5),
            request(None, 1, true, 4),
            request(Some("m1"), 1, true, 4),
        ];
        let outputs: Vec<_> = settle(copies)
            .iter()
            .map(|copy| copy.tokens.output)
            .collect();
        assert_eq!(outputs, [Some(4), Some(5)]);
    }

    #[test]
    fn a_push_goes_to_the_message_that_was_finished() {
        let copies = vec![
            request(Some("m1"), 1, false, 1),
            request(None, 2, true, 289),
            request(Some("m2"), 2, true, 289),
        ];
        let outputs: Vec<_> = settle(copies)
            .iter()
            .map(|copy| copy.tokens.output)
            .collect();
        assert_eq!(outputs, [Some(1), Some(289)]);
    }

    #[test]
    fn a_request_without_an_id_is_this_machines_alone() {
        let local = |writer| Request {
            id: RequestId::local("line-9"),
            writer: WriterId::new(writer),
            ..request(None, 1, true, 1)
        };
        assert!(local("w1").id.is_local());
        assert_ne!(local("w1").key(), local("w2").key());
        assert!(Fact::from(local("w1")).check().is_ok());
        let nameless = Request {
            id: RequestId::new("", None),
            ..request(None, 1, true, 1)
        };
        assert!(Fact::from(nameless).check().is_err());
    }

    fn any_copy() -> impl Strategy<Value = Request> {
        let folder = prop::option::of(prop::sample::select(vec!["/w/acme", "/w/globex"]));
        let message = prop::option::of(prop::sample::select(vec!["m1", "m2"]));
        let writer = prop::sample::select(vec!["w1", "w2", "w3"]);
        (
            message,
            0i64..4,
            any::<bool>(),
            0u64..3,
            folder,
            0u8..3,
            writer,
        )
            .prop_map(
                |(message, at, finished, output, folder, session, writer)| Request {
                    writer: WriterId::new(writer),
                    folder: folder.map(String::from),
                    session: Some(SessionId::new(format!("s{session}"))),
                    ..request(message, at, finished, output)
                },
            )
    }

    proptest! {
        /// Whatever the order, and however the copies are grouped on the way
        /// (two machines merging what each already merged), one copy is kept.
        #[test]
        fn which_copy_wins_does_not_depend_on_order(
            copies in prop::collection::vec(any_copy(), 1..8),
            shuffled in any::<prop::sample::Index>(),
            split in any::<prop::sample::Index>(),
        ) {
            let copies: Vec<_> = copies.into_iter().map(|c| Request { id: RequestId::new("r", None), ..c }).collect();
            let expected = kept(&copies);
            let mut turned = copies.clone();
            turned.rotate_left(shuffled.index(copies.len()));
            prop_assert_eq!(&kept(&turned), &expected);
            turned.reverse();
            turned.extend(copies.clone());
            prop_assert_eq!(&kept(&turned), &expected);
            let (a, b) = turned.split_at(split.index(turned.len() - 1) + 1);
            prop_assert_eq!(&kept(&[kept(b), kept(a)]), &expected);
            // One of the copies, with the writers of all.
            let writers: BTreeSet<_> = copies.iter().map(|copy| &copy.writer).collect();
            prop_assert_eq!(expected.writers().collect::<Vec<_>>(), Vec::from_iter(writers));
            prop_assert!(Fact::from(expected.clone()).check().is_ok());
            let content = |copy: &Request| Request { writer: WriterId::new(""), other_writers: vec![], ..copy.clone() };
            prop_assert!(copies.iter().any(|copy| content(copy) == content(&expected)));
        }
    }
}
