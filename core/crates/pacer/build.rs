//! Puts into the program what setup writes out: the plugins for Claude Code and the
//! statusline step. So there is one signed file to ship, and no part of it that could be
//! of another version.
//!
//! The step is a program of its own, built before this one with other settings
//! (`core/install/build.sh`) and named in `PACER_STATUSLINE_STEP`. Without it the build is
//! one for development, and setup says that the step is missing.

// A build that cannot be done right must stop.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::{env, fs};

fn main() {
    let here = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let plugins = here.join("../../plugins");
    println!("cargo::rerun-if-changed={}", plugins.display());
    println!("cargo::rerun-if-env-changed=PACER_STATUSLINE_STEP");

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
            mark.add(name.as_bytes());
            mark.add(&fs::read(&path).unwrap());
            let path = path.canonicalize().unwrap();
            writeln!(files, "        ({name:?}, include_bytes!({path:?})),").unwrap();
        }
        let name = folder.file_name().unwrap().to_str().unwrap();
        let mark = mark.text();
        all.add(mark.as_bytes());
        writeln!(
            out,
            "    CarriedPlugin {{ folder: {name:?}, mark: {mark:?}, files: &[\n{files}    ] }},"
        )
        .unwrap();
    }
    out.push_str("];\n");

    let step = env::var_os("PACER_STATUSLINE_STEP").filter(|path| !path.is_empty());
    match step.map(PathBuf::from) {
        Some(path) => {
            let path = path.canonicalize().expect("PACER_STATUSLINE_STEP");
            println!("cargo::rerun-if-changed={}", path.display());
            all.add(&fs::read(&path).unwrap());
            writeln!(
                out,
                "pub const STEP: Option<&[u8]> = Some(include_bytes!({path:?}));"
            )
            .unwrap();
        }
        None => out.push_str("pub const STEP: Option<&[u8]> = None;\n"),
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

/// FNV-1a. It tells one version from the next and keeps nobody out, so it need not be
/// more than these lines.
struct Mark(u64);

impl Mark {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn add(&mut self, bytes: &[u8]) {
        for byte in (bytes.len() as u64).to_le_bytes().iter().chain(bytes) {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn text(&self) -> String {
        format!("{:016x}", self.0)
    }
}
