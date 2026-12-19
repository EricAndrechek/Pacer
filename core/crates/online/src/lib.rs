//! The one way Pacer reaches a server. Whoever needs something from one asks here, so there
//! is one TLS stack, one set of time limits and one place to look at.
//!
//! What a server learns is the address, the name that the caller gives itself and the
//! headers it adds. Nothing is added here.

#[cfg(any(test, feature = "testing"))]
pub mod testing;

use std::io::{ErrorKind, Read};
use std::sync::Arc;
use std::time::Duration;

use pacer_ports::{Letter, NetworkError, Post, Question, Reply, Web};
use ureq::tls::{Certificate, RootCerts, TlsConfig};

const CONNECTING: Duration = Duration::from_secs(20);
/// Between two parts of an answer.
const SILENCE: Duration = Duration::from_secs(30);

/// A question with a token follows none: the answer is this server's or nobody's.
const REDIRECTS: u32 = 5;

/// Makes each connection anew. Hours can lie between two questions, and until then neither
/// a connection nor a list of certificates is kept, so that one which was added or taken
/// back since is known.
pub struct Https {
    /// What it calls itself.
    name: String,
    /// `None`: those that this computer trusts.
    trusted: Option<RootCerts>,
    connecting: Duration,
    silence: Duration,
}

/// The beginning of an answer, and the rest to be read.
pub struct Opened {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    body: ureq::BodyReader<'static>,
}

impl Https {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            trusted: None,
            connecting: CONNECTING,
            silence: SILENCE,
        }
    }

    /// A proxy is taken from the usual environment variables.
    fn agent(&self, redirects: u32, patience: Duration) -> ureq::Agent {
        ureq::Agent::config_builder()
            .tls_config(TlsConfig::builder().root_certs(self.roots()).build())
            // Where a server sends us on to, too.
            .https_only(true)
            .max_redirects(redirects)
            .max_idle_connections(0)
            .http_status_as_error(false)
            .user_agent(self.name.clone())
            .timeout_connect(Some(self.connecting))
            .timeout_per_read(Some(self.silence))
            .timeout_global(Some(patience))
            .build()
            .new_agent()
    }

    pub fn open(&self, question: &Question<'_>) -> Result<Opened, NetworkError> {
        let redirects = match question.token {
            Some(_) => 0,
            None => REDIRECTS,
        };
        let agent = self.agent(redirects, question.patience);
        let mut request = agent.get(question.url);
        for (name, value) in question.headers {
            request = request.header(*name, *value);
        }
        if let Some(token) = question.token {
            let mut value = ureq::http::HeaderValue::try_from(format!("Bearer {}", token.expose()))
                .map_err(|_| NetworkError::Unreachable)?;
            // Then not even a `Debug` of the request shows it.
            value.set_sensitive(true);
            request = request.header("authorization", value);
        }
        let answer = request.call().map_err(reason)?;
        Ok(Opened {
            status: answer.status().as_u16(),
            headers: headers(&answer),
            body: answer.into_body().into_reader(),
        })
    }

    fn roots(&self) -> RootCerts {
        if let Some(trusted) = &self.trusted {
            return trusted.clone();
        }
        let own: Vec<_> = rustls_native_certs::load_native_certs()
            .certs
            .iter()
            .map(|certificate| Certificate::from_der(certificate).to_owned())
            .collect();
        // A slim container has no certificates; then Mozilla's list, built in.
        if own.is_empty() {
            RootCerts::WebPki
        } else {
            RootCerts::Specific(Arc::new(own))
        }
    }
}

fn headers<T>(answer: &ureq::http::Response<T>) -> Vec<(String, String)> {
    let headers = answer.headers().iter();
    let headers = headers.filter_map(|(name, value)| {
        let value = value.to_str().ok()?;
        Some((name.as_str().to_owned(), value.to_owned()))
    });
    headers.collect()
}

impl Opened {
    /// The next bytes, and 0 at the end.
    pub fn read(&mut self, buffer: &mut [u8]) -> Result<usize, NetworkError> {
        let read = self.body.read(buffer);
        read.map_err(|error| reason(ureq::Error::from(error)))
    }

    /// All of it, if it is shorter than `longest`.
    pub fn whole(mut self, longest: u64) -> Result<Vec<u8>, NetworkError> {
        let mut body = Vec::new();
        match (&mut self.body).take(longest).read_to_end(&mut body) {
            Ok(_) if body.len() as u64 == longest => Err(NetworkError::WrongSize),
            Ok(_) => Ok(body),
            Err(error) => Err(reason(ureq::Error::from(error))),
        }
    }
}

impl Web for Https {
    fn ask(&self, question: &Question<'_>) -> Result<Reply, NetworkError> {
        let mut opened = self.open(question)?;
        Ok(Reply {
            status: opened.status,
            headers: std::mem::take(&mut opened.headers),
            body: opened.whole(question.longest)?,
        })
    }
}

impl Post for Https {
    /// What the server writes back is not read: its status says it all.
    fn post(&self, letter: &Letter<'_>) -> Result<Reply, NetworkError> {
        let mut request = self.agent(0, letter.patience).post(letter.url);
        for (name, value) in letter.headers {
            request = request.header(*name, *value);
        }
        let answer = request.send(letter.body).map_err(reason)?;
        Ok(Reply {
            status: answer.status().as_u16(),
            headers: headers(&answer),
            body: vec![],
        })
    }
}

/// Never the library's own words: they can have the address or a header in them.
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
mod tests;
