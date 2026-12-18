//! The little of git's config that says where a repository's remotes are.
//! `include` is not followed: remotes are written by `git remote` and `git
//! clone`, always into the repository's own file.

use std::path::Path;

use super::paths;

/// Every setting in order, as (section, subsection, name, value).
#[derive(Debug, Default)]
pub struct Config(Vec<(String, String, String, String)>);

impl Config {
    pub fn parse(text: &str) -> Self {
        let mut settings = Vec::new();
        let (mut section, mut subsection) = (String::new(), String::new());
        let mut lines = text.trim_start_matches('\u{feff}').lines();
        while let Some(line) = lines.next() {
            let mut line = line.trim();
            if let Some(header) = line.strip_prefix('[') {
                let Some(end) = end_of_header(header) else {
                    section.clear(); // whatever follows belongs to nothing
                    continue;
                };
                (section, subsection) = read_header(&header[..end]);
                line = header[end + 1..].trim();
            }
            if line.is_empty() || line.starts_with(['#', ';']) {
                continue;
            }
            let (name, value) = line.split_once('=').unwrap_or((line, ""));
            let mut written = value.to_owned();
            // A backslash at the very end goes on in the next line.
            while written.ends_with('\\') && !written.ends_with("\\\\") {
                written.pop();
                written.push_str(lines.next().unwrap_or_default());
            }
            settings.push((
                section.clone(),
                subsection.clone(),
                name.trim().to_ascii_lowercase(),
                read_value(&written),
            ));
        }
        Self(settings)
    }

    fn all<'a>(
        &'a self,
        section: &'a str,
        name: &'a str,
    ) -> impl Iterator<Item = (&'a str, &'a str)> {
        self.0
            .iter()
            .filter(move |(s, _, n, _)| s == section && n == name)
            .map(|(_, subsection, _, value)| (subsection.as_str(), value.as_str()))
    }

    /// The name and address of each remote. One with several addresses comes
    /// several times; git fetches from the first. Git allows no `:` in a name,
    /// but a file edited by hand may have a whole address there, password and all.
    pub fn remotes(&self) -> impl Iterator<Item = (&str, &str)> {
        self.all("remote", "url")
            .filter(|(name, url)| !name.is_empty() && !name.contains(':') && !url.is_empty())
    }

    /// The checkout of a repository that is kept somewhere else.
    pub fn worktree(&self) -> Option<&str> {
        self.all("core", "worktree").last().map(|(_, path)| path)
    }

    /// `gh:acme/app`, as the person's own git settings spell it out: the longest
    /// `url.<address>.insteadOf` that fits.
    pub fn written_out(&self, url: &str, home: &Path) -> String {
        let own = [".gitconfig", ".config/git/config"]
            .map(|file| paths::read_text(&home.join(file)).unwrap_or_default())
            .map(|text| Self::parse(&text));
        own.iter()
            .chain([self])
            .flat_map(|config| config.all("url", "insteadof"))
            .filter(|(_, short)| !short.is_empty() && url.starts_with(short))
            .max_by_key(|(_, short)| short.len())
            .map_or_else(
                || url.to_owned(),
                |(address, short)| format!("{address}{}", &url[short.len()..]),
            )
    }
}

/// Whether the part in front of the first `:` is a made-up word and no host:
/// only then is an address worth spelling out. The same setting is also used to
/// send a whole network through a mirror, and a repository is not known by the
/// mirror it came through.
pub fn is_shorthand(url: &str) -> bool {
    url.split_once(':')
        .is_some_and(|(word, rest)| !rest.starts_with("//") && !word.contains(['.', '@', '/']))
}

fn end_of_header(header: &str) -> Option<usize> {
    let (mut quoted, mut escaped) = (false, false);
    header.char_indices().find_map(|(at, c)| {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => quoted = !quoted,
            ']' if !quoted => return Some(at),
            _ => {}
        }
        None
    })
}

/// `remote "origin"`, or `remote.origin` as git once wrote it.
fn read_header(header: &str) -> (String, String) {
    match header.split_once('"') {
        Some((section, rest)) => {
            let name = rest.trim_end().strip_suffix('"').unwrap_or(rest);
            (section.trim().to_ascii_lowercase(), unescaped(name))
        }
        None => {
            let (section, name) = header.split_once('.').unwrap_or((header, ""));
            (section.trim().to_ascii_lowercase(), name.trim().to_owned())
        }
    }
}

fn unescaped(text: &str) -> String {
    let mut plain = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => plain.extend(chars.next()),
            c => plain.push(c),
        }
    }
    plain
}

/// A value without its quotes, comment and the space around it.
fn read_value(written: &str) -> String {
    let mut value = String::new();
    let mut kept = 0; // up to here, space at the end is meant
    let mut quoted = false;
    let mut chars = written.trim_start().chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '#' | ';' if !quoted => break,
            '\\' => match chars.next() {
                Some('n') => value.push('\n'),
                Some('t') => value.push('\t'),
                Some(c) => value.push(c),
                None => {}
            },
            c if c.is_whitespace() && !quoted => {
                value.push(c);
                continue;
            }
            c => value.push(c),
        }
        kept = value.len();
    }
    value.truncate(kept);
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes_are_found_however_they_are_written() {
        let config = Config::parse(
            "[core]\n\tbare = false\n\tworktree = \"../../my app\" ; where\n\
             [remote \"origin\"]\n\tfetch = +refs/*\n\turl = https://git.example/acme/app.git\n\
             \turl = https://mirror.example/acme/app.git\n\
             # [remote \"commented\"]\n\
             [REMOTE \"a \\\"b\\\" ]\"] URL=git@git.example:acme/lib.git # why\n\
             [remote.old]\nurl = \\\n  /srv/git/old.git\n\
             [branch \"main\"]\n\tremote = origin\n\turl = no\n[remote \"none\"]\n\turl\n[broken\nurl = x",
        );
        assert_eq!(
            config.remotes().collect::<Vec<_>>(),
            [
                ("origin", "https://git.example/acme/app.git"),
                ("origin", "https://mirror.example/acme/app.git"),
                ("a \"b\" ]", "git@git.example:acme/lib.git"),
                ("old", "/srv/git/old.git"),
            ]
        );
        assert_eq!(config.worktree(), Some("../../my app"));
    }

    #[test]
    fn only_a_made_up_word_is_spelled_out() {
        let config = Config::parse(
            "[url \"https://git.example/\"]\n insteadOf = ex:\n\
             [url \"https://git.example/acme/\"]\n insteadOf = ex:a/\n",
        );
        let nowhere = Path::new("/no-such-folder-7");
        assert_eq!(
            config.written_out("ex:globex/app", nowhere),
            "https://git.example/globex/app"
        );
        assert_eq!(
            config.written_out("ex:a/app", nowhere),
            "https://git.example/acme/app"
        );
        assert_eq!(config.written_out("other:app", nowhere), "other:app");
        for (url, short) in [
            ("ex:acme/app", true),
            ("https://git.example/acme/app", false),
            ("git@git.example:acme/app", false),
            ("git.example:acme/app", false),
            ("/srv/a:b", false),
        ] {
            assert_eq!(is_shorthand(url), short, "{url}");
        }
    }
}
