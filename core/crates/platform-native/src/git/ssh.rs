//! Host names that only exist in someone's ssh settings. People with two logins
//! at one server give it a second name (`Host github.com-work`), and a clone
//! made through it is still the same repository.
//!
//! Read directly and not by `ssh -G`, which runs the commands in `Match exec`.

use std::fs;
use std::path::{Path, PathBuf};

use super::paths;

/// Whether git would reach this address with ssh.
pub fn is_ssh(url: &str) -> bool {
    match url.split_once("://") {
        Some((scheme, _)) => scheme.to_ascii_lowercase().contains("ssh"),
        None => !url.starts_with(['/', '.', '~']) && url.contains(':'),
    }
}

/// The `HostName` that `home`'s ssh settings give a host.
pub fn host_name(host: &str, home: &Path) -> Option<String> {
    let folder = home.join(".ssh");
    let mut applies = true; // what comes before the first `Host` is for all
    let name = search(&folder.join("config"), host, home, &mut applies, 0)?;
    let name = name.replace("%h", host).to_ascii_lowercase();
    (name != host && !name.contains('%')).then_some(name)
}

/// The first value that applies counts, as in ssh.
fn search(file: &Path, host: &str, home: &Path, applies: &mut bool, depth: u8) -> Option<String> {
    let text = paths::read_text(file).ok()?;
    for line in text.lines() {
        let line = line.trim();
        let Some(end) = line.find(|c: char| c.is_whitespace() || c == '=') else {
            continue;
        };
        let (key, value) = line.split_at(end);
        let value = value.trim_start_matches(|c: char| c.is_whitespace() || c == '=');
        let mut words = value.split_whitespace().map(|word| word.trim_matches('"'));
        match key.to_ascii_lowercase().as_str() {
            "host" => *applies = fits_any(host, words),
            // Its conditions can be commands. None of them is about a name.
            "match" => *applies = false,
            "hostname" if *applies => return words.next().map(str::to_owned),
            "include" if *applies && depth < 4 => {
                for included in words.flat_map(|pattern| files(pattern, home)) {
                    // What an included file sets ends with that file.
                    let found = search(&included, host, home, &mut true, depth + 1);
                    if found.is_some() {
                        return found;
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn fits_any<'a>(host: &str, patterns: impl Iterator<Item = &'a str>) -> bool {
    let mut any = false;
    for pattern in patterns {
        match pattern.strip_prefix('!') {
            Some(pattern) if fits(pattern, host) => return false,
            Some(_) => {}
            None => any |= fits(pattern, host),
        }
    }
    any
}

/// `*` is any number of characters and `?` is one.
fn fits(pattern: &str, text: &str) -> bool {
    let mut rest = text.chars();
    let mut pattern = pattern.chars();
    loop {
        match (pattern.next(), rest.clone().next()) {
            (None, next) => return next.is_none(),
            (Some('*'), _) => {
                let pattern = pattern.as_str();
                let rest = rest.as_str();
                let mut starts = rest.char_indices().map(|(at, _)| at).chain([rest.len()]);
                return starts.any(|at| fits(pattern, &rest[at..]));
            }
            (Some(wanted), Some(next)) if wanted == '?' || wanted.eq_ignore_ascii_case(&next) => {
                rest.next();
            }
            _ => return false,
        }
    }
}

/// The files an `Include` means, in order. Only the last part may be a pattern.
fn files(pattern: &str, home: &Path) -> Vec<PathBuf> {
    let path = match pattern.strip_prefix("~/") {
        Some(inside) => home.join(inside),
        None => home.join(".ssh").join(pattern),
    };
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return Vec::new();
    };
    let name = name.to_string_lossy();
    if !name.contains(['*', '?']) {
        return vec![path.clone()];
    }
    let inside = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut files: Vec<_> = inside
        .filter(|entry| fits(&name, &entry.file_name().to_string_lossy()))
        .map(|entry| entry.path())
        .collect();
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns() {
        for (pattern, text, expected) in [
            ("*", "", true),
            ("*.example", "git.example", true),
            ("git*.ex?mple", "git-work.example", true),
            ("git", "git.example", false),
            ("GIT.example", "git.example", true),
        ] {
            assert_eq!(fits(pattern, text), expected, "{pattern} {text}");
        }
        assert!(!fits_any("a.example", ["*", "!a.*"].into_iter()));
    }

    #[test]
    fn which_addresses_go_through_ssh() {
        for url in [
            "work:acme/app",
            "git@git.example:acme/app",
            "ssh://git.example/app",
        ] {
            assert!(is_ssh(url), "{url}");
        }
        for url in ["https://git.example/app", "/srv/a:b", "../a:b"] {
            assert!(!is_ssh(url), "{url}");
        }
    }
}
