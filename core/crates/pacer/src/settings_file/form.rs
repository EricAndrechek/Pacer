//! The settings file as TOML: which line is which setting, and how a value is written there
//! (`core/docs/settings.md`, "The file").
//!
//! A setting's name is its place: the word's parts are tables, and so is each part of what
//! it is about, as `[project.color."git:github.com/acme/app"]`. Those of this computer alone
//! are under `[computer."<its name>"]`. A value with fields is the table at that place, and
//! any other value the last key, as `crashes = false` under `[telemetry]`.

use std::collections::BTreeMap;
use std::ops::Range;

use pacer_api::{FileProblem, SETTING, setting_path};
use pacer_domain::settings::{SettingName, words};
use serde_json::{Map, Number, Value};
use toml_edit::{Array, Document, DocumentMut, InlineTable, Item, Key, Table, TableLike};

/// Where the settings of each computer of its own are, by its name.
pub const COMPUTERS: &str = "computer";

/// In the table of a computer: the id of its store and of the file that is in, which makes it
/// that computer's. Names can be the same on two computers, and a store can be copied to
/// another one with its id. A table that has another id is not read, written or renamed, but
/// for one that a store made anew on the same computer takes as its own ([`mine`]).
pub const ID: &str = "id";

/// At the top of a file that Pacer starts.
pub const HEADER: &str = "\
# Pacer's settings. What is set anywhere, as in the app or with `pacer config`, is written
# here, and what is changed here is taken in. Each one, and what this file is:
# https://github.com/EricAndrechek/Pacer/blob/main/core/docs/settings.md
";

const NOT_TOML: &str = "cannot be read as TOML, so nothing in the file is taken in until it can be";
const NOT_A_TABLE: &str = "is not a table, and the settings that would be in it are not read";
const UNKNOWN: &str = "is no setting that this Pacer knows, and is left as it is";
const OF_THIS_COMPUTER: &str = "is of one computer alone, and is read under [computer.\"NAME\"]";
const OF_EVERY_COMPUTER: &str =
    "holds for every computer, and is read at the top of the file, not under [computer]";
const NOT_KEPT: &str = "is not read from the file, as Pacer changes it by itself";
const OTHER_WAY_ROUND: &str = "names the two projects the other way round: the one that sorts \
                               first comes first";
const NOT_A_NUMBER: &str = "is a number that cannot be stored";
const A_DATE: &str = "is a date, which no setting has";
const PUT_BACK: &str = "stays off: Pacer wrote a yes here before, so this one may be from an older \
                        copy of the file that was put back. Turn it on with `pacer telemetry WORD \
                        on` or the app's switch";
const TAKEN: &str = "is the table of another store, by its id, so this computer's settings are \
                     under [computer.\"NAME\"]. Where it was this computer's before its store \
                     was made anew, move what you want from it into that one";

/// Whether a setting is kept in the file. Each that comes has to say.
pub fn is_in_file(name: &SettingName) -> bool {
    match name {
        // A button sets it, for an hour or a day, and it ends by itself: in somebody's
        // dotfiles it would be a change every time.
        SettingName::AlertsMutedUntil { .. } => false,
        SettingName::ProjectPair(..)
        | SettingName::ProjectColor(_)
        | SettingName::ProjectBudget(_)
        | SettingName::Collection(_)
        | SettingName::CollectionFolders(_)
        | SettingName::AlertLimit { .. }
        | SettingName::AlertRule(_)
        | SettingName::AlertDayCost
        | SettingName::AlertReset
        | SettingName::AlertEarlyReset
        | SettingName::AlertDaySummary
        | SettingName::AlertLogin
        | SettingName::AlertEstimates
        | SettingName::AlertsOn
        | SettingName::AccountName(_)
        | SettingName::OnlineLimits
        | SettingName::OnlinePrices
        | SettingName::OnlineKeychain
        | SettingName::OnlineDesktop
        | SettingName::UpdateAutomatic
        | SettingName::ApiPort
        | SettingName::DesktopFolders
        | SettingName::SpareFolders
        | SettingName::MenuBar
        | SettingName::TelemetryCrashes
        | SettingName::TelemetryUsage => true,
    }
}

/// Where in the file `name` is, from the top. `None` for one that is not kept there.
pub fn place(name: &SettingName, computer: &str) -> Option<Vec<String>> {
    if !is_in_file(name) {
        return None;
    }
    let mut path = vec![];
    if name.is_of_this_computer() {
        path.extend([COMPUTERS.to_owned(), computer.to_owned()]);
    }
    path.extend(name.word().split('.').map(str::to_owned));
    path.extend(name.about());
    Some(path)
}

/// What the file says.
#[derive(Debug, Default)]
pub struct Found {
    /// What can be used, by the name in the store, settled as the store would have it.
    pub values: BTreeMap<String, Said>,
    /// Places in it, from the top, where something cannot be used: no setting there or under
    /// it is changed by what the file says, and none is written there.
    pub blocked: Vec<Vec<String>>,
    pub problems: Vec<FileProblem>,
    /// Whether anything is in it but comments and empty lines.
    pub says_anything: bool,
    /// The line of each that can be used, by the name in the store.
    pub lines: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Said {
    pub name: SettingName,
    pub value: Value,
}

impl Found {
    pub fn is_blocked(&self, path: &[String]) -> bool {
        self.blocked.iter().any(|blocked| path.starts_with(blocked))
    }
}

/// `computer` is the name of the table of this computer's own settings. Those of others are
/// not read.
pub fn read(text: &str, computer: &str) -> Result<Found, FileProblem> {
    let document = Document::parse(text).map_err(|error| FileProblem {
        line: error.span().map_or(1, |span| line(text, span.start)),
        name: None,
        problem: NOT_TOML.to_owned(),
    })?;
    let mut reader = Reader {
        text,
        computer,
        words: known(),
        found: Found::default(),
    };
    let top = document.as_table();
    reader.found.says_anything = !top.is_empty();
    reader.table(top, Tree::Everywhere, &[], &[], 1);
    Ok(reader.found)
}

/// Counted from 1.
fn line(text: &str, at: usize) -> u64 {
    let before = text.as_bytes().get(..at).unwrap_or(text.as_bytes());
    let breaks = before.iter().filter(|byte| **byte == b'\n').count();
    u64::try_from(breaks).unwrap_or(u64::MAX).saturating_add(1)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tree {
    Everywhere,
    /// Under this computer's own table.
    Here,
}

struct Word {
    word: &'static str,
    parts: usize,
    tree: Tree,
    is_kept: bool,
}

fn known() -> Vec<Word> {
    let all = words().map(|(word, parts)| {
        let about = vec!["x".to_owned(); parts];
        let name = SettingName::of(word, &about).ok()?;
        Some(Word {
            word,
            parts,
            tree: match name.is_of_this_computer() {
                true => Tree::Here,
                false => Tree::Everywhere,
            },
            is_kept: is_in_file(&name),
        })
    });
    all.flatten().collect()
}

enum Kind {
    /// The word, and how many parts after it say what the setting is about.
    Setting(&'static str, usize),
    /// A setting that is not read from the file.
    NotKept,
    /// Settings are under it.
    Inside,
    /// A setting, or the start of one, that is read in the other part of the file.
    Elsewhere(Tree),
    Unknown,
}

struct Reader<'a> {
    text: &'a str,
    computer: &'a str,
    words: Vec<Word>,
    found: Found,
}

impl Reader<'_> {
    fn kind(&self, tree: Tree, word: &str) -> Kind {
        let begins = |known: &Word| {
            let rest = known.word.strip_prefix(word);
            rest.is_some_and(|rest| rest.starts_with('.'))
        };
        let mine = self.words.iter().filter(|known| known.tree == tree);
        if let Some(known) = mine.clone().find(|known| known.word == word) {
            return match known.is_kept {
                true => Kind::Setting(known.word, known.parts),
                false => Kind::NotKept,
            };
        }
        if mine.clone().any(begins) {
            return Kind::Inside;
        }
        let other = self.words.iter().filter(|known| known.tree != tree);
        match other
            .clone()
            .any(|known| known.word == word || begins(known))
        {
            true => Kind::Elsewhere(tree),
            false => Kind::Unknown,
        }
    }

    fn line_of(&self, key: Option<&Key>, item: &Item, or: u64) -> u64 {
        let span = key.and_then(Key::span).or_else(|| item.span());
        span.map_or(or, |span| line(self.text, span.start))
    }

    fn problem(&mut self, line: u64, name: Option<&SettingName>, problem: &str) {
        let name = name.map(|name| {
            let path = setting_path(name.word(), &name.about());
            path.trim_start_matches(SETTING).to_owned()
        });
        self.found.problems.push(FileProblem {
            line,
            name,
            problem: problem.to_owned(),
        });
    }

    /// `word` is the parts of a setting's word that lead here, and `path` the whole way.
    fn table(
        &mut self,
        table: &dyn TableLike,
        tree: Tree,
        word: &[&str],
        path: &[String],
        at: u64,
    ) {
        for (key, item) in table.iter() {
            let line = self.line_of(table.key(key), item, at);
            let path = [path, &[key.to_owned()]].concat();
            if tree == Tree::Everywhere && word.is_empty() && key == COMPUTERS {
                self.computers(item, &path, line);
                continue;
            }
            // Whose table it is, which [`mine`] has read.
            if tree == Tree::Here && word.is_empty() && key == ID {
                continue;
            }
            // A key with a dot in it would be a second name for a place.
            let kind = match key.contains('.') {
                true => Kind::Unknown,
                false => self.kind(tree, &[word, &[key]].concat().join(".")),
            };
            match kind {
                Kind::NotKept => self.problem(line, None, NOT_KEPT),
                Kind::Setting(word, parts) => self.about(word, parts, item, vec![], &path, line),
                Kind::Inside => match item.as_table_like() {
                    Some(inner) => self.table(inner, tree, &[word, &[key]].concat(), &path, line),
                    None => self.blocked(path, line, None, NOT_A_TABLE),
                },
                Kind::Elsewhere(Tree::Everywhere) => {
                    let said = OF_THIS_COMPUTER.replace("NAME", self.computer);
                    self.problem(line, None, &said);
                    let place = [COMPUTERS, self.computer].map(str::to_owned);
                    let word = word.iter().chain([&key]).map(|it| (*it).to_owned());
                    let word: Vec<_> = word.collect();
                    self.moved(item, Tree::Here, &word, &[&place[..], &word].concat());
                }
                Kind::Elsewhere(Tree::Here) => {
                    self.problem(line, None, OF_EVERY_COMPUTER);
                    let word = word.iter().chain([&key]).map(|it| (*it).to_owned());
                    let word: Vec<_> = word.collect();
                    self.moved(item, Tree::Everywhere, &word, &word);
                }
                Kind::Unknown => self.problem(line, None, UNKNOWN),
            }
        }
    }

    /// Settings in the wrong part of the file, which are read in `tree`: their own places there
    /// are blocked, so that what the store has of each holds and is not written there while
    /// they are here. `word` is the parts of a word that lead to `item`, and `place` where in
    /// the file that word is read.
    fn moved(&mut self, item: &Item, tree: Tree, word: &[String], place: &[String]) {
        let joined = word.join(".");
        let mut known = self.words.iter().filter(|known| known.tree == tree);
        if let Some(parts) = known
            .clone()
            .find(|known| known.word == joined)
            .map(|it| it.parts)
        {
            return self.moved_about(item, parts, place.to_vec());
        }
        let begins = known.any(|known| {
            let rest = known.word.strip_prefix(joined.as_str());
            rest.is_some_and(|rest| rest.starts_with('.'))
        });
        match (begins, item.as_table_like()) {
            (false, _) => {}
            (true, None) => self.found.blocked.push(place.to_vec()),
            (true, Some(inner)) => {
                for (key, item) in inner.iter() {
                    let word = [word, &[key.to_owned()]].concat();
                    self.moved(item, tree, &word, &[place, &[key.to_owned()]].concat());
                }
            }
        }
    }

    /// One table for each part of what they are about, as [`Self::about`] reads them.
    fn moved_about(&mut self, item: &Item, parts: usize, place: Vec<String>) {
        match (parts, item.as_table_like()) {
            (0, _) | (_, None) => self.found.blocked.push(place),
            (_, Some(inner)) => {
                for (key, item) in inner.iter() {
                    let place = [&place[..], &[key.to_owned()]].concat();
                    self.moved_about(item, parts - 1, place);
                }
            }
        }
    }

    fn blocked(&mut self, path: Vec<String>, line: u64, name: Option<&SettingName>, why: &str) {
        self.problem(line, name, why);
        self.found.blocked.push(path);
    }

    fn computers(&mut self, item: &Item, path: &[String], line: u64) {
        let Some(all) = item.as_table_like() else {
            return self.blocked(path.to_vec(), line, None, NOT_A_TABLE);
        };
        let Some((key, mine)) = all.get_key_value(self.computer) else {
            return; // the others' are theirs
        };
        let line = self.line_of(Some(key), mine, line);
        let path = [path, &[self.computer.to_owned()]].concat();
        match mine.as_table_like() {
            Some(mine) => self.table(mine, Tree::Here, &[], &path, line),
            None => self.blocked(path, line, None, NOT_A_TABLE),
        }
    }

    /// What a setting is about, one table for each part.
    fn about(
        &mut self,
        word: &'static str,
        parts: usize,
        item: &Item,
        about: Vec<String>,
        path: &[String],
        line: u64,
    ) {
        if about.len() == parts {
            return self.value(word, item, &about, path, line);
        }
        let Some(inner) = item.as_table_like() else {
            return self.blocked(path.to_vec(), line, None, NOT_A_TABLE);
        };
        for (key, item) in inner.iter() {
            let line = self.line_of(inner.key(key), item, line);
            let about = [&about[..], &[key.to_owned()]].concat();
            let path = [path, &[key.to_owned()]].concat();
            self.about(word, parts, item, about, &path, line);
        }
    }

    fn value(&mut self, word: &str, item: &Item, about: &[String], path: &[String], line: u64) {
        let name = match SettingName::of(word, about) {
            Ok(name) => name,
            Err(why) => return self.blocked(path.to_vec(), line, None, &why.to_string()),
        };
        if name.about() != about {
            return self.blocked(path.to_vec(), line, Some(&name), OTHER_WAY_ROUND);
        }
        let value = match json(item) {
            Ok(value) => value,
            Err(Wrong(span, why)) => {
                let line = span.map_or(line, |span| self::line(self.text, span.start));
                return self.blocked(path.to_vec(), line, Some(&name), why);
            }
        };
        match name.settle(&value) {
            Ok(value) => {
                let said = Said { name, value };
                self.found.lines.insert(said.name.key(), line);
                self.found.values.insert(said.name.key(), said);
            }
            Err(why) => self.blocked(path.to_vec(), line, Some(&name), &why.to_string()),
        }
    }
}

/// Where in the text, and why it cannot be a value.
struct Wrong(Option<Range<usize>>, &'static str);

fn json(item: &Item) -> Result<Value, Wrong> {
    match item {
        Item::None => Ok(Value::Null),
        Item::Value(value) => json_of(value),
        Item::Table(table) => object(table),
        Item::ArrayOfTables(all) => {
            let all = all.iter().map(|table| object(table));
            Ok(Value::Array(all.collect::<Result<_, _>>()?))
        }
    }
}

fn json_of(value: &toml_edit::Value) -> Result<Value, Wrong> {
    use toml_edit::Value as Toml;
    match value {
        Toml::String(text) => Ok(Value::String(text.value().clone())),
        Toml::Integer(number) => Ok(Value::from(*number.value())),
        Toml::Float(number) => {
            let number = Number::from_f64(*number.value());
            number
                .map(Value::Number)
                .ok_or(Wrong(value.span(), NOT_A_NUMBER))
        }
        Toml::Boolean(on) => Ok(Value::Bool(*on.value())),
        Toml::Datetime(_) => Err(Wrong(value.span(), A_DATE)),
        Toml::Array(all) => Ok(Value::Array(
            all.iter().map(json_of).collect::<Result<_, _>>()?,
        )),
        Toml::InlineTable(table) => object(table),
    }
}

fn object(table: &dyn TableLike) -> Result<Value, Wrong> {
    let fields = table
        .iter()
        .map(|(key, item)| Ok((key.to_owned(), json(item)?)));
    Ok(Value::Object(fields.collect::<Result<Map<_, _>, _>>()?))
}

/// The same value, as a number is the same however it is written and a field that says
/// nothing is as good as none.
pub fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => match (a.as_i64(), b.as_i64()) {
            (Some(a), Some(b)) => a == b,
            _ => a.as_f64() == b.as_f64(),
        },
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            let said = |fields: &Map<String, Value>| {
                let said = fields.iter().filter(|(_, value)| !value.is_null());
                said.map(|(key, _)| key.clone()).collect::<Vec<_>>()
            };
            said(a) == said(b)
                && a.iter()
                    .all(|(key, a)| b.get(key).is_none_or(|b| same(a, b)))
        }
        (a, b) => a == b,
    }
}

/// Writes `value` at `path`, changing as little as can be of what is there: a field that
/// stays keeps how it was written and what is said beside it.
pub fn put(document: &mut DocumentMut, path: &[String], value: &Value) {
    let Some((last, above)) = path.split_last() else {
        return;
    };
    let mut here: &mut dyn TableLike = document.as_table_mut();
    for key in above {
        if !here.contains_key(key) {
            let mut table = Table::new();
            table.set_implicit(true);
            here.insert(key, Item::Table(table));
        }
        let Some(inner) = here.get_mut(key).and_then(Item::as_table_like_mut) else {
            return; // what cannot be read is not written over
        };
        here = inner;
    }
    match here.get_mut(last) {
        Some(item) => change(item, value),
        None => {
            if let Some(item) = new_item(value) {
                here.insert(last, item);
            }
        }
    }
}

/// Takes out what is at `path`, and the tables around it that only it was in, but for those
/// that somebody wrote a line for.
pub fn take(document: &mut DocumentMut, path: &[String]) {
    take_from(document.as_table_mut(), path);
}

fn take_from(table: &mut dyn TableLike, path: &[String]) {
    match path {
        [] => {}
        [last] => {
            table.remove(last);
        }
        [first, rest @ ..] => {
            let Some(item) = table.get_mut(first) else {
                return;
            };
            let is_empty = match item.as_table_like_mut() {
                Some(inner) => {
                    take_from(inner, rest);
                    inner.is_empty()
                }
                None => false,
            };
            let is_unwritten = item.as_table().is_some_and(Table::is_implicit)
                || item.as_table_like().is_some_and(TableLike::is_dotted);
            if is_empty && is_unwritten {
                table.remove(first);
            }
        }
    }
}

/// Which table under `[computer]` is this computer's: the one with the id of its store,
/// whatever it is called; else the one with its name, if no other store's id is in that, or a
/// store that has nothing of this computer yet may adopt it; else one with the id in its name,
/// which no other computer has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mine {
    /// Its name in the file as it is, which it is read by.
    pub name: String,
    /// What it is to be called: the computer's name, where no other table has that.
    pub called: String,
    /// Whether it is in the file.
    pub is_there: bool,
    /// Whether it has the id of this computer's store.
    pub is_claimed: bool,
    /// Whether it has another store's id, which this one's is to take the place of: as on a
    /// computer whose store was made anew.
    pub adopts: bool,
}

/// In `text`, of the store `id` and the computer of that name. Of a file that cannot be read,
/// the one it would be. `may_adopt`: the store has nothing of this computer alone, so the
/// table of its name is its own whoever's id is in it, where no table has its own.
pub fn mine(text: &str, id: &str, computer: &str, may_adopt: bool) -> Mine {
    match Document::parse(text) {
        Ok(document) => mine_in(document.as_table(), id, computer, may_adopt),
        Err(_) => Mine {
            name: computer.to_owned(),
            called: computer.to_owned(),
            is_there: false,
            is_claimed: false,
            adopts: false,
        },
    }
}

fn mine_in(top: &dyn TableLike, id: &str, computer: &str, may_adopt: bool) -> Mine {
    let all = top.get(COMPUTERS).and_then(Item::as_table_like);
    let whose = |name: &str| all.and_then(|all| all.get(name)).map(id_in);
    let is_there = |name: &str| whose(name).is_some();
    let ours = all.into_iter().flat_map(|all| all.iter());
    let ours: Vec<_> = ours
        .filter(|(_, item)| id_in(item) == Some(Some(id)))
        .collect();
    let ours = ours
        .iter()
        .find(|(name, _)| *name == computer)
        .or(ours.first());
    if let Some((name, _)) = ours {
        let is_free = *name != computer && !is_there(computer);
        return Mine {
            name: (*name).to_owned(),
            called: if is_free { computer } else { *name }.to_owned(),
            is_there: true,
            is_claimed: true,
            adopts: false,
        };
    }
    if may_adopt && whose(computer).is_some_and(|id| id.is_some()) {
        return Mine {
            name: computer.to_owned(),
            called: computer.to_owned(),
            is_there: true,
            is_claimed: false,
            adopts: true,
        };
    }
    // The first name that no other store's id is in.
    let names = [computer.to_owned(), format!("{computer} ({id})")].into_iter();
    let mut names = names.chain((2..).map(|n| format!("{computer} ({id}) {n}")));
    let name = names.find(|name| whose(name).is_none_or(|id| id.is_none()));
    let name = name.unwrap_or_default();
    Mine {
        is_there: is_there(&name),
        called: name.clone(),
        name,
        is_claimed: false,
        adopts: false,
    }
}

/// Of a switch of reports at `line`, which is off although the file says yes: a yes that a file
/// Pacer wrote had before, which an older copy that was put back would have too.
pub fn put_back(name: &SettingName, line: u64) -> FileProblem {
    let word = match name {
        SettingName::TelemetryCrashes => "crashes",
        _ => "usage",
    };
    let path = setting_path(name.word(), &name.about());
    FileProblem {
        line,
        name: Some(path.trim_start_matches(SETTING).to_owned()),
        problem: PUT_BACK.replace("WORD", word),
    }
}

/// Where the table of this computer's name has another store's id and this computer's own is
/// called otherwise, which somebody looking for its settings is to hear: as when its store was
/// made anew, and had settings of this computer already before it could take that table.
pub fn taken(text: &str, id: &str, computer: &str, called: &str) -> Option<FileProblem> {
    if called == computer {
        return None;
    }
    let document = Document::parse(text).ok()?;
    let all = document.get(COMPUTERS).and_then(Item::as_table_like)?;
    let (key, item) = all.get_key_value(computer)?;
    let theirs = id_in(item).flatten()?;
    if theirs == id {
        return None;
    }
    let span = key.span().or_else(|| item.span());
    Some(FileProblem {
        line: span.map_or(1, |span| line(text, span.start)),
        name: None,
        problem: TAKEN.replace("NAME", called),
    })
}

/// The id in a computer's table: `None` where it has none, as one that somebody wrote or that
/// is no table, and `Some(None)` where it is no text, which is somebody else's too.
fn id_in(item: &Item) -> Option<Option<&str>> {
    let id = item.as_table_like().and_then(|table| table.get(ID))?;
    Some(id.as_str())
}

/// Writes the store's id into the table of this computer, where there is one. It is that
/// computer's from then on, whatever it is called. `adopts`: in the place of another store's.
pub fn claim(document: &mut DocumentMut, name: &str, id: &str, adopts: bool) {
    let all = document
        .get_mut(COMPUTERS)
        .and_then(Item::as_table_like_mut);
    let Some(item) = all.and_then(|all| all.get_mut(name)) else {
        return;
    };
    if let Some(table) = item.as_table_mut() {
        table.set_implicit(false);
    }
    if let Some(table) = item.as_table_like_mut()
        && (adopts || !table.contains_key(ID))
    {
        match table.get_mut(ID) {
            Some(Item::Value(was)) => {
                let mut new = toml_edit::Value::from(id);
                *new.decor_mut() = was.decor().clone();
                *was = new;
            }
            _ => {
                table.insert(ID, Item::Value(id.into()));
            }
        }
    }
    // First in it, where it is a table of its own, which is what makes it this computer's.
    if let Some(table) = item.as_table_mut() {
        table.sort_values_by(|one, _, other, _| (one.get() != ID).cmp(&(other.get() != ID)));
    }
}

/// Renames the table of a computer, with all in it and around it.
pub fn rename(document: &mut DocumentMut, was: &str, now: &str) {
    let Some(all) = document
        .get_mut(COMPUTERS)
        .and_then(Item::as_table_like_mut)
    else {
        return;
    };
    if all.contains_key(now) {
        return;
    }
    if let Some(table) = all.remove(was) {
        all.insert(now, table);
    }
}

fn change(item: &mut Item, value: &Value) {
    if json(item).is_ok_and(|now| same(&now, value)) {
        return;
    }
    match (item, value) {
        (item, Value::Object(fields)) if item.is_table_like() => {
            if let Some(table) = item.as_table_like_mut() {
                change_fields(table, fields);
            }
        }
        (Item::Value(was), value) => {
            if let Some(mut new) = toml_value(value) {
                // What is said beside it stays.
                *new.decor_mut() = was.decor().clone();
                *was = new;
            }
        }
        (item, value) => {
            if let Some(new) = toml_value(value) {
                *item = Item::Value(new);
            }
        }
    }
}

fn change_fields(table: &mut dyn TableLike, fields: &Map<String, Value>) {
    let gone = table.iter().map(|(key, _)| key.to_owned());
    let gone: Vec<_> = gone
        .filter(|key| fields.get(key).is_none_or(Value::is_null))
        .collect();
    for key in gone {
        table.remove(&key);
    }
    for (key, value) in in_order(fields) {
        match table.get_mut(key) {
            Some(item) => change(item, value),
            None => {
                if let Some(new) = toml_value(value) {
                    table.insert(key, Item::Value(new));
                }
            }
        }
    }
}

/// What has no fields first, as somebody would write it.
fn in_order(fields: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut fields: Vec<_> = fields
        .iter()
        .filter(|(_, value)| !value.is_null())
        .collect();
    fields.sort_by_key(|(key, value)| (value.is_array() || value.is_object(), *key));
    fields
}

/// A table of its own where it has fields, as `[alert.day_cost]`.
fn new_item(value: &Value) -> Option<Item> {
    let Value::Object(fields) = value else {
        return toml_value(value).map(Item::Value);
    };
    let mut table = Table::new();
    for (key, value) in in_order(fields) {
        if let Some(value) = toml_value(value) {
            table.insert(key, Item::Value(value));
        }
    }
    Some(Item::Table(table))
}

fn toml_value(value: &Value) -> Option<toml_edit::Value> {
    Some(match value {
        Value::Null => return None,
        Value::Bool(on) => (*on).into(),
        Value::Number(number) => match number.as_i64() {
            Some(whole) => whole.into(),
            None => number.as_f64()?.into(),
        },
        Value::String(text) => text.as_str().into(),
        Value::Array(all) => {
            let mut array: Array = all.iter().filter_map(toml_value).collect();
            // One to a line where each has fields, as the chips of the menu bar.
            if array.len() > 1 && array.iter().any(toml_edit::Value::is_inline_table) {
                for one in array.iter_mut() {
                    one.decor_mut().set_prefix("\n  ");
                }
                array.set_trailing_comma(true);
                array.set_trailing("\n");
            }
            array.into()
        }
        Value::Object(fields) => {
            let mut table = InlineTable::new();
            for (key, value) in in_order(fields) {
                if let Some(value) = toml_value(value) {
                    table.insert(key, value);
                }
            }
            table.into()
        }
    })
}
