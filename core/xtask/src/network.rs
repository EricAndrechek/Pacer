//! Only our own release builds can reach the network. Whoever builds Pacer, or gets it from
//! Homebrew, has a program without any code for it: they need not believe that it stays
//! silent.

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

const FEATURE: &str = "self-update";

pub fn check(root: &Path) -> Result<Vec<String>, String> {
    let (without, with) = (tree(root, &[])?, tree(root, &["--features", FEATURE])?);
    let (without, with) = (found(&without), found(&with));
    let mut problems = Vec::new();
    if !without.is_empty() {
        problems.push(format!(
            "`pacer` has network code without the feature {FEATURE}: {}",
            without.join(", ")
        ));
    }
    if !with.contains(&"ureq") {
        problems.push(format!(
            "`pacer` with {FEATURE} does not use ureq, so xtask/src/network.rs looks for the \
             wrong crates"
        ));
    }
    Ok(problems)
}

/// What `pacer` is made of on every system, one `name version` a line.
#[allow(clippy::disallowed_methods)] // a developer tool, not part of Pacer
fn tree(root: &Path, features: &[&str]) -> Result<String, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args(["tree", "--locked", "--package", "pacer", "--target", "all"])
        .args(["--edges", "normal,build", "--prefix", "none"])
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

fn found(tree: &str) -> Vec<&str> {
    let used = tree.lines().filter_map(|line| line.split(' ').next());
    let mut found: Vec<_> = used.filter(|name| NETWORK.contains(name)).collect();
    found.sort_unstable();
    found.dedup();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crate_is_known_by_its_whole_name() {
        let tree = "pacer v0.1.0 (/core/crates/pacer)\nrustls v0.23.0\nureq v3.0.0\nrustls v0.23.0 (*)\nringbuffer v1.0.0\n";
        assert_eq!(found(tree), ["rustls", "ureq"]);
    }
}
