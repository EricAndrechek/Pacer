//! Who put this program here, which decides who may replace it.

use std::fs;
use std::path::Path;

/// In the folder that is usual for Pacer's data, as the install script does not look at
/// PACER_DATA_DIR. The script writes into it the path of the program it installed, so a
/// copy that came another way is not taken for its own.
pub const RECEIPT: &str = "installed-by-script";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Our install script. It updates by itself unless that is turned off.
    Script,
    /// One of our builds, put there by hand: when asked, and by itself only once
    /// that is turned on.
    ByHand,
    /// Something else looks after it, and would not know of a file we changed. `instead`
    /// is a sentence: what to do for a newer one.
    Managed { instead: &'static str },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    ByPerson,
    ByItself,
}

impl Origin {
    /// `program` is the file itself, with no link left in its path, and `receipt` where
    /// [`RECEIPT`] would be.
    pub fn of(program: &Path, receipt: &Path) -> Self {
        if let Some(instead) = manager(program) {
            Self::Managed { instead }
        } else if cfg!(not(feature = "self-update")) {
            Self::Managed {
                instead: "Install the new version the way you installed this one.",
            }
        } else if has_receipt(program, receipt) {
            Self::Script
        } else {
            Self::ByHand
        }
    }

    /// `automatic` is the person's setting, `None` while they have not touched it.
    pub fn may_update(self, asked: Asked, automatic: Option<bool>) -> bool {
        match self {
            Self::Managed { .. } => false,
            _ if asked == Asked::ByPerson => true,
            Self::Script => automatic != Some(false),
            Self::ByHand => automatic == Some(true),
        }
    }
}

fn manager(program: &Path) -> Option<&'static str> {
    if is_in_app(program) {
        return Some("The app that it is a part of updates it.");
    }
    if program
        .components()
        .any(|part| part.as_os_str() == "Cellar")
    {
        return Some("Run `brew upgrade pacer`.");
    }
    let is_in = |folders: &[&str]| folders.iter().any(|folder| program.starts_with(folder));
    if is_in(&["/nix/store", "/gnu/store", "/snap"]) {
        return Some("Update it with the tool that installed it.");
    }
    (is_in(&["/usr", "/bin", "/sbin", "/lib"]) && !is_in(&["/usr/local"]))
        .then_some("Update it with your system's package manager.")
}

/// Whether it is a part of a Mac app, as `Pacer.app/Contents/MacOS/pacerd` is. Another file
/// there would break the signature of the whole app.
pub fn is_in_app(program: &Path) -> bool {
    let is_app = |folder: &Path| folder.extension().is_some_and(|it| it == "app");
    let mut above = program.ancestors();
    above.any(|it| it.ends_with("Contents") && it.parent().is_some_and(is_app))
}

/// The folder may be reached through a link (`/home` is one on some systems). The
/// program may not: a link at that place is another tool's work.
fn has_receipt(program: &Path, receipt: &Path) -> bool {
    let named = fs::read_to_string(receipt).unwrap_or_default();
    let named = Path::new(named.trim_end_matches('\n'));
    let real = named
        .parent()
        .and_then(|folder| fs::canonicalize(folder).ok())
        .zip(named.file_name())
        .map(|(folder, name)| folder.join(name));
    real.is_some_and(|real| real == program)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANAGED: Origin = Origin::Managed { instead: "" };

    #[test]
    fn who_may_update() {
        use Asked::{ByItself, ByPerson};
        for (origin, asked, automatic, may) in [
            (Origin::Script, ByItself, None, true),
            (Origin::Script, ByItself, Some(false), false),
            (Origin::Script, ByPerson, Some(false), true),
            (Origin::ByHand, ByItself, None, false),
            (Origin::ByHand, ByItself, Some(true), true),
            (Origin::ByHand, ByPerson, None, true),
            (MANAGED, ByItself, Some(true), false),
            (MANAGED, ByPerson, Some(true), false),
        ] {
            assert_eq!(
                origin.may_update(asked, automatic),
                may,
                "{origin:?} {asked:?} {automatic:?}"
            );
        }
    }

    #[test]
    fn package_managers_are_known_by_where_they_put_things() {
        let instead = |path: &str| manager(Path::new(path));
        let brew = "/home/linuxbrew/.linuxbrew/Cellar/pacer/0.2.0/bin/pacer";
        assert_eq!(instead(brew), Some("Run `brew upgrade pacer`."));
        assert!(instead("/usr/bin/pacer").is_some());
        assert!(instead("/nix/store/abc-pacer-0.2.0/bin/pacer").is_some());
        let app = "/Applications/Pacer.app/Contents/MacOS/pacerd";
        assert_eq!(
            instead(app),
            Some("The app that it is a part of updates it.")
        );
        for ours in [
            "/home/a/notes.app/pacer",
            "/home/a/Contents/pacer",
            "/usr/local/bin/pacer",
            "/home/a/.local/bin/pacer",
            "/opt/pacer",
        ] {
            assert_eq!(instead(ours), None, "{ours}");
        }
    }
}
