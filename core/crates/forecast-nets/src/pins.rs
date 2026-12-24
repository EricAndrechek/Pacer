//! The weights a network runs on, pinned: the files 0.9 measured, by SHA-256 and size, and
//! where they come from (`ArenaWeightStore.swift` in 0.9). A file that does not match its pin
//! is not the network that was measured, whatever it is called.
//!
//! None of them is in this repository. They are downloaded from Hugging Face at the pinned
//! revision: `https://huggingface.co/<repo>/resolve/<revision>/<file>`.
//!
//! # The weights' licence
//!
//! Mistral AI publishes the Timestral weights under a **Modified MIT licence** (model card:
//! `license: other`; the `LICENSE` pinned below, the same at every revision 0.9 pinned). It
//! grants use, copying, modification and distribution, on two conditions that matter here:
//!
//! - its copyright and permission notice go with every copy, so a build that ships weights
//!   ships `LICENSE` beside them;
//! - **it grants nothing to a company whose global consolidated monthly revenue (or that of
//!   the user's employer) exceeded $20 million, or its equivalent, in the month before**;
//!   that holds for work derived from the weights too. Such a company needs a commercial
//!   licence from Mistral AI.
//!
//! The model card adds that the weights may not be used in a way that infringes anybody's
//! rights. The code they run on (`github.com/mistralai/timestral`) is Apache-2.0.

/// A pinned file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct File {
    pub name: &'static str,
    /// SHA-256, lowercase hex.
    pub sha256: &'static str,
    pub bytes: u64,
}

/// A network's weights at one revision of one repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Weights {
    /// The Hugging Face repository, `org/name`.
    pub repo: &'static str,
    /// The commit its files are taken at.
    pub revision: &'static str,
    pub config: File,
    pub model: File,
    pub licence: File,
}

impl Weights {
    /// Where one of its files is downloaded from.
    #[must_use]
    pub fn url(&self, file: &File) -> String {
        format!(
            "https://huggingface.co/{}/resolve/{}/{}",
            self.repo, self.revision, file.name
        )
    }

    /// Its three files.
    #[must_use]
    pub fn files(&self) -> [File; 3] {
        [self.config, self.model, self.licence]
    }
}

/// Mistral AI's weights licence (Modified MIT), the same file at every pinned revision.
pub const LICENCE: File = File {
    name: "LICENSE",
    sha256: "648194727930df730890e9f9affdbcc5c930d406d6829559b25ca3d5a973fc8c",
    bytes: 1695,
};

/// Timestral 5M, `fm-timestral-5m-meter`'s network: 5,208,960 numbers.
pub const TIMESTRAL_5M: Weights = Weights {
    repo: "mistralai/Timestral-5M",
    revision: "bdd20cfc15a3fea0e4cb5ccef37f8d3ca7aa335f",
    config: File {
        name: "config.json",
        sha256: "b5f27f61513f8fd1a3aa996f3720d3679cb40bce5bcb08eb3dc320ce726e7c2f",
        bytes: 904,
    },
    model: File {
        name: "model.safetensors",
        sha256: "7ace108c4987e7f2a99a75a445240019d1d31c2117139d1bd05ffdfd25aca738",
        bytes: 20_843_960,
    },
    licence: LICENCE,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_names_its_download() {
        assert_eq!(
            TIMESTRAL_5M.url(&TIMESTRAL_5M.model),
            "https://huggingface.co/mistralai/Timestral-5M/resolve/bdd20cfc15a3fea0e4cb5ccef37f8d3ca7aa335f/model.safetensors"
        );
        for file in TIMESTRAL_5M.files() {
            assert_eq!(file.sha256.len(), 64);
            assert!(
                file.sha256
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            );
        }
    }
}
