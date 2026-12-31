//! The file this program was started from.

use std::env;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

pub struct Program {
    path: PathBuf,
    /// Device and number of the file. A path can hold another one a moment later.
    file: (u64, u64),
    /// The link it was started through, if it was. Homebrew has a folder for each version
    /// and may leave the old one where it is: then only the link tells.
    link: Option<PathBuf>,
}

impl Program {
    /// Ask once, at the start, and keep the answer: after an update the path leads to
    /// another file.
    ///
    /// [`io::ErrorKind::NotFound`] when it was replaced since it was started.
    pub fn running() -> io::Result<Self> {
        let program = Self::at(fs::canonicalize(env::current_exe()?)?)?;
        // A service names the whole path. One word says only that a shell found it, and then a Mac
        // says by which path: the link, where it was one.
        let named = env::args_os().next().map(PathBuf::from);
        let named = named.filter(|named| named.components().count() > 1);
        let named = named.or_else(|| env::current_exe().ok());
        Ok(
            match named.and_then(|named| std::path::absolute(named).ok()) {
                Some(named) => program.started_as(named),
                None => program,
            },
        )
    }

    /// As [`Self::running`] is for a program that was started by `path`, for a test.
    pub fn started_from(path: &Path) -> io::Result<Self> {
        Ok(Self::at(fs::canonicalize(path)?)?.started_as(path.to_owned()))
    }

    pub(crate) fn at(path: PathBuf) -> io::Result<Self> {
        let file = id(&path)?;
        Ok(Self {
            path,
            file,
            link: None,
        })
    }

    fn started_as(self, named: PathBuf) -> Self {
        // Whoever starts a program may tell it any name.
        let leads_here = fs::canonicalize(&named).is_ok_and(|file| file == self.path);
        let link = (leads_here && named != self.path).then_some(named);
        Self { link, ..self }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Device and number of the file it was started from: two programs with the same are
    /// one build, whatever their version says.
    pub fn file(&self) -> (u64, u64) {
        self.file
    }

    /// Another version lies where this one was started from: an update by us, by a
    /// person in another window or by a package manager. Whoever runs for long asks
    /// this now and then, finishes its work and ends, and is started again as the new
    /// one.
    pub fn is_replaced(&self) -> bool {
        let leads_elsewhere = |link: &PathBuf| {
            // A link that leads nowhere is one that is being changed.
            fs::canonicalize(link).is_ok_and(|file| file != self.path)
        };
        id(&self.path).ok() != Some(self.file) || self.link.as_ref().is_some_and(leads_elsewhere)
    }

    /// The files that lie now where this one was started from, where they are others: by the link
    /// first, which is what an update changes where each version has a folder of its own. There
    /// they are, no more: one that is being copied is among them.
    pub fn successors(&self) -> impl Iterator<Item = (&Path, (u64, u64))> {
        let paths = [self.link.as_deref(), Some(self.path())];
        let found = paths.into_iter().flatten().filter_map(|path| {
            let real = fs::canonicalize(path).ok()?;
            Some((path, id(&real).ok()?))
        });
        found.filter(|(_, file)| *file != self.file)
    }
}

fn id(path: &Path) -> io::Result<(u64, u64)> {
    let found = fs::symlink_metadata(path)?;
    Ok((found.dev(), found.ino()))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::testing::Folder;

    #[test]
    fn a_program_knows_when_it_was_replaced() {
        let home = Folder::new();
        let (file, new) = (home.path().join("pacer"), home.path().join("new"));
        fs::write(&file, "old").unwrap();
        let program = Program::at(file.clone()).unwrap();
        assert!(!program.is_replaced());
        fs::write(&new, "new").unwrap();
        fs::rename(&new, &file).unwrap();
        assert!(program.is_replaced());
        let next = Program::at(file.clone()).unwrap();
        assert!(!next.is_replaced());
        fs::remove_file(&file).unwrap();
        assert!(next.is_replaced());
    }

    /// As `brew upgrade` does it: a new folder, the link, and then perhaps the old folder.
    #[test]
    fn a_link_that_leads_to_another_version_counts_too() {
        let home = Folder::new();
        let (link, new) = (home.path().join("bin"), home.path().join("new"));
        let version = |name: &str| {
            let folder = home.path().join("Cellar").join(name);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("pacer"), name).unwrap();
            folder
        };
        let (first, second) = (version("0.1.0"), version("0.2.0"));
        symlink(&first, &link).unwrap();
        let start = || Program::at(first.join("pacer")).unwrap();

        let program = start().started_as(link.join("pacer"));
        assert!(!program.is_replaced());
        fs::remove_file(&link).unwrap();
        assert!(!program.is_replaced(), "there is no other one yet");
        symlink(&second, &new).unwrap();
        fs::rename(&new, &link).unwrap();
        assert!(program.is_replaced());

        // A name that leads to something else, or is that of the file, says nothing.
        assert!(!start().started_as(link.join("pacer")).is_replaced());
        assert!(!start().started_as(first.join("pacer")).is_replaced());
        fs::remove_dir_all(&first).unwrap();
        assert!(program.is_replaced());
    }
}
