//! A part of Pacer ended where nobody expected it to.

use pacer_domain::UtcMs;
use serde::{Deserialize, Serialize};

use crate::words::{Command, File, Function, Thread, Version, Wrong};

/// Of a long stack the beginning says what happened, and the end is always the same.
const DEEPEST: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Crash {
    pub at: UtcMs,
    /// Which may be another by the time it is sent.
    pub version: Version,
    pub command: Command,
    pub thread: Thread,
    /// What the language says of it. What our own code says is left out: it can have
    /// something from outside in it, and the place tells which sentence it was.
    pub wrong: Wrong,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
    /// The functions of ours it was in, the innermost first. Empty in a build that has no
    /// names in it.
    #[serde(default)]
    pub stack: Vec<Function>,
    /// For how many seconds the program had run.
    pub after: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub file: File,
    pub line: u32,
}

impl Place {
    /// `None` when it is in no file that is known, as with code somebody built elsewhere.
    pub fn of(file: &str, line: u32) -> Option<Self> {
        File::of(file).map(|file| Self { file, line })
    }
}

/// The functions of ours in a backtrace as the standard library writes it, from where it
/// went wrong on.
pub fn stack(backtrace: &str) -> Vec<Function> {
    // `  12: pacer::daemon::run`, and then maybe a line that says where that is.
    let frames = backtrace.lines().filter_map(|line| {
        let (number, name) = line.trim_start().split_once(": ")?;
        let is_frame = number.bytes().all(|byte| byte.is_ascii_digit());
        is_frame.then(|| without_hash(name.trim()))
    });
    let frames: Vec<_> = frames.collect();
    // What comes before is who looks at the crash: the hook, and who called that. A release
    // has only the names of our own functions in it.
    let looks = |name: &&str| name.contains("panicking::") || name.contains("reports::hook::");
    let ours = frames.iter().rposition(looks);
    let frames = &frames[ours.map_or(0, |last| last + 1)..];
    let ours = frames.iter().filter_map(|name| Function::read(name));
    ours.take(DEEPEST).collect()
}

/// `…::h0a1b2c3d4e5f6071`, which is another in every build.
fn without_hash(name: &str) -> &str {
    match name.rsplit_once("::h") {
        Some((name, hash)) if hash.len() == 16 && hash.bytes().all(|it| it.is_ascii_hexdigit()) => {
            name
        }
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stack_is_of_our_functions_from_where_it_went_wrong() {
        let backtrace = "\
   0: pacer::reports::crashed::h0a1b2c3d4e5f6071
             at ./crates/pacer/src/reports.rs:10:5
   1: std::panicking::panic_with_hook
   2: core::panicking::panic_fmt
   3: core::option::unwrap_failed
   4: <pacer_engine::catch_up::Engine>::take_in
             at /home/alice/pacer/core/crates/engine/src/catch_up.rs:1:2
   5: pacer_daemon::follow::follow::{{closure}}::h0a1b2c3d4e5f6071
   6: <unknown>
   7: pacer::main
   8: main
";
        let found = stack(backtrace);
        let names: Vec<_> = found.iter().map(Function::text).collect();
        let expected = [
            "<pacer_engine::catch_up::Engine>::take_in",
            "pacer_daemon::follow::follow::{{closure}}",
            "pacer::main",
        ];
        assert_eq!(names, expected);
        // As a release writes it.
        let release = "\
   0: pacer::reports::hook::crashed
   1: <pacer::reports::hook::watch::{closure#0} as core::ops::function::Fn>::call
   2: <unknown>
   3: <unknown>
   4: pacer_daemon::follow::follow
   5: <unknown>
   6: pacer::main
";
        let found = stack(release);
        let names: Vec<_> = found.iter().map(Function::text).collect();
        assert_eq!(names, ["pacer_daemon::follow::follow", "pacer::main"]);
        // As a program without names writes it.
        assert!(stack("   0: <unknown>\n   1: <unknown>\n").is_empty());
        assert!(stack("disabled backtrace").is_empty());
    }

    #[test]
    fn a_stack_without_end_is_cut() {
        let line = "1: core::panicking::panic\n".to_owned();
        let endless = line + &"2: pacer::again_and_again\n".repeat(10_000);
        assert_eq!(stack(&endless).len(), DEEPEST);
    }
}
