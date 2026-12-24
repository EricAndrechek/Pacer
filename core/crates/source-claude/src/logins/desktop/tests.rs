//! Desktop's caches, made here with a password of our own as Chromium makes them.

use cbc::Encryptor;
use cbc::cipher::BlockModeEncrypt;

use super::*;
use crate::logins::switcher::tests::base64;
use crate::transcript::testing::Folder;

/// Of nobody: what the keychain gives a test.
pub const PASSWORD: &str = "c2FsdHktdGVzdC1wYXNzd29yZA==";
pub const DESKTOP: &str = "sk-ant-oat01-MARKER-desktop-acme";
pub const DESKTOP_CLI: &str = "sk-ant-oat01-MARKER-desktop-cli";
const REQUESTS_ONLY: &str = "sk-ant-oat01-MARKER-desktop-inference";

/// What Chromium would write, with `password`.
pub fn sealed(plain: &str, password: &str) -> String {
    let mut key = [0; 16];
    pbkdf2::pbkdf2_hmac::<Sha1>(password.as_bytes(), SALT, ROUNDS, &mut key);
    let cipher = Encryptor::<Aes128>::new(&key.into(), &IV.into());
    let mut raw = VERSION.to_vec();
    raw.extend(cipher.encrypt_padded_vec::<Pkcs7>(plain.as_bytes()));
    base64(&raw)
}

/// A cache as Desktop has it: its own login for a year, Claude Code's within it for hours,
/// and one for requests only.
pub fn cache(until: i64) -> String {
    format!(
        r#"{{
          "a473d7bb:acme-user:https://api.anthropic.com:user:inference user:profile":
            {{"token":"{DESKTOP}","refreshToken":"sk-ant-ort01-MARKER-refresh","expiresAt":{until},
              "subscriptionType":"max","rateLimitTier":"default_claude_max_20x"}},
          "9d1c250a:acme-user:https://api.anthropic.com:user:inference user:profile user:sessions:claude_code":
            {{"token":"{DESKTOP_CLI}","refreshToken":"sk-ant-ort01-MARKER-refresh2","expiresAt":{until}}},
          "9d1c250a:acme-user:https://api.anthropic.com:user:inference":
            {{"token":"{REQUESTS_ONLY}","expiresAt":{until}}}
        }}"#
    )
}

/// Desktop's folder in `home`, with what it encrypted with `password`.
pub fn install(home: &Folder, name: &str, plain: &str, password: &str) {
    let config = format!(
        r#"{{"locale":"en-US","oauth:tokenCacheV2":"{}","userThemeMode":"system"}}"#,
        sealed(plain, password)
    );
    home.file(
        &format!("Library/Application Support/{name}/config.json"),
        &config,
    );
}

fn places(home: &Folder) -> Places {
    Places {
        home: home.path().to_owned(),
        config_dir: None,
        xdg_config_home: None,
        apps: Some(home.path().join("Library/Application Support")),
        desktops: vec![],
    }
}

#[test]
fn what_desktop_encrypted_is_read_with_its_password_and_with_no_other() {
    let home = Folder::new();
    let now = UtcMs(1_797_595_200_000);
    install(&home, "Claude", &cache(now.0 + 86_400_000), PASSWORD);
    let mut watch = Watch::default();
    watch.look(&places(&home));
    assert_eq!(watch.installs.len(), 1);
    let opened = open(&watch.installs[0], &Secret::new(PASSWORD.to_owned()), now);
    assert!(opened.is_key);
    let logins = opened.logins;
    let tokens: Vec<_> = logins.iter().map(|login| login.token.expose()).collect();
    // In the order of their keys, and none for requests only.
    assert_eq!(tokens, [DESKTOP_CLI, DESKTOP]);
    assert_eq!(logins[1].plan.name().as_deref(), Some("Ultra"));
    assert_eq!(logins[1].until, Some(UtcMs(now.0 + 86_400_000)));
    let other = open(&watch.installs[0], &Secret::new("another".to_owned()), now);
    assert!(!other.is_key && other.logins.is_empty());
}

#[test]
fn the_fingerprint_changes_with_the_logins_and_needs_no_key() {
    let home = Folder::new();
    let now = UtcMs(1_797_595_200_000);
    install(&home, "Claude", &cache(now.0), PASSWORD);
    // Another program's folder, and one of Desktop's without a login.
    home.file("Library/Application Support/Claude Code/config.json", "{}");
    home.file("Library/Application Support/Other/config.json", "{}");
    let mut watch = Watch::default();
    watch.look(&places(&home));
    let first = watch.installs[0].fingerprint.clone();
    assert_eq!(watch.installs.len(), 1);
    watch.look(&places(&home));
    assert_eq!(watch.installs[0].fingerprint, first);
    install(&home, "Claude", &cache(now.0 + 1), PASSWORD);
    watch.look(&places(&home));
    assert_ne!(watch.installs[0].fingerprint, first);
    // A second install, for another login.
    install(&home, "Claude-Globex", &cache(now.0), PASSWORD);
    watch.look(&places(&home));
    assert_eq!(watch.installs.len(), 2);
    assert_ne!(watch.installs[0].name, watch.installs[1].name);
}

#[test]
fn what_cannot_be_decrypted_or_read_gives_nothing() {
    let key = [0; 16];
    for blob in ["", "djEw", "not base64!", &base64(b"v11abcdefghijklmnop")] {
        assert!(decrypt(blob, &key).is_none(), "{blob}");
    }
    let now = UtcMs(0);
    // Not a cache: not what the key opens.
    assert!(logins_in(b"", now).is_none() && logins_in(b"[]", now).is_none());
    for plain in [
        "",
        "[]",
        "{\"a:b:c:user:profile\":{\"token\":5}}",
        "{\"a:b:c:user:profile\":{\"token\":\"x y\"}}",
    ] {
        let found = logins_in(plain.as_bytes(), now);
        assert!(found.unwrap_or_default().is_empty(), "{plain}");
    }
}
