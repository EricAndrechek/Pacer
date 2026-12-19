//! The two downloads: the feed and a build. What arrives is checked by its
//! signature or its hash; HTTPS is here so that nobody on the way learns or
//! withholds more than they must.

use std::fs::File;
use std::io::Write as _;
use std::time::Duration;

use pacer_online::{Https, Opened};
use pacer_ports::{NetworkError, Question};
use sha2::Digest as _;

use crate::{Sha256, UpdateError, Version};

/// Two signatures and a page of text are 7 KB.
const FEED_LIMIT: u64 = 256 * 1024;

/// How long each may take. A slow line gets its build in the quarter of an hour.
struct Patience {
    feed: Duration,
    build: Duration,
}

const PATIENCE: Patience = Patience {
    feed: Duration::from_secs(60),
    build: Duration::from_secs(15 * 60),
};

pub struct Network {
    https: Https,
    patience: Patience,
}

impl Network {
    /// All that a server learns is that a Pacer of this version asks.
    pub fn new(running: Version) -> Self {
        Self {
            https: Https::new(format!("Pacer/{running}")),
            patience: PATIENCE,
        }
    }

    pub(crate) fn feed(&self, url: &str) -> Result<Vec<u8>, UpdateError> {
        let body = self.get(url, self.patience.feed);
        let body = body.and_then(|opened| opened.whole(FEED_LIMIT));
        body.map_err(|why| UpdateError::Network {
            what: "the update feed",
            why,
        })
    }

    /// Writes it into `out` and says what it was. `size` is the signed one: whatever a
    /// server says or sends, no more than that reaches the disk.
    pub(crate) fn build(
        &self,
        url: &str,
        size: u64,
        out: &mut File,
    ) -> Result<Sha256, UpdateError> {
        let failed = |why| UpdateError::Network {
            what: "the new version",
            why,
        };
        let mut body = self.get(url, self.patience.build).map_err(failed)?;
        let mut hash = sha2::Sha256::new();
        let mut left = size;
        let mut buffer = vec![0; 64 * 1024];
        loop {
            let read = body.read(&mut buffer).map_err(failed)?;
            if read == 0 {
                break;
            }
            left = left
                .checked_sub(read as u64)
                .ok_or(failed(NetworkError::WrongSize))?;
            hash.update(&buffer[..read]);
            out.write_all(&buffer[..read])
                .map_err(UpdateError::disk("writing the new version"))?;
        }
        if left > 0 {
            return Err(failed(NetworkError::WrongSize));
        }
        Ok(Sha256(hash.finalize().into()))
    }

    fn get(&self, url: &str, patience: Duration) -> Result<Opened, NetworkError> {
        let opened = self.https.open(&Question {
            url,
            token: None,
            headers: &[],
            longest: u64::MAX, // whoever reads it sees to that
            patience,
        })?;
        match opened.status {
            200..300 => Ok(opened),
            status => Err(NetworkError::Status(status)),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
