//! Answers whoever comes through a [`Door`].

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use pacer_api::{
    AccountChange, Changed, FRESH, KEEPALIVE, Moment, SETTING, frame, public_id, short_frame,
};
use pacer_ports::Revision;

use crate::door::Door;
use crate::hall::Hall;
use crate::http::{self, Line};
use crate::hub::{Hub, Times};
use crate::long;
use crate::routes::{FROM_THE_STORE, Reply, is_private, pairs};
use crate::settings::{self, METHODS};

const STREAM: &str = "/v1/stream";
const CHANGES: &str = "/v1/changes";

const ONLY_PRIVATE: &str = "What people set up is told at the socket pacer.sock, or at a port that \
    asks for a token (pacer daemon --token-file)\n";

/// For both ends to notice that the other is gone.
const KEEPALIVE_EVERY: Duration = Duration::from_secs(20);

/// More connections than this at once at one door are somebody's mistake. Each door has its
/// own places: a program that fills those of the port, which every program on this computer
/// can reach, takes none from the owner's socket.
const MOST: usize = 64;

/// The name of a thread that looks after one connection.
pub const GUEST: &str = "guest";

/// Every path there is, for whoever asks at `/`.
pub fn endpoints() -> Vec<&'static str> {
    let mut all = vec!["/healthz"];
    all.extend(FROM_THE_STORE);
    all.extend(long::PATHS);
    all.extend([STREAM, CHANGES]);
    all
}

pub struct Server {
    hub: Arc<Hub>,
}

impl Server {
    pub fn new(hub: &Arc<Hub>) -> Self {
        Self {
            hub: Arc::clone(hub),
        }
    }

    /// Answers at `door`, on a thread of its own, for as long as the process runs.
    pub fn answer_at(&self, door: Door) -> io::Result<()> {
        let hub = Arc::clone(&self.hub);
        // The connections there are now at this door.
        let open = Arc::new(AtomicUsize::new(0));
        let thread = thread::Builder::new().name("door".to_owned());
        let house = House {
            serve,
            most: MOST,
            open,
            full: |_| Reply::not_yet(),
            is_closing: AtomicBool::new(false),
        };
        thread.spawn(move || stand_at(door, &hub, &Arc::new(house)))?;
        Ok(())
    }
}

/// How those are received who come through a door.
pub struct House<S> {
    pub serve: S,
    /// So many at once, and what is said to one more when each of them may be there.
    pub most: usize,
    pub full: fn(&Hub) -> Reply,
    /// Those that are there now.
    pub open: Arc<AtomicUsize>,
    /// The next one finds the door closed.
    pub is_closing: AtomicBool,
}

/// Lets in whoever comes through `door`, each on a thread of its own, until it is closed.
/// Nothing here waits for anything but the next one: a full row of connections would make
/// whoever tries another wait.
pub fn stand_at<S>(door: Door, hub: &Arc<Hub>, house: &Arc<House<S>>)
where
    S: Fn(&mut dyn Line, &Door, &Hub) -> io::Result<()> + Send + Sync + 'static,
{
    let door = Arc::new(door);
    let hall = Arc::new(Hall::default());
    let is_over = || hub.bell.is_stopping() || house.is_closing.load(Ordering::Relaxed);
    while !is_over() {
        let (mut line, hush) = match door.next() {
            Ok(next) => next,
            // As when too many files are open. It would fail again at once.
            Err(_) => {
                hub.bell.pause(Duration::from_millis(200));
                continue;
            }
        };
        if is_over() {
            return;
        }
        // Who has to go needs a moment for that, so there can be one too many for as long.
        let share = Share::take(&house.open, 1, house.most)
            .or_else(|| Share::take(&house.open, 1, usize::MAX).filter(|_| hall.make_room()));
        let Some(share) = share else {
            // Small enough for the system to take it at once, whoever does not read it.
            let _ = http::write(line.as_mut(), &(house.full)(hub));
            continue;
        };
        let mut guest = hall.receive(line, hush);
        let (door, hub, house) = (Arc::clone(&door), Arc::clone(hub), Arc::clone(house));
        let thread = thread::Builder::new().name(GUEST.to_owned());
        // Without a thread the connection is closed, which says as much.
        let _ = thread.spawn(move || {
            let _share = share;
            // Whoever went away meanwhile needs no answer, and nobody else is concerned.
            let _ = (house.serve)(&mut guest, &door, &hub);
        });
    }
}

/// Some of what there is only so much of, until it is dropped.
pub struct Share {
    of: Arc<AtomicUsize>,
    size: usize,
}

impl Share {
    /// `None` when more than `most` would be taken with it.
    pub fn take(of: &Arc<AtomicUsize>, size: usize, most: usize) -> Option<Self> {
        let before = of.fetch_add(size, Ordering::Relaxed);
        let share = Self {
            of: Arc::clone(of),
            size,
        };
        (before + size <= most).then_some(share)
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        self.of.fetch_sub(self.size, Ordering::Relaxed);
    }
}

fn serve(line: &mut dyn Line, door: &Door, hub: &Hub) -> io::Result<()> {
    let mut request = match http::read_within(line, hub.clock(), door.wait()) {
        Ok(request) => request,
        Err(refused) => {
            return refused
                .reply()
                .map_or(Ok(()), |reply| http::write(line, &reply));
        }
    };
    // Each gets an answer now, and so many at once are enough to work on.
    line.settle();
    let target = request.target.clone();
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let is_setting = path.starts_with(SETTING);
    let is_change = is_setting && matches!(request.method.as_str(), "PUT" | "DELETE");
    let reply = if request.method != "GET" && !is_change {
        Reply {
            headers: match is_setting {
                true => &[("Allow", METHODS)],
                false => &[("Allow", "GET")],
            },
            ..Reply::text(405, "Method Not Allowed\n")
        }
    } else if let Some(refused) = door.refuse(&request) {
        refused
    } else if path == "/healthz" {
        Reply::text(200, format!("ok {}\n", hub.about().version))
    } else if path == "/" {
        Reply::json(&match query == FRESH {
            true => hub.about_now(),
            false => hub.about(),
        })
    } else if let Some(refused) = door.unauthorized(&request) {
        refused
    } else if is_private(path) && !door.is_private() {
        Reply::text(403, ONLY_PRIVATE)
    } else if is_setting {
        settings::answer(line, hub, &mut request, path)
    } else if path == STREAM {
        return stream(line, hub);
    } else if path == CHANGES {
        return changes(line, hub, query);
    } else if long::PATHS.contains(&path) {
        return long::answer(line, hub, path, query);
    } else if FROM_THE_STORE.contains(&path) {
        hub.reply(&target)
    } else {
        Reply::text(404, "Not Found\n")
    };
    if reply.status >= 400 {
        http::hear_out(line, hub.clock(), &request);
    }
    http::write(line, &reply)
}

fn begin_stream(line: &mut dyn Line) -> io::Result<()> {
    line.patience(http::PATIENCE)?;
    line.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\
          Connection: keep-alive\r\n\r\n",
    )
}

/// Waits for as long as `is_old` says so of what there was to tell. `false` when there will
/// be no more, as the daemon ends.
fn wait_while(line: &mut dyn Line, hub: &Hub, is_old: impl Fn(Times) -> bool) -> io::Result<bool> {
    while is_old(hub.times()) {
        hub.wait_while(KEEPALIVE_EVERY, &is_old);
        if hub.bell.is_stopping() {
            return Ok(false);
        }
        if is_old(hub.times()) {
            line.write_all(KEEPALIVE.as_bytes())?;
        }
    }
    Ok(true)
}

/// Says what changed since the revision in `?since=`, at once, and then again whenever
/// something does.
fn changes(line: &mut dyn Line, hub: &Hub, query: &str) -> io::Result<()> {
    let mut since = None;
    for (name, value) in pairs(query) {
        match (name.as_str(), value.parse().map(Revision)) {
            ("since", _) if value.is_empty() => {}
            ("since", Ok(revision)) => since = Some(revision),
            _ => {
                let why = "It takes \"since\" and the number of a revision, or nothing\n";
                return http::write(line, &Reply::text(400, why));
            }
        }
    }
    begin_stream(line)?;
    let mut is_first = true;
    let (mut widgets, mut online) = (0, 0);
    loop {
        // Before looking, as in `stream`.
        let times = hub.times();
        let mut changes = hub.changes_since(since);
        // It is written after the store, and not of every revision. So whoever comes hears of
        // it once, whatever they knew before.
        if times.widgets != widgets {
            changes.topics.push(Changed::Widgets);
            widgets = times.widgets;
        }
        // Nothing of this is in the store either, so who comes back is told of it again.
        if times.online != online {
            if !changes.topics.contains(&Changed::Limits) {
                changes.topics.push(Changed::Limits);
            }
            online = times.online;
        }
        if is_first || !changes.topics.is_empty() {
            line.write_all(short_frame("changes", &changes).as_bytes())?;
        }
        is_first = false;
        since = Some(Revision(changes.revision));
        if !wait_while(line, hub, |now| now == times)? {
            return Ok(());
        }
    }
}

/// Says how things are, and again whenever there is news.
fn stream(line: &mut dyn Line, hub: &Hub) -> io::Result<()> {
    begin_stream(line)?;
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
        if !wait_while(line, hub, |now| now.news == news)? {
            return Ok(());
        }
    }
}
