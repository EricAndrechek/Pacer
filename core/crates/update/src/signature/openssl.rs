//! Our two libraries against OpenSSL's own, which shares no code with them. The
//! signatures in `testdata/` were made by OpenSSL 3.5; the second test makes new ones
//! both ways where there is an OpenSSL that can (3.5 or later):
//!
//! ```sh
//! PACER_OPENSSL=/opt/homebrew/opt/openssl@3/bin/openssl cargo test -p pacer-update
//! ```

use std::fs;
use std::process::Command;

use super::tests::Signers;
use super::*;
use crate::testing::Folder;

const TEXT: &str = "Signed by OpenSSL.\n";

#[test]
fn signatures_openssl_made_pass() {
    let keys = TrustedKeys {
        ed25519: vec![*include_bytes!("testdata/ed25519.pub")],
        ml_dsa_65: vec![*include_bytes!("testdata/ml-dsa-65.pub")],
    };
    let file = |text| {
        let ed25519 = include_bytes!("testdata/ed25519.sig");
        let ml_dsa_65 = include_bytes!("testdata/ml-dsa-65.sig");
        close(text, [&ed25519[..]], [&ml_dsa_65[..]])
    };
    assert!(open(file(TEXT).as_bytes(), &keys).is_some());
    assert!(open(file("Signed by somebody.\n").as_bytes(), &keys).is_none());
}

#[test]
fn openssl_and_we_agree_both_ways() {
    let Some(openssl) = std::env::var_os("PACER_OPENSSL") else {
        eprintln!("not run: PACER_OPENSSL does not name an OpenSSL 3.5 or later");
        return;
    };
    let folder = Folder::new();
    #[allow(clippy::disallowed_methods)] // a test
    let run = |args: &[&str]| {
        let output = Command::new(&openssl)
            .args(args)
            .current_dir(folder.path())
            .output()
            .unwrap();
        output.status.success()
    };
    let read = |name: &str| fs::read(folder.path().join(name)).unwrap();
    let write = |name: &str, bytes: &[u8]| fs::write(folder.path().join(name), bytes).unwrap();
    write("text", TEXT.as_bytes());

    // Theirs, read by us.
    let mut theirs = Vec::new();
    for (kind, name) in [("ED25519", "ed"), ("ML-DSA-65", "ml")] {
        let key = format!("{name}.pem");
        assert!(run(&["genpkey", "-algorithm", kind, "-out", &key]));
        let der = format!("{name}.der");
        assert!(run(&[
            "pkey", "-in", &key, "-pubout", "-outform", "DER", "-out", &der
        ]));
        let args = ["pkeyutl", "-sign", "-rawin", "-in", "text", "-inkey"];
        assert!(run(&[&args[..], &[&key, "-out", "signature"]].concat()));
        theirs.push((read(&der), read("signature")));
    }
    let keys = TrustedKeys {
        ed25519: vec![*theirs[0].0.last_chunk().unwrap()],
        ml_dsa_65: vec![*theirs[1].0.last_chunk().unwrap()],
    };
    let file = close(TEXT, [&theirs[0].1[..]], [&theirs[1].1[..]]);
    assert!(open(file.as_bytes(), &keys).is_some());

    // Ours, read by them. A public key file is the raw key behind a fixed beginning.
    let ours = Signers::new();
    let (ed25519, ml_dsa_65) = ours.both(TEXT);
    let public = ours.public();
    let raw = [&public.ed25519[0][..], &public.ml_dsa_65[0][..]];
    for ((signature, raw), (der, _)) in [ed25519, ml_dsa_65].iter().zip(raw).zip(&theirs) {
        write("key", &[&der[..der.len() - raw.len()], raw].concat());
        write("signature", signature);
        let args = ["pkeyutl", "-verify", "-rawin", "-pubin", "-inkey", "key"];
        let args = [&args[..], &["-sigfile", "signature", "-in"]].concat();
        assert!(run(&[&args[..], &["text"]].concat()));
        write("other", b"Signed by nobody.\n");
        assert!(!run(&[&args[..], &["other"]].concat()));
    }
}
