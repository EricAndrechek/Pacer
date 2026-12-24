//! Asks the daemon, and is never kept waiting by it: one that is not there, hangs or is
//! of another version is no different from none.
//!
//! What a command gains is the look at every transcript. The answers it then reads from
//! the store itself, like the daemon would.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use pacer_api::{About, FRESH, LOOK, Moment, SOCKET, setting_path};
use serde_json::Value;

/// The daemon answers this from memory, at most after a tenth of a second for what is just
/// coming in. When it does not, finding out for oneself is the shorter way.
const PATIENCE: Duration = Duration::from_millis(200);

/// For somebody who looks how things stand, or sets something: a daemon that is only busy must
/// not be said to be none. Where none runs the system says so at once.
const PATIENCE_TO_LOOK: Duration = Duration::from_secs(2);

/// Longer than the daemon waits for another command that is writing.
const PATIENCE_TO_CHANGE: Duration = Duration::from_secs(60);

const LONGEST: u64 = 1024 * 1024;

/// The daemon that keeps the store in `folder`, when it is of this `version`, so that
/// it reads the same things in the same way. What the system has told it of is in the store
/// then, or the daemon does not say that it is. Of what was written within the last second it
/// may not have heard.
pub fn daemon(folder: &Path, version: &str, store: &str) -> Option<About> {
    let about = about(folder, format!("/?{FRESH}"), PATIENCE);
    about.filter(|about| about.version == version && about.store == store)
}

/// The same daemon, as it is: it is not asked to store first what it heard. For whoever reads
/// that where it waits, as the gate does. Each `/?fresh` has the daemon write what is new at
/// once, and every other answer is made again after a write: asked by many sessions every few
/// seconds, that was most of what the daemon did.
pub fn daemon_as_it_is(folder: &Path, version: &str, store: &str) -> Option<About> {
    let about = about(folder, "/".to_owned(), PATIENCE);
    about.filter(|about| about.version == version && about.store == store)
}

/// The daemon that runs for `folder`, of whatever version it is. Not for what has to be quick.
pub fn any_daemon(folder: &Path) -> Option<About> {
    about(folder, "/".to_owned(), PATIENCE_TO_LOOK)
}

/// How long ago a limit was read, as the daemon knows it. One that did not move is not stored
/// again, so the store alone can only tell when it was read first at that level, or some
/// minutes after that.
#[derive(Debug, Clone, PartialEq)]
pub struct LastRead {
    /// By its public id. `None` where nobody knows whose the limit is.
    pub account: Option<String>,
    pub identity: String,
    pub used_percent: f64,
    pub seconds_ago: i64,
    /// What the daemon estimated of it between its readings, where it did.
    pub live: Option<LiveRead>,
}

/// A live estimate of a limit, as `/v1/limits` has it.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveRead {
    pub percent: f64,
    pub is_estimate: bool,
    pub whole: f64,
    pub basis: Option<String>,
    /// When it was made.
    pub as_of: Moment,
}

/// Of every limit, from the daemon that keeps the store in `folder`. Nothing without one.
pub fn last_read(folder: &Path) -> Vec<LastRead> {
    let asked = request("GET", "/v1/limits", "");
    let answer = exchange(&folder.join(SOCKET), asked, PATIENCE);
    let answer = answer.filter(|(status, _)| *status == 200);
    let answer = answer.and_then(|(_, answer)| serde_json::from_str(&answer).ok());
    answer.map_or(vec![], |answer| each_read(&answer))
}

/// The same from what `/v1/limits` says, for who has that already.
pub fn each_read(answer: &Value) -> Vec<LastRead> {
    let accounts = answer["accounts"].as_array().into_iter().flatten();
    let windows = accounts.flat_map(|one| {
        let account = one["account"].as_str();
        // Those that every plan has are there by name, and the others in a list.
        let limits = one["limits"].as_object();
        let limits = limits.into_iter().flat_map(|limits| limits.values());
        let windows = limits.flat_map(|limit| match limit {
            Value::Array(scoped) => scoped.as_slice(),
            own => std::slice::from_ref(own),
        });
        windows.map(move |window| (account, window))
    });
    let live = |window: &Value| {
        Some(LiveRead {
            percent: window["livePercentage"].as_f64()?,
            is_estimate: window["liveIsEstimate"].as_bool()?,
            whole: window["liveWholePercentage"].as_f64()?,
            basis: window["liveBasis"].as_str().map(str::to_owned),
            as_of: Moment::read(window["liveAsOf"].as_str()?)?,
        })
    };
    let read = windows.filter_map(move |(account, window)| {
        Some(LastRead {
            account: account.map(str::to_owned),
            identity: window["identity"].as_str()?.to_owned(),
            used_percent: window["usedPercent"].as_f64()?,
            seconds_ago: window["sampleAgeSeconds"].as_i64()?,
            live: live(window),
        })
    });
    read.collect()
}

/// What the daemon that answers in `folder` says to one look at the limits (`/v1/look`), asked
/// with `query`, if it says so within `patience`. Nothing from one without that route, as an
/// older one is: who asked then reads the store itself.
///
/// Whether it is the daemon of this version and of the store in `folder` its answer says,
/// and is for who asked to see: unlike [`daemon`], who asks this has opened no store.
pub fn look(folder: &Path, query: &str, patience: Duration) -> Option<String> {
    let asked = request("GET", &format!("{LOOK}?{query}"), "");
    let (status, answer) = exchange(&folder.join(SOCKET), asked, patience)?;
    (status == 200).then_some(answer)
}

/// `name=value` for a question, with all in `value` as codes that could end it or mean
/// something else.
pub fn pair(name: &str, value: &str) -> String {
    let mut pair = format!("{name}=");
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                pair.push(char::from(byte));
            }
            _ => pair.push_str(&format!("%{byte:02X}")),
        }
    }
    pair
}

/// Has the daemon write down a setting, or take back with `None` what was said of it, so that
/// whoever shows it hears of that at once. The status and the text of its answer. Without one
/// nobody knows whether it was done.
/// The settings file as the daemon that answers in `folder` keeps it, where it says (`GET
/// /v1/settings`): in a Mac app the daemon is started with other variables than a shell has,
/// and it is the one that keeps it.
pub fn settings_file(folder: &Path) -> Option<pacer_api::SettingsFile> {
    let asked = request("GET", "/v1/settings", "");
    let (status, answer) = exchange(&folder.join(SOCKET), asked, PATIENCE)?;
    let mut answer: Value = serde_json::from_str(&answer)
        .ok()
        .filter(|_| status == 200)?;
    serde_json::from_value(answer.get_mut("file")?.take()).ok()
}

pub fn change(
    folder: &Path,
    name: &str,
    about: &[String],
    value: Option<&str>,
) -> Option<(u16, String)> {
    let path = setting_path(name, about);
    let asked = match value {
        Some(value) => request("PUT", &path, value),
        None => request("DELETE", &path, ""),
    };
    exchange(&folder.join(SOCKET), asked, PATIENCE_TO_CHANGE)
}

/// Longer than the daemon takes to ask Anthropic once with a token, and to keep it.
const PATIENCE_TO_ADD: Duration = Duration::from_secs(90);

/// Asks the daemon at its socket, with time for one question to a server. The status and the
/// text of its answer. `body` is for a POST, and is sent nowhere else.
pub fn tokens(folder: &Path, method: &str, path: &str, body: &str) -> Option<(u16, String)> {
    exchange(
        &folder.join(SOCKET),
        request(method, path, body),
        PATIENCE_TO_ADD,
    )
}

fn about(folder: &Path, path: String, patience: Duration) -> Option<About> {
    let asked = request("GET", &path, "");
    let (status, answer) = exchange(&folder.join(SOCKET), asked, patience)?;
    let about = serde_json::from_str(&answer).ok();
    about.filter(|_| status == 200)
}

fn request(method: &str, path: &str, body: &str) -> String {
    let length = match method {
        "GET" => String::new(),
        _ => format!("Content-Length: {}\r\n", body.len()),
    };
    format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n{length}\r\n{body}")
}

/// The status and the body of the answer, if there is one in that time.
fn exchange(socket: &Path, request: String, patience: Duration) -> Option<(u16, String)> {
    let (tell, told) = mpsc::channel();
    let socket = PathBuf::from(socket);
    // On a thread that may be left behind. A time limit on the socket is not enough: to
    // connect to a daemon that hangs waits without end, once enough others have tried.
    let asking = thread::Builder::new().spawn(move || {
        let answer = ask(&socket, &request);
        // Nobody may be waiting any more.
        let _ = tell.send(answer);
    });
    asking.ok()?;
    let answer = told.recv_timeout(patience).ok()?.ok()?;
    let (head, body) = answer.split_once("\r\n\r\n")?;
    let status = head.strip_prefix("HTTP/1.1 ")?.get(..3)?.parse().ok()?;
    Some((status, body.to_owned()))
}

#[cfg(unix)]
fn ask(socket: &Path, request: &str) -> io::Result<String> {
    let mut line = std::os::unix::net::UnixStream::connect(socket)?;
    line.write_all(request.as_bytes())?;
    let mut answer = String::new();
    line.take(LONGEST).read_to_string(&mut answer)?;
    Ok(answer)
}

#[cfg(not(unix))]
fn ask(_: &Path, _: &str) -> io::Result<String> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use pacer_api::{AllLimits, Limits, LimitsOfOne, Live, Moment, Window};
    use pacer_domain::UtcMs;

    use super::*;

    #[test]
    fn it_reads_what_the_daemon_says_of_the_limits() {
        let now = UtcMs(1_000_000);
        let window = |identity: &str, used_percent, seconds_ago: i64| {
            let window = Window {
                identity: identity.to_owned(),
                label: String::new(),
                group: String::new(),
                length_seconds: None,
                is_active: None,
                severity: None,
                used_percent,
                resets_at: None,
                resets_in_seconds: None,
                recent_burn_percent_per_hour: None,
                short_burn_percent_per_hour: None,
                reading_coverage_seconds: None,
                will_hit_limit: false,
                sampled_at: Moment(UtcMs(now.0 - seconds_ago * 1000)),
                sample_age_seconds: 0,
                reset_early_at: None,
                live: None,
            };
            window.at(now)
        };
        let live = Live {
            live_percentage: 14.3,
            live_is_estimate: true,
            live_whole_percentage: 14.0,
            live_as_of: Moment(now),
            live_added_points: 2.0,
            live_basis: "own".to_owned(),
            live_until: Moment(UtcMs(now.0 + 3_600_000)),
            live_rule: "per-model".to_owned(),
            live_low_percent: None,
            live_high_percent: None,
        };
        let limits = |own, scoped: Vec<_>| Limits {
            own: [("sessionLimit", own)].into(),
            scoped,
        };
        let of = |account: Option<&str>, limits| LimitsOfOne {
            account: account.map(str::to_owned),
            limits,
            trouble: None,
        };
        let all = AllLimits {
            generated_at: Moment(now),
            revision: 1,
            accounts: vec![
                of(
                    Some("acme"),
                    limits(
                        Window {
                            live: Some(live.clone()),
                            ..window("short", 12.5, 3)
                        },
                        vec![window("long|a|", 40.0, 200)],
                    ),
                ),
                of(None, limits(window("short", 1.0, 0), vec![])),
            ],
        };
        let answer: Value = serde_json::from_str(&pacer_api::to_json(&all)).unwrap();
        let read = |account: Option<&str>, identity: &str, used_percent, seconds_ago| LastRead {
            account: account.map(str::to_owned),
            identity: identity.to_owned(),
            used_percent,
            seconds_ago,
            live: None,
        };
        let estimated = LastRead {
            live: Some(LiveRead {
                percent: 14.3,
                is_estimate: true,
                whole: 14.0,
                basis: Some("own".to_owned()),
                as_of: Moment(now),
            }),
            ..read(Some("acme"), "short", 12.5, 3)
        };
        assert_eq!(
            each_read(&answer),
            [
                read(Some("acme"), "long|a|", 40.0, 200),
                estimated,
                read(None, "short", 1.0, 0),
            ]
        );
        assert_eq!(each_read(&Value::Null), []);
    }
}
