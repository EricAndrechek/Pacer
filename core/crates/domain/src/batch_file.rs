//! A batch of records as a file: a header that names the batch before it, the
//! records, and a trailer that shows whether all of it arrived. Written once,
//! never changed, one series per writer. Compression is the caller's.

use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::record::Head;
use crate::{
    FORMAT_VERSION, Fact, Record, RecordError, UtcMs, WriterId, read_record, write_record,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchHeader {
    pub writer: WriterId,
    /// 1 for a writer's first batch, then one more each time.
    pub seq: u64,
    /// The hash of the batch before it, so a missing one shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev: Option<String>,
    pub at: UtcMs,
}

#[derive(Serialize, Deserialize)]
struct Trailer {
    count: u64,
    /// Of every byte before the trailer's line.
    sha256: String,
}

#[derive(Serialize)]
struct Line<'a, T> {
    v: u32,
    t: &'a str,
    #[serde(flatten)]
    body: &'a T,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BatchFile {
    pub header: BatchHeader,
    pub records: Vec<Record>,
    /// Line numbers of records that could not be read, and why. The rest of the
    /// batch is still good.
    pub unreadable: Vec<(usize, RecordError)>,
    /// What the next batch names as its `prev`.
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchError {
    NotABatch,
    Newer(u32),
    /// The end is missing: the file was still being written or copied.
    CutOff,
    /// The end is there and does not match what comes before it.
    Damaged,
}

impl fmt::Display for BatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotABatch => f.write_str("not a Pacer batch"),
            Self::Newer(version) => write!(
                f,
                "batch format {version}, this Pacer reads {FORMAT_VERSION}"
            ),
            Self::CutOff => f.write_str("the batch is incomplete"),
            Self::Damaged => f.write_str("the batch was changed after it was written"),
        }
    }
}

impl std::error::Error for BatchError {}

/// The batch as text, and its hash. It holds no request without a provider's id:
/// no other machine could recognise one, so it would be counted again. Nor one that
/// is not finished: it comes in a later batch once it is, so that a service that
/// keeps the first copy of everything is right too.
pub fn write_batch(header: &BatchHeader, records: &[Record]) -> (String, String) {
    let mut text = line("batch", header);
    let mut count = 0;
    for record in records {
        if let Record::Fact(Fact::Request(request)) = record
            && (request.id.is_local() || !request.finished)
        {
            continue;
        }
        text.push_str(&write_record(record));
        text.push('\n');
        count += 1;
    }
    let hash = hash(&text);
    text.push_str(&line(
        "end",
        &Trailer {
            count,
            sha256: hash.clone(),
        },
    ));
    (text, hash)
}

/// Reads a batch, or nothing of it: a batch that is cut off or damaged gives no
/// records, so a half-copied file is simply tried again later.
pub fn read_batch(text: &str) -> Result<BatchFile, BatchError> {
    let (first, _) = text.split_once('\n').ok_or(BatchError::NotABatch)?;
    let header: BatchHeader = read_line("batch", first)?.ok_or(BatchError::NotABatch)?;
    let complete = text.strip_suffix('\n').ok_or(BatchError::CutOff)?;
    let end = complete.rfind('\n').map_or(0, |at| at + 1);
    let (body, last) = complete.split_at(end);
    let trailer: Trailer = read_line("end", last)?.ok_or(BatchError::CutOff)?;
    let hash = hash(body);
    let lines: Vec<_> = body.lines().enumerate().skip(1).collect();
    if hash != trailer.sha256 || lines.len() as u64 != trailer.count {
        return Err(BatchError::Damaged);
    }
    let mut batch = BatchFile {
        header,
        records: Vec::with_capacity(lines.len()),
        unreadable: Vec::new(),
        hash,
    };
    for (index, line) in lines {
        match read_record(line) {
            Ok(record) => batch.records.push(record),
            Err(error) => batch.unreadable.push((index + 1, error)),
        }
    }
    Ok(batch)
}

fn line<T: Serialize>(kind: &str, body: &T) -> String {
    let mut line = serde_json::to_string(&Line {
        v: FORMAT_VERSION,
        t: kind,
        body,
    })
    .unwrap_or_default();
    line.push('\n');
    line
}

/// `None` when the line is something else.
fn read_line<'a, T: Deserialize<'a>>(kind: &str, line: &'a str) -> Result<Option<T>, BatchError> {
    let Ok(head) = serde_json::from_str::<Head>(line) else {
        return Ok(None);
    };
    if head.v > FORMAT_VERSION {
        return Err(BatchError::Newer(head.v));
    }
    Ok((head.t == kind)
        .then(|| serde_json::from_str(line).ok())
        .flatten())
}

fn hash(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limit::tests::reading;

    fn batch() -> (String, String) {
        let header = BatchHeader {
            writer: WriterId::new("w1"),
            seq: 1,
            prev: None,
            at: UtcMs(5),
        };
        let records: Vec<_> = (0..3)
            .map(|i| Record::Fact(reading(i * 60_000, 40.0).into()))
            .collect();
        write_batch(&header, &records)
    }

    #[test]
    fn a_batch_comes_back_and_names_itself() {
        let (text, hash) = batch();
        let read = read_batch(&text).unwrap();
        assert_eq!(
            (read.records.len(), read.unreadable.len(), &read.hash),
            (3, 0, &hash)
        );
        assert_eq!(write_batch(&read.header, &read.records), (text, hash));
    }

    #[test]
    fn a_batch_holds_only_requests_that_are_final_everywhere() {
        let request = |id: &str, done: bool| {
            let line = format!(
                r#"{{"v":1,"t":"request","provider":"claude-code","writer":"w1","at":5,{id},"done":{done}}}"#
            );
            read_record(&line).unwrap()
        };
        let records = [
            request(r#""request":"r1""#, true),
            request(r#""request":"r2""#, false),
            request(r#""local":"line-9""#, true),
        ];
        let (text, _) = write_batch(&read_batch(&batch().0).unwrap().header, &records);
        assert_eq!(read_batch(&text).unwrap().records, records[..1]);
    }

    #[test]
    fn half_a_batch_is_no_batch() {
        let (text, _) = batch();
        for end in 1..text.len() {
            let error = read_batch(&text[..end]).unwrap_err();
            assert!(
                matches!(error, BatchError::CutOff | BatchError::NotABatch),
                "{end}: {error:?}"
            );
        }
        assert_eq!(
            read_batch(&text.replacen("0.4", "0.5", 1)),
            Err(BatchError::Damaged)
        );
    }

    #[test]
    fn one_unreadable_record_does_not_lose_the_rest() {
        let (text, _) = batch();
        let (body, _) = text.rsplit_once("{\"v\":1,\"t\":\"end\"").unwrap();
        let body = body.replacen("\"fraction\":0.4", "\"fraction\":\"x\"", 1);
        let text = format!(
            "{body}{}",
            line(
                "end",
                &Trailer {
                    count: 3,
                    sha256: hash(&body)
                }
            )
        );
        let read = read_batch(&text).unwrap();
        assert_eq!(read.records.len(), 2);
        assert!(matches!(
            read.unreadable[..],
            [(2, RecordError::Malformed { .. })]
        ));
    }
}
