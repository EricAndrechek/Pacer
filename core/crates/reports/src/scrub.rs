//! Takes out of a text whatever names a person, a project or a login, before it can leave
//! this computer.
//!
//! The messages here are built from types that hold no text from outside, so there should
//! be nothing to find. This is for the day somebody is wrong about that: everything that is
//! sent goes through it, and nothing else in Pacer opens a way past it.
//!
//! The same rules in the same order as the Mac app's `TelemetryScrubber`, with what Linux
//! calls a home folder besides. The order matters: a home folder has in it the name that
//! Claude Code's folder for a project has too.

use serde_json::Value;

/// No text of ours is longer.
const LONGEST: usize = 200;

/// The home folder is cut to `~`, and so is everybody else's. `home` is where this person's
/// is, which can be anywhere.
pub fn scrub(text: &str, home: &str) -> String {
    let mut text = text.to_owned();
    if home.len() > 1 {
        text = text.replace(home, "~");
    }
    let rules: [(&str, Find); 8] = [
        ("~", other_home),
        ("<project>", project_folder),
        ("<email>", email),
        ("<redacted>", bearer),
        ("<redacted>", key),
        ("<redacted>", long_hex),
        ("<redacted>", long_run),
        ("~", root_home),
    ];
    for (instead, find) in rules {
        text = replace(&text, instead, find);
    }
    text
}

/// [`scrub`], and then what may be in a report of a crash on a Mac and has no place in any
/// message of this program: a path, an id, or more text than a sentence.
pub fn clean(text: &str, home: &str) -> String {
    let text = replace(&scrub(text, home), "<id>", id);
    let text = replace(&text, "<path>", path);
    match text.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    }
}

/// Every text in `value`, also the names of its fields.
pub fn clean_all(value: Value, home: &str) -> Value {
    match value {
        Value::String(text) => Value::String(clean(&text, home)),
        Value::Array(all) => {
            let all = all.into_iter().map(|value| clean_all(value, home));
            Value::Array(all.collect())
        }
        Value::Object(all) => {
            let all = all.into_iter();
            let all = all.map(|(name, value)| (clean(&name, home), clean_all(value, home)));
            Value::Object(all.collect())
        }
        number => number,
    }
}

/// How many bytes of `rest` to take out, from its beginning. The first argument is the
/// character before it.
type Find = fn(Option<char>, &str) -> Option<usize>;

fn replace(text: &str, instead: &str, find: Find) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut rest, mut before) = (text, None);
    while let Some(next) = rest.chars().next() {
        let length = match find(before, rest) {
            Some(length) if length > 0 => {
                out.push_str(instead);
                length
            }
            _ => {
                out.push(next);
                next.len_utf8()
            }
        };
        before = rest[..length].chars().next_back();
        rest = &rest[length..];
    }
    out
}

/// How many bytes of `text` are such characters, from its beginning.
fn run(text: &str, is_one: impl Fn(char) -> bool) -> usize {
    text.find(|next| !is_one(next)).unwrap_or(text.len())
}

/// What a regular expression calls `\w`, for the ASCII that tokens are made of.
fn is_word(next: char) -> bool {
    next.is_ascii_alphanumeric() || next == '_'
}

fn is_inside_word(before: Option<char>) -> bool {
    before.is_some_and(is_word)
}

fn other_home(_: Option<char>, rest: &str) -> Option<usize> {
    let folder = ["/Users/", "/home/"]
        .into_iter()
        .find(|folder| rest.starts_with(folder))?;
    let is_name = |next: char| !next.is_whitespace() && !matches!(next, '/' | ':' | '"' | '\'');
    let name = run(&rest[folder.len()..], is_name);
    (name > 0).then_some(folder.len() + name)
}

fn root_home(before: Option<char>, rest: &str) -> Option<usize> {
    const ROOT: &str = "/root";
    let after = rest.strip_prefix(ROOT)?.chars().next();
    let is_it = !is_inside_word(before) && !after.is_some_and(|it| is_word(it) || it == '-');
    is_it.then_some(ROOT.len())
}

/// `-Users-alice-Code-acme`, as Claude Code calls the folder it keeps a project's sessions
/// in. It goes before the rule for long runs could leave half of it.
fn project_folder(_: Option<char>, rest: &str) -> Option<usize> {
    let start = ["-Users-", "-home-", "-root-"]
        .into_iter()
        .find(|start| rest.starts_with(start))?;
    let is_name = |next: char| next.is_ascii_alphanumeric() || matches!(next, '.' | '_' | '-');
    let name = run(&rest[start.len()..], is_name);
    (name > 0).then_some(start.len() + name)
}

fn email(before: Option<char>, rest: &str) -> Option<usize> {
    let is_local =
        |next: char| next.is_ascii_alphanumeric() || matches!(next, '.' | '_' | '%' | '+' | '-');
    if before.is_some_and(is_local) {
        return None; // it was looked at from its beginning
    }
    let local = run(rest, is_local);
    let after = rest[local..].strip_prefix('@')?;
    if local == 0 {
        return None;
    }
    let is_domain = |next: char| next.is_ascii_alphanumeric() || matches!(next, '.' | '-');
    let domain = &after[..run(after, is_domain)];
    // Up to the last dot that has letters after it.
    domain.rmatch_indices('.').find_map(|(dot, _)| {
        let letters = run(&domain[dot + 1..], |next| next.is_ascii_alphabetic());
        (dot > 0 && letters >= 2).then_some(local + 1 + dot + 1 + letters)
    })
}

fn bearer(_: Option<char>, rest: &str) -> Option<usize> {
    const BEARER: &str = "bearer";
    let start = rest.get(..BEARER.len())?;
    if !start.eq_ignore_ascii_case(BEARER) {
        return None;
    }
    let after = &rest[BEARER.len()..];
    let space = run(after, char::is_whitespace);
    let is_token = |next: char| {
        next.is_ascii_alphanumeric() || matches!(next, '.' | '_' | '~' | '+' | '/' | '=' | '-')
    };
    let token = run(&after[space..], is_token);
    (space > 0 && token > 0).then_some(BEARER.len() + space + token)
}

fn key(before: Option<char>, rest: &str) -> Option<usize> {
    const STARTS: [&str; 12] = [
        "sk-ant-",
        "sk-",
        "ghp_",
        "gho_",
        "ghs_",
        "ghu_",
        "ghr_",
        "github_pat_",
        "xoxa-",
        "xoxb-",
        "xoxp-",
        "xoxr-",
    ];
    if is_inside_word(before) {
        return None;
    }
    STARTS.into_iter().find_map(|start| {
        let after = rest.strip_prefix(start)?;
        let length = run(after, |next| is_word(next) || next == '-');
        (length >= 8).then_some(start.len() + length)
    })
}

/// A key, a hash or a token. Not a UUID, which has dashes.
fn long_hex(before: Option<char>, rest: &str) -> Option<usize> {
    if is_inside_word(before) {
        return None;
    }
    let length = run(rest, |next| next.is_ascii_hexdigit());
    let ends = !rest[length..].chars().next().is_some_and(is_word);
    (length >= 32 && ends).then_some(length)
}

/// A token always has a digit. A long name often has none, and stays.
fn long_run(before: Option<char>, rest: &str) -> Option<usize> {
    let is_one = |next: char| is_word(next) || matches!(next, '+' | '/' | '-');
    if before.is_some_and(is_one) {
        return None;
    }
    let length = run(rest, is_one);
    let has_digit = rest[..length].contains(|next: char| next.is_ascii_digit());
    let ends = run(&rest[length..], |next| next == '=').min(2);
    (length >= 40 && has_digit).then_some(length + ends)
}

/// `0a1b2c3d-4e5f-4061-8293-a4b5c6d7e8f9`
fn id(before: Option<char>, rest: &str) -> Option<usize> {
    const PARTS: [usize; 5] = [8, 4, 4, 4, 12];
    if is_inside_word(before) {
        return None;
    }
    let mut length = 0;
    for (nth, part) in PARTS.into_iter().enumerate() {
        if nth > 0 {
            rest[length..].strip_prefix('-')?;
            length += 1;
        }
        if run(&rest[length..], |next| next.is_ascii_hexdigit()) != part {
            return None;
        }
        length += part;
    }
    Some(length)
}

/// From the root or from a home folder. A path inside our own source has no `/` in front.
fn path(before: Option<char>, rest: &str) -> Option<usize> {
    if before.is_some_and(|it| is_word(it) || matches!(it, '.' | '>' | '/')) {
        return None;
    }
    let start = run(rest, |next| next == '~');
    let after = rest[start..].strip_prefix('/')?;
    let is_path = |next: char| !next.is_whitespace() && !matches!(next, '"' | '\'');
    let length = run(after, is_path);
    (start <= 1 && length > 0).then_some(start + 1 + length)
}

#[cfg(test)]
mod tests;
