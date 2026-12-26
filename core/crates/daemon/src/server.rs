//! Answers whoever comes through a [`Door`].

use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::Duration;

use pacer_api::{
    AccountChange, CARRIED, Changed, FRESH, KEEPALIVE, LOOK, Moment, RUN, SETTING, STORE, TOKEN,
    TOKENS, frame, public_id, short_frame,
};
use pacer_ports::Revision;

use crate::door::{Door, Guest, Rules};
use crate::hall::Hall;
use crate::http::{self, Line};
use crate::hub::{Hub, Times};
use crate::long;
use crate::looks;
use crate::reports;
use crate::routes::{FROM_THE_STORE, Reply, is_private, pairs};
use crate::settings::{self, METHODS};
use crate::{counted, crew};
use crate::{token, tokens};

const STREAM: &str = "/v1/stream";
const CHANGES: &str = "/v1/changes";

const ONLY_PRIVATE: &str = "What people set up and what Pacer keeps is told at the socket \
    pacer.sock, or at a port that asks for a token (pacer config token)\n";

const ONLY_SOCKET: &str = "A look is for the commands of this computer, at the socket pacer.sock\n";
/// A command runs as the user of the daemon, with what it reads and writes: whoever may reach
/// a port is nobody it may run for.
const ONLY_SOCKET_RUNS: &str = "Commands are run for the owner of the socket pacer.sock alone\n";
const ONLY_OWNER: &str = "The token is set and taken away at the socket pacer.sock alone\n";
const ONLY_THE_APP: &str = "That is for the app on this computer, at the socket pacer.sock\n";

/// A login's token is somebody's credential, and the port can be reached by every program
/// and every web page on this computer.
const ONLY_OWNER_TOKENS: &str = "Tokens are added and taken away at the socket pacer.sock \
    alone\n";

/// For both ends to notice that the other is gone.
const KEEPALIVE_EVERY: Duration = Duration::from_secs(20);

/// More connections than this at once at one door are somebody's mistake. Each door has its
/// own places: a program that fills those of the port, which every program on this computer
/// can reach, takes none from the owner's socket.
const MOST: usize = 64;

/// What only takes a moment, when a door is closed.
const CLOSING: Duration = Duration::from_secs(1);

/// The name of a thread that answers ([`crew`]).
pub const GUEST: &str = "guest";

/// Every path there is, for whoever asks at `/`.
pub fn endpoints() -> Vec<&'static str> {
    let mut all = vec!["/healthz"];
    all.extend(FROM_THE_STORE);
    all.extend(long::PATHS);
    all.extend([STREAM, CHANGES, STORE, TOKEN, TOKENS, CARRIED, LOOK, RUN]);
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

    /// Answers at `door`, on a thread of its own, until it is closed or the process ends.
    pub fn answer_at(&self, door: Door) -> io::Result<Standing> {
        let house = House {
            serve,
            most: MOST,
            full: |_| Reply::not_yet(),
        };
        stand_at(door, "door", &self.hub, house)
    }
}

/// How those are received who come through a door.
pub struct House<S> {
    pub serve: S,
    /// So many at once, and what is said to one more when each of them may be there.
    pub most: usize,
    pub full: fn(&Hub) -> Reply,
}

/// A door that somebody stands at.
pub struct Standing {
    rules: Arc<Rules>,
    at: Option<SocketAddr>,
    /// Ends with the thread.
    left: Receiver<()>,
}

impl Standing {
    /// Lets nobody in any more. The port is free when this returns. Who is inside and waits
    /// for news goes when they are woken next.
    pub fn close(self) {
        self.rules.close();
        let Some(mut at) = self.at else { return };
        if at.ip().is_unspecified() {
            // It listens at every address, so also at this one.
            at.set_ip(match at {
                SocketAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
                SocketAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
            });
        }
        // Whoever stands at the door waits for the next one, and this is it.
        let _ = TcpStream::connect_timeout(&at, CLOSING);
        let _ = self.left.recv_timeout(CLOSING);
    }
}

/// Lets in whoever comes through `door`, until it is closed. Each is answered by the [`crew`],
/// on a thread that nobody else has meanwhile.
pub fn stand_at<S>(door: Door, name: &str, hub: &Arc<Hub>, house: House<S>) -> io::Result<Standing>
where
    S: Fn(&mut dyn Line, &Rules, &Hub) -> io::Result<()> + Send + Sync + 'static,
{
    let (rules, at, hub) = (Arc::clone(door.rules()), door.at(), Arc::clone(hub));
    let (leaving, left) = channel();
    let thread = thread::Builder::new().name(name.to_owned());
    thread.spawn(move || {
        let_in(door, &hub, &Arc::new(house));
        drop(leaving); // after the door, which is gone with the listener
    })?;
    Ok(Standing { rules, at, left })
}

/// Nothing here waits for anything but the next one: a full row of connections would make
/// whoever tries another wait.
#[allow(clippy::needless_pass_by_value)] // the door is gone when this returns
fn let_in<S>(door: Door, hub: &Arc<Hub>, house: &Arc<House<S>>)
where
    S: Fn(&mut dyn Line, &Rules, &Hub) -> io::Result<()> + Send + Sync + 'static,
{
    let hall = Arc::new(Hall::default());
    // The connections there are now at this door.
    let open = Arc::new(AtomicUsize::new(0));
    let is_over = || hub.bell.is_stopping() || door.rules().is_closed();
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
        let share = Share::take(&open, 1, house.most)
            .or_else(|| Share::take(&open, 1, usize::MAX).filter(|_| hall.make_room()));
        let Some(share) = share else {
            // Small enough for the system to take it at once, whoever does not read it.
            let _ = http::write(line.as_mut(), &(house.full)(hub));
            continue;
        };
        let mut guest = hall.receive(line, hush);
        // Not the door: its port is to be free while somebody is still inside.
        let (rules, hub, house) = (Arc::clone(door.rules()), Arc::clone(hub), Arc::clone(house));
        // Without a thread the connection is closed, which says as much.
        let _ = crew::shared().run(Box::new(move || {
            let _share = share;
            // Whoever went away meanwhile needs no answer, and nobody else is concerned.
            let _ = (house.serve)(&mut guest, &rules, &hub);
        }));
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

fn serve(line: &mut dyn Line, rules: &Rules, hub: &Hub) -> io::Result<()> {
    let mut request = match http::read_within(line, hub.clock(), rules.wait()) {
        Ok(request) => counted::request(rules, request),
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
    let can_change = path.starts_with(SETTING) || path == TOKEN || path == CARRIED;
    let is_change = can_change && matches!(request.method.as_str(), "PUT" | "DELETE");
    // What is wrong with a method there is said below.
    let is_tokens = path == TOKENS || path.starts_with(tokens::ONE);
    // A command is handed on in a body, and asks nothing to be answered from the store.
    let is_run = path == RUN;
    let is_wrong_method = match is_run {
        true => request.method != "POST",
        false => request.method != "GET" && !is_change && !is_tokens,
    };
    let reply = if is_wrong_method {
        Reply {
            headers: match (is_run, can_change) {
                (true, _) => &[("Allow", "POST")],
                (false, true) => &[("Allow", METHODS)],
                (false, false) => &[("Allow", "GET")],
            },
            ..Reply::text(405, "Method Not Allowed\n")
        }
    } else if path == "/healthz" {
        Reply::text(200, format!("ok {}\n", hub.about().version))
    } else if path == "/" {
        let mut about = match query == FRESH {
            true => hub.about_now(),
            false => hub.about(),
        };
        // Who asks what is for whoever may ask the rest: at a port with a token, who has it.
        let guest = rules.receive(&request).ok();
        about.requests = guest.is_some().then(counted::so_far);
        // A path of this computer's, for the commands of its owner at the socket.
        if guest != Some(Guest::Owner) {
            about.room_file = None;
        }
        Reply::json(&about)
    } else {
        match rules.receive(&request) {
            Err(refused) => refused,
            Ok(guest) if path == TOKEN && guest != Guest::Owner => Reply::text(403, ONLY_OWNER),
            Ok(guest) if is_tokens && request.method != "GET" && guest != Guest::Owner => {
                Reply::text(403, ONLY_OWNER_TOKENS)
            }
            Ok(guest) if path == CARRIED && guest != Guest::Owner => Reply::text(403, ONLY_THE_APP),
            Ok(Guest::Anybody) if is_private(path) => Reply::text(403, ONLY_PRIVATE),
            Ok(_) if path == TOKEN => token::answer(line, hub, &mut request),
            Ok(_) if path == CARRIED && request.method == "DELETE" => Reply {
                headers: &[("Allow", reports::METHODS)],
                ..Reply::text(405, "Method Not Allowed\n")
            },
            Ok(_) if path == CARRIED => reports::answer(hub, &request),
            Ok(_) if path == STORE => Reply::json(&hub.store_now()),
            Ok(_) if is_tokens => tokens::answer(line, hub, &mut request, path),
            Ok(_) if path.starts_with(SETTING) => settings::answer(line, hub, &mut request, path),
            Ok(_) if path == STREAM || path == CHANGES => {
                // For as long as somebody listens, on a thread that is no longer the crew's.
                crew::on_its_own();
                // The door can be closed, or have another token, while somebody listens.
                let may_stay = || !rules.is_closed() && rules.receive(&request).is_ok();
                return match path == STREAM {
                    true => stream(line, hub, &may_stay),
                    false => changes(line, hub, query, &may_stay),
                };
            }
            // Of this computer's own commands: it tells whose each session is.
            Ok(guest) if path == LOOK && guest != Guest::Owner => Reply::text(403, ONLY_SOCKET),
            Ok(_) if path == LOOK => return looks::answer(line, hub, query),
            // The port is never the socket, whatever token it was shown.
            Ok(guest) if is_run && guest != Guest::Owner => Reply::text(403, ONLY_SOCKET_RUNS),
            #[cfg(unix)]
            Ok(_) if is_run => return crate::commands::answer(line, hub, &mut request),
            Ok(guest) if long::PATHS.contains(&path) => {
                return long::answer(line, hub, guest, path, query);
            }
            Ok(_) if FROM_THE_STORE.contains(&path) => hub.reply(&target),
            Ok(_) => Reply::text(404, "Not Found\n"),
        }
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
/// be no more, as the daemon ends or they may not stay.
fn wait_while(
    line: &mut dyn Line,
    hub: &Hub,
    may_stay: &dyn Fn() -> bool,
    is_old: impl Fn(Times) -> bool,
) -> io::Result<bool> {
    loop {
        let before = hub.times();
        if hub.bell.is_stopping() || !may_stay() {
            return Ok(false);
        }
        if !is_old(before) {
            return Ok(true);
        }
        // Who may stay can be different with every change of the port.
        let is_same = |now: Times| is_old(now) && now.port == before.port;
        hub.wait_while(KEEPALIVE_EVERY, is_same);
        if is_same(hub.times()) && !hub.bell.is_stopping() {
            line.write_all(KEEPALIVE.as_bytes())?;
        }
    }
}

/// Says what changed since the revision in `?since=`, at once, and then again whenever
/// something does.
fn changes(
    line: &mut dyn Line,
    hub: &Hub,
    query: &str,
    may_stay: &dyn Fn() -> bool,
) -> io::Result<()> {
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
    let mut told = Times::default();
    loop {
        // Before looking, as in `stream`.
        let times = hub.times();
        let mut changes = hub.changes_since(since);
        // These are written after the store, and not of every revision. So whoever comes hears
        // of them once, whatever they knew before.
        if times.widgets != told.widgets {
            changes.topics.push(Changed::Widgets);
        }
        let is_set_up = times.port != told.port || times.file != told.file;
        if is_set_up && !changes.topics.contains(&Changed::Settings) {
            changes.topics.push(Changed::Settings);
        }
        let foreseen = times.forecasts != told.forecasts;
        if (times.online != told.online || foreseen) && !changes.topics.contains(&Changed::Limits) {
            changes.topics.push(Changed::Limits);
        }
        let is_other = times.programs != told.programs || times.logins != told.logins;
        if is_other && !changes.topics.contains(&Changed::Accounts) {
            changes.topics.push(Changed::Accounts);
        }
        if times.spend != told.spend && !changes.topics.contains(&Changed::Usage) {
            changes.topics.push(Changed::Usage);
        }
        told = times;
        if is_first || !changes.topics.is_empty() {
            line.write_all(short_frame("changes", &changes).as_bytes())?;
        }
        is_first = false;
        since = Some(Revision(changes.revision));
        if !wait_while(line, hub, may_stay, |now| now == times)? {
            return Ok(());
        }
    }
}

/// Says how things are, and again whenever there is news.
fn stream(line: &mut dyn Line, hub: &Hub, may_stay: &dyn Fn() -> bool) -> io::Result<()> {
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
        if !wait_while(line, hub, may_stay, |now| now.news == news)? {
            return Ok(());
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
