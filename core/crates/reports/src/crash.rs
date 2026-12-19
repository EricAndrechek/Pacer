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

/// What the standard library calls when there is a panic.
const HOOKS: [&str; 2] = ["reports::hook::", "pacer::parts::"];

/// The functions of ours in a backtrace as the standard library writes it, the innermost
/// first. Without the hooks, which only look at the crash.
///
/// Each is judged by its own name and never by where it is in the list: the standard library
/// catches a panic around every thread and around `main`, so its functions for that are at
/// both ends, and which of them are named differs by system and by build.
pub fn stack(backtrace: &str) -> Vec<Function> {
    // `  12: pacer::daemon::run`, and then maybe a line that says where that is.
    let names = backtrace.lines().filter_map(|line| {
        let (number, name) = line.trim_start().split_once(": ")?;
        let is_frame = number.bytes().all(|byte| byte.is_ascii_digit());
        is_frame.then(|| without_hash(name.trim()))
    });
    let names = names.filter(|name| !HOOKS.iter().any(|hook| name.contains(hook)));
    names.filter_map(Function::read).take(DEEPEST).collect()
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
   0: pacer::reports::hook::crashed::h0a1b2c3d4e5f6071
             at ./crates/pacer/src/reports/hook.rs:10:5
   0: pacer::parts::end_with_each::{{closure}}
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
    fn what_the_standard_library_puts_around_our_code_takes_none_of_it_away() {
        // As Linux writes it for a program with all its names (Rust 1.100.1).
        let main = "\
   0: <std::backtrace::Backtrace>::create
   1: pacer::reports::hook::watch::{closure#0}
   2: std::panicking::panic_with_hook
   3: std::panicking::panic_handler::{closure#0}
   4: std::sys::backtrace::__rust_end_short_backtrace::<std::panicking::panic_handler::{closure#0}, !>
   5: core::panicking::panic_fmt
   6: core::panicking::panic_bounds_check
   7: pacer::run
   8: pacer::main
   9: <fn() as core::ops::function::FnOnce<()>>::call_once
  10: std::panicking::catch_unwind::do_call::<&dyn core::ops::function::Fn<(), Output = i32>, i32>
  11: std::panicking::catch_unwind::<isize, std::rt::lang_start_internal::{closure#0}>
  12: std::rt::lang_start_internal
  13: main
";
        let names = |text| -> Vec<_> {
            let found = stack(text);
            found.iter().map(|it| it.text().to_owned()).collect()
        };
        assert_eq!(names(main), ["pacer::run", "pacer::main"]);
        let thread = "\
   0: pacer::reports::hook::watch::{closure#0}
   1: core::panicking::panic_fmt
   2: pacer_daemon::errands::run
   3: std::sys::backtrace::__rust_begin_short_backtrace::<pacer_daemon::errands::start::{closure#0}, ()>
   4: std::panicking::catch_unwind::<(), core::panic::unwind_safe::AssertUnwindSafe<pacer_daemon::errands::start::{closure#0}>>
   5: <std::sys::thread::unix::Thread>::new::thread_start
";
        assert_eq!(names(thread), ["pacer_daemon::errands::run"]);
    }

    #[test]
    fn a_stack_without_end_is_cut() {
        let line = "1: core::panicking::panic\n".to_owned();
        let endless = line + &"2: pacer::again_and_again\n".repeat(10_000);
        assert_eq!(stack(&endless).len(), DEEPEST);
    }
}
