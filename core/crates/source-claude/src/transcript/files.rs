//! The transcripts in a projects folder, and what their place in it says.

use std::collections::{BTreeSet, HashSet};
use std::fs::{self, Metadata};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use pacer_domain::{AccountId, UtcMs};

use super::checkpoint::Stamp;
use super::places::{Root, is_there};

#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    /// The real path, however it was reached.
    pub path: PathBuf,
    pub stamp: Stamp,
    pub part: Part,
    /// Whose all of it is, where its place says that.
    pub account: Option<AccountId>,
}

/// Whose work a transcript records.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    /// `<project>/<session>.jsonl`
    Session,
    /// `<project>/<session>/subagents/<agent>.jsonl`
    Subagent,
    /// `<project>/<session>/subagents/workflows/<run>/<agent>.jsonl`
    Workflow { run: String },
    /// Anywhere else: read, and nothing is concluded from its place.
    Unknown,
}

/// What a look at the folders came upon.
#[derive(Debug, Default)]
pub struct Found {
    pub transcripts: Vec<Transcript>,
    /// How many files and folders are there and could not be looked at.
    pub unread: u64,
    /// How many were there at first and then were not.
    pub gone: u64,
}

impl Part {
    fn of(root: &Root, inside: &Path) -> Self {
        let project = root.is_project.then_some("a project");
        let inside = inside.components();
        let inside = inside.map(|name| name.as_os_str().to_str().unwrap_or_default());
        let names: Vec<_> = project.into_iter().chain(inside).collect();
        match names[..] {
            [_, _] => Self::Session,
            [_, _, "subagents", _] => Self::Subagent,
            [_, _, "subagents", "workflows", run, _] => Self::Workflow {
                run: run.to_owned(),
            },
            _ => Self::Unknown,
        }
    }
}

impl Found {
    /// The one at `path`, which is inside `root`, unless it is no transcript or is not
    /// there any more. `real` when no link leads to it: finding that out takes longer
    /// than everything else here together.
    fn add(&mut self, root: &Root, path: PathBuf, real: bool) {
        match transcript(root, path, real) {
            Ok(found) => self.transcripts.extend(found),
            // A link can have led nowhere for long.
            Err(error) if real => self.lost(&error),
            Err(error) => self.missed(&error),
        }
    }

    fn missed(&mut self, error: &io::Error) {
        self.unread += u64::from(is_there(error));
    }

    /// Of something that its folder just named, so that it was there.
    fn lost(&mut self, error: &io::Error) {
        self.missed(error);
        self.gone += u64::from(!is_there(error));
    }
}

fn transcript(root: &Root, path: PathBuf, real: bool) -> io::Result<Option<Transcript>> {
    let Ok(inside) = path.strip_prefix(&root.folder) else {
        return Ok(None);
    };
    if path.extension().is_none_or(|end| end != "jsonl") || hidden(inside) {
        return Ok(None);
    }
    // Follows a link, as a transcript kept elsewhere is still one.
    let found = fs::metadata(&path)?;
    if !found.is_file() {
        return Ok(None);
    }
    if real {
        return Ok(Some(Transcript {
            part: Part::of(root, inside),
            stamp: Stamp::of(&found),
            path,
            account: root.account.clone(),
        }));
    }
    let inside = inside.to_owned();
    let path = fs::canonicalize(path)?;
    Ok(Some(Transcript {
        // The same part whether it is come upon by its link or by itself.
        part: Part::of(root, path.strip_prefix(&root.folder).unwrap_or(&inside)),
        stamp: Stamp::of(&found),
        path,
        account: root.account.clone(),
    }))
}

impl Stamp {
    pub fn of(file: &Metadata) -> Self {
        let modified = file.modified().ok();
        let since = modified.and_then(|time| time.duration_since(UNIX_EPOCH).ok());
        Self {
            size: file.len(),
            modified: since.map_or(0, |time| u64::try_from(time.as_nanos()).unwrap_or(0)),
        }
    }

    /// When the last line was, at the latest.
    pub fn written(self) -> UtcMs {
        UtcMs((self.modified / 1_000_000).cast_signed())
    }
}

/// Names that begin with a dot are the system's or an editor's.
fn hidden(inside: &Path) -> bool {
    inside.components().any(|part| match part {
        Component::Normal(name) => name.as_encoded_bytes().starts_with(b"."),
        _ => true,
    })
}

/// Every transcript below `roots`, or only those at and below the paths that
/// `changed`. Each once, the one that changed last first: whoever waits for a
/// first read of years of work sees today before anything else.
pub fn find(roots: &[Root], changed: Option<&[PathBuf]>) -> Found {
    let mut found = Found::default();
    match changed {
        None => {
            for root in roots {
                walk(root, &root.folder, &mut found);
            }
        }
        Some(changed) => {
            // A folder is often reported along with what is in it.
            for path in changed.iter().collect::<BTreeSet<_>>() {
                for root in roots {
                    if root.folder.starts_with(path) {
                        walk(root, &root.folder, &mut found);
                    } else if path.starts_with(&root.folder) {
                        look_at(root, path, &mut found);
                    }
                }
            }
        }
    }
    let transcripts = &mut found.transcripts;
    transcripts.sort_by(|a, b| {
        let newest = b.stamp.modified.cmp(&a.stamp.modified);
        newest.then_with(|| (&a.path, &a.part).cmp(&(&b.path, &b.part)))
    });
    // As text: a path is compared name by name, which is slow for thousands.
    let mut seen = HashSet::new();
    transcripts.retain(|transcript| seen.insert(transcript.path.as_os_str().to_owned()));
    found
}

fn look_at(root: &Root, path: &Path, found: &mut Found) {
    if fs::symlink_metadata(path).is_ok_and(|path| path.is_dir()) {
        // A link on the way can lead out of the root.
        match fs::canonicalize(path) {
            Ok(path) if path.starts_with(&root.folder) => walk(root, &path, found),
            Ok(_) => {}
            Err(error) => found.missed(&error),
        }
    } else {
        found.add(root, path.to_owned(), false);
    }
}

/// What cannot be read is counted and passed over: the rest still can. A link to a
/// folder is not followed, because it can lead anywhere, its own parent included. Where
/// one stands for a whole project is a root of its own (places.rs). So `folder`, a real
/// path at first, stays one.
fn walk(root: &Root, folder: &Path, found: &mut Found) {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => return found.lost(&error),
    };
    for entry in entries {
        match entry.and_then(|entry| Ok((entry.file_type()?, entry))) {
            Ok((kind, entry)) if kind.is_dir() => {
                if !entry.file_name().as_encoded_bytes().starts_with(b".") {
                    walk(root, &entry.path(), found);
                }
            }
            Ok((kind, entry)) => found.add(root, entry.path(), !kind.is_symlink()),
            Err(error) => found.lost(&error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::Folder;
    use super::*;

    #[test]
    fn the_place_says_whose_work_it_is() {
        for (path, part) in [
            ("acme/s1.jsonl", Part::Session),
            ("acme/s1/subagents/agent-a1.jsonl", Part::Subagent),
            (
                "acme/s1/subagents/workflows/run-1/agent-a1.jsonl",
                Part::Workflow {
                    run: "run-1".into(),
                },
            ),
            ("s1.jsonl", Part::Unknown),
            ("acme/s1/other/agent-a1.jsonl", Part::Unknown),
        ] {
            let root = Root::of_projects("/projects".into());
            assert_eq!(Part::of(&root, Path::new(path)), part, "{path}");
            // The same in a project that is kept elsewhere.
            if let Some(inside) = path.strip_prefix("acme/") {
                let project = Root {
                    is_project: true,
                    ..root
                };
                assert_eq!(Part::of(&project, Path::new(inside)), part, "{inside}");
            }
        }
    }

    #[test]
    fn only_transcripts_are_found_and_only_where_asked() {
        let folder = Folder::new();
        for file in [
            "acme/s1.jsonl",
            "acme/s1/subagents/a.jsonl",
            "acme/s1/subagents/a.meta.json",
            "globex/s2.jsonl",
            "globex/.hidden.jsonl",
            ".hidden/s3.jsonl",
            "globex/memory.md",
        ] {
            folder.file(file, "");
        }
        folder.folder("globex/folder.jsonl");
        let roots = [Root::of_projects(folder.path().to_owned())];
        let names = |changed: Option<&[&str]>| {
            let changed: Option<Vec<_>> =
                changed.map(|paths| paths.iter().map(|path| folder.path().join(path)).collect());
            let found = find(&roots, changed.as_deref());
            assert_eq!(found.unread, 0);
            let found = found.transcripts.iter();
            let inside = found.map(|t| t.path.strip_prefix(folder.path()).unwrap());
            let mut names: Vec<_> = inside.map(|path| path.display().to_string()).collect();
            names.sort();
            names
        };
        let everything = [
            "acme/s1.jsonl",
            "acme/s1/subagents/a.jsonl",
            "globex/s2.jsonl",
        ];
        assert_eq!(names(None), everything);
        assert_eq!(names(Some(&[])), [""; 0]);
        assert_eq!(names(Some(&["globex"])), ["globex/s2.jsonl"]);
        assert_eq!(
            names(Some(&[
                "acme/s1",
                "acme/s1/subagents/a.jsonl",
                "acme/gone.jsonl"
            ])),
            ["acme/s1/subagents/a.jsonl"]
        );
        assert_eq!(
            names(Some(&["globex/.hidden.jsonl", "globex/memory.md"])),
            [""; 0]
        );
        assert_eq!(names(Some(&[".."])), [""; 0]);
        let above = folder.path().parent().unwrap().to_owned();
        assert_eq!(find(&roots, Some(&[above])).transcripts.len(), 3);
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_transcript_is_read_once() {
        let folder = Folder::new();
        folder.file("root/acme/s1.jsonl", "");
        folder.file("outside/s2.jsonl", "");
        folder.folder("root/globex");
        folder.link("root/acme/s1.jsonl", "root/globex/s1.jsonl");
        folder.link("outside/s2.jsonl", "root/globex/s2.jsonl");
        folder.link("gone.jsonl", "root/globex/gone.jsonl");
        folder.link("root", "root/globex/loop");
        let root = Root::of_projects(folder.path().join("root"));
        let found = find(&[root], None);
        let mut paths: Vec<_> = found.transcripts.iter().map(|t| t.path.clone()).collect();
        paths.sort();
        assert_eq!(
            paths,
            [
                folder.path().join("outside/s2.jsonl"),
                folder.path().join("root/acme/s1.jsonl")
            ]
        );
        assert_eq!(found.unread, 0);
    }
}
