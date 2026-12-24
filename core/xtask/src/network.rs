//! Who can reach the network, in three steps that anybody can check for themselves:
//!
//! - `--no-default-features`: nobody. There is no code for it in the program, and none that
//!   writes a message to us.
//! - as it comes: limits and prices are asked for, crashes and how Pacer is used are told
//!   if the build was given an address, and nothing in it replaces a program.
//! - `--features self-update`, only for our own release builds: that too.

use std::path::Path;
use std::process::Command;

/// Crates that open connections or speak TLS. One that is missing here is no hole: the one
/// that is used is asserted below, and a second would have to be added by somebody.
const NETWORK: &[&str] = &[
    "aws-lc-rs",
    "aws-lc-sys",
    "curl",
    "h2",
    "hyper",
    "isahc",
    "minreq",
    "native-tls",
    "openssl",
    "openssl-sys",
    "quinn",
    "reqwest",
    "ring",
    "rustls",
    "rustls-native-certs",
    "tokio",
    "ureq",
    "webpki-roots",
];

/// The one that is used.
const USED: &str = "ureq";

/// What writes the messages that are sent to us, also when nothing could bring them.
const REPORTS: &str = "pacer-reports";

const UPDATER: &str = "pacer-update";
const UPDATES: &str = "self-update";

pub fn check(root: &Path) -> Result<Vec<String>, String> {
    let without = tree(root, "pacer", "all", &["--no-default-features"])?;
    let usual = tree(root, "pacer", "all", &[])?;
    let ours = tree(root, "pacer", "all", &["--features", UPDATES])?;
    Ok(problems(&without, &usual, &ours))
}

/// The window asks only the daemon, at its socket or on 127.0.0.1, with the standard library:
/// it has no code that could reach anything further, on the systems it is built for. (On the
/// web winit would bring tokio, through wasm-bindgen-futures.)
pub fn check_window(root: &Path) -> Result<Vec<String>, String> {
    let mut problems = Vec::new();
    for (target, _) in crate::licences::WINDOW_BUILDS {
        let window = tree(
            &root.join(crate::edges::WINDOW),
            "pacer-window",
            target,
            &[],
        )?;
        let code = found(&window);
        if !code.is_empty() {
            problems.push(format!(
                "`pacer-window` has network code for {target}: {}",
                code.join(", ")
            ));
        }
    }
    Ok(problems)
}

fn problems(without: &str, usual: &str, ours: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let code = found(without);
    if !code.is_empty() {
        problems.push(format!(
            "`pacer` has network code with --no-default-features: {}",
            code.join(", ")
        ));
    }
    if has(without, REPORTS) {
        problems.push(format!(
            "`pacer` has {REPORTS} with --no-default-features, which is to tell nobody anything"
        ));
    }
    if !has(usual, REPORTS) {
        problems.push(format!(
            "`pacer` as it comes does not use {REPORTS}, so xtask/src/network.rs looks for the \
             wrong crate"
        ));
    }
    for (tree, name) in [
        (usual, "as it comes"),
        (ours, "with --features self-update"),
    ] {
        if !found(tree).contains(&USED) {
            problems.push(format!(
                "`pacer` {name} does not use {USED}, so xtask/src/network.rs looks for the \
                 wrong crates"
            ));
        }
    }
    if updates_itself(usual) {
        problems.push(format!(
            "`pacer` as it comes has the code that replaces programs ({UPDATER}/{UPDATES}). It is \
             for our release builds alone"
        ));
    }
    if !updates_itself(ours) {
        problems.push(format!(
            "`pacer` with --features {UPDATES} cannot update itself, so xtask/src/network.rs \
             looks for the wrong feature"
        ));
    }
    problems
}

/// What a program is made of on every system, one `name version|its features` a line.
#[allow(clippy::disallowed_methods)] // a developer tool, not part of Pacer
fn tree(root: &Path, program: &str, target: &str, features: &[&str]) -> Result<String, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args(["tree", "--locked", "--package", program, "--target", target])
        .args(["--edges", "normal,build", "--prefix", "none"])
        .args(["--format", "{p}|{f}"])
        .args(features)
        .current_dir(root)
        .output()
        .map_err(|error| format!("cargo tree: {error}"))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(format!("cargo tree: {said}"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn has(tree: &str, name: &str) -> bool {
    tree.lines()
        .any(|line| line.split(' ').next() == Some(name))
}

fn found(tree: &str) -> Vec<&str> {
    let used = tree.lines().filter_map(|line| line.split(' ').next());
    let mut found: Vec<_> = used.filter(|name| NETWORK.contains(name)).collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// Whether the updater is in it, and not only what says who else updates it.
fn updates_itself(tree: &str) -> bool {
    tree.lines().any(|line| {
        let is_updater = line.split(' ').next() == Some(UPDATER);
        let features = line.rsplit_once('|').map_or("", |(_, features)| features);
        let mut features = features.split([',', ' ']);
        is_updater && features.any(|feature| feature == UPDATES)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: &str = "pacer v0.1.0 (/core/crates/pacer)|\npacer-update v0.1.0 (/core/up)|\n";
    const USUAL: &str = "pacer v0.1.0 (/core/crates/pacer)|default,online\n\
                         pacer-update v0.1.0 (/core/up)|\nureq v3.6.0|rustls\n\
                         pacer-reports v0.1.0 (/core/re)|\n";
    const OURS: &str = "pacer v0.1.0 (/core/crates/pacer)|default,online,self-update\n\
                        pacer-update v0.1.0 (/core/up)|self-update\nureq v3.6.0|rustls (*)\n\
                        pacer-reports v0.1.0 (/core/re)|\n";

    #[test]
    fn a_crate_is_known_by_its_whole_name() {
        let tree = "pacer v0.1.0 (/core/crates/pacer)|\nrustls v0.23.0|\nureq v3.0.0|a\nrustls v0.23.0 (*)|\nringbuffer v1.0.0|\n";
        assert_eq!(found(tree), ["rustls", "ureq"]);
    }

    #[test]
    fn each_build_has_what_it_says_and_no_more() {
        assert_eq!(problems(PLAIN, USUAL, OURS), [""; 0]);
        let tells = format!("{PLAIN}pacer-reports v0.1.0 (/core/re)|\n");
        let silent = USUAL.replace("pacer-reports", "other");
        for (without, usual, ours, wrong) in [
            (USUAL, USUAL, OURS, 2),
            (&tells, USUAL, OURS, 1),
            (PLAIN, PLAIN, OURS, 2),
            (PLAIN, &silent, OURS, 1),
            (PLAIN, OURS, OURS, 1),
            (PLAIN, USUAL, USUAL, 1),
        ] {
            assert_eq!(problems(without, usual, ours).len(), wrong);
        }
    }
}
