//! The two downloads: the feed and a build. What arrives is checked by its
//! signature or its hash; HTTPS is here so that nobody on the way learns or
//! withholds more than they must.

use std::fs::File;
use std::io::{ErrorKind, Read, Write as _};
use std::sync::Arc;
use std::time::Duration;

use sha2::Digest as _;
use ureq::tls::{Certificate, RootCerts, TlsConfig};

use crate::{NetworkError, Sha256, UpdateError, Version};

/// Two signatures and a page of text are 7 KB.
const FEED_LIMIT: u64 = 256 * 1024;

/// How long to wait for a server. A slow line gets its build in the quarter of an
/// hour; a server that sends a byte now and then does not keep us longer than that.
struct Patience {
    connect: Duration,
    silence: Duration,
    feed: Duration,
    build: Duration,
}

const PATIENCE: Patience = Patience {
    connect: Duration::from_secs(20),
    silence: Duration::from_secs(30),
    feed: Duration::from_secs(60),
    build: Duration::from_secs(15 * 60),
};

pub struct Network {
    agent: ureq::Agent,
    patience: Patience,
}

impl Network {
    /// A proxy is taken from the usual environment variables. All that a server learns
    /// is that a Pacer of this version asks.
    pub fn new(running: Version) -> Self {
        let own: Vec<_> = rustls_native_certs::load_native_certs()
            .certs
            .iter()
            .map(|certificate| Certificate::from_der(certificate).to_owned())
            .collect();
        // A slim container has no certificates; then Mozilla's list, built in.
        let roots = if own.is_empty() {
            RootCerts::WebPki
        } else {
            RootCerts::Specific(Arc::new(own))
        };
        Self::with(running, roots, PATIENCE)
    }

    fn with(running: Version, roots: RootCerts, patience: Patience) -> Self {
        let agent = ureq::Agent::config_builder()
            .tls_config(TlsConfig::builder().root_certs(roots).build())
            // Where a server sends us on to, too.
            .https_only(true)
            .max_redirects(5)
            // A server may hang up on a connection that it was done with at the very moment
            // we ask for the next thing on it. There are two things to ask for.
            .max_idle_connections(0)
            .user_agent(format!("Pacer/{running}"))
            .timeout_connect(Some(patience.connect))
            .timeout_per_read(Some(patience.silence))
            .build()
            .new_agent();
        Self { agent, patience }
    }

    pub(crate) fn feed(&self, url: &str) -> Result<Vec<u8>, UpdateError> {
        let failed = |why| UpdateError::Network {
            what: "the update feed",
            why,
        };
        let mut body = self.get(url, self.patience.feed).map_err(failed)?;
        let mut feed = Vec::new();
        match body.by_ref().take(FEED_LIMIT).read_to_end(&mut feed) {
            Ok(_) if feed.len() as u64 == FEED_LIMIT => Err(failed(NetworkError::WrongSize)),
            Ok(_) => Ok(feed),
            Err(error) => Err(failed(reason(ureq::Error::from(error)))),
        }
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
            let read = body
                .read(&mut buffer)
                .map_err(|error| failed(reason(ureq::Error::from(error))))?;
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

    fn get(&self, url: &str, time: Duration) -> Result<impl Read + use<>, NetworkError> {
        let answer = self
            .agent
            .get(url)
            .config()
            .timeout_global(Some(time))
            .build()
            .call()
            .map_err(reason)?;
        Ok(answer.into_body().into_reader())
    }
}

fn reason(error: ureq::Error) -> NetworkError {
    match error {
        ureq::Error::StatusCode(status) => NetworkError::Status(status),
        ureq::Error::Timeout(_) => NetworkError::TooSlow,
        ureq::Error::RequireHttpsOnly(_) | ureq::Error::Tls(_) | ureq::Error::Rustls(_) => {
            NetworkError::NotSecure
        }
        // How a certificate that is refused arrives.
        ureq::Error::Io(error) if error.kind() == ErrorKind::InvalidData => NetworkError::NotSecure,
        ureq::Error::Io(error) if error.kind() == ErrorKind::TimedOut => NetworkError::TooSlow,
        ureq::Error::Io(error) if error.kind() == ErrorKind::UnexpectedEof => {
            NetworkError::WrongSize
        }
        _ => NetworkError::Unreachable,
    }
}

#[cfg(test)]
pub(crate) mod tests;
