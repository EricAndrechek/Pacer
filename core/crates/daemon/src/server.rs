//! Answers whoever comes through a [`Door`].

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use pacer_api::{AccountChange, KEEPALIVE, Moment, frame, public_id};

use crate::door::Door;
use crate::http::{self, Line};
use crate::hub::Hub;
use crate::routes::{FROM_THE_STORE, Reply};

const STREAM: &str = "/v1/stream";

/// For both ends to notice that the other is gone.
const KEEPALIVE_EVERY: Duration = Duration::from_secs(20);

/// More connections than this at once are somebody's mistake.
const MOST: usize = 64;

/// Every path there is, for whoever asks at `/`.
pub fn endpoints() -> Vec<&'static str> {
    let mut all = vec!["/healthz"];
    all.extend(FROM_THE_STORE);
    all.push(STREAM);
    all
}

pub struct Server {
    hub: Arc<Hub>,
    /// Connections there are now.
    open: Arc<AtomicUsize>,
}

impl Server {
    pub fn new(hub: &Arc<Hub>) -> Self {
        Self {
            hub: Arc::clone(hub),
            open: Arc::default(),
        }
    }

    /// Answers at `door`, on a thread of its own, for as long as the process runs.
    pub fn answer_at(&self, door: Door) -> io::Result<()> {
        let (hub, open) = (Arc::clone(&self.hub), Arc::clone(&self.open));
        let thread = thread::Builder::new().name("door".to_owned());
        thread.spawn(move || {
            let door = Arc::new(door);
            while !hub.bell.is_stopping() {
                match door.next() {
                    Ok(line) => let_in(line, &door, &hub, &open),
                    // As when too many files are open. It would fail again at once.
                    Err(_) => hub.bell.pause(Duration::from_millis(200)),
                }
            }
        })?;
        Ok(())
    }
}

/// Counts a connection until it is over.
struct Guest(Arc<AtomicUsize>);

impl Drop for Guest {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn let_in(mut line: Box<dyn Line>, door: &Arc<Door>, hub: &Arc<Hub>, open: &Arc<AtomicUsize>) {
    let before = open.fetch_add(1, Ordering::Relaxed);
    let guest = Guest(Arc::clone(open));
    if before >= MOST {
        // Small enough for the system to take it at once, whoever does not read it.
        let _ = http::write(line.as_mut(), &Reply::not_yet());
        return;
    }
    let (door, hub) = (Arc::clone(door), Arc::clone(hub));
    let thread = thread::Builder::new().name("guest".to_owned());
    // Without a thread the connection is closed, which says as much.
    let _ = thread.spawn(move || {
        let _guest = guest;
        // Whoever went away meanwhile needs no answer, and nobody else is concerned.
        let _ = serve(line.as_mut(), &door, &hub);
    });
}

fn serve(line: &mut dyn Line, door: &Door, hub: &Hub) -> io::Result<()> {
    let request = match http::read(line, hub.clock()) {
        Ok(request) => request,
        Err(refused) => {
            return refused
                .reply()
                .map_or(Ok(()), |reply| http::write(line, &reply));
        }
    };
    let path = request.target.split('?').next().unwrap_or_default();
    let reply = if request.method != "GET" {
        Reply {
            headers: &[("Allow", "GET")],
            ..Reply::text(405, "Method Not Allowed\n")
        }
    } else if let Some(refused) = door.refuse(&request) {
        refused
    } else if path == "/healthz" {
        Reply::text(200, "ok\n")
    } else if path == "/" {
        Reply::json(&hub.about())
    } else if let Some(refused) = door.unauthorized(&request) {
        refused
    } else if path == STREAM {
        return stream(line, hub);
    } else if FROM_THE_STORE.contains(&path) {
        hub.reply(&request.target)
    } else {
        Reply::text(404, "Not Found\n")
    };
    http::write(line, &reply)
}

/// Says how things are, and again whenever there is news.
fn stream(line: &mut dyn Line, hub: &Hub) -> io::Result<()> {
    line.patience(http::PATIENCE)?;
    line.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\
          Connection: keep-alive\r\n\r\n",
    )?;
    let mut account = None;
    let mut is_first = true;
    loop {
        // Before looking: what comes while it looks is told next.
        let news = hub.news();
        match hub.now() {
            Ok(now) => {
                let current = now.account.as_ref().map(|current| &current.account);
                if let Some(current) = now.account.as_ref()
                    && !is_first
                    && account.as_ref() != Some(&current.account)
                {
                    let change = AccountChange {
                        active_account_id: public_id(&current.account).to_owned(),
                        since: current.since.map_or(now.snapshot.generated_at, Moment),
                    };
                    line.write_all(frame("account", &change).as_bytes())?;
                }
                account = current.cloned();
                is_first = false;
                line.write_all(frame("snapshot", &now.snapshot).as_bytes())?;
            }
            Err(error) => hub.say(&format!("The stream missed something: {error}.")),
        }
        while hub.news() == news {
            hub.wait_for_news(news, KEEPALIVE_EVERY);
            if hub.bell.is_stopping() {
                return Ok(());
            }
            if hub.news() == news {
                line.write_all(KEEPALIVE.as_bytes())?;
            }
        }
    }
}
