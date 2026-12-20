//! What Pacer adds to Claude Code's settings, and how it comes out again.
//!
//! The plugins are turned on by two entries: a marketplace that is a folder of Pacer's
//! own, and the plugins of it that are on. Claude Code loads them from where they are,
//! says nothing about it, and nothing when an organization's settings forbid them or
//! the folder is gone. Not by `CLAUDE_CODE_PLUGIN_DIRS`, which would be one entry less:
//! where an organization sets `disableSideloadFlags`, Claude Code then does not start
//! (2.1.321 and 2.1.353), and an organization's settings come with the login.
//!
//! What tells Pacer of requests as they happen are variables under `env`, and a command for the
//! headers ([`Sends`]).
//!
//! Nothing here reads or writes a file: [`add`] and [`take_out`] turn one text into
//! another, so that it can be shown before it is done.

mod json;
mod policy;
mod sending;
mod statusline;

use std::fmt;

use serde::Serialize;

use json::{Node, Object};
use sending::HEADERS;

pub use json::Splice;
pub use policy::{Policy, what_is_off};
pub use sending::{Address, ENABLE, HEADERS_FILE, Sending, Sends, is_about_telemetry};
pub use statusline::Step;

/// The marketplace. Not `pacer`, which is the one on GitHub.
pub const MARKETPLACE: &str = "pacer-local";
/// The plugin for agents as it comes from GitHub. With that and ours, each does all of it.
const FROM_GITHUB: &str = "pacer@pacer";

const MARKETPLACES: &str = "extraKnownMarketplaces";
const PLUGINS: &str = "enabledPlugins";
const STATUSLINE: &str = "statusLine";
const COMMAND: &str = "command";
const ENV: &str = "env";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Plugin {
    /// Passes the limits on that Claude Code sees. Silent.
    Readings,
    /// Pauses work before a limit.
    Agents,
}

impl Plugin {
    pub const ALL: [Self; 2] = [Self::Readings, Self::Agents];

    /// As in its `plugin.json`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Readings => "pacer-readings",
            Self::Agents => "pacer-agents",
        }
    }

    /// As in the settings.
    pub fn key(self) -> String {
        format!("{}@{MARKETPLACE}", self.name())
    }
}

/// What is to be in the settings. What is there already and not named here stays.
#[derive(Clone, Default)]
pub struct Wanted<'a> {
    pub plugins: Vec<Plugin>,
    /// Turned off where they are on. No other file says anything of them.
    pub off: Vec<Plugin>,
    /// The folder with the marketplace.
    pub folder: String,
    pub step: Option<Step>,
    pub sends: Sends<'a>,
}

impl Wanted<'_> {
    /// What [`add`] puts into settings that have `there`, for a person to read: each entry
    /// in JSON. What goes in front of their own statusline is not in it.
    pub fn entries(&self, there: &InPlace) -> Vec<String> {
        let text = |text: &str| serde_json::Value::from(text).to_string();
        let mut entries = vec![];
        if !self.plugins.is_empty() && there.folder.as_ref() != Some(&self.folder) {
            entries.push(format!(
                "\"{MARKETPLACES}\": {{ \"{MARKETPLACE}\": {{ \"source\": \
                 {{ \"source\": \"directory\", \"path\": {} }} }} }}",
                text(&self.folder)
            ));
        }
        let new = self.plugins.iter();
        let new = new.filter(|plugin| !there.plugins.contains(plugin));
        let new = new.map(|plugin| format!("{}: true", text(&plugin.key())));
        let off = self.off.iter();
        let off = off.filter(|plugin| there.plugins.contains(plugin));
        let off = off.map(|plugin| plugin.key());
        let off = off.chain(self.replaces(there).then(|| FROM_GITHUB.to_owned()));
        let off = off.map(|key| format!("{}: false", text(&key)));
        let new: Vec<_> = new.chain(off).collect();
        if !new.is_empty() {
            entries.push(format!("\"{PLUGINS}\": {{ {} }}", new.join(", ")));
        }
        if let Sends::To(address) = self.sends {
            let missing = there.sending.missing(address).into_iter();
            let missing =
                missing.map(|(name, value)| (name, format!("\"{name}\": {}", text(&value))));
            let (headers, missing): (Vec<_>, Vec<_>) = missing.partition(|it| it.0 == HEADERS);
            let missing: Vec<_> = missing.into_iter().map(|(_, entry)| entry).collect();
            if !missing.is_empty() {
                entries.push(format!("\"{ENV}\": {{\n  {}\n}}", missing.join(",\n  ")));
            }
            entries.extend(headers.into_iter().map(|(_, entry)| entry));
        }
        if let Some(step) = &self.step
            && there.own_line.is_none()
            && there.step.as_ref() != Some(step)
        {
            entries.push(format!(
                "\"{STATUSLINE}\": {{ \"type\": \"{COMMAND}\", \"{COMMAND}\": {} }}",
                text(&step.before(""))
            ));
        }
        entries
    }

    /// Whether the one from GitHub is turned off, as ours has its place.
    fn replaces(&self, there: &InPlace) -> bool {
        there.from_github && self.plugins.contains(&Plugin::Agents)
    }

    /// What goes out of settings that have `there`, of [`Sends`].
    pub fn taken_out(&self, there: &InPlace) -> Vec<&'static str> {
        match self.sends {
            Sends::Nowhere => there.sending.ours(),
            Sends::AsIs | Sends::To(_) => vec![],
        }
    }
}

/// The settings as they will be, and what makes them so.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Change {
    pub text: String,
    pub splices: Vec<Splice>,
}

impl Change {
    fn of(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            splices: vec![],
        }
    }

    fn make(&mut self, splice: Splice) {
        self.text = splice.apply(&self.text);
        self.splices.push(splice);
    }
}

/// Why a file is left alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unusable {
    NotJson {
        line: usize,
        column: usize,
    },
    /// The entry of this name is something else, or all of the file if it is empty.
    NotAnObject(String),
    /// The entry is there more than once.
    Twice(String),
    /// A statusline that is no command.
    StatusLine,
}

impl fmt::Display for Unusable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotJson { line, column } => write!(
                f,
                "it is not plain JSON (line {line}, column {column}; comments and a comma after \
                 the last entry are not allowed there)"
            ),
            Self::NotAnObject(key) if key.is_empty() => f.write_str("it is not a JSON object"),
            Self::NotAnObject(key) => write!(f, "its “{key}” is not an object"),
            Self::Twice(key) => write!(f, "it has “{key}” twice"),
            Self::StatusLine => write!(f, "its “{STATUSLINE}” is not a command"),
        }
    }
}

/// Where the plugins are, as Claude Code's settings have it.
#[derive(Serialize)]
struct Marketplace<'a> {
    source: Source<'a>,
}

#[derive(Serialize)]
struct Source<'a> {
    source: &'a str,
    path: &'a str,
}

impl<'a> Marketplace<'a> {
    fn at(path: &'a str) -> Self {
        let source = "directory";
        Self {
            source: Source { source, path },
        }
    }
}

#[derive(Serialize)]
struct StatusLine {
    r#type: &'static str,
    command: String,
}

/// `text` with what is wanted. Nothing to change is no splices.
pub fn add(text: &str, wanted: &Wanted) -> Result<Change, Unusable> {
    let mut change = Change::of(if text.trim().is_empty() { "{}\n" } else { text });
    if change.text != text {
        // An empty file is what `touch` leaves. It was no settings, and now is.
        change.splices.push(Splice {
            at: 0,
            old: text.to_owned(),
            new: change.text.clone(),
        });
    }
    let before = change.splices.len();
    if !wanted.plugins.is_empty() {
        let marketplace = Marketplace::at(&wanted.folder);
        set(&mut change, Some(MARKETPLACES), MARKETPLACE, &marketplace)?;
        for plugin in &wanted.plugins {
            set(&mut change, Some(PLUGINS), &plugin.key(), &true)?;
        }
    }
    let there = in_place(&change.text)?;
    for plugin in wanted.off.iter().filter(|it| there.plugins.contains(it)) {
        set(&mut change, Some(PLUGINS), &plugin.key(), &false)?;
    }
    if wanted.replaces(&there) {
        set(&mut change, Some(PLUGINS), FROM_GITHUB, &false)?;
    }
    if let Sends::To(address) = wanted.sends {
        for (name, value) in there.sending.missing(address) {
            set(&mut change, object_of(name), name, &value)?;
        }
    }
    for name in wanted.taken_out(&there) {
        unset(&mut change, object_of(name), name)?;
    }
    if let Some(step) = &wanted.step {
        put_before(&mut change, step)?;
    }
    if change.splices.len() == before {
        return Ok(Change::of(text));
    }
    Ok(change)
}

/// Where this one of [`Sending`] is.
fn object_of(name: &str) -> Option<&'static str> {
    (name != HEADERS).then_some(ENV)
}

/// Makes `key` in `object`, or in the settings themselves, be `value`.
fn set(
    change: &mut Change,
    object: Option<&str>,
    key: &str,
    value: &impl Serialize,
) -> Result<(), Unusable> {
    let text = change.text.clone();
    let root = json::read(&text)?;
    let inner = match object {
        None => &root,
        Some(object) => match root.object(object)? {
            Some(inner) => inner,
            None => {
                let empty = serde_json::json!({});
                change.make(json::insert(&text, &root, &root, object, &empty));
                return set(change, Some(object), key, value);
            }
        },
    };
    let splice = match inner.member(key)? {
        None => json::insert(&text, &root, inner, key, value),
        Some(member) => {
            let there: Option<serde_json::Value> =
                serde_json::from_str(&text[member.value.span()]).ok();
            if there == serde_json::to_value(value).ok() {
                return Ok(());
            }
            json::replace(&text, &root, member, value)
        }
    };
    change.make(splice);
    Ok(())
}

fn put_before(change: &mut Change, step: &Step) -> Result<(), Unusable> {
    let text = change.text.clone();
    let root = json::read(&text)?;
    let Some(line) = line(&text, &root)? else {
        let line = StatusLine {
            r#type: COMMAND,
            command: step.before(""),
        };
        change.make(json::insert(&text, &root, &root, STATUSLINE, &line));
        return Ok(());
    };
    let new = match Step::of(&line.command) {
        Some((there, _)) if there == *step => return Ok(()),
        // For another folder, from another time.
        Some((there, _)) => Some((there.before(""), step.before(""))),
        None => None,
    };
    let (old, new) = match new {
        Some((old, new)) => (escaped(&old), escaped(&new)),
        None => (String::new(), escaped(&step.before(&line.command))),
    };
    if !text[line.at..].starts_with(&old) {
        return Err(Unusable::StatusLine);
    }
    let at = line.at;
    change.make(Splice { at, old, new });
    Ok(())
}

struct Line {
    command: String,
    /// Where the text of the command begins, after the quotation mark.
    at: usize,
}

/// The person's statusline.
fn line(text: &str, root: &Object) -> Result<Option<Line>, Unusable> {
    let Some(member) = root.member(STATUSLINE)? else {
        return Ok(None);
    };
    let Node::Object(line) = &member.value else {
        return Err(Unusable::StatusLine);
    };
    let word = |key: &str| -> Result<(String, usize), Unusable> {
        let member = line.member(key)?.ok_or(Unusable::StatusLine)?;
        let Node::Text(span) = &member.value else {
            return Err(Unusable::StatusLine);
        };
        let word = serde_json::from_str(&text[span.clone()]);
        Ok((word.map_err(|_| Unusable::StatusLine)?, span.start + 1))
    };
    if word("type")?.0 != COMMAND {
        return Err(Unusable::StatusLine);
    }
    let (command, at) = word(COMMAND)?;
    Ok(Some(Line { command, at }))
}

/// As it is written within a JSON string.
fn escaped(text: &str) -> String {
    let quoted = serde_json::Value::from(text).to_string();
    quoted[1..quoted.len() - 1].to_owned()
}

/// `text` without anything of Pacer's. `made` are the splices of earlier [`add`]s, in
/// their order: while what they put in is where they put it, the text becomes what it
/// was to the byte. Since then the person may have changed it, and then what is ours is
/// looked for.
pub fn take_out(text: &str, made: &[Splice]) -> Result<Change, Unusable> {
    if !is_ours_in(text)? {
        return Ok(Change::of(text));
    }
    let undone = made
        .iter()
        .rev()
        .try_fold(text.to_owned(), |text, splice| splice.undo(&text));
    if let Some(undone) = undone
        && is_ours_in(&undone) == Ok(false)
    {
        let whole = Splice {
            at: 0,
            old: text.to_owned(),
            new: undone,
        };
        let mut change = Change::of(text);
        change.make(whole);
        return Ok(change);
    }
    let mut change = Change::of(text);
    // One that is off there, and was not put there by us, is the person's own word.
    let off = in_place(text)?.turned_off;
    let is_theirs = |plugin: &Plugin| {
        off.contains(plugin) && !made.iter().any(|it| it.new.contains(&plugin.key()))
    };
    for plugin in Plugin::ALL.into_iter().filter(|plugin| !is_theirs(plugin)) {
        unset(&mut change, Some(PLUGINS), &plugin.key())?;
    }
    unset(&mut change, Some(MARKETPLACES), MARKETPLACE)?;
    for name in in_place(text)?.sending.ours() {
        unset(&mut change, object_of(name), name)?;
    }
    take_from_before(&mut change, made)?;
    Ok(change)
}

fn unset(change: &mut Change, object: Option<&str>, key: &str) -> Result<(), Unusable> {
    let text = change.text.clone();
    let root = json::read(&text)?;
    let inner = match object {
        None => Some(&root),
        Some(object) => root.object(object)?,
    };
    let Some(inner) = inner else {
        return Ok(());
    };
    let splice = match (json::remove(&text, inner, key), object) {
        // An empty one says nothing, whoever made it.
        (Some(_), Some(object)) if inner.members.len() == 1 => json::remove(&text, &root, object),
        (splice, _) => splice,
    };
    if let Some(splice) = splice {
        change.make(splice);
    }
    Ok(())
}

fn take_from_before(change: &mut Change, made: &[Splice]) -> Result<(), Unusable> {
    let text = change.text.clone();
    let root = json::read(&text)?;
    // What is not a command was changed since: Claude Code rewrites the file, and writes `null`
    // or `{}` where there was a line. Nothing of ours is in it, and it stays.
    let line = match line(&text, &root) {
        Err(Unusable::StatusLine) => return Ok(()),
        found => found?,
    };
    let Some(line) = line else {
        return Ok(());
    };
    let Some((step, length)) = Step::of(&line.command) else {
        return Ok(());
    };
    if line.command[length..].trim().is_empty() {
        change
            .splices
            .extend(json::remove(&text, &root, STATUSLINE));
        if let Some(splice) = change.splices.last() {
            change.text = splice.apply(&text);
        }
        return Ok(());
    }
    // `exec` goes too if it was put there.
    let put = |between: &str| escaped(&format!("{}{between}", step.before("")));
    let with_exec = put("; exec ");
    let candidates = [
        made.iter()
            .any(|splice| splice.new == with_exec)
            .then_some(with_exec),
        Some(put("; ")),
        Some(put("")),
    ];
    let rest = &text[line.at..];
    let Some(old) = candidates
        .into_iter()
        .flatten()
        .find(|put| rest.starts_with(put))
    else {
        return Err(Unusable::StatusLine);
    };
    change.make(Splice {
        at: line.at,
        old,
        new: String::new(),
    });
    Ok(())
}

/// What of Pacer's is in some settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InPlace {
    /// On, and not only there.
    pub plugins: Vec<Plugin>,
    /// Named, with whatever value. A person can turn one off there.
    pub turned_off: Vec<Plugin>,
    /// The plugin for agents from GitHub is on. It is the person's, and not taken out.
    pub from_github: bool,
    /// Where the marketplace is said to be.
    pub folder: Option<String>,
    pub step: Option<Step>,
    /// The command of the person's own statusline, if they have one.
    pub own_line: Option<String>,
    /// What the settings set for Claude Code's own processes, and so for the plugins:
    /// another data folder there than here, and the two do not meet.
    pub data_dir: Option<String>,
    pub data_home: Option<String>,
    pub sending: Sending,
}

impl InPlace {
    pub fn is_any(&self) -> bool {
        !self.plugins.is_empty()
            || !self.turned_off.is_empty()
            || self.folder.is_some()
            || self.step.is_some()
            || !self.sending.ours().is_empty()
    }
}

fn is_ours_in(text: &str) -> Result<bool, Unusable> {
    if text.trim().is_empty() {
        return Ok(false);
    }
    in_place(text).map(|found| found.is_any())
}

pub fn in_place(text: &str) -> Result<InPlace, Unusable> {
    if text.trim().is_empty() {
        return Ok(InPlace::default());
    }
    json::read(text)?;
    let value: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    let state = |plugin: &Plugin| value[PLUGINS][plugin.key()].as_bool();
    let of = |wanted: bool| {
        let all = Plugin::ALL.into_iter();
        all.filter(|plugin| state(plugin) == Some(wanted)).collect()
    };
    let word = |value: &serde_json::Value| value.as_str().map(str::to_owned);
    let command = value[STATUSLINE][COMMAND].as_str().unwrap_or_default();
    let step = Step::of(command);
    let own = &command[step.as_ref().map_or(0, |(_, length)| *length)..];
    let has_own = !own.trim().is_empty() || step.is_none() && !value[STATUSLINE].is_null();
    Ok(InPlace {
        plugins: of(true),
        turned_off: of(false),
        from_github: value[PLUGINS][FROM_GITHUB].as_bool() == Some(true),
        folder: word(&value[MARKETPLACES][MARKETPLACE]["source"]["path"]),
        own_line: has_own.then(|| own.to_owned()),
        step: step.map(|(step, _)| step),
        data_dir: word(&value[ENV]["PACER_DATA_DIR"]),
        data_home: word(&value[ENV]["XDG_DATA_HOME"]),
        sending: Sending::of(&value[ENV], &value[HEADERS]),
    })
}

#[cfg(test)]
mod tests;
