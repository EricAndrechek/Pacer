//! Changes a JSON text in single places and leaves every other byte as it was.
//!
//! The file is somebody else's: their order, spacing and habits stay. Reading it into
//! values and writing it out again would lose them.

use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::Unusable;

/// One place where text was taken out and other text put in. Where several were made,
/// each is about the text as the ones before left it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Splice {
    pub at: usize,
    pub old: String,
    pub new: String,
}

impl Splice {
    pub fn apply(&self, text: &str) -> String {
        replaced(text, self.at, &self.old, &self.new)
    }

    /// The text as it was before, if what was put in is still there.
    pub fn undo(&self, text: &str) -> Option<String> {
        let is_there = text.get(self.at..)?.starts_with(&self.new);
        is_there.then(|| replaced(text, self.at, &self.new, &self.old))
    }
}

fn replaced(text: &str, at: usize, old: &str, new: &str) -> String {
    let (before, after) = (&text[..at], &text[at + old.len()..]);
    [before, new, after].concat()
}

#[derive(Debug)]
pub struct Object {
    /// From the opening bracket to the closing one.
    pub span: Range<usize>,
    pub members: Vec<Member>,
}

#[derive(Debug)]
pub struct Member {
    pub key: String,
    /// Where the key begins.
    pub start: usize,
    pub value: Node,
}

#[derive(Debug)]
pub enum Node {
    Object(Object),
    Text(Range<usize>),
    /// Arrays are not looked into: Pacer has nothing in one.
    Other(Range<usize>),
}

impl Node {
    pub fn span(&self) -> Range<usize> {
        match self {
            Self::Object(object) => object.span.clone(),
            Self::Text(span) | Self::Other(span) => span.clone(),
        }
    }
}

impl Object {
    /// Refuses a key that is there twice. Claude Code goes by the last, but which one
    /// the person believes in cannot be known.
    pub fn member(&self, key: &str) -> Result<Option<&Member>, Unusable> {
        let mut found = self.members.iter().filter(|member| member.key == key);
        match (found.next(), found.next()) {
            (_, Some(_)) => Err(Unusable::Twice(key.to_owned())),
            (found, None) => Ok(found),
        }
    }

    pub fn object(&self, key: &str) -> Result<Option<&Object>, Unusable> {
        match self.member(key)?.map(|member| &member.value) {
            None => Ok(None),
            Some(Node::Object(object)) => Ok(Some(object)),
            Some(_) => Err(Unusable::NotAnObject(key.to_owned())),
        }
    }
}

/// `text` as JSON says what it is: an object, or no settings.
pub fn read(text: &str) -> Result<Object, Unusable> {
    // First by a reader that knows every rule. What is found after is where things are.
    let value: serde_json::Value = serde_json::from_str(text).map_err(|error| {
        let (line, column) = (error.line(), error.column());
        Unusable::NotJson { line, column }
    })?;
    if !value.is_object() {
        return Err(Unusable::NotAnObject(String::new()));
    }
    let mut scan = Scan { text, at: 0 };
    match scan.node() {
        Some(Node::Object(object)) => Ok(object),
        _ => Err(Unusable::NotAnObject(String::new())),
    }
}

/// Goes over a text that is known to be JSON. `None` would mean that it is not.
struct Scan<'a> {
    text: &'a str,
    at: usize,
}

impl Scan<'_> {
    fn next(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn skip_space(&mut self) {
        while self.next().is_some_and(|byte| byte.is_ascii_whitespace()) {
            self.at += 1;
        }
    }

    fn node(&mut self) -> Option<Node> {
        self.skip_space();
        let start = self.at;
        match self.next()? {
            b'{' => {
                let members = self.members()?;
                let span = start..self.at;
                Some(Node::Object(Object { span, members }))
            }
            b'"' => {
                self.string()?;
                Some(Node::Text(start..self.at))
            }
            b'[' => {
                self.array()?;
                Some(Node::Other(start..self.at))
            }
            _ => {
                let ends = |byte: u8| b",]}".contains(&byte) || byte.is_ascii_whitespace();
                while self.next().is_some_and(|byte| !ends(byte)) {
                    self.at += 1;
                }
                Some(Node::Other(start..self.at))
            }
        }
    }

    fn members(&mut self) -> Option<Vec<Member>> {
        self.at += 1;
        let mut members = vec![];
        loop {
            self.skip_space();
            match self.next()? {
                b'}' => {
                    self.at += 1;
                    return Some(members);
                }
                b',' => self.at += 1,
                _ => {
                    let start = self.at;
                    self.string()?;
                    let key = serde_json::from_str(&self.text[start..self.at]).ok()?;
                    self.skip_space();
                    self.at += 1; // the colon
                    let value = self.node()?;
                    members.push(Member { key, start, value });
                }
            }
        }
    }

    fn array(&mut self) -> Option<()> {
        let mut depth = 0;
        loop {
            match self.next()? {
                b'"' => {
                    self.string()?;
                    continue;
                }
                b'[' | b'{' => depth += 1,
                b']' | b'}' => depth -= 1,
                _ => {}
            }
            self.at += 1;
            if depth == 0 {
                return Some(());
            }
        }
    }

    fn string(&mut self) -> Option<()> {
        self.at += 1;
        loop {
            match self.next()? {
                b'\\' => self.at += 2,
                b'"' => {
                    self.at += 1;
                    return Some(());
                }
                _ => self.at += 1,
            }
        }
    }
}

/// How the file is laid out.
struct Layout<'a> {
    /// `None` when all of it is on one line.
    newline: Option<&'a str>,
    /// What one level is indented by.
    indent: &'a str,
}

impl<'a> Layout<'a> {
    fn of(text: &'a str, root: &Object) -> Self {
        let Some(first) = root.members.first() else {
            return Self {
                newline: Some("\n"),
                indent: "  ",
            };
        };
        let space = space_before(text, first.start);
        let newline = match space {
            _ if space.contains("\r\n") => Some("\r\n"),
            _ if space.contains('\n') => Some("\n"),
            _ => None,
        };
        Self {
            newline,
            indent: last_line(space),
        }
    }
}

/// Adds a member at the end, as far in and on as many lines as what is there already.
pub fn insert(
    text: &str,
    root: &Object,
    into: &Object,
    key: &str,
    value: &impl Serialize,
) -> Splice {
    let layout = Layout::of(text, root);
    let Some(last) = into.members.last() else {
        let inside = into.span.start + 1..into.span.end - 1;
        let outer = last_line(space_at_line_start(text, into.span.start));
        let new = match layout.newline {
            Some(newline) => {
                let inner = format!("{outer}{}", layout.indent);
                let member = member(key, value, &layout, &inner);
                format!("{newline}{inner}{member}{newline}{outer}")
            }
            None => member(key, value, &layout, ""),
        };
        return Splice {
            at: inside.start,
            old: text[inside].to_owned(),
            new,
        };
    };
    let space = space_before(text, last.start);
    let member = member(key, value, &layout, last_line(space));
    Splice {
        at: last.value.span().end,
        old: String::new(),
        new: format!(",{space}{member}"),
    }
}

/// Takes a member out, with the comma and the space that came with it.
pub fn remove(text: &str, from: &Object, key: &str) -> Option<Splice> {
    let index = from.members.iter().position(|member| member.key == key)?;
    let member = &from.members[index];
    let gone = match (index.checked_sub(1), from.members.get(index + 1)) {
        (_, Some(next)) => member.start..next.start,
        (Some(before), None) => from.members[before].value.span().end..member.value.span().end,
        (None, None) => from.span.start + 1..from.span.end - 1,
    };
    Some(Splice {
        at: gone.start,
        old: text[gone].to_owned(),
        new: String::new(),
    })
}

/// Puts another value in the place of one.
pub fn replace(text: &str, root: &Object, member: &Member, value: &impl Serialize) -> Splice {
    let layout = Layout::of(text, root);
    let outer = last_line(space_at_line_start(text, member.start));
    let span = member.value.span();
    Splice {
        at: span.start,
        old: text[span].to_owned(),
        new: shown(value, &layout, outer),
    }
}

fn member(key: &str, value: &impl Serialize, layout: &Layout, indent: &str) -> String {
    let key = serde_json::Value::from(key);
    format!("{key}: {}", shown(value, layout, indent))
}

fn shown(value: &impl Serialize, layout: &Layout, indent: &str) -> String {
    let Some(newline) = layout.newline else {
        return serde_json::to_string(value).unwrap_or_default();
    };
    let style = serde_json::ser::PrettyFormatter::with_indent(layout.indent.as_bytes());
    let mut out = vec![];
    let mut writer = serde_json::Serializer::with_formatter(&mut out, style);
    // Only our own values come here, and they can all be written.
    if value.serialize(&mut writer).is_err() {
        return String::new();
    }
    // No line break can be within a string: they are escaped there.
    String::from_utf8_lossy(&out).replace('\n', &format!("{newline}{indent}"))
}

fn space_before(text: &str, at: usize) -> &str {
    let before = &text[..at];
    let end = before.trim_end_matches(|c: char| c.is_ascii_whitespace());
    &before[end.len()..]
}

/// What the line of `at` is indented by.
fn space_at_line_start(text: &str, at: usize) -> &str {
    let line = last_line(&text[..at]);
    let words = line.trim_start_matches([' ', '\t']);
    &line[..line.len() - words.len()]
}

fn last_line(text: &str) -> &str {
    text.rfind('\n')
        .map_or(text, |newline| &text[newline + 1..])
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn with(text: &str, into: &str, key: &str, value: &serde_json::Value) -> String {
        let root = read(text).expect("JSON");
        let object = if into.is_empty() {
            &root
        } else {
            root.object(into).expect("an object").expect("there")
        };
        let splice = insert(text, &root, object, key, value);
        let new = splice.apply(text);
        serde_json::from_str::<serde_json::Value>(&new).expect("still JSON");
        assert_eq!(splice.undo(&new).as_deref(), Some(text));
        // The same without knowing what was put in, when there was something before.
        let root = read(&new).expect("JSON");
        let object = if into.is_empty() {
            &root
        } else {
            root.object(into).expect("an object").expect("there")
        };
        if object.members.len() > 1 {
            let gone = remove(&new, object, key).expect("there");
            assert_eq!(gone.apply(&new), text);
        }
        new
    }

    #[test]
    fn a_member_looks_like_the_ones_before_it() {
        let value = json!({ "b": true });
        let two = "{\n  \"a\": 1\n}\n";
        assert_eq!(
            with(two, "", "k", &value),
            "{\n  \"a\": 1,\n  \"k\": {\n    \"b\": true\n  }\n}\n"
        );
        let tabs = "{\r\n\t\"a\" : { \"x\": [1, {\"}\": \"]\"}] }\r\n}";
        assert_eq!(
            with(tabs, "", "k", &value),
            "{\r\n\t\"a\" : { \"x\": [1, {\"}\": \"]\"}] },\r\n\t\"k\": {\r\n\t\t\"b\": true\r\n\t}\r\n}"
        );
        // In an object that is on one line itself.
        assert_eq!(
            with(tabs, "a", "k", &json!(true)),
            "{\r\n\t\"a\" : { \"x\": [1, {\"}\": \"]\"}], \"k\": true }\r\n}"
        );
        assert_eq!(
            with("{\"a\":\"\\\"}\"}", "", "k", &value),
            "{\"a\":\"\\\"}\",\"k\": {\"b\":true}}"
        );
    }

    #[test]
    fn an_empty_object_is_filled_and_emptied() {
        let value = json!(true);
        for text in ["{}", "{ }", "{\n}\n", "\n{\n\n}"] {
            let new = with(text, "", "k", &value);
            assert_eq!(new.trim(), "{\n  \"k\": true\n}", "{text:?}");
        }
        assert_eq!(
            with("{\n    \"a\": {}\n}", "a", "k", &value),
            "{\n    \"a\": {\n        \"k\": true\n    }\n}"
        );
    }

    #[test]
    fn a_member_in_the_middle_goes_without_a_trace() {
        let text = "{\n  \"a\": 1,\n  \"k\": [2, 3],\n\n  \"b\": 4\n}";
        let root = read(text).expect("JSON");
        let gone = remove(text, &root, "k").expect("there");
        assert_eq!(gone.apply(text), "{\n  \"a\": 1,\n  \"b\": 4\n}");
        let gone = remove(text, &root, "a").expect("there");
        assert_eq!(gone.apply(text), "{\n  \"k\": [2, 3],\n\n  \"b\": 4\n}");
        assert_eq!(remove(text, &root, "c"), None);
    }

    #[test]
    fn what_cannot_be_read_or_is_not_clear_is_refused() {
        for (text, line, column) in [
            ("{\n  // mine\n}", 2, 3),
            ("{\"a\": 1,}", 1, 9),
            ("", 1, 0),
            ("\u{feff}{}", 1, 1),
        ] {
            let error = read(text).expect_err(text);
            assert_eq!(error, Unusable::NotJson { line, column }, "{text:?}");
        }
        let error = read("[]").expect_err("a list");
        assert_eq!(error, Unusable::NotAnObject(String::new()));
        let twice = read("{\"a\": {}, \"\\u0061\": {}, \"b\": 1}").expect("JSON");
        let error = twice.object("a").expect_err("which one?");
        assert_eq!(error, Unusable::Twice("a".into()));
        let error = twice.object("b").expect_err("a number");
        assert_eq!(error, Unusable::NotAnObject("b".into()));
    }
}
