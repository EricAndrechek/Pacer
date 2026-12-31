//! The files that this program carries for Claude Code to run, and their copies in
//! Pacer's data folder.
//!
//! Sessions use the copies while they are replaced. So each version of a plugin has a
//! folder of its own, which is there whole or not at all; one small file says which is the
//! one to use, and changes in one step. A version that was replaced stays for a month
//! ([`IS_USED`]), for the sessions that began with it.
//!
//! And `pacer-gate`, which is not a copy of Pacer's folder but goes beside the program
//! ([`Gate`]).

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs, process};

use pacer_platform_native::files::{is_written_within, make_folder, put, touch};
use pacer_source_claude::settings::{MARKETPLACE, Plugin};
use serde::{Deserialize, Serialize};

include!(concat!(env!("OUT_DIR"), "/carried.rs"));

pub struct CarriedPlugin {
    /// As in `core/plugins`.
    folder: &'static str,
    /// Another one for other files.
    mark: &'static str,
    files: &'static [(&'static str, &'static [u8])],
}

/// In the folder that Claude Code's settings name.
const INDEX: &str = ".claude-plugin/marketplace.json";

/// A file of each plugin. Its time says when the plugin was written, or replaced by another.
const MANIFEST: &str = ".claude-plugin/plugin.json";

/// How long a session is thought to use the plugin that it began with, after another came in
/// its place: the skill's commands are run from there.
const IS_USED: Duration = Duration::from_secs(30 * 24 * 60 * 60);

const STEP_FILE: &str = "bin/pacer-statusline";

/// What agents start for a gate and a status (`crates/gate`, `core/docs/gate.md`): it finds the
/// program beside itself by one of these names.
const GATE_FILE: &str = "pacer-gate";
const NAMES_IT_FINDS: [&str; 2] = ["pacer", "pacerd"];
/// What every `pacer-gate` says where it has nobody to ask (`crates/gate/src/main.rs`), so what
/// is in each of them: one written by an earlier version is Pacer's too.
pub const GATE_SAYS: &str = "pace: no Pacer to ask";

/// `None` when this build was made without it.
pub fn plugin(plugin: Plugin) -> Option<&'static CarriedPlugin> {
    let folder = match plugin {
        Plugin::Readings => "claude-readings",
        Plugin::Agents => "claude-agents",
    };
    PLUGINS.iter().find(|carried| carried.folder == folder)
}

/// The folder that Claude Code's settings name.
pub fn marketplace(data: &Path) -> PathBuf {
    data.join("plugins")
}

pub fn step(data: &Path) -> PathBuf {
    data.join(STEP_FILE)
}

#[derive(Serialize, Deserialize)]
struct Marketplace {
    name: String,
    owner: Owner,
    plugins: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
struct Owner {
    name: String,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    name: String,
    source: String,
}

impl CarriedPlugin {
    fn folder_name(&self, plugin: Plugin) -> String {
        format!("{}-{}", plugin.name(), self.mark)
    }
}

/// The plugins of this program, each with the name of its folder.
fn plugins() -> impl Iterator<Item = (Plugin, &'static CarriedPlugin, String)> {
    Plugin::ALL.into_iter().filter_map(|it| {
        let carried = plugin(it)?;
        Some((it, carried, carried.folder_name(it)))
    })
}

/// The small file that says which folders are the ones to use.
fn index() -> Vec<u8> {
    let entries = plugins().map(|(plugin, _, folder)| Entry {
        name: plugin.name().to_owned(),
        source: format!("./{folder}"),
    });
    let index = Marketplace {
        name: MARKETPLACE.to_owned(),
        owner: Owner {
            name: "Pacer".to_owned(),
        },
        plugins: entries.collect(),
    };
    serde_json::to_vec_pretty(&index).unwrap_or_default()
}

/// Every file that [`write`] makes, with its path below the data folder.
pub fn files() -> Vec<(String, Cow<'static, [u8]>)> {
    let mut all = vec![(format!("plugins/{INDEX}"), Cow::from(index()))];
    for (_, carried, folder) in plugins() {
        let files = carried.files.iter();
        all.extend(
            files.map(|(name, text)| (format!("plugins/{folder}/{name}"), Cow::from(*text))),
        );
    }
    all.extend(STEP.map(|program| (STEP_FILE.to_owned(), Cow::from(program))));
    all
}

/// Writes what is missing or different. `put` keeps every file whole for who reads it.
pub fn write(data: &Path) -> io::Result<()> {
    let folder = marketplace(data);
    let at = folder.join(INDEX);
    let before = in_use(&at);
    let mut now = BTreeSet::new();
    for (_, carried, name) in plugins() {
        write_plugin(&folder.join(&name), carried)?;
        now.insert(name);
    }
    if let Some(program) = STEP {
        let path = step(data);
        make_folder(&data.join("bin"))?;
        if !is_same(&path, program) || !is_program(&path) {
            put(&path, program, 0o700)?;
        }
    }
    for replaced in before.difference(&now) {
        // Without it, its time is when it was written.
        let _ = touch(&folder.join(replaced).join(MANIFEST));
    }
    let text = index();
    if !is_same(&at, &text) {
        make_folder(&folder.join(".claude-plugin"))?;
        put(&at, &text, 0o600)?;
    }
    for found in fs::read_dir(&folder)?.flatten() {
        let name = found.file_name().to_string_lossy().into_owned();
        let is_used = || is_written_within(&found.path().join(MANIFEST), IS_USED);
        let is_left = name.starts_with(".new-") || name.starts_with("pacer-") && !is_used();
        if is_left && !now.contains(&name) && !before.contains(&name) {
            // It is looked at again the next time.
            let _ = fs::remove_dir_all(found.path());
        }
    }
    Ok(())
}

/// The folders of the plugins that the file names.
fn in_use(index: &Path) -> BTreeSet<String> {
    let text = fs::read(index).unwrap_or_default();
    let found: Option<Marketplace> = serde_json::from_slice(&text).ok();
    let entries = found.into_iter().flat_map(|found| found.plugins);
    let names = entries.filter_map(|entry| Some(entry.source.strip_prefix("./")?.to_owned()));
    names.collect()
}

fn write_plugin(folder: &Path, plugin: &CarriedPlugin) -> io::Result<()> {
    let write_into = |folder: &Path| -> io::Result<()> {
        for (name, text) in plugin.files {
            let path = folder.join(name);
            if !is_as_carried(&path, text) {
                make_folder(path.parent().unwrap_or(folder))?;
                put(&path, text, if is_script(text) { 0o700 } else { 0o600 })?;
            }
        }
        Ok(())
    };
    if folder.is_dir() {
        return write_into(folder);
    }
    let mut new = OsString::from(format!(".new-{}-", process::id()));
    new.push(folder.file_name().unwrap_or_default());
    let new = folder.with_file_name(new);
    make_folder(&new)?;
    write_into(&new)?;
    match fs::rename(&new, folder) {
        // Another Pacer did the same.
        Err(error) if error.kind() == ErrorKind::DirectoryNotEmpty => fs::remove_dir_all(&new),
        renamed => renamed,
    }
}

/// Whether everything is there as this program has it.
pub fn is_written(data: &Path) -> bool {
    let mut files = files().into_iter();
    files.all(|(name, text)| is_as_carried(&data.join(name), &text))
        && (STEP.is_none() || is_program(&step(data)))
}

/// The skill's `pacer`, which is run as it is.
fn is_script(text: &[u8]) -> bool {
    text.starts_with(b"#!")
}

fn is_as_carried(path: &Path, text: &[u8]) -> bool {
    is_same(path, text) && (!is_script(text) || is_program(path))
}

fn is_same(path: &Path, text: &[u8]) -> bool {
    fs::read(path).is_ok_and(|there| there == text)
}

fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|found| found.permissions().mode() & 0o100 != 0)
}

/// `pacer-gate`, as this program carries it, and where it goes: beside the file of the program,
/// through every link, which is the one that an update replaces in place. The skill's `pacer`
/// script and the plugin's hook ask it for a gate wherever it is beside the program they find,
/// and ask the program where it is not. The Linux release carries it, as it carries the step;
/// Pacer.app and Homebrew have it beside the program already, and a build without it has none to
/// write.
pub struct Gate {
    pub path: PathBuf,
    pub program: &'static [u8],
}

/// Where this program carries it: `None` for most builds.
pub fn gate() -> Option<Gate> {
    let program = GATE?;
    let running = env::current_exe().and_then(fs::canonicalize).ok()?;
    Some(Gate {
        path: gate_beside(&running)?,
        program,
    })
}

/// Beside `program`, if that is a name it finds there. Beside one of another name it would find
/// none, and a gate asked of it would go ungated. Never into an app, whose files its signature
/// covers: Pacer.app has its own.
pub fn gate_beside(program: &Path) -> Option<PathBuf> {
    let name = program.file_name()?;
    let is_found = NAMES_IT_FINDS.iter().any(|known| name == *known);
    let is_ours = is_found && !pacer_update::is_in_app(program);
    is_ours.then(|| program.with_file_name(GATE_FILE))
}

impl Gate {
    /// Where it is missing or one of another version: a program for anybody to run, as the one
    /// beside it is. `put` keeps it whole for who starts it meanwhile. A file there that no
    /// setup wrote is somebody else's, as for [`Gate::remove`], and stays as it is: agents ask
    /// whatever program is there, as they would have before.
    pub fn write(&self) -> io::Result<()> {
        if is_same(&self.path, self.program) && is_program(&self.path) {
            return Ok(());
        }
        match fs::symlink_metadata(&self.path) {
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Ok(_) if is_same(&self.path, self.program) || is_a_gate(&self.path) => {}
            Ok(_) => return Ok(()),
            Err(error) => return Err(error),
        }
        put(&self.path, self.program, 0o755)
    }

    /// Where it is one that setup wrote, of this version or of one before an update that has
    /// not yet written its own: another is not setup's to take.
    pub fn remove(&self) -> io::Result<()> {
        match is_same(&self.path, self.program) || is_a_gate(&self.path) {
            true => fs::remove_file(&self.path),
            false => Ok(()),
        }
    }
}

/// Where it is one that setup wrote, of any version.
pub fn remove_gate(path: &Path) -> io::Result<()> {
    match is_a_gate(path) {
        true => fs::remove_file(path),
        false => Ok(()),
    }
}

fn is_a_gate(path: &Path) -> bool {
    let says = GATE_SAYS.as_bytes();
    // A few hundred kB at most; a file much longer than any is somebody else's.
    let is_small = fs::metadata(path).is_ok_and(|file| file.is_file() && file.len() < 1 << 22);
    is_small && fs::read(path).is_ok_and(|text| text.windows(says.len()).any(|at| at == says))
}

/// Takes the copies away. A session that runs goes on without them.
pub fn remove(data: &Path) -> io::Result<()> {
    for gone in [
        fs::remove_dir_all(marketplace(data)),
        fs::remove_file(step(data)),
        fs::remove_dir(data.join("bin")),
    ] {
        match gone {
            Err(error)
                if ![ErrorKind::NotFound, ErrorKind::DirectoryNotEmpty].contains(&error.kind()) =>
            {
                return Err(error);
            }
            _ => {}
        }
    }
    Ok(())
}
