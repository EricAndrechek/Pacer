//! Claude Code's own lists of plugins and marketplaces. It notes there what it once
//! loaded, and an entry without its settings does nothing. The lists are not ours to
//! write, so Claude Code is asked to take our entry out. It changes the settings too if
//! they still name the marketplace, so this comes after them.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::Path;
use std::time::Duration;

use pacer_platform_native::commands;
use pacer_source_claude::settings::MARKETPLACE;
use serde_json::Value;

use super::service::on_path;
use super::{Here, fence};

/// It takes a tenth of a second.
const LIMIT: Duration = Duration::from_secs(20);

/// What a person types for the same.
pub const COMMAND: &str = "claude plugin marketplace remove pacer-local";

/// Whether a folder of Claude Code's has us in its lists.
pub fn is_in(folder: &Path) -> bool {
    let list = |name: &str| -> Option<Value> {
        let text = fs::read(folder.join("plugins").join(name)).ok()?;
        serde_json::from_slice(&text).ok()
    };
    let ours = format!("@{MARKETPLACE}");
    let marketplaces = list("known_marketplaces.json").unwrap_or_default();
    let plugins = list("installed_plugins.json").unwrap_or_default();
    let mut plugins = plugins["plugins"].as_object().into_iter().flatten();
    !marketplaces[MARKETPLACE].is_null() || plugins.any(|(name, _)| name.ends_with(&ours))
}

/// Whether we are in none of its lists any more.
pub fn take_out(here: &Here, folder: &Path) -> bool {
    if fence::check(folder).is_err() {
        return false;
    }
    let home = &here.places.home;
    let usual = home.join(".local/bin/claude");
    let claude = on_path("claude").or_else(|| usual.is_file().then_some(usual));
    let Some(claude) = claude else {
        return false;
    };
    // Named for its usual folder too, it would keep its other files somewhere else.
    let mut named = OsString::from("CLAUDE_CONFIG_DIR=");
    named.push(folder);
    let mut words: Vec<&OsStr> = if folder == home.join(".claude") {
        vec!["-u".as_ref(), "CLAUDE_CONFIG_DIR".as_ref()]
    } else {
        vec![named.as_ref()]
    };
    words.push(claude.as_ref());
    words.extend(COMMAND.split(' ').skip(1).map(OsStr::new));
    let quiet = [
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1".as_ref()),
        ("DISABLE_AUTOUPDATER", "1".as_ref()),
    ];
    let ended = commands::run("env".as_ref(), &words, &quiet, LIMIT);
    ended.is_ok_and(|ended| ended.is_good()) && !is_in(folder)
}
