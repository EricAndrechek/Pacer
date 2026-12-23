//! The two servers that stand in for those the real program tells of crashes and of its use.

use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;

use pacer_online::testing::{Reply, Server};
use serde_json::Value;

use super::{Home, PACER};

/// Those whom the program tells things, in whose place two servers write down every byte.
pub struct Makers {
    pub sentry: Server,
    pub posthog: Server,
}

impl Makers {
    pub fn new() -> Self {
        Self::who_say(|| Reply::Sends(b"{}".to_vec()))
    }

    pub fn who_say(answer: fn() -> Reply) -> Self {
        Self {
            sentry: Server::new(move |_| answer()),
            posthog: Server::new(move |_| answer()),
        }
    }

    /// `pacer` with these words, in a build that has an address.
    pub fn command(&self, home: &Home, words: &str) -> Command {
        self.command_of(home, Path::new(PACER), words)
    }

    /// The same with a copy of the program.
    pub fn command_of(&self, home: &Home, program: &Path, words: &str) -> Command {
        let trusted = home.path("certificates.pem");
        let both = [&self.sentry, &self.posthog].map(|it| it.certificate.as_str());
        fs::write(&trusted, both.concat()).unwrap();
        let address = self.sentry.url.strip_prefix("https://").unwrap();
        let mut command = home.command_of(program, words);
        command
            .env("SSL_CERT_FILE", trusted)
            .env("NO_PROXY", "localhost")
            .env(
                "PACER_TEST_SENTRY_DSN",
                format!("https://acmekey@{address}/7"),
            )
            .env("PACER_TEST_POSTHOG_TOKEN", "phc_acme")
            .env("PACER_TEST_POSTHOG_HOST", &self.posthog.url)
            .env("PACER_TEST_GLANCE_MS", "50");
        command
    }

    pub fn run(&self, home: &Home, words: &str) -> String {
        let output = self.command(home, words).output().unwrap();
        String::from_utf8(output.stdout).unwrap()
    }

    pub fn count(&self) -> usize {
        let count = |server: &Server| server.requests.lock().unwrap().len();
        count(&self.sentry) + count(&self.posthog)
    }

    /// What Sentry was told.
    pub fn events(&self) -> Vec<Value> {
        let bodies = self.sentry.bodies.lock().unwrap();
        let events = bodies.iter().map(|body| {
            let event = body.split(|byte| *byte == b'\n').nth(2).unwrap();
            serde_json::from_slice(event).unwrap()
        });
        events.collect()
    }

    pub fn crashes(&self) -> Vec<Value> {
        let mut events = self.events();
        events.retain(|event| event["level"] == "fatal");
        events
    }

    pub fn days(&self) -> Vec<Value> {
        let bodies = self.posthog.bodies.lock().unwrap();
        let days = bodies.iter().map(|body| serde_json::from_slice(body));
        days.map(Result::unwrap).collect()
    }

    /// Every byte that came.
    pub fn all(&self) -> String {
        let of = |server: &Server| {
            let heads = server.requests.lock().unwrap().concat();
            let bodies = server.bodies.lock().unwrap().concat();
            heads + &String::from_utf8(bodies).unwrap()
        };
        of(&self.sentry) + &of(&self.posthog)
    }
}

/// Ended by a signal at the latest when the test is done, never by a fault of its own.
pub struct Daemon(pub Child);

impl Daemon {
    pub fn start(mut command: Command) -> Self {
        let child = command.stderr(Stdio::piped()).spawn().unwrap();
        Self(child)
    }

    /// And waits until it answers.
    pub fn answering(command: Command) -> Self {
        let mut daemon = Self::start(command);
        let mut log = BufReader::new(daemon.0.stderr.take().unwrap());
        let mut line = String::new();
        while !super::untimed(&line).starts_with("Answering at ") {
            line.clear();
            assert_ne!(log.read_line(&mut line).unwrap(), 0);
        }
        // Or it could not write any more.
        thread::spawn(move || log.read_to_end(&mut vec![]));
        daemon
    }

    pub fn wait_for_its_end(&mut self) -> Option<i32> {
        self.0.wait().unwrap().code()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
