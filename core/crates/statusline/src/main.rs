//! The statusline step: `pacer-statusline FOLDER`.
//!
//! Claude Code runs the user's statusline on every redraw and gives it a few kilobytes
//! of JSON on its standard input, the only place an older Claude Code says how much of
//! the limits is used. Setup puts this program before the user's own, in the same line:
//!
//! ```sh
//! [ -x 'STEP' ] && 'STEP' 'FOLDER'; exec /the/users/own command   # a program and its words
//! [ -x 'STEP' ] && 'STEP' 'FOLDER'; anything | else, as it was    # any other shell line
//! [ -x 'STEP' ] && 'STEP' 'FOLDER'                                # there was none
//! ```
//!
//! FOLDER is Pacer's data folder, in quotes: on a Mac its path has a space.
//!
//! **It looks at the input without taking it** (`MSG_PEEK`), so the user's command reads
//! the bytes Claude Code sent from where Claude Code put them, whether this program ran,
//! crashed, was killed or is gone. Nothing here can change, cut or hold them. Running the
//! user's command from here instead would save one fork and lose that.
//!
//! What it saw goes to a file in the inbox (`core/docs/inbox.md`), unless that file says
//! the same of the limits already, as it does at most redraws. It understands none of it:
//! whatever Claude Code changes is the reader's problem, off this path. It prints nothing
//! and has nothing to report to.
//!
//! No standard library: what that costs to load is most of what a small program costs
//! (`docs/research/claude-code-data-sources.md`, "A statusline step"). Built for use with
//! `--profile statusline`, and for Linux without a C library to load
//! (`--target …-linux-musl`). In a debug or test build the standard library is linked for
//! the code that unwinds a panic, and nothing else is different.

#![no_std]
#![no_main]

#[cfg(panic = "unwind")]
extern crate std;

mod sys;
mod text;

use core::ffi::{CStr, c_char, c_int};
use core::mem::zeroed;
use core::ptr::null_mut;

use text::{Path, after, hash, object_after};

/// Claude Code sends 1 to 4 KB. More than this does not fit in a socket on Linux, nor
/// the half of it on macOS, where Bun, which Claude Code is built on, makes room for it.
const MOST: usize = 256 * 1024;

/// What was seen of the input. Not on the stack, where it would be cleared first: here,
/// what is not used is never touched and costs nothing.
static mut INPUT: [u8; MOST] = [0; MOST];

/// Claude Code writes the input as it starts the command, so it is there already. If
/// the machine is so busy that it is not, the user's command would wait for it too.
const WAIT_FOR_INPUT_MS: c_int = 50;

/// A disk that hangs must not hold up the user's line: the system ends the step.
const WAIT_FOR_DISK_US: u32 = 100_000;

/// The inbox has this many names for statuslines: an hour of slots for each of 64 groups
/// of sessions. It cannot grow past them, with or without Pacer. Limits reset on a
/// multiple of five minutes, so the last word before a reset keeps its name.
const SLOTS: i64 = 12;
const SLOT_S: i64 = 300;
const GROUPS: u32 = 64;

/// A limit that stays where it is need not be told sooner. Pacer leaves the file where it
/// is for as long, so that it can be seen here.
const AGAIN_AFTER_S: i64 = 60;

#[cfg(panic = "abort")]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    // Nothing here panics. If that were ever wrong: end, so that the user's line goes on.
    unsafe extern "C" {
        fn abort() -> !;
    }
    // SAFETY: takes nothing and does not return.
    unsafe { abort() }
}

#[unsafe(no_mangle)]
extern "C" fn main(count: c_int, arguments: *const *const c_char) -> c_int {
    if count < 2 {
        return 0;
    }
    // SAFETY: the system gives `count` C strings that live as long as the program.
    let folder = unsafe { CStr::from_ptr(*arguments.add(1)) }.to_bytes();
    // A folder from wherever the step is run would be another in each repository.
    if folder.first() != Some(&b'/') {
        return 0;
    }
    let seen = look();
    // The first redraw of a session says nothing of limits. There is nothing to keep.
    if let Some(limits) = object_after(seen, b"\"rate_limits\"") {
        keep(folder, seen, limits);
    }
    // Always well: a failure here is nobody's but Pacer's.
    0
}

/// What is waiting on the standard input, which stays there. Empty when that is no
/// socket: anything else can only be looked at by taking it.
fn look() -> &'static [u8] {
    let into = &raw mut INPUT;
    let peek = || {
        // SAFETY: at most `MOST` bytes go into `INPUT`, which nothing else uses yet.
        unsafe { sys::recv(0, into.cast(), MOST, sys::MSG_PEEK | sys::MSG_DONTWAIT) }
    };
    let mut got = peek();
    if got < 0 {
        let mut input = sys::PollFd {
            file: 0,
            events: sys::POLLIN,
            returned: 0,
        };
        // SAFETY: one entry, which lives until the call is over.
        if unsafe { sys::poll(&mut input, 1, WAIT_FOR_INPUT_MS) } > 0 {
            got = peek();
        }
    }
    let got = usize::try_from(got).unwrap_or(0).min(MOST);
    // SAFETY: from here on `INPUT` is only read, and all of it has a value.
    unsafe { core::slice::from_raw_parts(into.cast(), got) }
}

/// Leaves what was seen in the inbox, whole or not at all.
fn keep(folder: &[u8], seen: &[u8], limits: &[u8]) {
    // The session names the file, so that each keeps its own. Not understood, only
    // looked for: without it, all share one.
    let session = after(seen, b"\"session_id\":\"").unwrap_or_default();
    let group = hash(session.get(..36).unwrap_or_default()) % GROUPS;
    // SAFETY: asked for the time and for no copy of it.
    let now = unsafe { sys::time(null_mut()) };
    let slot = now / SLOT_S % SLOTS;

    let (mut kept, mut unfinished) = ([0; 1024], [0; 1024]);
    let name = |buffer, before: &[u8]| {
        let mut path = Path::new(buffer);
        path.add(folder).add(b"/inbox/").add(before);
        path.add(b"statusline-").number(slot as u32).add(b"-");
        path.number(group).add(b".json").fits()
    };
    if !(name(&mut kept, b"") && name(&mut unfinished, b".")) {
        return;
    }
    let (kept, unfinished) = (kept.as_ptr().cast(), unfinished.as_ptr().cast());
    // The file's time says when it was written, and in the part below a second what it
    // says of the limits: one look tells whether there is anything new. A disk that
    // cannot hold that part gets a file at every redraw, and nothing is lost.
    let time = sys::Time {
        seconds: now,
        nanoseconds: (hash(limits) % 1_000_000_000).into(),
    };
    // SAFETY: both paths end with a zero (`Path::fits`), `Stat` is a structure of numbers
    // for which zero is a value, and everything pointed to outlives the calls.
    unsafe {
        sys::ualarm(WAIT_FOR_DISK_US, 0);
        let mut last: sys::Stat = zeroed();
        if sys::stat(kept, &mut last) == 0
            && last.modified.nanoseconds == time.nanoseconds
            && (0..AGAIN_AFTER_S).contains(&(now - last.modified.seconds))
        {
            return;
        }
        // Only its owner may read it, and only one step at a time writes it.
        let flags = sys::O_WRONLY | sys::O_CREAT | sys::O_EXCL;
        let file = sys::open(unfinished, flags, 0o600);
        if file < 0 {
            // No inbox, or a step that was killed here left its file. The next redraw,
            // a moment away, finds the name free.
            sys::unlink(unfinished);
            return;
        }
        let wrote = sys::write(file, seen.as_ptr().cast(), seen.len());
        sys::futimens(file, &[time, time]);
        // In one step, so that a full disk or a kill leaves the last one as it was.
        if wrote != seen.len() as isize || sys::rename(unfinished, kept) != 0 {
            sys::unlink(unfinished);
        }
    }
}
