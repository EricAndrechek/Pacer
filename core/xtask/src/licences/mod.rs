//! `cargo xtask licences` writes `licenses.txt`, the licence notices of everything that is
//! linked into the programs that we release, and `cargo xtask check` fails when the file
//! that is committed is not what that would write now. `pacer licenses` prints the file
//! (it is part of the program), and the Mac app has it in its bundle.
//!
//! What is in it: the crates that `pacer` and `pacer-statusline` link in the four builds that
//! we make, as `gather` finds them; the licences that each crate offers, one chosen by `spdx`
//! (MIT, then Apache-2.0, then the rest of the list there); and what is no crate but is in the
//! program: Rust's standard library, musl on Linux, and SQLite.

mod gather;
mod spdx;
mod text;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

/// Where the text is written, from the workspace root.
const FILE: &str = "licenses.txt";

/// A file of fewer characters than this that names no licence is a pointer to another file.
const POINTER: usize = 200;

/// The command that writes it, which a failing check names.
const COMMAND: &str = "cargo xtask licences";

const HEAD: &str = "\
These are the licences of what is built into Pacer's programs: the Rust crates that they use,
and what is no crate (Rust's standard library, SQLite and, on Linux, musl). A text that several
parts have is printed once, with the names of all of them above it.

This file is made by `cargo xtask licences`. Do not edit it.";

/// Texts of what is no crate, and of crates that ship none. Each is taken word for word from
/// where the comment says, and checked into `xtask/licences/`.
struct Own {
    /// Who it is for: crate names, or a plain description.
    names: &'static [&'static str],
    text: &'static str,
}

const EXTRA: &[Own] = &[
    // The standard library of the compiler that releases are built with (1.100.1, the
    // container image of `install/build.sh`). Made from, in https://github.com/rust-lang/rust
    // at the tag 1.100.1: LICENSE-MIT; LICENSES/Unicode-3.0.txt (the tables in core);
    // LICENSES/LLVM-exception.txt (the unwinder); and the licence of each crate that the
    // library links in, MIT where there is a choice. Those come from COPYRIGHT-library.html
    // of that release (share/doc/rust in the toolchain), except addr2line, adler2, miniz_oxide
    // and object, which that file does not list, and which are from the LICENSE-MIT of the
    // heads of gimli-rs/addr2line (1cccf48), oyvindln/adler2 (89a031a),
    // Frommi/miniz_oxide (7600725) and gimli-rs/object (9bd1cc9). What its COPYRIGHT file asks
    // of a binary is those notices.
    Own {
        names: &["Rust standard library"],
        text: include_str!("../../licences/rust-std.txt"),
    },
    // `COPYRIGHT` of musl 1.2.5 (the version of Alpine 3.23 that the image has), from the
    // tag v1.2.5 of https://github.com/kraj/musl, a mirror of upstream's git.
    Own {
        names: &["musl libc, in the programs for Linux"],
        text: include_str!("../../licences/musl.txt"),
    },
    // `LICENSE.md` of https://github.com/sqlite/sqlite: the notice that its source files have,
    // for the SQLite that libsqlite3-sys compiles in.
    Own {
        names: &["SQLite, in libsqlite3-sys"],
        text: include_str!("../../licences/sqlite.txt"),
    },
];

/// Crates that ship no licence text of their own. All five are of one repository,
/// https://github.com/madsmtm/objc2, whose LICENSE.md at the commits of these versions only
/// says "MIT" and links to opensource.org: the text is its LICENSE-MIT.txt (blob ce8c4c1, last
/// changed in ee9a7ad, 2026-03-18), as the repository has it today.
const SHIPS_NONE: &[(&str, &str)] = &[
    ("block2", include_str!("../../licences/objc2.txt")),
    ("objc2", include_str!("../../licences/objc2.txt")),
    ("objc2-encode", include_str!("../../licences/objc2.txt")),
    ("objc2-foundation", include_str!("../../licences/objc2.txt")),
    (
        "objc2-user-notifications",
        include_str!("../../licences/objc2.txt"),
    ),
];

/// `cargo xtask licences`: writes the file.
pub fn write(root: &Path) -> Result<(), String> {
    let text = make(root)?;
    fs::write(root.join(FILE), text).map_err(|error| format!("{FILE}: {error}"))?;
    println!("wrote core/{FILE}");
    Ok(())
}

/// What `cargo xtask check` finds wrong: a licence that is not on the list, a crate without a
/// text, a file that is not what would be written now.
pub fn check(root: &Path) -> Result<Vec<String>, String> {
    let made = match make(root) {
        Ok(text) => text,
        Err(problem) => return Ok(vec![problem]),
    };
    Ok(match fs::read_to_string(root.join(FILE)) {
        Ok(committed) if committed == made => vec![],
        Ok(_) => vec![format!(
            "core/{FILE} is out of date: run `{COMMAND}` and commit it"
        )],
        Err(_) => vec![format!(
            "core/{FILE} is missing: run `{COMMAND}` and commit it"
        )],
    })
}

fn make(root: &Path) -> Result<String, String> {
    let crates = gather::linked(root)?;
    // Printed text -> who has it.
    let mut groups: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut problems = Vec::new();
    for krate in &crates {
        match texts_of(krate) {
            Ok(texts) => {
                for text in texts {
                    groups.entry(text).or_default().insert(krate.name.clone());
                }
            }
            Err(problem) => problems.push(problem),
        }
    }
    if !problems.is_empty() {
        return Err(problems.join("\nerror: "));
    }
    for own in EXTRA {
        let text = text::tidy(own.text);
        groups
            .entry(text)
            .or_default()
            .extend(own.names.iter().map(|name| (*name).to_owned()));
    }
    Ok(render(&groups))
}

/// Every text that has to go with one crate.
fn texts_of(krate: &gather::Linked) -> Result<Vec<String>, String> {
    let name = &krate.name;
    let Some(license) = &krate.license else {
        return Err(format!(
            "{name} {} says nothing of its licence",
            krate.version
        ));
    };
    let chosen = spdx::parse(license)
        .and_then(|expr| spdx::choose(&expr))
        .map_err(|why| {
            format!(
                "{name} {} is “{license}”, and {why} is not on the list of licences we accept \
                 (xtask/src/licences/spdx.rs)",
                krate.version
            )
        })?;
    let files = text::files(name, &krate.dir)?;
    let mut texts = Vec::new();
    let mut covered = BTreeSet::new();
    for (file, content) in &files {
        let ids = text::licences_in(content);
        let wanted = ids.iter().any(|id| chosen.contains(*id));
        // A notice goes with Apache-2.0. A file that is none of the licences we know may say
        // more than they do, so, being in doubt, it is printed; unless it is a line or two
        // that only points to the files that are (`MIT OR Apache-2.0`).
        let in_doubt = ids.is_empty() && content.trim().len() > POINTER;
        let notice = text::is_notice(file) && chosen.contains("Apache-2.0");
        if wanted || in_doubt || notice {
            texts.push(text::tidy(content));
            covered.extend(ids.iter().map(|id| (*id).to_owned()));
        }
    }
    let missing: Vec<&String> = chosen.iter().filter(|id| !covered.contains(*id)).collect();
    if missing.is_empty() {
        return Ok(texts);
    }
    // A crate that ships no text.
    if files.is_empty()
        && let Some((_, text)) = SHIPS_NONE.iter().find(|(known, _)| known == name)
    {
        return Ok(vec![text::tidy(text)]);
    }
    Err(format!(
        "{name} {} has no text of {} in its files, and none in xtask/licences (SHIPS_NONE)",
        krate.version,
        missing
            .iter()
            .map(|id| id.as_str())
            .collect::<Vec<_>>()
            .join(" and ")
    ))
}

fn render(groups: &BTreeMap<String, BTreeSet<String>>) -> String {
    let mut ordered: Vec<(&BTreeSet<String>, &String)> =
        groups.iter().map(|(text, names)| (names, text)).collect();
    ordered.sort();
    let rule = "=".repeat(78);
    let mut out = format!("{HEAD}\n");
    for (names, text) in ordered {
        out.push_str(&format!("\n{rule}\n{}\n{rule}\n\n{text}\n", wrapped(names)));
    }
    out
}

/// The names in lines of at most 78 characters, as `a, b, c`.
fn wrapped(names: &BTreeSet<String>) -> String {
    let mut lines: Vec<String> = Vec::new();
    for name in names {
        match lines.last_mut() {
            Some(line) if line.len() + name.len() + 2 <= 78 => {
                line.push_str(", ");
                line.push_str(name);
            }
            _ => lines.push(name.clone()),
        }
    }
    lines.join(",\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_wrapped_before_they_are_too_long() {
        let names: BTreeSet<String> = (0..30).map(|n| format!("crate-number-{n}")).collect();
        let lines = wrapped(&names);
        assert!(lines.lines().all(|line| line.len() <= 79), "{lines}");
        assert_eq!(lines.matches("crate-number").count(), 30);
    }

    #[test]
    fn a_text_that_two_crates_have_is_printed_once() {
        let mut groups = BTreeMap::new();
        groups.insert(
            "TEXT".to_owned(),
            BTreeSet::from(["b".to_owned(), "a".to_owned()]),
        );
        let out = render(&groups);
        assert_eq!(out.matches("TEXT").count(), 1);
        assert!(out.contains("a, b"));
    }

    #[test]
    fn the_texts_that_are_ours_are_whole() {
        for own in EXTRA {
            assert!(own.text.lines().count() > 3, "{:?}", own.names);
        }
        for (name, text) in SHIPS_NONE {
            assert!(text.contains("Permission is hereby granted"), "{name}");
        }
    }
}
