//! Claude Desktop's logins, on a Mac where somebody allowed them to be read (`online.desktop`).
//!
//! Desktop keeps them in its `config.json`, encrypted as Chromium encrypts what an app gives it
//! to keep (`safeStorage`): with a key made from a password in the keychain, `Claude Safe
//! Storage`. That item is Desktop's, and the system asks the person each time another program
//! reads it, also after "Always Allow" (the Mac app's PR #96). So it is read only when
//! Desktop's logins changed since it was read last, which a hash of the encrypted text shows
//! without the key, and none of the tokens that Pacer kept from that install works any more.
//! What it gives is kept (`held`), so a restart asks nobody.
//!
//! The tokens and the password are only in a [`Secret`]. The refresh tokens beside them are
//! never taken out of what was decrypted: Pacer renews nothing. The key made from the
//! password, what it decrypts and what that is read into are overwritten once read.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use aes::Aes128;
use cbc::Decryptor;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, KeyIvInit};
use pacer_domain::UtcMs;
use pacer_ports::Secret;
use serde_json::Value;
use sha1::Sha1;
use sha2::{Digest, Sha256};
use zeroize::Zeroize;

use super::file::{self, Login, Mark};
use super::files::{Looks, mark};
use super::held::wipe;
use super::kept;
use super::plan::Plan;
use super::switcher::from_base64;
use crate::Places;

/// The item with the password, and the account it has.
pub const SERVICE: &str = "Claude Safe Storage";

const CONFIG: &str = "config.json";
/// Where it has them, the second one in newer versions. Either can be there.
const CACHES: [&str; 2] = ["oauth:tokenCache", "oauth:tokenCacheV2"];
/// Chromium's, for every app on a Mac.
const SALT: &[u8] = b"saltysalt";
const ROUNDS: u32 = 1003;
const IV: [u8; 16] = [b' '; 16];
const VERSION: &[u8] = b"v10";
/// What a token must be good for: the question about limits needs it.
const PROFILE: &str = "user:profile";
/// A config of Desktop's is some kilobytes.
const LONGEST: u64 = 16 << 20;

/// One install, as far as it can be read without the key.
pub struct Install {
    /// A piece of the hash of its folder, which does not say where somebody has it.
    pub name: String,
    blobs: Vec<String>,
    /// Of what is encrypted. It changes when the logins do.
    pub fingerprint: String,
}

/// Desktop's installs, looked at every few seconds: each `config.json` is read again when it
/// changes.
#[derive(Default)]
pub struct Watch {
    marks: BTreeMap<PathBuf, Looks>,
    pub installs: Vec<Install>,
}

impl Watch {
    pub fn look(&mut self, places: &Places) {
        let files = configs(places);
        let marks: BTreeMap<_, _> = files
            .iter()
            .map(|file| (file.clone(), mark(file)))
            .collect();
        if marks == self.marks {
            return;
        }
        self.marks = marks;
        self.installs = files.iter().filter_map(|file| read(file)).collect();
    }
}

/// Each `config.json` of an install: in the folders of programs that begin with "Claude", as
/// Desktop names its own for each login, and in those that somebody named.
fn configs(places: &Places) -> Vec<PathBuf> {
    let all = places.apps.iter().flat_map(fs::read_dir);
    let all = all.flatten().flatten();
    let its = all.filter(|entry| entry.file_name().as_encoded_bytes().starts_with(b"Claude"));
    let its = its.map(|entry| entry.path());
    let its = its.chain(places.desktops.iter().cloned());
    let its = its.filter_map(|folder| fs::canonicalize(folder).ok());
    let mut files: Vec<_> = its.map(|folder| folder.join(CONFIG)).collect();
    files.retain(|file| file.is_file());
    files.sort();
    files.dedup();
    files
}

fn read(file: &Path) -> Option<Install> {
    let (text, _) = file::content(file)
        .ok()
        .filter(|(text, _)| text.len() as u64 <= LONGEST)?;
    let config: Value = serde_json::from_slice(&text).ok()?;
    let blobs: Vec<String> = CACHES
        .iter()
        .filter_map(|name| config.get(name)?.as_str().map(str::to_owned))
        .collect();
    if blobs.is_empty() {
        return None;
    }
    let mut hash = Sha256::new();
    for blob in &blobs {
        hash.update(blob.as_bytes());
        hash.update([0]);
    }
    let fingerprint = hash
        .finalize()
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let folder = file.parent().unwrap_or(file);
    Some(Install {
        name: kept::own_name(folder),
        blobs,
        fingerprint,
    })
}

/// What came of opening an install's logins with a password.
pub struct Opened {
    /// Those that can ask for limits.
    pub logins: Vec<Login>,
    /// Whether it was the key to them: one of them opened, with or without such a login.
    pub is_key: bool,
}

/// What `install` has that can ask for limits, with the password from the keychain. Nothing
/// where that is not its key.
pub fn open(install: &Install, password: &Secret, now: UtcMs) -> Opened {
    let mut key = [0; 16];
    pbkdf2::pbkdf2_hmac::<Sha1>(password.expose().as_bytes(), SALT, ROUNDS, &mut key);
    let mut opened = Opened {
        logins: vec![],
        is_key: false,
    };
    for blob in &install.blobs {
        let Some(mut plain) = decrypt(blob, &key) else {
            continue;
        };
        // A wrong key leaves padding that looks right once in 256 times, and never JSON.
        let found = logins_in(&plain, now);
        plain.zeroize();
        let Some(found) = found else {
            continue;
        };
        opened.is_key = true;
        for login in found {
            if opened
                .logins
                .iter()
                .all(|known| known.mark.id != login.mark.id)
            {
                opened.logins.push(login);
            }
        }
    }
    key.zeroize();
    opened
}

fn decrypt(blob: &str, key: &[u8; 16]) -> Option<Vec<u8>> {
    let raw = from_base64(blob.as_bytes())?;
    let sealed = raw.strip_prefix(VERSION)?;
    if sealed.is_empty() {
        return None;
    }
    let cipher = Decryptor::<Aes128>::new(key.into(), &IV.into());
    // A buffer of its own, which the caller wipes.
    cipher.decrypt_padded_vec::<Pkcs7>(sealed).ok()
}

/// The cache is a map from `<client>:<account>:<host>:<scopes>` to a login. Never why one
/// cannot be read: serde would quote what it found.
fn logins_in(plain: &[u8], now: UtcMs) -> Option<Vec<Login>> {
    let mut cache = match serde_json::from_slice::<Value>(plain) {
        Ok(Value::Object(cache)) => cache,
        Ok(mut other) => {
            wipe(&mut other);
            return None;
        }
        Err(_) => return None,
    };
    let logins = logins_of(&cache, now);
    // With the tokens that renew them.
    cache.values_mut().for_each(wipe);
    Some(logins)
}

fn logins_of(cache: &serde_json::Map<String, Value>, now: UtcMs) -> Vec<Login> {
    let mut logins = vec![];
    for (key, entry) in cache {
        // The first scope follows the host after a colon, and scopes have colons in them.
        let mut words = key.split(' ');
        if !words.any(|word| word == PROFILE || word.ends_with(&format!(":{PROFILE}"))) {
            continue;
        }
        let text = |name: &str| entry.get(name).and_then(Value::as_str);
        let Some(token) = text("token").filter(|token| is_token(token)) else {
            continue;
        };
        let plan = Plan {
            subscription: text("subscriptionType").map(str::to_owned),
            tier: text("rateLimitTier").map(str::to_owned),
        };
        let until = entry.get("expiresAt").and_then(Value::as_f64);
        let until = until
            .filter(|at| (1.0..1e15).contains(at))
            .map(|at| UtcMs(at as i64));
        logins.push(Login {
            mark: Mark {
                id: file::hash_of(token),
                ends: None,
                kind: file::hash_of(&format!("{plan:?}\n{key}")),
            },
            token: Secret::new(token.to_owned()),
            until,
            may_ask: true,
            plan,
            since: now,
        });
    }
    logins
}

/// It goes into a header, where nothing else can be.
fn is_token(token: &str) -> bool {
    !token.is_empty() && token.len() <= 4096 && token.bytes().all(|byte| byte.is_ascii_graphic())
}

#[cfg(test)]
pub mod tests;
