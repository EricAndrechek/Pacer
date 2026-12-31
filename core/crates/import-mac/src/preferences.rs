//! What the app kept in its preferences and not in its store: the alerts for limits and for
//! days, its local API, and where other Claude Desktops are. A property list in Apple's binary form, beside the store.
//!
//! **Logins are in that file too.** So only a value whose name is asked for is ever looked
//! at, and of the others not even what kind they are. One that is asked for is a secret, the
//! token of the API, and that is kept as one.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use pacer_ports::Secret;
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
pub const API: &str = "pacer.api.enabled";
pub const API_PORT: &str = "pacer.api.port";
pub const API_ADDRESS: &str = "pacer.api.bindHost";
pub const API_TOKEN: &str = "pacer.api.token";
/// Whether it said any alert.
pub const ALERTS_ON: &str = "pacer.notifications.enabled";
/// That a limit will be full before it resets.
pub const PACE: &str = "pacer.notifications.burnRate";
/// What an alert goes by.
pub const ALERTS_BY: &str = "pacer.notifications.alertSource";
/// By the app's name for a limit of an account, until when its alerts are kept back, in
/// seconds since 1970.
pub const MUTED: &str = "pacer.notifications.mutedUntil";
/// Where somebody said that a Claude Desktop keeps what is its.
pub const DESKTOPS: &str = "pacer.desktop.extraDataDirectories";
/// The same where the app found one that ran, and by that the `CLAUDE_CONFIG_DIR` that it ran
/// with, or an empty text.
pub const DESKTOPS_SEEN: &str = "pacer.desktop.rememberedInstalls";
/// Whether it read Claude Desktop's logins, with Desktop's key in the keychain.
pub const DESKTOP_LOGINS: &str = "pacer.desktop.credentialsEnabled";

const ASKED: [&str; 19] = [
    ALERTS_OF_WINDOWS[0].0,
    ALERTS_OF_WINDOWS[1].0,
    DAY_COST,
    DAY_COST_ABOVE,
    RESET,
    EARLY_RESET,
    DAY_SUMMARY,
    DAY_SUMMARY_HOUR,
    API,
    API_PORT,
    API_ADDRESS,
    API_TOKEN,
    ALERTS_ON,
    PACE,
    ALERTS_BY,
    MUTED,
    DESKTOPS,
    DESKTOPS_SEEN,
    DESKTOP_LOGINS,
];

#[derive(Debug, Clone, PartialEq)]
pub enum Word {
    Flag(bool),
    Number(f64),
    Text(String),
    /// The texts of a list, and no more of it.
    Texts(Vec<String>),
    /// By name, where each is one of the first three.
    Named(BTreeMap<String, Word>),
}

/// What is there under the names above. What is not was never changed in the app.
#[derive(Default)]
pub struct Preferences {
    words: BTreeMap<&'static str, Word>,
    /// Never among the others, which can be printed.
    api_token: Option<Secret>,
}

impl From<BTreeMap<&'static str, Word>> for Preferences {
    fn from(mut words: BTreeMap<&'static str, Word>) -> Self {
        let api_token = match words.remove(API_TOKEN) {
            // The app was as good as without one where it was empty.
            Some(Word::Text(token)) if !token.trim().is_empty() => {
                Some(Secret::new(token.trim().to_owned()))
            }
            _ => None,
        };
        Self { words, api_token }
    }
}

impl Preferences {
    /// Those beside the store at `file`. `None` where there are none that can be read: a
    /// store that was copied somewhere else has none.
    pub fn beside(file: &Path) -> Option<Self> {
        let path = file.parent()?.join(PLACE);
        if fs::metadata(&path).ok()?.len() > MOST {
            return None;
        }
        Some(List::of(&fs::read(path).ok()?)?.words()?.into())
    }

    pub fn api_token(&self) -> Option<&Secret> {
        self.api_token.as_ref()
    }

    pub fn flag(&self, name: &str) -> Option<bool> {
        match self.words.get(name)? {
            Word::Flag(flag) => Some(*flag),
            Word::Number(number) => Some(*number != 0.0),
            // `defaults write` makes a text of it when nobody says `-bool`, and the app took it.
            Word::Text(text) => match text.to_ascii_lowercase().as_str() {
                "yes" | "true" | "1" => Some(true),
                "no" | "false" | "0" => Some(false),
                _ => None,
            },
            Word::Texts(_) | Word::Named(_) => None,
        }
    }

    pub fn number(&self, name: &str) -> Option<f64> {
        match self.words.get(name)? {
            Word::Number(number) => Some(*number),
            // As with a flag.
            Word::Text(text) => text.trim().parse().ok().filter(|it: &f64| it.is_finite()),
            Word::Flag(_) | Word::Texts(_) | Word::Named(_) => None,
        }
    }

    pub fn text(&self, name: &str) -> Option<&str> {
        match self.words.get(name)? {
            Word::Text(text) => Some(text),
            _ => None,
        }
    }

    pub fn texts(&self, name: &str) -> &[String] {
        match self.words.get(name) {
            Some(Word::Texts(texts)) => texts,
            _ => &[],
        }
    }

    pub fn named(&self, name: &str) -> impl Iterator<Item = (&str, &Word)> {
        let named = match self.words.get(name) {
            Some(Word::Named(named)) => Some(named),
            _ => None,
        };
        let named = named.into_iter().flatten();
        named.map(|(name, word)| (name.as_str(), word))
    }
}

/// `bplist00`, the objects, where each of them begins, and 32 bytes that say where that
/// table is and how wide the numbers in it are. Nothing in a file is trusted: a place that
/// is not in it is an end to the reading, and no object is followed into another but the
/// outermost, which is the list of names, and what is asked for, one step.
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
        let mut words = BTreeMap::new();
        for (name, value) in self.pairs(self.object(self.top)?)? {
            let Some(Word::Text(name)) = self.word(name) else {
                continue;
            };
            let Some(asked) = ASKED.into_iter().find(|asked| *asked == name) else {
                continue;
            };
            let word = self.word(value).or_else(|| self.several(value));
            words.extend(word.map(|word| (asked, word)));
        }
        Some(words)
    }

    /// The numbers of the objects that another one consists of.
    fn numbers(&self, at: usize, count: usize) -> Option<Vec<usize>> {
        let width = self.number_width;
        let bytes = self.slice(at, count.checked_mul(width)?)?;
        let numbers = (width > 0).then(|| bytes.chunks_exact(width).map(whole))?;
        numbers.collect()
    }

    /// Name and value of each in a dictionary: all the names are there first.
    fn pairs(&self, (kind, count, at): (u8, usize, usize)) -> Option<Vec<(usize, usize)>> {
        if kind != DICTIONARY {
            return None;
        }
        let names = self.numbers(at, count)?;
        let values = at.checked_add(count.checked_mul(self.number_width)?)?;
        let values = self.numbers(values, count)?;
        Some(names.into_iter().zip(values).collect())
    }

    /// Of what is asked for and has others in it.
    fn several(&self, number: usize) -> Option<Word> {
        let object = self.object(number)?;
        let (kind, count, at) = object;
        if kind == LIST {
            let words = self.numbers(at, count)?.into_iter();
            let texts = words.filter_map(|it| match self.word(it) {
                Some(Word::Text(text)) => Some(text),
                _ => None,
            });
            return Some(Word::Texts(texts.collect()));
        }
        let pairs = self.pairs(object)?.into_iter();
        let named = pairs.filter_map(|(name, value)| match self.word(name)? {
            Word::Text(name) => Some((name, self.word(value)?)),
            _ => None,
        });
        Some(Word::Named(named.collect()))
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
const LIST: u8 = 10;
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

/// Preferences that say this.
#[cfg(test)]
pub fn said<const N: usize>(words: [(&'static str, Word); N]) -> Preferences {
    BTreeMap::from(words).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "an-invented-token";

    /// As macOS made it, with more in it than is asked for.
    const FILE: &[u8] = include_bytes!("../../../testdata/mac-store/preferences.plist");

    fn read(bytes: &[u8]) -> Option<Preferences> {
        List::of(bytes)?.words().map(Preferences::from)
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
        assert_eq!(found.flag(API), Some(true));
        assert_eq!(found.number(API_PORT), Some(7300.0));
        assert_eq!(found.text(API_ADDRESS), Some("192.0.2.7"));
        assert!(found.api_token().is_some_and(|it| it.expose() == TOKEN));
        assert_eq!(
            (found.flag(ALERTS_ON), found.flag(PACE)),
            (Some(true), Some(true))
        );
        assert_eq!(found.text(ALERTS_BY), Some("readings"));
        let muted: Vec<_> = found.named(MUTED).map(|(_, until)| until).collect();
        assert_eq!(muted, [&Word::Number(1.5)]);
        assert_eq!(found.texts(DESKTOPS), ["~/Acme/Desk", "/work/globex/desk"]);
        let seen: Vec<_> = found.named(DESKTOPS_SEEN).collect();
        assert_eq!(seen.len(), 2);
        // The token is kept apart, and that file has nothing of Desktop's logins.
        assert_eq!(found.words.len() + 2, ASKED.len());
        let shown = format!("{:?}", found.words);
        assert!(!shown.contains("not-a-secret") && !shown.contains(TOKEN));
        // Another kind than it should be is as if it was not there.
        assert_eq!(found.number(RESET), None);
        assert_eq!(found.flag(ALERTS_OF_WINDOWS[1].0), None);
    }

    #[test]
    fn a_broken_file_is_none_or_says_less() {
        for length in 0..FILE.len() {
            assert!(read(&FILE[..length]).is_none(), "{length}");
        }
        assert!(read(b"<?xml version=\"1.0\"?><plist/>").is_none());
        let whole = read(FILE).unwrap();
        for at in 0..FILE.len() {
            for letter in [0, 0x0f, 0x7f, 0xff] {
                let mut broken = FILE.to_vec();
                broken[at] = letter;
                let found = read(&broken).unwrap_or_default();
                assert!(found.words.len() <= whole.words.len(), "{at}");
            }
        }
    }

    /// `defaults write <domain> pacer.api.port 8080`
    #[test]
    fn a_value_that_was_written_as_a_text_counts() {
        let said = |text: &str| said([(API, Word::Text(text.to_owned()))]);
        for (text, flag, number) in [
            ("YES", Some(true), None),
            ("false", Some(false), None),
            ("1", Some(true), Some(1.0)),
            ("8080", None, Some(8080.0)),
            ("nan", None, None),
            ("", None, None),
        ] {
            assert_eq!(said(text).flag(API), flag, "{text}");
            assert_eq!(said(text).number(API), number, "{text}");
        }
    }
}
