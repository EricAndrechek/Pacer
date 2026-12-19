use std::hash::{BuildHasher as _, RandomState};

use ml_dsa::signature::{Keypair as _, Signer as _};
use proptest::prelude::*;

use super::*;

/// A pair of each kind, made on the spot.
pub(crate) struct Signers {
    ed25519: ed25519_dalek::SigningKey,
    ml_dsa_65: ml_dsa::SigningKey<MlDsa65>,
}

impl Signers {
    pub fn new() -> Self {
        let seed = || {
            let mut seed = [0; 32];
            let random = RandomState::new();
            for (index, eight) in seed.as_chunks_mut().0.iter_mut().enumerate() {
                *eight = random.hash_one(index).to_ne_bytes();
            }
            seed
        };
        Self {
            ed25519: ed25519_dalek::SigningKey::from_bytes(&seed()),
            ml_dsa_65: ml_dsa::SigningKey::from_seed(&seed().into()),
        }
    }

    pub fn public(&self) -> TrustedKeys {
        TrustedKeys {
            ed25519: vec![self.ed25519.verifying_key().to_bytes()],
            ml_dsa_65: vec![self.ml_dsa_65.verifying_key().encode().into()],
        }
    }

    pub fn both(&self, text: &str) -> (Vec<u8>, Vec<u8>) {
        let ed25519 = self.ed25519.sign(text.as_bytes()).to_bytes().to_vec();
        let ml_dsa_65 = self.ml_dsa_65.sign(text.as_bytes()).encode().to_vec();
        (ed25519, ml_dsa_65)
    }

    pub fn close(&self, text: &str) -> String {
        let (ed25519, ml_dsa_65) = self.both(text);
        close(text, [&ed25519[..]], [&ml_dsa_65[..]])
    }
}

const TEXT: &str = "{\n  \"format\": 1\n}\n";

fn opens(file: &str, keys: &TrustedKeys) -> bool {
    match open(file.as_bytes(), keys) {
        Some(text) => text == TEXT.as_bytes(),
        None => false,
    }
}

#[test]
fn both_signatures_are_needed() {
    let ours = Signers::new();
    let keys = ours.public();
    let (ed25519, ml_dsa_65) = ours.both(TEXT);
    let (other_ed25519, other_ml_dsa_65) = Signers::new().both(TEXT);
    let file = |a: &[&[u8]], b: &[&[u8]]| close(TEXT, a.iter().copied(), b.iter().copied());

    assert!(opens(&file(&[&ed25519], &[&ml_dsa_65]), &keys));
    for (what, file) in [
        ("no Ed25519", file(&[], &[&ml_dsa_65])),
        ("no ML-DSA", file(&[&ed25519], &[])),
        ("neither", file(&[], &[])),
        ("swapped", file(&[&ml_dsa_65], &[&ed25519])),
        ("the same twice", file(&[&ed25519, &ed25519], &[])),
        ("another's Ed25519", file(&[&other_ed25519], &[&ml_dsa_65])),
        ("another's ML-DSA", file(&[&ed25519], &[&other_ml_dsa_65])),
        ("empty ones", file(&[&[]], &[&[]])),
    ] {
        assert!(!opens(&file, &keys), "{what}");
    }
}

#[test]
fn a_changed_bit_anywhere_is_noticed() {
    let ours = Signers::new();
    let keys = ours.public();
    let file = ours.close(TEXT).into_bytes();
    // All of the text, and samples of the long signatures.
    let text = file.len() - TEXT.len()..file.len();
    for at in text.chain((0..file.len()).step_by(97)) {
        let mut changed = file.clone();
        changed[at] ^= 1;
        assert!(open(&changed, &keys).is_none(), "byte {at}");
    }
    for end in (0..file.len()).step_by(31) {
        assert!(open(&file[..end], &keys).is_none(), "cut at {end}");
    }
}

#[test]
fn a_new_key_is_introduced_beside_the_old_one() {
    let (old, new) = (Signers::new(), Signers::new());
    let ((ed_old, ml_old), (ed_new, ml_new)) = (old.both(TEXT), new.both(TEXT));
    let by_both = close(TEXT, [&ed_old[..], &ed_new], [&ml_old[..], &ml_new]);

    let mut between = old.public();
    between.ed25519.extend(new.public().ed25519);
    between.ml_dsa_65.extend(new.public().ml_dsa_65);

    for keys in [&old.public(), &between, &new.public()] {
        assert!(opens(&by_both, keys));
    }
    assert!(opens(&old.close(TEXT), &between));
    assert!(opens(&new.close(TEXT), &between));
    assert!(!opens(&new.close(TEXT), &old.public()));
}

#[test]
fn a_kind_of_signature_from_the_future_is_passed_over() {
    let ours = Signers::new();
    let file = ours.close(TEXT).replacen("\n", "\nslh-dsa AAAA\n", 1);
    assert!(opens(&file, &ours.public()));
}

#[test]
fn a_file_full_of_signatures_is_not_worked_through() {
    let ours = Signers::new();
    let (ed25519, ml_dsa_65) = ours.both(TEXT);
    let junk = [0; 64];
    let many = std::iter::repeat_n(&junk[..], MOST_LINES).chain([&ed25519[..]]);
    assert!(!opens(&close(TEXT, many, [&ml_dsa_65[..]]), &ours.public()));
}

#[test]
fn pacers_own_keys_are_keys() {
    let keys = TrustedKeys::pacer();
    let [key] = &keys.ed25519[..] else {
        panic!("one Ed25519 key")
    };
    let key = ed25519_dalek::VerifyingKey::from_bytes(key).unwrap();
    assert!(!key.is_weak());
    assert_eq!(keys.ml_dsa_65.len(), 1);
    assert!(open(Signers::new().close(TEXT).as_bytes(), &keys).is_none());
}

proptest! {
    #[test]
    fn nothing_from_outside_makes_it_fall_over(
        head in "(pacer-feed 1)?\n?(ed25519 |ml-dsa-65 )?[ -~\n]{0,200}",
        text in any::<Vec<u8>>(),
    ) {
        let file = [head.as_bytes(), b"\n\n", &text].concat();
        prop_assert!(open(&file, &TrustedKeys::pacer()).is_none());
    }
}
