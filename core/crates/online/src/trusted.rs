//! The certificates that this computer trusts, kept from one question to the next.
//!
//! To read them is most of what a question costs: a Mac says of each of its hundred and fifty
//! what somebody decided about it, and reads a file of all those decisions anew for every one.
//! That was a tenth of a second of work, and a daemon that asks for the limits of several logins
//! asks every minute or two.

use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ureq::tls::{Certificate, RootCerts};

/// Somebody may stop trusting one while Pacer runs: so long at the most it is still trusted,
/// while the computer is awake. One that is added is known with the first question that needs
/// it ([`Trusted::again`]).
const KEPT: Duration = Duration::from_secs(10 * 60);

pub(crate) struct Trusted {
    read: Box<dyn Fn() -> RootCerts + Send + Sync>,
    kept_for: Duration,
    last: Mutex<Option<(Instant, RootCerts)>>,
}

/// Of the whole program, whoever asks and under whatever name.
static HERE: LazyLock<Arc<Trusted>> = LazyLock::new(|| Arc::new(Trusted::by(read_here)));

impl Trusted {
    pub fn here() -> Arc<Self> {
        Arc::clone(&HERE)
    }

    pub fn by(read: impl Fn() -> RootCerts + Send + Sync + 'static) -> Self {
        Self {
            read: Box::new(read),
            kept_for: KEPT,
            last: Mutex::new(None),
        }
    }

    fn last(&self) -> MutexGuard<'_, Option<(Instant, RootCerts)>> {
        self.last.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// And whether they were read before this question.
    #[allow(clippy::disallowed_methods)] // how long ago, whatever a clock on the wall says
    pub fn roots(&self) -> (RootCerts, bool) {
        // Who asks meanwhile waits: it would only read the same.
        let mut last = self.last();
        let kept = last.as_ref();
        if let Some((_, roots)) = kept.filter(|(at, _)| at.elapsed() < self.kept_for) {
            return (roots.clone(), true);
        }
        let roots = (self.read)();
        *last = Some((Instant::now(), roots.clone()));
        (roots, false)
    }

    /// Those that were kept did not do.
    pub fn forget(&self) {
        *self.last() = None;
    }

    /// As they are now.
    pub fn again(&self) -> RootCerts {
        self.forget();
        self.roots().0
    }
}

fn read_here() -> RootCerts {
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use pacer_ports::{Letter, NetworkError, Post, Question, Web};

    use super::*;
    use crate::Https;
    use crate::testing::{Reply, Server};

    /// A client of `server` whose list has its certificate from the `nth` read on, and how
    /// often it was read.
    fn client(server: &Server, nth: usize, kept_for: Duration) -> (Https, Arc<AtomicUsize>) {
        let (reads, count) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (roots, counted) = (server.trusted(), Arc::clone(&count));
        let read = move || {
            counted.fetch_add(1, Ordering::Relaxed);
            match reads.fetch_add(1, Ordering::Relaxed) + 1 >= nth {
                true => roots.roots().0,
                false => RootCerts::WebPki,
            }
        };
        let trusted = Trusted {
            kept_for,
            ..Trusted::by(read)
        };
        let client = Https {
            trusted: Arc::new(trusted),
            ..server.client("Pacer/1")
        };
        (client, count)
    }

    fn ask(client: &Https, server: &Server) -> Result<u16, NetworkError> {
        let question = Question {
            url: &server.url,
            token: None,
            headers: &[],
            longest: 1000,
            patience: Duration::from_secs(5),
        };
        client.ask(&question).map(|reply| reply.status)
    }

    fn bring(client: &Https, server: &Server) -> Result<u16, NetworkError> {
        let letter = Letter {
            url: &server.url,
            headers: &[],
            body: b"{}",
            patience: Duration::from_secs(5),
        };
        client.post(&letter).map(|reply| reply.status)
    }

    #[test]
    fn the_list_is_read_once_for_many_questions() {
        let server = Server::new(|_| Reply::Sends(vec![]));
        let (client, reads) = client(&server, 1, KEPT);
        for _ in 0..3 {
            assert_eq!(ask(&client, &server), Ok(200));
            assert_eq!(bring(&client, &server), Ok(200));
        }
        assert_eq!(reads.load(Ordering::Relaxed), 1);
    }

    /// So one that was taken back is not trusted for long.
    #[test]
    fn the_list_is_read_again_after_a_while() {
        let server = Server::new(|_| Reply::Sends(vec![]));
        let (client, reads) = client(&server, 1, Duration::ZERO);
        for _ in 0..3 {
            assert_eq!(ask(&client, &server), Ok(200));
        }
        assert_eq!(reads.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn a_certificate_that_was_added_is_known_at_once() {
        let server = Server::new(|_| Reply::Sends(vec![]));
        let (client, reads) = client(&server, 2, KEPT);
        client.trusted.roots();
        assert_eq!(ask(&client, &server), Ok(200));
        assert_eq!(reads.load(Ordering::Relaxed), 2);
        // Asked once: the first time it was told nothing.
        assert_eq!(server.requests.lock().unwrap().len(), 1);
    }

    /// What is brought is not brought again by itself: whoever brings it does that.
    #[test]
    fn what_was_not_brought_is_brought_the_next_time() {
        let server = Server::new(|_| Reply::Sends(vec![]));
        let (client, _) = client(&server, 2, KEPT);
        assert_eq!(bring(&client, &server), Err(NetworkError::NotSecure));
        assert_eq!(server.last(), None);
        assert_eq!(bring(&client, &server), Ok(200));
    }

    #[test]
    fn a_list_that_was_just_read_is_not_read_again() {
        let server = Server::new(|_| Reply::Sends(vec![]));
        let (client, reads) = client(&server, usize::MAX, KEPT);
        assert_eq!(ask(&client, &server), Err(NetworkError::NotSecure));
        assert_eq!(reads.load(Ordering::Relaxed), 1);
        assert_eq!(server.last(), None);
    }
}
