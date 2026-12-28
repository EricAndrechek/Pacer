//! Puts into the program what setup writes out: the plugins for Claude Code, the
//! statusline step and, on Linux, `pacer-gate`. So there is one signed file to ship, and no
//! part of it that could be of another version.
//!
//! The step and `pacer-gate` are programs of their own, built before this one with other
//! settings (`core/install/build.sh`) and named in `PACER_STATUSLINE_STEP` and
//! `PACER_GATE_PROGRAM`. Without the step the build is one for development, and setup says that
//! the step is missing. Without `pacer-gate` setup writes none: Pacer.app and Homebrew have it
//! beside the program already, and where there is none agents ask the program.

// A build that cannot be done right must stop.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::{env, fs};

#[path = "src/setup/mark.rs"]
mod mark;

use mark::Mark;

fn main() {
    let here = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let plugins = here.join("../../plugins");
    println!("cargo::rerun-if-changed={}", plugins.display());
    println!("cargo::rerun-if-env-changed=PACER_STATUSLINE_STEP");
    println!("cargo::rerun-if-env-changed=PACER_GATE_PROGRAM");

    let mut out = String::from("pub const PLUGINS: &[CarriedPlugin] = &[\n");
    let mut all = Mark::new();
    for folder in folders(&plugins) {
        if !folder.join(".claude-plugin/plugin.json").is_file() {
            continue;
        }
        let mut mark = Mark::new();
        let mut files = String::new();
        for path in files_in(&folder) {
            let name = path.strip_prefix(&folder).unwrap().to_str().unwrap();
            mark = mark.add(name.as_bytes()).add(&fs::read(&path).unwrap());
            let path = path.canonicalize().unwrap();
            writeln!(files, "        ({name:?}, include_bytes!({path:?})),").unwrap();
        }
        let name = folder.file_name().unwrap().to_str().unwrap();
        let mark = mark.text();
        all = all.add(mark.as_bytes());
        writeln!(
            out,
            "    CarriedPlugin {{ folder: {name:?}, mark: {mark:?}, files: &[\n{files}    ] }},"
        )
        .unwrap();
    }
    out.push_str("];\n");

    for (name, variable) in [
        ("STEP", "PACER_STATUSLINE_STEP"),
        ("GATE", "PACER_GATE_PROGRAM"),
    ] {
        let program = env::var_os(variable).filter(|path| !path.is_empty());
        match program.map(PathBuf::from) {
            Some(path) => {
                let path = path.canonicalize().expect(variable);
                println!("cargo::rerun-if-changed={}", path.display());
                all = all.add(&fs::read(&path).unwrap());
                writeln!(
                    out,
                    "pub const {name}: Option<&[u8]> = Some(include_bytes!({path:?}));"
                )
                .unwrap();
            }
            None => writeln!(out, "pub const {name}: Option<&[u8]> = None;").unwrap(),
        }
    }
    writeln!(out, "pub const MARK: &str = {:?};", all.text()).unwrap();
    let into = PathBuf::from(env::var("OUT_DIR").unwrap()).join("carried.rs");
    fs::write(into, out).unwrap();
}

/// Sorted, so that the same source always makes the same program.
fn folders(inside: &Path) -> Vec<PathBuf> {
    sorted(inside)
        .into_iter()
        .filter(|path| path.is_dir())
        .collect()
}

fn files_in(folder: &Path) -> Vec<PathBuf> {
    let mut files = vec![];
    for path in sorted(folder) {
        if path.is_dir() {
            files.extend(files_in(&path));
        // What an editor or a Mac leaves there is no part of a plugin.
        } else if !matches!(path.file_name(), Some(name) if name == ".DS_Store") {
            files.push(path);
        }
    }
    files
}

fn sorted(folder: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(folder).unwrap_or_else(|error| panic!("{folder:?}: {error}"));
    let mut paths: Vec<_> = entries.map(|entry| entry.unwrap().path()).collect();
    paths.sort();
    paths
}
