//! A row of `TokenSample` as a request.

use pacer_domain::{
    Extras, Fact, ModelId, ReportedCost, Request, RequestId, SessionId, SourceId, Tokens, Unit,
    UtcMs, WriterId,
};
use pacer_source_claude::{mac, provider};
use rusqlite::Row;

use crate::error::Result;
use crate::known::Known;
use crate::old::{OldStore, REQUESTS, filled, int, real, time};
use crate::{READER, SOURCE};

/// Why a row is not taken in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Why {
    /// No model was asked: Claude Code made up the answer.
    MadeUp,
    /// It has no id, and the transcript of its session is here. So it may be in it.
    MayBeKnown,
    /// It has no id, and it may be in a transcript that could not be read just now. The next
    /// import knows more.
    Unread,
    /// It has no id, and is like another one in all that there is of it.
    Twice,
    /// What it says cannot be true, or is not there.
    Unreadable,
}

/// How much of the transcripts was read before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transcripts {
    All,
    /// Something is there that could not be opened or read to its end, or it went away while
    /// it was looked at.
    Some,
}

/// One row, and what is made of it.
pub struct Sample {
    pub row: i64,
    pub at: Option<UtcMs>,
    pub model: Option<String>,
    /// Input, output, read from a cache, and written to one for 5 minutes and for an hour.
    pub counts: [Option<i64>; 5],
    pub thinking: Option<i64>,
    /// The account the app counted it for, in the app's words.
    pub account: Option<String>,
    /// The project it was counted for.
    pub project: Option<String>,
    pub made: std::result::Result<Made, Why>,
}

pub struct Made {
    pub request: Request,
    /// The app had only one of the two ids, or none, and kept neither.
    pub has_no_key: bool,
}

/// What is done with it, given what is here already.
pub enum Taken {
    New,
    /// A transcript has told the same, or more.
    Known,
    Left(Why),
}

impl Made {
    pub fn taken(&self, known: &Known, read: Transcripts) -> Taken {
        let request = &self.request;
        if self.has_no_key {
            let session = request.session.as_ref();
            return match session.is_some_and(|session| known.has_session(session)) {
                true => Taken::Left(Why::MayBeKnown),
                // Once it is stored nothing takes it back, and nothing would tell that the
                // transcript says the same.
                false if read == Transcripts::Some => Taken::Left(Why::Unread),
                false => Taken::New,
            };
        }
        match known.has(request) {
            true => Taken::Known,
            false => Taken::New,
        }
    }
}

const COLUMNS: [&str; 17] = [
    "ZDEDUPKEY",
    "ZSAMPLEDAT",
    "ZSESSIONID",
    "ZMODEL",
    "ZORIGINALPROJECTPATH",
    "ZCCVERSION",
    "ZINPUTTOKENS",
    "ZOUTPUTTOKENS",
    "ZCACHEREADTOKENS",
    "ZCACHECREATION5MTOKENS",
    "ZCACHECREATION1HTOKENS",
    "ZTHINKINGTOKENS",
    "ZSPEED",
    "ZINFERENCEGEO",
    "ZSOURCECOSTUSD",
    "ZACCOUNTID",
    "ZPROJECTPATH",
];

/// How many rows [`samples`] goes through.
pub fn count(old: &OldStore, after: i64) -> Result<u64> {
    old.count(&REQUESTS, "Z_PK > ?1", [after])
}

/// Every row after the one with this number, in their order, until `each` has enough.
pub fn samples(
    old: &OldStore,
    after: i64,
    writer: &WriterId,
    mut each: impl FnMut(Sample) -> Result<bool>,
) -> Result<()> {
    let sql = format!(
        "SELECT {}, Z_PK FROM {} WHERE Z_PK > ?1 ORDER BY Z_PK",
        old.columns(&REQUESTS, &COLUMNS),
        REQUESTS.name
    );
    old.each(&sql, [after], |row| {
        let mut counts = [None; 5];
        for (count, column) in counts.iter_mut().zip(6..) {
            *count = int(row, column)?;
        }
        let (at, model) = (time(row, 1)?, filled(row, 3)?);
        each(Sample {
            row: row.get(17)?,
            at,
            counts,
            thinking: int(row, 11)?,
            account: filled(row, 15)?,
            project: filled(row, 16)?,
            made: made(row, writer, at, model.as_deref(), counts)?,
            model,
        })
    })
}

fn made(
    row: &Row,
    writer: &WriterId,
    at: Option<UtcMs>,
    model: Option<&str>,
    said: [Option<i64>; 5],
) -> Result<std::result::Result<Made, Why>> {
    if model.is_some_and(mac::is_made_up) {
        return Ok(Err(Why::MadeUp));
    }
    let Some(at) = at else {
        return Ok(Err(Why::Unreadable));
    };
    let mut counts = [0; 5];
    for (count, said) in counts.iter_mut().zip(said) {
        match said.and_then(|count| u64::try_from(count).ok()) {
            Some(number) => *count = number,
            None => return Ok(Err(Why::Unreadable)),
        }
    }
    let [input, output, cache_read, cache_write_5m, cache_write_1h] = counts;
    let session = filled(row, 2)?;
    let key = filled(row, 0)?.and_then(|key| id(&key));
    let has_no_key = key.is_none();
    let known_as = || stand_in(session.as_deref(), at, model, counts);
    let request = Request {
        provider: provider(),
        writer: writer.clone(),
        other_writers: vec![],
        source: SourceId::new(SOURCE),
        reader: READER,
        at,
        id: key.unwrap_or_else(|| RequestId::known_as(known_as())),
        session: session.map(SessionId::new),
        other_sessions: vec![],
        turn: None,
        model: model.map(ModelId::new),
        folder: filled(row, 4)?,
        other_folders: vec![],
        login: None,
        client: filled(row, 5)?,
        finished: false,
        tokens: Tokens {
            input: Some(input),
            output: Some(output),
            cache_read: Some(cache_read),
            cache_write_5m: Some(cache_write_5m),
            cache_write_1h: Some(cache_write_1h),
            input_mixed: None,
            thinking: int(row, 11)?.and_then(|count| u64::try_from(count).ok()),
        },
        speed: filled(row, 12)?,
        region: filled(row, 13)?,
        cost: real(row, 14)?.map(|amount| ReportedCost {
            amount,
            unit: Unit::usd(),
            extras: Extras::default(),
        }),
        extras: Extras::default(),
    };
    let fact = Fact::Request(request);
    let is_sound = fact.check().is_ok();
    let Fact::Request(request) = fact else {
        return Ok(Err(Why::Unreadable));
    };
    Ok(match is_sound {
        true => Ok(Made {
            request,
            has_no_key,
        }),
        false => Err(Why::Unreadable),
    })
}

/// The app's key, `message:request` or `message:request#n`, and nothing that is only
/// nearly so: a key that is taken apart in the wrong place is another request for good.
fn id(key: &str) -> Option<RequestId> {
    let (ids, part) = match key.split_once('#') {
        Some((ids, part)) => (ids, Some(number(part)?)),
        None => (key, None),
    };
    let (message, request) = ids.split_once(':')?;
    if !is_plain(message) || !is_plain(request) {
        return None;
    }
    let id = RequestId::new(request, Some(message.to_owned()));
    Some(match part {
        Some(part) => id.part(part),
        None => id,
    })
}

fn is_plain(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte))
}

/// As the app wrote it, so `01` and `+1` are none.
fn number(text: &str) -> Option<u32> {
    let number: u32 = text.parse().ok()?;
    (number.to_string() == text).then_some(number)
}

/// Of nothing but what was read, so that the same file says the same wherever it is read.
fn stand_in(session: Option<&str>, at: UtcMs, model: Option<&str>, counts: [u64; 5]) -> String {
    let [input, output, cache_read, cache_5m, cache_1h] = counts;
    let (session, model) = (session.unwrap_or("-"), model.unwrap_or("-"));
    format!(
        "{session} {} {model} {input} {output} {cache_read} {cache_5m} {cache_1h}",
        at.0
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_taken_apart_only_when_it_is_exactly_one() {
        let of = |message: &str, request: &str| RequestId::new(request, Some(message.into()));
        assert_eq!(id("msg_1:req_1"), Some(of("msg_1", "req_1")));
        assert_eq!(id("msg_1:req_1#0"), Some(of("msg_1", "req_1").part(0)));
        assert_eq!(id("msg_1:req_1#12"), Some(of("msg_1", "req_1").part(12)));
        // Ids that are not Anthropic's are ids too.
        assert_eq!(id("chat-9.a:7f"), Some(of("chat-9.a", "7f")));
        for key in [
            "",
            "msg_1",
            "req_1",
            ":req_1",
            "msg_1:",
            ":",
            "msg_1:req_1:req_2",
            "gw:msg_1:req_1",
            "msg_1::req_1",
            "msg 1:req_1",
            "msg_1:req_1 ",
            "msg_1:req/1",
            "msg_é:req_1",
            "msg_1:req_1#",
            "msg_1:req_1#x",
            "msg_1:req_1#01",
            "msg_1:req_1#+1",
            "msg_1:req_1#-1",
            "msg_1:req_1#1#2",
            "msg_1#1:req_1",
            "#1",
            "msg_1:req_1#99999999999",
        ] {
            assert_eq!(id(key), None, "{key}");
        }
    }
}
