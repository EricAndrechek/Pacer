//! `pacer licenses`: the notices of what is built into the program come with every copy.

#![cfg(unix)]
// These start the program and wait, and a helper that fails is a failed test.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use common::Home;

#[test]
fn the_program_prints_the_licences_that_are_inside_it() {
    let home = Home::new();
    let done = home.run("licenses");
    assert_eq!(done.status.code(), Some(0));
    let said = String::from_utf8(done.stdout).unwrap();
    // Of a crate, of what has no crate, and of C that is compiled in.
    for part in [
        "Permission is hereby granted, free of charge",
        "Apache License",
        "Rust standard library",
        "SQLite, in libsqlite3-sys",
        "aws-lc-sys",
    ] {
        assert!(said.contains(part), "{part}");
    }
    // The file that `cargo xtask check` keeps up to date is what is printed.
    let file = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../licenses.txt"));
    assert_eq!(said, file.unwrap());
    assert!(home.run("licenses --help").status.success());
}

#[test]
fn it_takes_no_words_and_is_in_the_full_help_after_the_first_commands() {
    let home = Home::new();
    let done = home.run("licenses now");
    assert_eq!(done.status.code(), Some(1));
    let help = home.text("--help");
    let at = |word: &str| help.find(word).unwrap();
    assert!(at("pacer licenses") > at("pacer gate"));
    assert!(at("pacer licenses") > at("pacer usage"));
}
