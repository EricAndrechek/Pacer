//! Which crates are linked into what we release, and where their sources are.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// A target, and the arguments that it is built with.
pub type Build = (&'static str, &'static [&'static str]);

/// What a release is built for and with: `core/install/build.sh` (Linux, with the code that
/// replaces the program) and `build-mac.sh` (no features). A crate that any of the four
/// links is in.
pub const BUILDS: &[Build] = &[
    (
        "x86_64-unknown-linux-musl",
        &["--features", "pacer/self-update"],
    ),
    (
        "aarch64-unknown-linux-musl",
        &["--features", "pacer/self-update"],
    ),
    ("x86_64-apple-darwin", &[]),
    ("aarch64-apple-darwin", &[]),
];

/// The two programs that people get.
pub const PROGRAMS: &[&str] = &["pacer", "pacer-statusline"];

/// The window program, of its own workspace (`crates/window`), for where it is meant to run:
/// Linux (glibc, for the libraries of the desktop that it opens) and Windows.
pub const WINDOW_BUILDS: &[Build] = &[
    ("x86_64-unknown-linux-gnu", &[]),
    ("aarch64-unknown-linux-gnu", &[]),
    ("x86_64-pc-windows-msvc", &[]),
];

pub const WINDOW_PROGRAMS: &[&str] = &["pacer-window"];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Linked {
    pub name: String,
    pub version: String,
    /// The SPDX expression in its manifest.
    pub license: Option<String>,
    /// Where its source is, with its licence files.
    pub dir: PathBuf,
}

/// What `programs` link, of the workspace at `root`, in each of `builds`.
///
/// And the names of the crates of the workspace itself that they link, which are not notices.
pub fn linked(
    root: &Path,
    builds: &[Build],
    programs: &[&str],
) -> Result<(Vec<Linked>, BTreeSet<String>), String> {
    let mut own = BTreeSet::new();
    let mut wanted: BTreeSet<(String, String)> = BTreeSet::new();
    let mut sources: BTreeMap<(String, String), Linked> = BTreeMap::new();
    for (target, features) in builds {
        let tree = cargo(root, tree_args(target, features, programs))?;
        wanted.extend(linked_in(&tree));
        own.extend(own_in(&tree));
        let meta = cargo(
            root,
            [
                "metadata",
                "--format-version",
                "1",
                "--locked",
                "--filter-platform",
                target,
            ],
        )?;
        sources.extend(packages(&meta)?);
    }
    let crates = wanted
        .into_iter()
        .map(|key| {
            sources
                .remove(&key)
                .ok_or_else(|| format!("cargo metadata does not know {} {}", key.0, key.1))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok((crates, own))
}

/// The names of the crates of this workspace in one `cargo tree`: the ones with a path after
/// their version.
pub fn own_in(tree: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for line in tree.lines() {
        let rest = line.trim_start_matches(|c: char| c.is_ascii_digit());
        let mut words = rest.split(' ');
        if let (Some(name), Some(_), Some(path)) = (words.next(), words.next(), words.next())
            && path.starts_with("(/")
            && !rest.contains("(proc-macro)")
        {
            found.insert(name.to_owned());
        }
    }
    found
}

fn tree_args<'a>(target: &'a str, features: &[&'a str], programs: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["tree", "--locked", "--target", target];
    for program in programs {
        args.extend(["--package", program]);
    }
    args.extend(features);
    // Normal edges only: not what tests or build scripts use. Without sharing, so that what
    // only a proc-macro uses can be told from what the program uses too.
    args.extend(["--edges", "normal", "--no-dedupe", "--prefix", "depth"]);
    args.extend(["--format", "{p}"]);
    args
}

/// `name version` of every crate from a registry in one `cargo tree --prefix depth`, other
/// than the proc-macros (which run in the compiler) and everything below them.
pub fn linked_in(tree: &str) -> BTreeSet<(String, String)> {
    let mut found = BTreeSet::new();
    // The depth of the proc-macro whose branch we are in.
    let mut skipping: Option<usize> = None;
    for line in tree.lines() {
        let digits = line.chars().take_while(char::is_ascii_digit).count();
        let Ok(depth) = line[..digits].parse::<usize>() else {
            continue;
        };
        if skipping.is_some_and(|from| depth > from) {
            continue;
        }
        skipping = None;
        let rest = &line[digits..];
        if rest.ends_with("(proc-macro)") || rest.contains("(proc-macro) ") {
            skipping = Some(depth);
            continue;
        }
        let mut words = rest.split(' ');
        let (Some(name), Some(version)) = (words.next(), words.next()) else {
            continue;
        };
        // A crate of this workspace has a path after its version; ours is not a notice.
        if words.next().is_some_and(|word| word.starts_with("(/")) {
            continue;
        }
        found.insert((name.to_owned(), version.trim_start_matches('v').to_owned()));
    }
    found
}

fn packages(meta: &str) -> Result<BTreeMap<(String, String), Linked>, String> {
    let meta: Value = serde_json::from_str(meta).map_err(|error| format!("metadata: {error}"))?;
    let all = meta["packages"]
        .as_array()
        .ok_or("metadata has no packages")?;
    let mut found = BTreeMap::new();
    for package in all {
        let text = |key: &str| package[key].as_str().map(str::to_owned);
        let (Some(name), Some(version), Some(manifest)) =
            (text("name"), text("version"), text("manifest_path"))
        else {
            continue;
        };
        let Some(dir) = Path::new(&manifest).parent() else {
            continue;
        };
        found.insert(
            (name.clone(), version.clone()),
            Linked {
                name,
                version,
                license: text("license"),
                dir: dir.to_path_buf(),
            },
        );
    }
    Ok(found)
}

#[allow(clippy::disallowed_methods)] // a developer tool, not part of Pacer
fn cargo(
    root: &Path,
    args: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>,
) -> Result<String, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|error| format!("cargo: {error}"))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(format!("cargo: {said}"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proc_macro_and_what_only_it_uses_are_not_linked() {
        let tree = "\
0pacer v0.1.0 (/src/core/crates/pacer)
1serde v1.0.1
2serde_core v1.0.1
2serde_derive v1.0.1 (proc-macro)
3syn v3.0.1
4proc-macro2 v1.0.1
1proc-macro2 v1.0.1
1itoa v1.0.2
0pacer-statusline v0.1.0 (/src/core/crates/statusline)
";
        let found: Vec<_> = linked_in(tree).into_iter().collect();
        let names: Vec<_> = found.iter().map(|(name, _)| name.as_str()).collect();
        // proc-macro2 is there once through itoa's sibling: a normal dependency of the program.
        assert_eq!(names, ["itoa", "proc-macro2", "serde", "serde_core"]);
        assert_eq!(found[1].1, "1.0.1");
    }

    #[test]
    fn what_only_a_proc_macro_uses_is_dropped() {
        let tree = "\
0pacer v0.1.0 (/src/core/crates/pacer)
1serde_derive v1.0.1 (proc-macro)
2syn v3.0.1
";
        assert!(linked_in(tree).is_empty());
    }
}
