//! Which crate may use which.

use std::path::Path;
use std::process::Command;

use serde_json::Value;

struct Crate {
    name: &'static str,
    /// The crates of this workspace it may use, as a normal, build or dev
    /// dependency. A crate tested against a real store is not behind a wall.
    uses: &'static [&'static str],
    /// The crates from outside it may use. `None`: any that [`ONLY_IN`] allows.
    outside: Option<&'static [&'static str]>,
    /// Has its own `[lints]`, because it must call the system with `unsafe`.
    own_lints: bool,
}

const fn krate(name: &'static str, uses: &'static [&'static str]) -> Crate {
    Crate {
        name,
        uses,
        outside: None,
        own_lints: false,
    }
}

const PLAIN: &[&str] = &["pacer-domain", "pacer-ports"];

/// The table in `docs/core-design.md`, "Modules and interfaces". Crates that do
/// not exist yet are listed, so that adding one as designed changes nothing here.
const CRATES: &[Crate] = &[
    Crate {
        outside: Some(&["serde", "serde_json", "sha2", "proptest"]),
        ..krate("pacer-domain", &[])
    },
    Crate {
        // zeroize: a token is wiped from memory as it is dropped (`Secret`).
        outside: Some(&["serde_json", "proptest", "zeroize"]),
        ..krate("pacer-ports", &["pacer-domain"])
    },
    krate("pacer-store-sqlite", PLAIN),
    krate("pacer-source-claude", PLAIN),
    // Reads the Mac app's old store once. What is Claude's in it, the other one knows.
    krate(
        "pacer-import-mac",
        &["pacer-domain", "pacer-ports", "pacer-source-claude"],
    ),
    // The system's kernels for products of matrices, and the network's own compiled for AVX2:
    // it calls them with `unsafe`, which pacer-forecast-nets may not use.
    Crate {
        own_lints: true,
        ..krate(
            "pacer-platform-native",
            &["pacer-domain", "pacer-ports", "pacer-forecast-nets"],
        )
    },
    krate("pacer-engine", PLAIN),
    Crate {
        outside: Some(&["serde", "serde_json"]),
        ..krate("pacer-alerts", PLAIN)
    },
    krate("pacer-forecast", PLAIN),
    // Pretrained networks, from the bytes of their weights: no file, no thread, no `unsafe`.
    Crate {
        outside: Some(&["serde", "serde_json", "bytemuck", "sha2"]),
        ..krate("pacer-forecast-nets", &["pacer-domain"])
    },
    // Every server is asked through it, so that there is one TLS stack to look at.
    krate("pacer-online", PLAIN),
    krate(
        "pacer-update",
        &["pacer-domain", "pacer-ports", "pacer-online"],
    ),
    // Sends crashes and how Pacer is used to its authors. What it may send is in its types.
    Crate {
        outside: Some(&["serde", "serde_json"]),
        ..krate("pacer-reports", PLAIN)
    },
    // Holds private keys for a moment, in the release workflow. Nothing uses it.
    krate("pacer-sign", &["pacer-domain", "pacer-update"]),
    krate("pacer-api", &["pacer-domain"]),
    krate(
        "pacer-daemon",
        &[
            "pacer-domain",
            "pacer-ports",
            "pacer-engine",
            "pacer-alerts",
            "pacer-api",
        ],
    ),
    krate(
        "pacer-client",
        &["pacer-domain", "pacer-ports", "pacer-api"],
    ),
    krate(
        "pacer",
        &[
            "pacer-domain",
            "pacer-ports",
            "pacer-store-sqlite",
            "pacer-source-claude",
            "pacer-import-mac",
            "pacer-platform-native",
            "pacer-engine",
            "pacer-forecast",
            "pacer-forecast-nets",
            "pacer-api",
            "pacer-daemon",
            "pacer-client",
            "pacer-online",
            "pacer-reports",
            "pacer-update",
        ],
    ),
    Crate {
        outside: Some(&[]),
        own_lints: true,
        ..krate("pacer-statusline", &[])
    },
    // What agents start for a gate and a status: it asks the daemon at its socket, or runs the
    // whole program in its place (`core/docs/gate.md`). No standard library, as the statusline
    // step, so it calls the system itself.
    Crate {
        outside: Some(&[]),
        own_lints: true,
        ..krate("pacer-gate", &[])
    },
    // The tray icon and window, of a workspace of its own (`crates/window`): it links Slint,
    // under the GPL, and so may know nothing of the engine but its answers, and nothing of the
    // forecasts. Checked by `cargo xtask check window`.
    Crate {
        outside: Some(&[
            "serde",
            "serde_json",
            "chrono",
            "slint",
            "slint-build",
            "ksni",
            "tray-icon",
            "png",
            "zbus",
        ]),
        ..krate("pacer-window", &["pacer-api", "pacer-domain"])
    },
    krate("xtask", &[]),
];

/// The window's own workspace, from `core`.
pub const WINDOW: &str = "crates/window";

/// What makes a window, which no lock file but the window's may name: the engine's builds,
/// tests and programs never compile it, by a feature or a mistake.
const TOOLKIT: &[&str] = &[
    "slint",
    "slint-build",
    "i-slint-",
    "ksni",
    "tray-icon",
    "muda",
];

/// Outside crates that give away what only one crate may do, or one of those named here.
const ONLY_IN: &[(&str, &str)] = &[
    ("rusqlite", "pacer-store-sqlite"),
    ("rusqlite", "pacer-import-mac"), // reads a file that is not ours, and never writes
    ("libsqlite3-sys", "pacer-store-sqlite"),
    ("notify", "pacer-platform-native"),
    ("block2", "pacer-platform-native"),
    ("objc2", "pacer-platform-native"),
    ("objc2-foundation", "pacer-platform-native"),
    ("objc2-user-notifications", "pacer-platform-native"),
    ("security-framework", "pacer-platform-native"),
    // What opens Claude Desktop's logins, which Electron encrypts so.
    ("aes", "pacer-source-claude"),
    ("cbc", "pacer-source-claude"),
    ("pbkdf2", "pacer-source-claude"),
    ("sha1", "pacer-source-claude"),
    ("zbus", "pacer-platform-native"),
    ("zbus", "pacer-window"), // in its tests, which stand in for a desktop's panel
    ("slint", "pacer-window"),
    ("slint-build", "pacer-window"),
    ("ksni", "pacer-window"),
    ("tray-icon", "pacer-window"),
    ("pkcs8", "pacer-sign"),
    ("httparse", "pacer-daemon"),
    ("ureq", "pacer-online"),
    ("rustls", "pacer-online"),
    ("rustls-native-certs", "pacer-online"),
    // A network's numbers, read from its weights where they lie, and multiplied.
    ("bytemuck", "pacer-forecast-nets"),
    ("safetensors", "pacer-forecast-nets"),
    // Which allocator a program has is said once, in the program (`pacer/src/main.rs`).
    ("mimalloc", "pacer"),
    ("libmimalloc-sys", "pacer"),
];

/// The walls of the engine's workspace, and that its lock file has no toolkit in it.
pub fn check(root: &Path) -> Result<Vec<String>, String> {
    let mut problems = check_in(root)?;
    let lock = std::fs::read_to_string(root.join("Cargo.lock"))
        .map_err(|error| format!("Cargo.lock: {error}"))?;
    problems.extend(toolkit_in(&lock));
    Ok(problems)
}

/// The walls of the window's workspace.
pub fn check_window(root: &Path) -> Result<Vec<String>, String> {
    check_in(&root.join(WINDOW))
}

fn toolkit_in(lock: &str) -> Vec<String> {
    lock.lines()
        .filter_map(|line| line.strip_prefix("name = \""))
        .map(|name| name.trim_end_matches('"'))
        .filter(|name| {
            TOOLKIT
                .iter()
                .any(|toolkit| name == toolkit || (toolkit.ends_with('-') && name.starts_with(toolkit)))
        })
        .map(|name| {
            format!("core/Cargo.lock has {name}: only {WINDOW}, a workspace of its own, may (xtask/src/edges.rs)")
        })
        .collect()
}

#[allow(clippy::disallowed_methods)] // a developer tool, not part of Pacer
fn check_in(workspace: &Path) -> Result<Vec<String>, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args(["metadata", "--format-version=1", "--no-deps", "--locked"])
        .current_dir(workspace)
        .output()
        .map_err(|error| format!("cargo metadata: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo metadata: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let metadata: Value =
        serde_json::from_slice(&output.stdout).map_err(|error| error.to_string())?;
    let mut problems = edge_problems(&metadata);
    for package in packages(&metadata) {
        let name = text(package, "name");
        let manifest = std::fs::read_to_string(text(package, "manifest_path"))
            .map_err(|error| error.to_string())?;
        let own_lints = CRATES
            .iter()
            .any(|known| known.name == name && known.own_lints);
        if !own_lints
            && !manifest
                .replace(' ', "")
                .contains("[lints]\nworkspace=true")
        {
            problems.push(format!(
                "{name} does not inherit the workspace lints ([lints] workspace = true)"
            ));
        }
    }
    Ok(problems)
}

fn edge_problems(metadata: &Value) -> Vec<String> {
    let ours: Vec<_> = packages(metadata)
        .map(|package| text(package, "name"))
        .collect();
    let mut problems = Vec::new();
    for package in packages(metadata) {
        let name = text(package, "name");
        let Some(known) = CRATES.iter().find(|known| known.name == name) else {
            problems.push(format!(
                "{name} is not in the table in xtask/src/edges.rs: say what it may use"
            ));
            continue;
        };
        for dependency in package["dependencies"].as_array().into_iter().flatten() {
            let dependency = text(dependency, "name");
            let inside =
                ours.contains(&dependency) || CRATES.iter().any(|known| known.name == dependency);
            let allowed = if inside {
                known.uses.contains(&dependency)
            } else {
                let mut homes = ONLY_IN.iter().filter(|(only, _)| *only == dependency);
                let has_home = homes.clone().next().is_some();
                known
                    .outside
                    .is_none_or(|outside| outside.contains(&dependency))
                    && (!has_home || homes.any(|(_, home)| *home == name))
            };
            if !allowed {
                problems.push(format!(
                    "{name} may not use {dependency} (xtask/src/edges.rs)"
                ));
            }
        }
    }
    problems
}

fn packages(metadata: &Value) -> impl Iterator<Item = &Value> {
    metadata["packages"].as_array().into_iter().flatten()
}

fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn problems(name: &str, dependency: &str) -> Vec<String> {
        edge_problems(
            &json!({ "packages": [{ "name": name, "dependencies": [{ "name": dependency }] }] }),
        )
    }

    #[test]
    fn the_walls_stand() {
        assert!(problems("pacer-engine", "pacer-ports").is_empty());
        assert!(problems("pacer-store-sqlite", "rusqlite").is_empty());
        assert!(problems("pacer-import-mac", "rusqlite").is_empty());
        assert!(problems("pacer", "pacer-store-sqlite").is_empty());
        assert!(problems("pacer-forecast-nets", "bytemuck").is_empty());
        assert!(problems("pacer-platform-native", "pacer-forecast-nets").is_empty());
        assert!(problems("pacer", "pacer-forecast-nets").is_empty());
        for (name, dependency) in [
            ("pacer-engine", "pacer-store-sqlite"),
            ("pacer-engine", "rusqlite"),
            ("pacer-source-claude", "pacer-engine"),
            ("pacer-domain", "tokio"),
            ("pacer-domain", "pacer-ports"),
            ("pacer-statusline", "serde"),
            ("pacer-gate", "pacer-client"),
            ("pacer-gate", "libc"),
            ("pacer-something-new", "serde"),
            ("pacer-engine", "bytemuck"),
            ("pacer-forecast", "bytemuck"),
            ("pacer-forecast-nets", "pacer-ports"),
            ("pacer-forecast-nets", "pacer-platform-native"),
            ("pacer-forecast-nets", "rayon"),
        ] {
            assert_eq!(
                problems(name, dependency).len(),
                1,
                "{name} -> {dependency}"
            );
        }
    }

    #[test]
    fn the_window_reads_the_engine_s_answers_and_nothing_else() {
        assert!(problems("pacer-window", "pacer-api").is_empty());
        assert!(problems("pacer-window", "slint").is_empty());
        assert!(problems("pacer-window", "zbus").is_empty());
        for (name, dependency) in [
            ("pacer-window", "pacer-client"),
            ("pacer-window", "pacer-forecast"),
            ("pacer-window", "pacer-engine"),
            ("pacer-window", "tokio"),
            ("pacer", "slint"),
            ("pacer-daemon", "ksni"),
            ("pacer-platform-native", "tray-icon"),
        ] {
            assert_eq!(
                problems(name, dependency).len(),
                1,
                "{name} -> {dependency}"
            );
        }
    }

    #[test]
    fn the_engine_s_lock_file_has_no_toolkit() {
        let lock = "[[package]]\nname = \"serde\"\n\n[[package]]\nname = \"i-slint-core\"\n\n[[package]]\nname = \"slinte\"\n";
        assert_eq!(toolkit_in(lock).len(), 1);
        assert!(toolkit_in("name = \"ksni\"\nname = \"tray-icon\"\n").len() == 2);
    }

    #[test]
    fn the_table_names_only_crates_it_has() {
        for krate in CRATES {
            for used in krate.uses {
                assert!(
                    CRATES.iter().any(|known| known.name == *used),
                    "{} uses {used}",
                    krate.name
                );
            }
        }
    }
}
