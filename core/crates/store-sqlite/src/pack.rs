//! Ids of 128 bits in 17 bytes instead of 28 or 36. A million requests have two
//! each, which is most of what there is to store about them.

use rusqlite::ToSql;
use rusqlite::types::{Assign, FromSql, FromSqlError, FromSqlResult, ValueRef};

/// What an id of 22 base-58 digits begins with. The place in this list is the first
/// byte of the packed id, so it only ever grows at its end. An id that begins with
/// something else is stored as text: larger, and otherwise the same.
const PREFIXES: &[&str] = &["req_01", "msg_01"];
/// The first byte of a packed UUID.
const UUID: u8 = 255;

const DIGITS: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
const BASE58_LEN: usize = 22;
/// The place of each byte in [`DIGITS`].
const VALUES: [u8; 256] = {
    let mut values = [u8::MAX; 256];
    let mut digit = 0;
    while digit < DIGITS.len() {
        values[DIGITS[digit] as usize] = digit as u8;
        digit += 1;
    }
    values
};

/// A text as it is stored.
pub enum Packed<'a> {
    Text(&'a str),
    Id([u8; 17]),
}

impl<'a> Packed<'a> {
    pub fn new(text: &'a str) -> Self {
        let found = PREFIXES.iter().zip(0u8..).find_map(|(prefix, place)| {
            let digits = text.strip_prefix(prefix)?;
            Some((place, from_base58(digits.as_bytes())?))
        });
        let found = found.or_else(|| Some((UUID, from_uuid(text.as_bytes())?)));
        let Some((first, number)) = found else {
            return Self::Text(text);
        };
        let mut id = [first; 17];
        id[1..].copy_from_slice(&number.to_be_bytes());
        Self::Id(id)
    }

    /// Where an index keeps it. These ids begin with the time in milliseconds, so
    /// the 48 bits of it are nearly unique, and what was made together lies together:
    /// adding a batch changes a few pages and not one for each request. Any other id
    /// is scattered. Two that share a number are told apart by the rest of them.
    pub fn place(&self) -> i64 {
        match self {
            Self::Text(text) => hash(text),
            Self::Id(id) => id[1..7]
                .iter()
                .fold(0, |place, byte| place << 8 | i64::from(*byte)),
        }
    }
}

/// A number of 48 bits, which SQLite stores in six bytes. The same on every machine
/// and in every version, because it is stored (FNV-1a, folded).
pub fn hash(text: &str) -> i64 {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    ((hash >> 47 ^ hash) & 0x7fff_ffff_ffff) as i64
}

impl ToSql for Packed<'_> {
    fn to_sql(&self, to: Assign<'_>) -> rusqlite::Result<()> {
        match self {
            Self::Text(text) => text.to_sql(to),
            Self::Id(id) => ValueRef::Blob(id).to_sql(to),
        }
    }
}

/// A text read back from how [`Packed`] stores it.
pub struct Unpacked(pub String);

impl FromSql for Unpacked {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let blob = match value {
            ValueRef::Text(_) => return Ok(Self(value.as_str()?.to_owned())),
            _ => value.as_blob()?,
        };
        let id: &[u8; 17] = blob.try_into().map_err(|_| FromSqlError::InvalidType)?;
        let number = u128::from_be_bytes(std::array::from_fn(|i| id[i + 1]));
        if id[0] == UUID {
            return Ok(Self(to_uuid(number)));
        }
        let prefix = PREFIXES.get(usize::from(id[0]));
        let prefix = prefix.ok_or(FromSqlError::InvalidType)?;
        Ok(Self(to_base58(prefix, number)))
    }
}

fn from_base58(digits: &[u8]) -> Option<u128> {
    if digits.len() != BASE58_LEN {
        return None;
    }
    digits.iter().try_fold(0u128, |number, digit| {
        let value = VALUES[usize::from(*digit)];
        if value == u8::MAX {
            return None;
        }
        number.checked_mul(58)?.checked_add(u128::from(value))
    })
}

fn to_base58(prefix: &str, number: u128) -> String {
    // Ten digits at a time, which fit 64 bits: dividing 128 is slow.
    const TEN: u128 = 58u128.pow(10);
    let (mut digits, mut number) = ([0; BASE58_LEN], number);
    for ten in digits.rchunks_mut(10) {
        let mut part = (number % TEN) as u64;
        number /= TEN;
        for digit in ten.iter_mut().rev() {
            *digit = DIGITS[(part % 58) as usize];
            part /= 58;
        }
    }
    let mut text = String::with_capacity(prefix.len() + BASE58_LEN);
    text.push_str(prefix);
    text.extend(digits.iter().map(|digit| char::from(*digit)));
    text
}

fn from_uuid(text: &[u8]) -> Option<u128> {
    if text.len() != 36 {
        return None;
    }
    text.iter().enumerate().try_fold(0u128, |number, (i, c)| {
        let value = match (i, c) {
            (8 | 13 | 18 | 23, b'-') => return Some(number),
            (8 | 13 | 18 | 23, _) => return None,
            (_, b'0'..=b'9') => c - b'0',
            (_, b'a'..=b'f') => c - b'a' + 10,
            _ => return None, // capitals would not come back
        };
        Some(number << 4 | u128::from(value))
    })
}

fn to_uuid(number: u128) -> String {
    let hex = format!("{number:032x}");
    [
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ]
    .join("-")
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use rusqlite::Connection;

    use super::*;

    fn stored_and_read(text: &str) -> String {
        let db = Connection::open_in_memory().unwrap();
        let back = db.query_row("SELECT ?1", [Packed::new(text)], |row| row.get(0));
        let Unpacked(back) = back.unwrap();
        back
    }

    #[test]
    fn ids_are_packed_and_everything_comes_back() {
        for (text, packed) in [
            ("req_011CVCxaGKQ1ZVbJ3cMnpQ2r", true),
            ("msg_01111111111111111111111", false), // one digit short
            ("msg_011111111111111111111111", true),
            ("msg_01YcVfxkQb6JRzqk5kF2tNLv", true),
            ("msg_01zzzzzzzzzzzzzzzzzzzzzz", false), // more than 128 bits
            ("req_01YcVfxkQb6JRzqk5kF2tNL0", false), // no such digit
            ("0198c5c8-7a3e-7cc2-98c5-dc0c0c07398f", true),
            ("0198C5C8-7A3E-7CC2-98C5-DC0C0C07398F", false),
            ("00000000-0000-0000-0000-000000000000", true),
            ("0198c5c8-7a3e-7cc2-98c5-dc0c0c0739-f", false),
            ("", false),
            ("é", false),
        ] {
            assert_eq!(matches!(Packed::new(text), Packed::Id(_)), packed, "{text}");
            assert_eq!(stored_and_read(text), text);
        }
    }

    #[test]
    fn made_together_lies_together() {
        let place = |id: &str| Packed::new(id).place();
        let early = place("0198c5c8-7a3e-7cc2-98c5-dc0c0c07398f");
        assert_eq!(early, 0x0198_c5c8_7a3e);
        assert_eq!(place("0198c5c8-7a3f-7000-8000-000000000000"), early + 1);
        // Stored in files, so never another.
        assert_eq!(hash("acme"), 91_826_215_637_062);
    }

    proptest! {
        #[test]
        fn every_number_comes_back(number: u128) {
            for text in [to_uuid(number), to_base58("req_01", number), to_base58("msg_01", number)] {
                prop_assert!(matches!(Packed::new(&text), Packed::Id(_)));
                prop_assert_eq!(stored_and_read(&text), text);
            }
        }

        #[test]
        fn every_text_comes_back(text in "\\PC{0,40}|(req_01|msg_01)[0-9A-Za-z]{22}|[0-9a-f-]{36}") {
            prop_assert_eq!(stored_and_read(&text), text);
        }
    }
}
