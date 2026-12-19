//! How answers are written: as the app writes them, down to the spaces, because some
//! scripts search the text.

use std::io::{self, Write};

use pacer_domain::NanoUsd;
use serde::Serialize;
use serde_json::ser::Formatter;

/// Sorted keys, two spaces, `"key" : value`.
///
/// A whole number has no `.0`: a shell that compares `usedPercent` with `-ge` cannot
/// read `37.0`.
pub fn to_json<T: Serialize>(answer: &T) -> String {
    // A map of serde_json's is sorted, the fields of a struct are not.
    let sorted = serde_json::to_value(answer).unwrap_or_default();
    let mut text = Vec::new();
    let mut writer = serde_json::Serializer::with_formatter(&mut text, AsTheApp::default());
    // Neither can fail: no answer has a key that is no text, and memory takes all.
    let _ = sorted.serialize(&mut writer);
    String::from_utf8(text).unwrap_or_default()
}

/// What a share of a limit is in percent. A hundredth is not exact in binary, so
/// 0.29 times 100 is a little under 29, which nobody said.
pub fn percent(fraction: f64) -> f64 {
    (fraction * 1e8).round() / 1e6
}

#[allow(clippy::cast_precision_loss)] // past nine million dollars
pub fn usd(cost: NanoUsd) -> f64 {
    cost.0 as f64 / 1e9
}

#[derive(Default)]
struct AsTheApp {
    depth: usize,
    has_value: bool,
}

impl AsTheApp {
    fn line<W: ?Sized + Write>(&self, out: &mut W) -> io::Result<()> {
        out.write_all(b"\n")?;
        (0..self.depth).try_for_each(|_| out.write_all(b"  "))
    }

    fn begin<W: ?Sized + Write>(&mut self, out: &mut W, bracket: &[u8]) -> io::Result<()> {
        self.depth += 1;
        self.has_value = false;
        out.write_all(bracket)
    }

    fn next<W: ?Sized + Write>(&mut self, out: &mut W, first: bool) -> io::Result<()> {
        if !first {
            out.write_all(b",")?;
        }
        self.line(out)
    }

    fn end<W: ?Sized + Write>(&mut self, out: &mut W, bracket: &[u8]) -> io::Result<()> {
        self.depth -= 1;
        if !self.has_value {
            out.write_all(b"\n")?; // an empty one is an empty line between brackets
        }
        self.line(out)?;
        out.write_all(bracket)
    }
}

/// No spaces and no lines. Numbers are as [`to_json`] has them.
pub(crate) struct Short;

impl Formatter for Short {
    fn write_f64<W: ?Sized + Write>(&mut self, out: &mut W, value: f64) -> io::Result<()> {
        number(out, value)
    }
}

fn number<W: ?Sized + Write>(out: &mut W, value: f64) -> io::Result<()> {
    // Every whole number below this has one way to be written.
    #[allow(clippy::cast_possible_truncation)]
    if value.fract() == 0.0 && value.abs() < 9e15 {
        write!(out, "{}", value as i64)
    } else {
        write!(out, "{value}")
    }
}

impl Formatter for AsTheApp {
    fn write_f64<W: ?Sized + Write>(&mut self, out: &mut W, value: f64) -> io::Result<()> {
        number(out, value)
    }

    fn begin_array<W: ?Sized + Write>(&mut self, out: &mut W) -> io::Result<()> {
        self.begin(out, b"[")
    }

    fn end_array<W: ?Sized + Write>(&mut self, out: &mut W) -> io::Result<()> {
        self.end(out, b"]")
    }

    fn begin_array_value<W: ?Sized + Write>(&mut self, out: &mut W, first: bool) -> io::Result<()> {
        self.next(out, first)
    }

    fn end_array_value<W: ?Sized + Write>(&mut self, _: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }

    fn begin_object<W: ?Sized + Write>(&mut self, out: &mut W) -> io::Result<()> {
        self.begin(out, b"{")
    }

    fn end_object<W: ?Sized + Write>(&mut self, out: &mut W) -> io::Result<()> {
        self.end(out, b"}")
    }

    fn begin_object_key<W: ?Sized + Write>(&mut self, out: &mut W, first: bool) -> io::Result<()> {
        self.next(out, first)
    }

    fn begin_object_value<W: ?Sized + Write>(&mut self, out: &mut W) -> io::Result<()> {
        out.write_all(b" : ")
    }

    fn end_object_value<W: ?Sized + Write>(&mut self, _: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn written_as_the_app_writes_it() {
        let answer = json!({
            "b": [1.5, 37.0, -0.25],
            "a": { "none": [], "nothing": {}, "path": "/work/acme \"x\"" },
            "big": 9_007_199_254_740_993_u64,
            "yes": true
        });
        let expected = r#"{
  "a" : {
    "none" : [

    ],
    "nothing" : {

    },
    "path" : "/work/acme \"x\""
  },
  "b" : [
    1.5,
    37,
    -0.25
  ],
  "big" : 9007199254740993,
  "yes" : true
}"#;
        assert_eq!(to_json(&answer), expected);
    }

    #[test]
    fn a_whole_percent_stays_whole() {
        for whole in 0..=200 {
            let fraction = f64::from(whole) / 100.0;
            assert_eq!(percent(fraction), f64::from(whole));
        }
        assert_eq!(percent(0.1234567), 12.34567);
    }

    #[test]
    fn money_is_dollars() {
        assert_eq!(usd(NanoUsd(12_340_000_001)), 12.340000001);
    }
}
