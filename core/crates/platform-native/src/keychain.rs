//! The login keychain of a Mac, read with `/usr/bin/security` and never with the system's
//! own interface for it.
//!
//! Claude Code puts its login there so that Apple's own tools may have it and nobody else.
//! The system would ask the person at the screen about every other program, also one that
//! they always allowed, and about ours each time that it looks (the Mac app's
//! `KeychainOAuth.swift` has the whole story). `security` is one of Apple's and reads it
//! without a word. Only a locked keychain can still make it ask: then it is ended after a
//! while. So is one that is slow for another reason, and nobody can tell the two apart.

use std::ffi::{CStr, OsStr, OsString};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use pacer_domain::UtcMs;
use pacer_ports::{Keychain, KeychainItem, PlatformError, Secret};

use crate::commands;
use crate::files::user;

const SECURITY: &str = "/usr/bin/security";
/// In the home folder.
const FILE: &str = "Library/Keychains/login.keychain-db";
/// It takes some hundredths of a second, unless it waits for a person.
const LIMIT: Duration = Duration::from_secs(5);

const ASKING: &str = "asking the keychain";

/// Why there is no keychain to be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoKeychain {
    /// This system has none.
    None,
    /// The home folder in use is not the one of whoever runs this, as in a test or a trial.
    /// The keychain is the account's, whatever HOME says, and its logins would be taken for
    /// those of that other home.
    OtherHome,
}

pub struct LoginKeychain {
    program: PathBuf,
    /// Newer versions of Claude Code write down whose the item is.
    account: String,
    file: PathBuf,
    limit: Duration,
}

impl LoginKeychain {
    /// The one that belongs to `home`.
    pub fn of(home: &Path) -> Result<Self, NoKeychain> {
        if !cfg!(target_os = "macos") {
            return Err(NoKeychain::None);
        }
        Self::if_ours(home, account(), Path::new(SECURITY))
    }

    fn if_ours(
        home: &Path,
        account: Option<(String, PathBuf)>,
        program: &Path,
    ) -> Result<Self, NoKeychain> {
        let (name, own) = account.ok_or(NoKeychain::OtherHome)?;
        match (fs::canonicalize(home), fs::canonicalize(own)) {
            (Ok(home), Ok(own)) if home == own => Ok(Self::with(program, name, &own)),
            _ => Err(NoKeychain::OtherHome),
        }
    }

    /// For tests: another program in place of `security`, and a home folder that was made up.
    pub fn stand_in(program: &Path, home: &Path) -> Self {
        Self::with(program, "sam".to_owned(), home)
    }

    /// For whoever cannot wait as long as a daemon can, or for an item that brings up a
    /// dialog, which takes a person longer to answer.
    pub fn within(self, limit: Duration) -> Self {
        Self { limit, ..self }
    }

    /// What the system calls whoever it belongs to.
    pub fn account(&self) -> &str {
        &self.account
    }

    fn with(program: &Path, account: String, home: &Path) -> Self {
        Self {
            program: program.to_owned(),
            account,
            file: home.join(FILE),
            limit: LIMIT,
        }
    }

    /// What it prints, or `None` if there is no such item.
    fn ask(
        &self,
        service: &str,
        account: Option<&str>,
        and: Option<&str>,
    ) -> Result<Option<String>, PlatformError> {
        let failed = |what, code| PlatformError::Failed { what, code };
        let mut words = vec!["find-generic-password", "-s", service];
        words.extend(account.into_iter().flat_map(|account| ["-a", account]));
        words.extend(and);
        let words: Vec<&OsStr> = words.into_iter().map(OsStr::new).collect();
        let ended = commands::run(self.program.as_os_str(), &words, &[], self.limit);
        let ended = ended.map_err(|error| match error.kind() {
            ErrorKind::TimedOut => PlatformError::TooSlow,
            _ => failed(ASKING, error.raw_os_error()),
        })?;
        // The last byte of the system's own number for it (`SecBase.h`).
        match ended.code {
            Some(0) if ended.out.is_empty() => Err(failed(ASKING, None)),
            Some(0) => Ok(Some(ended.out)),
            // errSecItemNotFound, -25300
            Some(44) => Ok(None),
            // errSecInteractionNotAllowed, -25308: it would have to ask somebody, and cannot.
            Some(36) => Err(PlatformError::Unavailable("the keychain is locked")),
            // errSecAuthFailed, -25293, and errSecUserCanceled, -128: somebody was asked.
            Some(51 | 128) => Err(PlatformError::Denied),
            code => Err(failed(ASKING, code)),
        }
    }
}

impl Keychain for LoginKeychain {
    fn file(&self) -> &Path {
        &self.file
    }

    fn find(&self, service: &str) -> Result<Option<KeychainItem>, PlatformError> {
        // Where Claude Code was updated there can be an older item beside its own, without an
        // account. Nobody renews that one, and `security` finds it first when no account is
        // named.
        for account in [Some(self.account.as_str()), None] {
            let Some(about) = self.ask(service, account, None)? else {
                continue;
            };
            let written = written(&about).ok_or(PlatformError::Failed {
                what: "reading the date of an item in the keychain",
                code: None,
            })?;
            return Ok(Some(KeychainItem {
                service: service.to_owned(),
                account: account.map(str::to_owned),
                written,
            }));
        }
        Ok(None)
    }

    fn read(&self, item: &KeychainItem) -> Result<Option<Secret>, PlatformError> {
        let text = self.ask(&item.service, item.account.as_deref(), Some("-w"))?;
        Ok(text.map(|text| Secret::new(plain(text))))
    }
}

/// Of `"mdat"<timedate>=0x32…00  "20261218120000Z\000"`, which is in UTC.
fn written(about: &str) -> Option<UtcMs> {
    let mut lines = about.lines();
    let line = lines.find_map(|line| line.trim_start().strip_prefix("\"mdat\"<timedate>="))?;
    let (_, date) = line.split_once('"')?;
    let digits = date.get(..14)?;
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) || date.as_bytes().get(14) != Some(&b'Z') {
        return None;
    }
    let part = |from: usize, to: usize| digits.get(from..to)?.parse::<i32>().ok();
    // SAFETY: a `tm` is numbers and a pointer, for which all zeros is a value.
    let mut parts: libc::tm = unsafe { std::mem::zeroed() };
    parts.tm_year = part(0, 4)? - 1900;
    parts.tm_mon = part(4, 6)? - 1;
    parts.tm_mday = part(6, 8)?;
    parts.tm_hour = part(8, 10)?;
    parts.tm_min = part(10, 12)?;
    parts.tm_sec = part(12, 14)?;
    // SAFETY: reads and writes the one `tm` that it is given.
    let seconds = unsafe { libc::timegm(&mut parts) };
    (seconds > 0).then_some(UtcMs(seconds * 1000))
}

/// `security` prints what has a letter beyond ASCII or a line break in it as hexadecimal
/// digits, without a word about that. Nothing that is looked for here consists of such.
fn plain(text: String) -> String {
    let digits = text.trim_end().as_bytes();
    let digit = |byte: u8| char::from(byte).to_digit(16).map(|digit| digit as u8);
    let pairs = digits.chunks(2).map(|pair| match pair {
        [high, low] => Some(digit(*high)? << 4 | digit(*low)?),
        _ => None,
    });
    let bytes: Option<Vec<u8>> = pairs.collect();
    let decoded = bytes.and_then(|bytes| String::from_utf8(bytes).ok());
    decoded.filter(|text| !text.is_empty()).unwrap_or(text)
}

/// What the system calls whoever runs this, and where their home folder is.
fn account() -> Option<(String, PathBuf)> {
    // More than any entry. The system says so if not, and then nobody is known.
    let mut texts = [0 as libc::c_char; 16 * 1024];
    let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut found = std::ptr::null_mut();
    // SAFETY: each pointer is to something of ours that outlives the call, and the length is
    // that of `texts`.
    let failed = unsafe {
        libc::getpwuid_r(
            user(),
            entry.as_mut_ptr(),
            texts.as_mut_ptr(),
            texts.len(),
            &mut found,
        )
    };
    if failed != 0 || found.is_null() {
        return None;
    }
    // SAFETY: it was found, so `entry` is filled in, and its texts are in `texts` or null.
    let text = |pointer: *const libc::c_char| unsafe {
        (!pointer.is_null()).then(|| CStr::from_ptr(pointer).to_bytes().to_vec())
    };
    // SAFETY: as before.
    let entry = unsafe { entry.assume_init() };
    let name = String::from_utf8(text(entry.pw_name)?).ok()?;
    let home = PathBuf::from(OsString::from_vec(text(entry.pw_dir)?));
    Some((name, home))
}

#[cfg(test)]
mod tests;
