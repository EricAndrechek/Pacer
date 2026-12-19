//! The transcripts in a projects folder, and what their place in it says.

use std::collections::{BTreeSet, HashSet};
use std::fs::{self, Metadata};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use super::checkpoint::Stamp;

#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    /// The real path, however it was reached.
    pub path: PathBuf,
    pub stamp: Stamp,
    pub part: Part,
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

impl Part {
    fn of(inside: &Path) -> Self {
        let names: Vec<_> = inside
            .components()
            .map(|name| name.as_os_str().to_str().unwrap_or_default())
            .collect();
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

impl Transcript {
    /// The one at `path`, which is inside `root`. `None` when it is no transcript
    /// or is not there any more. `real` when no link leads to it: finding that out
    /// takes longer than everything else here together.
    fn at(root: &Path, path: PathBuf, real: bool) -> Option<Self> {
        let inside = path.strip_prefix(root).ok()?;
        if path.extension()? != "jsonl" || hidden(inside) {
            return None;
        }
        // Follows a link, as a transcript kept elsewhere is still one.
        let found = fs::metadata(&path).ok().filter(Metadata::is_file)?;
        if real {
            return Some(Self {
                part: Part::of(inside),
                stamp: Stamp::of(&found),
                path,
            });
        }
        let inside = inside.to_owned();
        let path = fs::canonicalize(path).ok()?;
        Some(Self {
            // The same part whether it is come upon by its link or by itself.
            part: Part::of(path.strip_prefix(root).unwrap_or(&inside)),
            stamp: Stamp::of(&found),
            path,
        })
    }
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
pub fn find(roots: &[PathBuf], changed: Option<&[PathBuf]>) -> Vec<Transcript> {
    let mut found = Vec::new();
    match changed {
        None => roots.iter().for_each(|root| walk(root, root, &mut found)),
        Some(changed) => {
            // A folder is often reported along with what is in it.
            for path in changed.iter().collect::<BTreeSet<_>>() {
                for root in roots {
                    if root.starts_with(path) {
                        walk(root, root, &mut found);
                    } else if path.starts_with(root) {
                        look_at(root, path, &mut found);
                    }
                }
            }
        }
    }
    found.sort_by(|a, b| {
        let newest = b.stamp.modified.cmp(&a.stamp.modified);
        newest.then_with(|| (&a.path, &a.part).cmp(&(&b.path, &b.part)))
    });
    // As text: a path is compared name by name, which is slow for thousands.
    let mut seen = HashSet::new();
    found.retain(|transcript| seen.insert(transcript.path.as_os_str().to_owned()));
    found
}

fn look_at(root: &Path, path: &Path, found: &mut Vec<Transcript>) {
    if fs::symlink_metadata(path).is_ok_and(|path| path.is_dir()) {
        // A link on the way can lead out of the root.
        let path = fs::canonicalize(path).ok();
        if let Some(path) = path.filter(|path| path.starts_with(root)) {
            walk(root, &path, found);
        }
    } else {
        found.extend(Transcript::at(root, path.to_owned(), false));
    }
}

/// A folder that cannot be read is passed over: the others still can. A link to a
/// folder is not followed, because it can lead anywhere, its own parent included.
/// So `folder`, a real path at first, stays one.
fn walk(root: &Path, folder: &Path, found: &mut Vec<Transcript>) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => {
                if !entry.file_name().as_encoded_bytes().starts_with(b".") {
                    walk(root, &entry.path(), found);
                }
            }
            Ok(kind) => found.extend(Transcript::at(root, entry.path(), !kind.is_symlink())),
            Err(_) => {}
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
            assert_eq!(Part::of(Path::new(path)), part, "{path}");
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
        let roots = [folder.path().to_owned()];
        let names = |changed: Option<&[&str]>| {
            let changed: Option<Vec<_>> =
                changed.map(|paths| paths.iter().map(|path| folder.path().join(path)).collect());
            let found = find(&roots, changed.as_deref());
            let inside = found
                .iter()
                .map(|t| t.path.strip_prefix(&roots[0]).unwrap());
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
        assert_eq!(find(&roots, Some(&[above])).len(), 3);
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_transcript_is_read_once_and_a_linked_folder_not_followed() {
        let folder = Folder::new();
        folder.file("root/acme/s1.jsonl", "");
        folder.file("outside/s2.jsonl", "");
        folder.folder("root/globex");
        folder.link("root/acme/s1.jsonl", "root/globex/s1.jsonl");
        folder.link("outside/s2.jsonl", "root/globex/s2.jsonl");
        folder.link("root", "root/globex/loop");
        let found = find(&[folder.path().join("root")], None);
        let mut paths: Vec<_> = found.iter().map(|t| t.path.clone()).collect();
        paths.sort();
        assert_eq!(
            paths,
            [
                folder.path().join("outside/s2.jsonl"),
                folder.path().join("root/acme/s1.jsonl")
            ]
        );
    }
}
