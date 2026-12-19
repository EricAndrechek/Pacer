//! The private keys, as `openssl genpkey` writes them. They come in two environment
//! variables and leave this module only as signatures.

use ed25519_dalek::Signer as _;
use ed25519_dalek::pkcs8::DecodePrivateKey as _;
use ml_dsa::{MlDsa65, Seed};
use pkcs8::der::asn1::OctetStringRef;
use pkcs8::der::{Decode as _, Reader as _, SliceReader};
use pkcs8::{PrivateKeyInfoRef, SecretDocument};

pub const ED25519_VARIABLE: &str = "CORE_UPDATE_ED25519_KEY";
pub const ML_DSA_65_VARIABLE: &str = "CORE_UPDATE_MLDSA65_KEY";

/// 2.16.840.1.101.3.4.3.18
const ML_DSA_65: pkcs8::ObjectIdentifier =
    pkcs8::ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.3.18");

pub struct PrivateKeys {
    ed25519: ed25519_dalek::SigningKey,
    ml_dsa_65: ml_dsa::SigningKey<MlDsa65>,
}

impl PrivateKeys {
    /// `read` gives the contents of a variable. What is wrong is said without a word of
    /// what was in it.
    pub fn read(read: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let pem = |name: &str| {
            let text = read(name).ok_or(format!("{name} is not set"))?;
            // A secret typed into a web page loses its last line end.
            Ok::<_, String>(text.trim().to_owned() + "\n")
        };
        let ed25519 = ed25519_dalek::SigningKey::from_pkcs8_pem(&pem(ED25519_VARIABLE)?)
            .map_err(|_| format!("{ED25519_VARIABLE} is not an Ed25519 private key"))?;
        let seed = ml_dsa_65_seed(&pem(ML_DSA_65_VARIABLE)?).ok_or(format!(
            "{ML_DSA_65_VARIABLE} is not an ML-DSA-65 private key with its seed"
        ))?;
        Ok(Self {
            ed25519,
            ml_dsa_65: ml_dsa::SigningKey::from_seed(&seed),
        })
    }

    pub fn close(&self, text: &str) -> String {
        let ed25519 = self.ed25519.sign(text.as_bytes()).to_bytes();
        let ml_dsa_65 = self.ml_dsa_65.sign(text.as_bytes()).encode();
        pacer_update::close(text, [&ed25519[..]], [&ml_dsa_65[..]])
    }
}

/// RFC 9881 allows a key file with the seed, with the key made from it, or with both,
/// which is what OpenSSL writes. The ml-dsa crate reads only the first.
fn ml_dsa_65_seed(pem: &str) -> Option<Seed> {
    let (_, document) = SecretDocument::from_pem(pem).ok()?;
    let info = PrivateKeyInfoRef::from_der(document.as_bytes()).ok()?;
    if info.algorithm.oid != ML_DSA_65 {
        return None;
    }
    let key = info.private_key.as_bytes();
    if let Ok(seed) = ml_dsa::SigningKey::<MlDsa65>::try_from(info) {
        return Some(*seed.as_seed());
    }
    let seed = SliceReader::new(key)
        .ok()?
        .sequence(|both| {
            let seed = <&OctetStringRef>::decode(both)?;
            let _expanded = <&OctetStringRef>::decode(both)?;
            Ok::<_, pkcs8::der::Error>(seed)
        })
        .ok()?;
    seed.as_bytes().try_into().ok()
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::pkcs8::EncodePrivateKey as _;
    use pacer_update::{TrustedKeys, open};
    use pkcs8::LineEnding;
    use pkcs8::spki::AlgorithmIdentifierRef;

    use super::*;

    fn pem(inside: &[u8]) -> String {
        let algorithm = AlgorithmIdentifierRef {
            oid: ML_DSA_65,
            parameters: None,
        };
        let key = OctetStringRef::new(inside).unwrap();
        let document = SecretDocument::encode_msg(&PrivateKeyInfoRef::new(algorithm, key));
        let pem = document.unwrap().to_pem("PRIVATE KEY", LineEnding::LF);
        pem.unwrap().to_string()
    }

    #[test]
    fn every_form_of_key_that_has_a_seed_signs() {
        let seed = [7; 32];
        let ed25519 = ed25519_dalek::SigningKey::from_bytes(&[8; 32]);
        let ed25519_pem = ed25519.to_pkcs8_pem(LineEnding::LF).unwrap();
        let trusted = TrustedKeys {
            ed25519: vec![ed25519.verifying_key().to_bytes()],
            ml_dsa_65: vec![
                ml_dsa::SigningKey::<MlDsa65>::from_seed(&seed.into())
                    .expanded_key()
                    .verifying_key()
                    .encode()
                    .into(),
            ],
        };
        // [0] seed; and what OpenSSL writes: SEQUENCE { seed, the 4032 bytes made from it }.
        let alone = [&[0x80, 32][..], &seed].concat();
        let both = [
            &[0x30, 0x82, 0x0f, 0xe6, 0x04, 32][..],
            &seed,
            &[0x04, 0x82, 0x0f, 0xc0],
            &[0; 4032],
        ]
        .concat();
        let expanded = [&[0x04, 0x82, 0x0f, 0xc0][..], &[0; 4032]].concat();

        let read = |ml_dsa_65: String| {
            PrivateKeys::read(|name| match name {
                ED25519_VARIABLE => Some(ed25519_pem.to_string()),
                _ => Some(ml_dsa_65.clone()),
            })
        };
        for inside in [&alone, &both] {
            for text in [pem(inside), pem(inside).trim().replace('\n', "\r\n")] {
                let file = read(text).unwrap().close("text");
                assert!(open(file.as_bytes(), &trusted).is_some());
            }
        }
        for wrong in [pem(&expanded), pem(&[]), String::new(), "rubbish".into()] {
            let said = read(wrong).err().unwrap();
            assert!(said.starts_with(ML_DSA_65_VARIABLE), "{said}");
        }
        let said = PrivateKeys::read(|_| None).err().unwrap();
        assert_eq!(said, "CORE_UPDATE_ED25519_KEY is not set");
    }
}
