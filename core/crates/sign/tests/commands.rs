//! The program itself, with keys made on the spot.

// A helper that fails is a failed test.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use ed25519_dalek::pkcs8::EncodePrivateKey as _;
use ml_dsa::MlDsa65;
use pkcs8::LineEnding;

struct Desk {
    folder: PathBuf,
    ed25519: String,
    ml_dsa_65: String,
}

impl Desk {
    /// `seed` makes the private keys, and the public ones in the folder.
    fn new(name: &str, seed: u8) -> Self {
        let name = format!("pacer-sign-tests-{}-{name}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        let ed25519 = ed25519_dalek::SigningKey::from_bytes(&[seed; 32]);
        let ml_dsa_65 = ml_dsa::SigningKey::<MlDsa65>::from_seed(&[seed; 32].into());
        let public = ml_dsa_65.expanded_key().verifying_key().encode();
        fs::write(folder.join("ed25519.pub"), ed25519.verifying_key()).unwrap();
        fs::write(folder.join("ml-dsa-65.pub"), public).unwrap();
        Self {
            folder,
            ed25519: ed25519.to_pkcs8_pem(LineEnding::LF).unwrap().to_string(),
            ml_dsa_65: ml_dsa_65.to_pkcs8_pem(LineEnding::LF).unwrap().to_string(),
        }
    }

    fn run(&self, arguments: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_pacer-sign"))
            .args(arguments.split_whitespace())
            .current_dir(&self.folder)
            .env("CORE_UPDATE_ED25519_KEY", &self.ed25519)
            .env("CORE_UPDATE_MLDSA65_KEY", &self.ml_dsa_65)
            .output()
            .unwrap()
    }

    fn works(&self, arguments: &str) -> String {
        let output = self.run(arguments);
        let said = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
        assert!(output.status.success(), "{arguments}: {said}");
        for secret in [&self.ed25519, &self.ml_dsa_65] {
            let secret = secret.lines().nth(1).unwrap();
            assert!(!said.contains(secret), "{arguments} printed a key");
        }
        said
    }

    fn fails(&self, arguments: &str) -> String {
        let output = self.run(arguments);
        assert!(!output.status.success(), "{arguments}");
        String::from_utf8(output.stderr).unwrap()
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn a_release_is_added_pulled_and_signed_again() {
    let desk = Desk::new("flow", 1);
    fs::write(desk.folder.join("pacer-one"), "one").unwrap();
    fs::write(desk.folder.join("pacer-two"), "two").unwrap();
    let urls = "--urls https://example.com/core --public-keys .";
    desk.works(&format!(
        "add --version 0.1.0 --build linux-x86_64=pacer-one --out 1.feed {urls}"
    ));
    desk.works(&format!(
        "add --version 0.2.0 --build linux-x86_64=pacer-two --feed 1.feed --minimum 0.1.0 \
         --rollout-hours 48 --out 2.feed {urls}"
    ));
    let keys = "--public-keys .";
    let said = desk.works(&format!(
        "check --feed 2.feed --build linux-x86_64=pacer-two {keys}"
    ));
    assert!(said.contains("0.2.0 over 48 hours\n") && said.contains("0.1.0 over 0 hours\n"));
    assert!(
        fs::read_to_string(desk.folder.join("2.feed"))
            .unwrap()
            .contains("\"url\": \"https://example.com/core/pacer-two\"")
    );

    let said = desk.works(&format!(
        "pull --version 0.2.0 --feed 2.feed --out 3.feed {keys}"
    ));
    assert!(said.contains("0.2.0 over 48 hours, PULLED"));
    desk.works(&format!("renew --feed 3.feed --out 4.feed {keys}"));

    let same = format!("add --version 0.2.0 --feed 4.feed --out 5.feed {urls}");
    assert!(desk.fails(&same).contains("this version or a newer one"));
    let other = format!("check --feed 2.feed --build linux-x86_64=pacer-one {keys}");
    assert!(desk.fails(&other).contains("names another file"));
    let none = format!("add --version 0.3.0 --feed 4.feed --out 5.feed {urls}");
    assert!(desk.fails(&none).contains("it has no builds"));
    assert!(!desk.folder.join("5.feed").exists());
}

/// `check` runs where there is no key and no network, on a feed that came out of a program
/// that may have turned bad: it carries nothing but what a machine reads.
#[test]
fn a_feed_with_a_line_that_is_not_ours_is_not_passed() {
    let desk = Desk::new("lines", 4);
    fs::write(desk.folder.join("pacer"), "one").unwrap();
    let keys = "--public-keys .";
    desk.works(&format!(
        "add --version 0.1.0 --build linux-x86_64=pacer --urls https://example.com --out 1.feed {keys}"
    ));
    desk.works(&format!("check --feed 1.feed {keys}"));
    let feed = fs::read_to_string(desk.folder.join("1.feed")).unwrap();
    let (head, text) = feed.split_once("\n\n").unwrap();
    for (name, extra) in [("2.feed", "x-secret AAAA"), ("3.feed", "ed25519")] {
        // Both are signed all the same, so that a machine would read them.
        fs::write(desk.folder.join(name), format!("{head}\n{extra}\n\n{text}")).unwrap();
        let said = desk.fails(&format!("check --feed {name} {keys}"));
        assert!(
            said.contains("a line that is not a signature of a kind we write"),
            "{said}"
        );
    }
}

/// What keeps a mistake with the keys from reaching anyone.
#[test]
fn what_pacer_would_not_trust_is_not_written() {
    let desk = Desk::new("keys", 2);
    fs::write(desk.folder.join("pacer"), "one").unwrap();
    let add = "add --version 0.1.0 --build linux-x86_64=pacer --urls https://example.com";
    // Without --public-keys: these throwaway keys are not Pacer's.
    let said = desk.fails(&format!("{add} --out 1.feed"));
    assert!(
        said.contains("not with the keys that Pacer trusts"),
        "{said}"
    );
    assert!(!desk.folder.join("1.feed").exists());

    desk.works(&format!("{add} --out 1.feed --public-keys ."));
    let said = desk.fails("renew --feed 1.feed --out 2.feed");
    assert!(said.contains("not signed by us"), "{said}");
    let other = Desk::new("others", 3);
    fs::copy(desk.folder.join("1.feed"), other.folder.join("1.feed")).unwrap();
    other.fails("renew --feed 1.feed --out 2.feed --public-keys .");
}
