//! What the app kept in its preferences and not in its store: the alerts for limits and for
//! days. A property list in Apple's binary form, beside the store.
//!
//! **Logins are in that file too.** So only a value whose name is asked for is ever looked
//! at, and of the others not even what kind they are.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use pacer_source_claude::mac::ALERTS_OF_WINDOWS;

/// Below the folder that the store is in.
pub const PLACE: &str = "Library/Preferences/YZXWMJ5VBY.com.ericandrechek.pacer.plist";

/// The app's has twenty kilobytes.
const MOST: u64 = 8 * 1024 * 1024;

pub const DAY_COST: &str = "pacer.notifications.dailyCost";
pub const DAY_COST_ABOVE: &str = "pacer.notifications.dailyCostThreshold";
pub const RESET: &str = "pacer.notifications.reset";
pub const EARLY_RESET: &str = "pacer.notifications.globalReset";
pub const DAY_SUMMARY: &str = "pacer.notifications.dailySummary";
pub const DAY_SUMMARY_HOUR: &str = "pacer.notifications.dailySummaryHour";

const ASKED: [&str; 8] = [
    ALERTS_OF_WINDOWS[0].0,
    ALERTS_OF_WINDOWS[1].0,
    DAY_COST,
    DAY_COST_ABOVE,
    RESET,
    EARLY_RESET,
    DAY_SUMMARY,
    DAY_SUMMARY_HOUR,
];

#[derive(Debug, Clone, PartialEq)]
enum Word {
    Flag(bool),
    Number(f64),
    Text(String),
}

/// What is there under the names above. What is not was never changed in the app.
#[derive(Debug, Default, PartialEq)]
pub struct Preferences(BTreeMap<&'static str, Word>);

impl Preferences {
    /// Those beside the store at `file`. `None` where there are none that can be read: a
    /// store that was copied somewhere else has none.
    pub fn beside(file: &Path) -> Option<Self> {
        let path = file.parent()?.join(PLACE);
        if fs::metadata(&path).ok()?.len() > MOST {
            return None;
        }
        Some(Self(List::of(&fs::read(path).ok()?)?.words()?))
    }

    pub fn flag(&self, name: &str) -> Option<bool> {
        match self.0.get(name)? {
            Word::Flag(flag) => Some(*flag),
            // As `defaults write` leaves it when nobody says `-bool`.
            Word::Number(number) => Some(*number != 0.0),
            Word::Text(_) => None,
        }
    }

    pub fn number(&self, name: &str) -> Option<f64> {
        match self.0.get(name)? {
            Word::Number(number) => Some(*number),
            Word::Flag(_) | Word::Text(_) => None,
        }
    }

    pub fn text(&self, name: &str) -> Option<&str> {
        match self.0.get(name)? {
            Word::Text(text) => Some(text),
            Word::Flag(_) | Word::Number(_) => None,
        }
    }
}

/// `bplist00`, the objects, where each of them begins, and 32 bytes that say where that
/// table is and how wide the numbers in it are. Nothing in a file is trusted: a place that
/// is not in it is an end to the reading, and no object is followed into another but the
/// outermost, which is the list of names.
struct List<'a> {
    bytes: &'a [u8],
    /// Where the table of places begins, how many there are, and how wide one is.
    table: usize,
    count: usize,
    place_width: usize,
    /// How wide the number of an object is.
    number_width: usize,
    top: usize,
}

impl<'a> List<'a> {
    fn of(bytes: &'a [u8]) -> Option<Self> {
        let end = bytes.strip_prefix(b"bplist00")?.last_chunk::<32>()?;
        let number = |at: usize| whole(end.get(at..at + 8)?);
        Some(Self {
            bytes,
            place_width: end[6].into(),
            number_width: end[7].into(),
            count: number(8)?,
            top: number(16)?,
            table: number(24)?,
        })
    }

    fn words(&self) -> Option<BTreeMap<&'static str, Word>> {
        let (kind, count, at) = self.object(self.top)?;
        if kind != DICTIONARY {
            return None;
        }
        // All names, and then all values.
        let numbers = |from: usize| {
            let width = self.number_width;
            let bytes = self.slice(at.checked_add(from)?, count.checked_mul(width)?)?;
            (width > 0).then(|| bytes.chunks_exact(width).map(whole))
        };
        let names = numbers(0)?;
        let values = numbers(count.checked_mul(self.number_width)?)?;
        let mut words = BTreeMap::new();
        for (name, value) in names.zip(values) {
            let Some(Word::Text(name)) = self.word(name?) else {
                continue;
            };
            let Some(asked) = ASKED.into_iter().find(|asked| *asked == name) else {
                continue;
            };
            words.extend(self.word(value?).map(|word| (asked, word)));
        }
        Some(words)
    }

    /// `None` for what is none of the three: a date, a list, bytes.
    fn word(&self, number: usize) -> Option<Word> {
        let (kind, count, at) = self.object(number)?;
        match (kind, count) {
            (SIMPLE, 8) => Some(Word::Flag(false)),
            (SIMPLE, 9) => Some(Word::Flag(true)),
            (INTEGER, power @ 0..=3) => {
                let bytes = self.slice(at, 1 << power)?;
                // Only one of eight bytes has a sign.
                let number = bytes
                    .iter()
                    .fold(0_u64, |all, it| all << 8 | u64::from(*it));
                Some(Word::Number(number.cast_signed() as f64))
            }
            (REAL, 2) => {
                let bytes = self.slice(at, 4)?.try_into().ok()?;
                Some(Word::Number(f32::from_be_bytes(bytes).into()))
            }
            (REAL, 3) => {
                let bytes = self.slice(at, 8)?.try_into().ok()?;
                Some(Word::Number(f64::from_be_bytes(bytes)))
            }
            (ASCII, length) => {
                let text = str::from_utf8(self.slice(at, length)?).ok()?;
                Some(Word::Text(text.to_owned()))
            }
            (UTF_16, length) => {
                let (pairs, _) = self.slice(at, length.checked_mul(2)?)?.as_chunks();
                let units: Vec<_> = pairs.iter().map(|it| u16::from_be_bytes(*it)).collect();
                String::from_utf16(&units).ok().map(Word::Text)
            }
            _ => None,
        }
    }

    /// What kind it is, how many it has of what it consists of, and where they begin.
    fn object(&self, number: usize) -> Option<(u8, usize, usize)> {
        if number >= self.count {
            return None;
        }
        let place = self
            .table
            .checked_add(number.checked_mul(self.place_width)?)?;
        let at = whole(self.slice(place, self.place_width)?)?;
        let mark = *self.bytes.get(at)?;
        let (kind, count, at) = (mark >> 4, usize::from(mark & 0xf), at + 1);
        if count < 0xf || matches!(kind, SIMPLE | INTEGER | REAL) {
            return Some((kind, count, at));
        }
        // Too many for half a byte, so a number follows that says it.
        let mark = *self.bytes.get(at)?;
        let width = (mark >> 4 == INTEGER && mark & 0xf <= 3).then(|| 1 << (mark & 0xf))?;
        Some((kind, whole(self.slice(at + 1, width)?)?, at + 1 + width))
    }

    fn slice(&self, at: usize, length: usize) -> Option<&'a [u8]> {
        self.bytes.get(at..at.checked_add(length)?)
    }
}

const SIMPLE: u8 = 0;
const INTEGER: u8 = 1;
const REAL: u8 = 2;
const ASCII: u8 = 5;
const UTF_16: u8 = 6;
const DICTIONARY: u8 = 13;

fn whole(bytes: &[u8]) -> Option<usize> {
    if !(1..=8).contains(&bytes.len()) {
        return None;
    }
    let number = bytes
        .iter()
        .fold(0_u64, |all, it| all << 8 | u64::from(*it));
    usize::try_from(number).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As macOS made it, with more in it than is asked for.
    const FILE: &[u8] = include_bytes!("../../../testdata/mac-store/preferences.plist");

    fn read(bytes: &[u8]) -> Option<Preferences> {
        List::of(bytes)?.words().map(Preferences)
    }

    #[test]
    fn what_is_asked_for_is_read_and_nothing_else() {
        let found = read(FILE).unwrap();
        let percentages = ALERTS_OF_WINDOWS.map(|(name, _)| found.text(name));
        assert_eq!(percentages, [Some("90,80"), Some("75")]);
        assert_eq!(found.flag(DAY_COST), Some(true));
        assert_eq!(found.number(DAY_COST_ABOVE), Some(120.5));
        assert_eq!(found.flag(RESET), Some(true));
        assert_eq!(found.flag(EARLY_RESET), Some(false));
        assert_eq!(found.flag(DAY_SUMMARY), Some(false));
        assert_eq!(found.number(DAY_SUMMARY_HOUR), Some(20.0));
        assert_eq!(found.0.len(), ASKED.len());
        assert!(!format!("{found:?}").contains("not-a-secret"));
        // Another kind than it should be is as if it was not there.
        assert_eq!(found.number(RESET), None);
        assert_eq!(found.flag(ALERTS_OF_WINDOWS[1].0), None);
    }

    #[test]
    fn a_broken_file_is_none_or_says_less() {
        for length in 0..FILE.len() {
            assert_eq!(read(&FILE[..length]), None, "{length}");
        }
        assert_eq!(read(b"<?xml version=\"1.0\"?><plist/>"), None);
        let whole = read(FILE).unwrap();
        for at in 0..FILE.len() {
            for letter in [0, 0x0f, 0x7f, 0xff] {
                let mut broken = FILE.to_vec();
                broken[at] = letter;
                let found = read(&broken).unwrap_or_default();
                assert!(found.0.len() <= whole.0.len(), "{at}");
            }
        }
    }
}
