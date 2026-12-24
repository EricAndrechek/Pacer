//! Where Pacer keeps the tokens that it holds itself (`core/docs/online.md`, "The tokens Pacer
//! keeps"). On a Mac in an item of its own in the login keychain, elsewhere in a file of the
//! data folder that only its owner may read. Never in the folder of settings: people keep that
//! in a repository.
//!
//! Only the daemon opens it. A command that did would be another program to the keychain, and
//! the keychain asks the person about another program.

use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use pacer_ports::{PlatformError, Secret, Vault};

use crate::Locations;
use crate::files;

/// In the data folder, where there is no keychain to keep them in.
pub const FILE: &str = "tokens.json";
/// Far more than a hundred tokens.
const LONGEST: u64 = 1 << 20;

const READING: &str = "reading the tokens Pacer keeps";
const WRITING: &str = "writing the tokens Pacer keeps";

/// The one for the daemon that keeps its data in `here`. The keychain only where that is the
/// usual folder of whoever runs it, as no variable moves it: a test, or a second daemon beside
/// the first, has a data folder of its own (`PACER_DATA_DIR`, or `XDG_DATA_HOME`) and must not
/// take the first one's tokens, nor write into the keychain of whoever runs the test. There is
/// one item, so one folder may have it.
pub fn of(here: &Locations) -> Box<dyn Vault> {
    #[cfg(target_os = "macos")]
    if here.data == crate::Locations::default_data(&here.home)
        && let Ok(keychain) = crate::keychain::LoginKeychain::of(&here.home)
    {
        return Box::new(mac::InKeychain::new(keychain.account().to_owned()));
    }
    Box::new(InFile::new(here.data.join(FILE)))
}

/// A file for its owner alone, written whole or not at all.
pub struct InFile {
    path: PathBuf,
}

impl InFile {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl Vault for InFile {
    fn open(&self) -> Result<Option<Secret>, PlatformError> {
        let failed = |error: std::io::Error| PlatformError::Failed {
            what: READING,
            code: error.raw_os_error(),
        };
        let about = match fs::symlink_metadata(&self.path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            about => about.map_err(failed)?,
        };
        // A link could lead to somebody else's file, and a pipe would wait for ever.
        if !about.is_file() || about.len() > LONGEST {
            return Err(PlatformError::Failed {
                what: READING,
                code: None,
            });
        }
        // As long as the file, so that it does not grow, and leave copies where it was.
        let mut text = String::with_capacity(usize::try_from(about.len()).unwrap_or(0));
        let file = File::open(&self.path).map_err(failed)?;
        file.take(LONGEST)
            .read_to_string(&mut text)
            .map_err(failed)?;
        // One that others could read is theirs no more after the next write.
        if about.permissions().mode() & 0o077 != 0 {
            let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(0o600));
        }
        Ok(Some(Secret::new(text)))
    }

    fn keep(&self, text: &Secret) -> Result<(), PlatformError> {
        let failed = |error: std::io::Error| PlatformError::Failed {
            what: WRITING,
            code: error.raw_os_error(),
        };
        if let Some(folder) = self.path.parent() {
            files::make_folder(folder).map_err(failed)?;
        }
        files::put(&self.path, text.expose().as_bytes(), 0o600).map_err(failed)
    }

    fn place(&self) -> String {
        self.path.display().to_string()
    }

    fn forget(&self) -> Result<(), PlatformError> {
        match fs::remove_file(&self.path) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(PlatformError::Failed {
                what: "deleting the tokens Pacer keeps",
                code: error.raw_os_error(),
            }),
            _ => Ok(()),
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use pacer_ports::{PlatformError, Secret, Vault};
    use security_framework::base::Error;
    use security_framework::os::macos::keychain::SecKeychain;
    use security_framework::passwords::{
        PasswordOptions, delete_generic_password_options, generic_password,
        set_generic_password_options,
    };

    /// What the item is called. Its account is that of whoever runs the daemon.
    pub const SERVICE: &str = "Pacer tokens";

    const NOT_FOUND: i32 = -25300;
    /// errSecInteractionNotAllowed: the system would have to ask somebody, as for an item that
    /// a build signed by another certificate wrote, or a keychain that is locked.
    const WOULD_ASK: i32 = -25308;
    /// errSecAuthFailed, and errSecUserCanceled.
    const NO: [i32; 2] = [-25293, -128];

    pub struct InKeychain {
        account: String,
    }

    impl InKeychain {
        pub fn new(account: String) -> Self {
            Self { account }
        }

        fn options(&self) -> PasswordOptions {
            PasswordOptions::new_generic_password(SERVICE, &self.account)
        }
    }

    /// The system's interface would bring up a dialog where the item is not this program's:
    /// whoever asks in the meantime gets a no instead, and nothing is shown. The item is
    /// this program's when this program made it: the system trusts whoever made an item,
    /// by the signature (its identifier, and the team that signed it), so the next version
    /// of the same program reads it without a word.
    fn quietly<T>(work: impl FnOnce() -> Result<T, Error>) -> Result<T, PlatformError> {
        quietly_with(SecKeychain::disable_user_interaction, work)
    }

    /// Where the dialogs cannot be turned off, the keychain is not touched at all: it could
    /// ask somebody.
    fn quietly_with<Q, T>(
        quiet: impl FnOnce() -> Result<Q, Error>,
        work: impl FnOnce() -> Result<T, Error>,
    ) -> Result<T, PlatformError> {
        let quiet = quiet().map_err(|_| {
            PlatformError::Unavailable("the keychain's dialogs cannot be turned off")
        })?;
        let done = work();
        drop(quiet);
        done.map_err(|error| failed(&error))
    }

    fn failed(error: &Error) -> PlatformError {
        match error.code() {
            WOULD_ASK => PlatformError::Unavailable("the keychain would have to ask for it"),
            code if NO.contains(&code) => PlatformError::Denied,
            code => PlatformError::Failed {
                what: "using Pacer's item in the keychain",
                code: Some(code),
            },
        }
    }

    impl Vault for InKeychain {
        fn open(&self) -> Result<Option<Secret>, PlatformError> {
            let found = quietly(|| match generic_password(self.options()) {
                Err(error) if error.code() == NOT_FOUND => Ok(None),
                found => found.map(Some),
            })?;
            let Some(bytes) = found else {
                return Ok(None);
            };
            let text = String::from_utf8(bytes).map_err(|_| PlatformError::Failed {
                what: super::READING,
                code: None,
            })?;
            Ok(Some(Secret::new(text)))
        }

        fn keep(&self, text: &Secret) -> Result<(), PlatformError> {
            quietly(|| set_generic_password_options(text.expose().as_bytes(), self.options()))
        }

        fn place(&self) -> String {
            format!("the keychain (“{SERVICE}”)")
        }

        fn forget(&self) -> Result<(), PlatformError> {
            quietly(|| match delete_generic_password_options(self.options()) {
                Err(error) if error.code() == NOT_FOUND => Ok(()),
                done => done,
            })
        }

        /// The Mac app's before 0.10, in items of its own. The system trusts the program that
        /// made an item, so these are read here only where the daemon counts as that program
        /// to it; else the system would ask somebody, and they are left where they are.
        fn earlier(&self) -> Vec<Secret> {
            let found = EARLIER.iter().filter_map(|service| {
                let options = PasswordOptions::new_generic_password(service, EARLIER_ACCOUNT);
                let found = quietly(|| generic_password(options)).ok()?;
                String::from_utf8(found).ok().map(Secret::new)
            });
            found.collect()
        }

        /// The Mac app's copy of the password in Claude Desktop's item (`Claude Safe
        /// Storage`), as `security` gave it to the app, under the same rule as its tokens.
        fn earlier_desktop_key(&self) -> Option<Secret> {
            let options = PasswordOptions::new_generic_password(EARLIER_KEY, EARLIER_ACCOUNT);
            let found = quietly(|| generic_password(options)).ok()?;
            let mut text = String::from_utf8(found).ok()?;
            text.truncate(text.trim_end_matches(['\n', '\r']).len());
            // Copied into a box of its length, and wiped where it was.
            (!text.is_empty()).then(|| Secret::new(text))
        }
    }

    /// The Mac app's copy of Claude Desktop's key until 0.10.
    const EARLIER_KEY: &str = "com.ericandrechek.pacer.desktop.safestorage.key";

    /// Where the Mac app kept tokens until 0.10: all of them, and the one it asked with.
    const EARLIER: [&str; 2] = [
        "com.ericandrechek.pacer.oauth.pool",
        "com.ericandrechek.pacer.oauth.held",
    ];
    const EARLIER_ACCOUNT: &str = "primary";

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_keychain_is_not_touched_where_its_dialogs_cannot_be_turned_off() {
            let mut is_touched = false;
            let done = quietly_with(
                || Err::<(), _>(Error::from_code(-25291)),
                || {
                    is_touched = true;
                    Ok(())
                },
            );
            assert!(matches!(done, Err(PlatformError::Unavailable(_))));
            assert!(!is_touched);
            let done = quietly_with(|| Ok(()), || Ok(5));
            assert!(matches!(done, Ok(5)));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn only_the_usual_data_folder_keeps_its_tokens_in_the_keychain() {
        let scratch = std::env::temp_dir().join(format!("pacer-vault-xdg-{}", std::process::id()));
        for name in ["XDG_DATA_HOME", "PACER_DATA_DIR"] {
            let here =
                Locations::by(|asked| (asked == name).then(|| scratch.clone().into_os_string()))
                    .unwrap();
            let vault = of(&here);
            assert!(
                vault.place().starts_with(&*scratch.to_string_lossy()),
                "{name}"
            );
        }
    }

    #[test]
    fn a_file_is_for_its_owner_alone_and_nothing_where_there_is_none() {
        let folder = std::env::temp_dir().join(format!("pacer-vault-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let vault = InFile::new(folder.join("data").join(FILE));
        assert!(vault.open().unwrap().is_none());
        vault
            .keep(&Secret::new("{\"tokens\":[]}".to_owned()))
            .unwrap();
        let mode = fs::metadata(folder.join("data").join(FILE)).unwrap();
        assert_eq!(mode.permissions().mode() & 0o777, 0o600);
        assert_eq!(vault.open().unwrap().unwrap().expose(), "{\"tokens\":[]}");
        // One that somebody opened to others is closed to them again.
        let path = folder.join("data").join(FILE);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(vault.open().unwrap().is_some());
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        // A link is no place for them.
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(folder.join("elsewhere"), &path).unwrap();
        assert!(vault.open().is_err());
        // Taken away with Pacer, and nothing where there is nothing.
        fs::remove_file(&path).unwrap();
        vault.keep(&Secret::new("{}".to_owned())).unwrap();
        vault.forget().unwrap();
        assert!(!path.exists());
        vault.forget().unwrap();
        let _ = fs::remove_dir_all(&folder);
    }
}
