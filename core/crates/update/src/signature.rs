//! The two signatures over a feed. Both must pass: Ed25519, which has been looked
//! at for longer, and ML-DSA-65, which a quantum computer does not break. Whoever
//! breaks one of them, or finds a mistake in one of the libraries, has nothing.

use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use ed25519_dalek::Signature as Ed25519Signature;
use ml_dsa::{MlDsa65, Signature as MlDsaSignature};

const FIRST_LINE: &str = "pacer-feed 1";
const ED25519: &str = "ed25519";
const ML_DSA_65: &str = "ml-dsa-65";

/// Both algorithms with an old and a new key are four lines. Each costs a check, so
/// a file with thousands of them is not worked through.
const MOST_LINES: usize = 16;

pub type Ed25519Key = [u8; 32];
pub type MlDsa65Key = [u8; 1952];

/// The public keys a program believes: one of each kind, or two while a key is
/// being replaced (`core/docs/update-feed.md`).
pub struct TrustedKeys {
    pub ed25519: Vec<Ed25519Key>,
    pub ml_dsa_65: Vec<MlDsa65Key>,
}

impl TrustedKeys {
    /// Pacer's own. The private halves are with the owner and in the release
    /// workflow, nowhere else.
    pub fn pacer() -> Self {
        Self {
            ed25519: vec![*include_bytes!("../trusted/ed25519.pub")],
            ml_dsa_65: vec![*include_bytes!("../trusted/ml-dsa-65.pub")],
        }
    }

    fn ed25519_passes(&self, text: &[u8], signature: &[u8]) -> bool {
        let Ok(signature) = Ed25519Signature::from_slice(signature) else {
            return false;
        };
        self.ed25519.iter().any(|key| {
            ed25519_dalek::VerifyingKey::from_bytes(key)
                .is_ok_and(|key| key.verify_strict(text, &signature).is_ok())
        })
    }

    fn ml_dsa_65_passes(&self, text: &[u8], signature: &[u8]) -> bool {
        let Ok(signature) = MlDsaSignature::<MlDsa65>::try_from(signature) else {
            return false;
        };
        self.ml_dsa_65.iter().any(|key| {
            ml_dsa::VerifyingKey::<MlDsa65>::decode(&(*key).into()).verify_with_context(
                text,
                &[],
                &signature,
            )
        })
    }
}

/// What was signed, if it was signed by both of our keys. Nothing may look inside
/// the file before this has said yes.
pub fn open<'a>(file: &'a [u8], keys: &TrustedKeys) -> Option<&'a [u8]> {
    let end = file.windows(2).position(|two| two == b"\n\n")?;
    let head = std::str::from_utf8(&file[..end]).ok()?;
    let text = &file[end + 2..];
    let mut lines = head.lines();
    if lines.next() != Some(FIRST_LINE) {
        return None;
    }
    let (mut ed25519, mut ml_dsa_65) = (false, false);
    for line in lines.take(MOST_LINES) {
        let (kind, signature) = line.split_once(' ')?;
        let signature = BASE64.decode(signature).ok()?;
        match kind {
            ED25519 => ed25519 |= keys.ed25519_passes(text, &signature),
            ML_DSA_65 => ml_dsa_65 |= keys.ml_dsa_65_passes(text, &signature),
            // One that comes after these two. Programs that know it ask for it.
            _ => {}
        }
    }
    (ed25519 && ml_dsa_65).then_some(text)
}

/// The file that [`open`] opens. Nothing may be changed in `text` afterwards, not
/// even a space.
pub fn close<'a>(
    text: &str,
    ed25519: impl IntoIterator<Item = &'a [u8]>,
    ml_dsa_65: impl IntoIterator<Item = &'a [u8]>,
) -> String {
    let mut file = format!("{FIRST_LINE}\n");
    let ed25519 = ed25519.into_iter().map(|signature| (ED25519, signature));
    let ml_dsa_65 = ml_dsa_65
        .into_iter()
        .map(|signature| (ML_DSA_65, signature));
    for (kind, signature) in ed25519.chain(ml_dsa_65) {
        // Writing into a String cannot fail.
        let _ = writeln!(file, "{kind} {}", BASE64.encode(signature));
    }
    file + "\n" + text
}

#[cfg(test)]
mod openssl;

#[cfg(test)]
pub(crate) mod tests;
