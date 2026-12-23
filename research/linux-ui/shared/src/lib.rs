//! What every prototype asks the engine, and the one screen they all draw from the answers.
//!
//! The toolkits differ only in how they draw a [`Screen`] and how they get it onto their own
//! thread: asking, parsing, the colours and the words are here, so that what is measured is the
//! toolkit and not four ways of reading JSON.

use std::io::{BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Local, SecondsFormat, Utc};
use serde_json::Value;

#[cfg(all(feature = "tray", target_os = "linux"))]
pub mod tray;
#[cfg(all(feature = "tray", target_os = "macos"))]
#[path = "tray_mac.rs"]
pub mod tray;
/// Elsewhere there is no tray here: on Windows it would be `tray-icon`'s, as on macOS.
#[cfg(all(feature = "tray", not(any(target_os = "linux", target_os = "macos"))))]
pub mod tray {
    pub struct Tray;
    impl Tray {
        pub fn start(_: impl Fn() + Send + Sync + 'static, _: impl Fn() + Send + Sync + 'static) -> Option<Tray> {
            None
        }
        pub fn show(&self, _: Vec<String>) {}
    }
}

/// How long the screen may stand without asking again: the even line moves with the clock, and
/// nothing at `/v1/changes` says so.
pub const CLOCK: Duration = Duration::from_secs(60);

/// The folder of the daemon to ask: the one of `PACER_SOCKET`, as `dev-invented.py` prints it,
/// or `PACER_DATA_DIR`. There is no default, so that nothing is ever pointed at a real one.
pub fn folder() -> PathBuf {
    if let Some(socket) = std::env::var_os("PACER_SOCKET") {
        let socket = PathBuf::from(socket);
        return socket.parent().map(Path::to_path_buf).unwrap_or_default();
    }
    match std::env::var_os("PACER_DATA_DIR") {
        Some(folder) => PathBuf::from(folder),
        None => {
            eprintln!("set PACER_SOCKET to the socket that dev-invented.py printed");
            std::process::exit(2)
        }
    }
}

/// `PROTO_THEME=dark` for the dark pictures. A real app would follow the desktop's setting.
pub fn is_dark() -> bool {
    std::env::var("PROTO_THEME").is_ok_and(|theme| theme == "dark")
}

/// Waits, at most `patience`, for a daemon to answer at `folder`, through the engine's client.
pub fn wait_for_daemon(folder: &Path, patience: Duration) -> bool {
    let began = Instant::now();
    while began.elapsed() < patience {
        if pacer_client::any_daemon(folder).is_some() {
            return true;
        }
        thread::sleep(Duration::from_millis(100));
    }
    false
}

/// One GET, and the answer's JSON when it is a 200 within two seconds.
///
/// `pacer-client` keeps its request and exchange private and only offers a few questions; a
/// window needs any route. This is the same exchange: one request per connection, on a thread
/// that may be left behind, so a hanging daemon never holds up whoever asks.
pub fn get(folder: &Path, path: &str) -> Option<Value> {
    let answer = exchange(folder, path)?;
    let (head, body) = answer.split_once("\r\n\r\n")?;
    if !head.starts_with("HTTP/1.1 200") {
        return None;
    }
    serde_json::from_str(body).ok()
}

#[cfg(unix)]
fn exchange(folder: &Path, path: &str) -> Option<String> {
    let socket = folder.join(pacer_api::SOCKET);
    let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n");
    let (tell, told) = mpsc::channel();
    thread::Builder::new()
        .spawn(move || {
            let answer = (|| {
                let mut line = UnixStream::connect(&socket)?;
                line.write_all(request.as_bytes())?;
                let mut answer = String::new();
                line.take(16 * 1024 * 1024).read_to_string(&mut answer)?;
                std::io::Result::Ok(answer)
            })();
            let _ = tell.send(answer);
        })
        .ok()?;
    told.recv_timeout(Duration::from_secs(2)).ok()?.ok()
}

/// The daemon has no door on Windows yet, and `pacer-client` says so too.
#[cfg(not(unix))]
fn exchange(_: &Path, _: &str) -> Option<String> {
    None
}

/// How far ahead of even pace a limit is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Band {
    Green,
    Yellow,
    Orange,
    Red,
}

impl Band {
    pub fn of(used: f64, even: f64) -> Band {
        let ahead = used - even;
        if used >= 90.0 || ahead > 15.0 {
            Band::Red
        } else if ahead > 10.0 {
            Band::Orange
        } else if ahead > 5.0 {
            Band::Yellow
        } else {
            Band::Green
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }

    pub fn f32(self) -> [f32; 3] {
        [self.0 as f32 / 255.0, self.1 as f32 / 255.0, self.2 as f32 / 255.0]
    }

    pub fn u32(self) -> u32 {
        (self.0 as u32) << 16 | (self.1 as u32) << 8 | self.2 as u32
    }
}

/// The same colours in every toolkit.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub background: Rgb,
    pub card: Rgb,
    pub border: Rgb,
    pub text: Rgb,
    pub secondary: Rgb,
    pub grid: Rgb,
    pub even: Rgb,
    pub chip: Rgb,
}

impl Palette {
    pub fn new(dark: bool) -> Palette {
        if dark {
            Palette {
                background: Rgb(0x1c, 0x1c, 0x1e),
                card: Rgb(0x2c, 0x2c, 0x2e),
                border: Rgb(0x3a, 0x3a, 0x3c),
                text: Rgb(0xf2, 0xf2, 0xf7),
                secondary: Rgb(0x98, 0x98, 0x9f),
                grid: Rgb(0x3a, 0x3a, 0x3c),
                even: Rgb(0x8e, 0x8e, 0x93),
                chip: Rgb(0x3a, 0x3a, 0x3c),
            }
        } else {
            Palette {
                background: Rgb(0xf2, 0xf2, 0xf7),
                card: Rgb(0xff, 0xff, 0xff),
                border: Rgb(0xd8, 0xd8, 0xdc),
                text: Rgb(0x1c, 0x1c, 0x1e),
                secondary: Rgb(0x6c, 0x6c, 0x70),
                grid: Rgb(0xe5, 0xe5, 0xea),
                even: Rgb(0x8e, 0x8e, 0x93),
                chip: Rgb(0xe9, 0xe9, 0xee),
            }
        }
    }

    pub fn band(&self, band: Band) -> Rgb {
        match band {
            Band::Green => Rgb(0x30, 0xa4, 0x4f),
            Band::Yellow => Rgb(0xd4, 0xa5, 0x00),
            Band::Orange => Rgb(0xf0, 0x7d, 0x1a),
            Band::Red => Rgb(0xe0, 0x3a, 0x30),
        }
    }
}

/// One limit of the account, as its column shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    /// "5-hour", "7-day", or the model's name for a limit of its own.
    pub label: String,
    /// For the tray: "5H", "7D", "FABLE 7D".
    pub short: String,
    pub used: f64,
    /// The share of the window gone by.
    pub even: f64,
    pub burn_per_hour: Option<f64>,
    pub band: Band,
    pub resets_in: String,
    /// The used line: x is the share of the window (0 to 1), y the percent used (0 to 100).
    pub line: Vec<(f32, f32)>,
}

impl Column {
    pub fn big(&self) -> String {
        format!("{:.0}% / {:.0}%", self.used, self.even)
    }

    pub fn chip(&self) -> String {
        match self.burn_per_hour {
            Some(burn) => format!("{burn:+.1}%/hr"),
            None => "–".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    /// Of `/v1/limits`, for `/v1/changes?since=`.
    pub revision: u64,
    pub account: String,
    pub columns: Vec<Column>,
    pub today_usd: Option<f64>,
}

impl Screen {
    pub fn today(&self) -> String {
        match self.today_usd {
            Some(usd) => format!("${usd:.2}"),
            None => "–".to_owned(),
        }
    }

    /// The tray's rows: "5H 37%".
    pub fn tray_rows(&self) -> Vec<String> {
        let rows = self.columns.iter();
        rows.map(|column| format!("{} {:.0}%", column.short, column.used)).collect()
    }
}

/// Everything on the screen, of the account that is signed in. `None` while no daemon answers.
pub fn load(folder: &Path) -> Option<Screen> {
    let now = Utc::now();
    let accounts = get(folder, "/v1/accounts")?;
    let all = accounts["accounts"].as_array()?;
    let active = accounts["activeAccountId"].as_str();
    let account = active.and_then(|id| all.iter().find(|one| one["id"] == id));
    let account = account.or_else(|| all.first())?;
    let id = account["id"].as_str()?.to_owned();
    let name = account["label"].as_str().or(account["displayName"].as_str());

    let limits = get(folder, "/v1/limits")?;
    let revision = limits["revision"].as_u64().unwrap_or(0);
    let mine = limits["accounts"].as_array()?.iter().find(|one| one["account"] == id.as_str());
    let mut windows: Vec<(bool, &Value)> = vec![];
    if let Some(Value::Object(fields)) = mine.map(|one| &one["limits"]) {
        for (field, limit) in fields {
            match limit {
                Value::Array(scoped) => windows.extend(scoped.iter().map(|it| (true, it))),
                own if field != "scoped" => windows.push((false, own)),
                _ => {}
            }
        }
    }
    let length = |window: &Value| window["lengthSeconds"].as_i64().unwrap_or(i64::MAX);
    windows.sort_by_key(|(scoped, window)| (length(window), *scoped));
    let columns = windows.into_iter().filter_map(|(scoped, window)| column(folder, &id, now, scoped, window));

    let today = Local::now().date_naive().format("%Y-%m-%d").to_string();
    let usage = get(folder, &format!("/v1/usage?from={today}&to={today}&account={id}"));
    let today_usd = usage.and_then(|usage| match usage["rows"].as_array() {
        Some(rows) if rows.is_empty() => Some(0.0),
        Some(rows) => rows[0]["costUSD"].as_f64(),
        None => None,
    });
    Some(Screen {
        revision,
        account: name.unwrap_or("Account").to_owned(),
        columns: columns.collect(),
        today_usd,
    })
}

fn column(folder: &Path, account: &str, now: DateTime<Utc>, scoped: bool, window: &Value) -> Option<Column> {
    let identity = window["identity"].as_str()?;
    let mut label = window["label"].as_str().unwrap_or(identity).to_owned();
    if scoped {
        // A model's own limit is labelled with the model's id: "claude-fable-5" is "Fable".
        let family = label.strip_prefix("claude-").unwrap_or(&label);
        let family = family.split(['-', ' ']).next().unwrap_or(family);
        let mut letters = family.chars();
        label = letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or(label);
    }
    let used = window["usedPercent"].as_f64()?;
    let length = window["lengthSeconds"].as_i64()?;
    let resets_at = moment(window["resetsAt"].as_str()?)?;
    let start = resets_at - chrono::Duration::seconds(length);
    let gone = (now - start).num_milliseconds() as f64 / (length as f64 * 1000.0);
    let even = gone.clamp(0.0, 1.0) * 100.0;

    let from = start.to_rfc3339_opts(SecondsFormat::Secs, true);
    // About one dot for each pixel of a column's chart.
    let stretch = (length / 400).max(1);
    let path = format!(
        "/v1/limits/readings?from={from}&account={account}&window={}&stretch={stretch}",
        escape(identity)
    );
    let readings = get(folder, &path);
    let readings = readings.as_ref().and_then(|it| it["readings"].as_array());
    let x = |at: DateTime<Utc>| ((at - start).num_milliseconds() as f64 / (length as f64 * 1000.0)) as f32;
    let mut line: Vec<(f32, f32)> = readings
        .into_iter()
        .flatten()
        .filter(|reading| reading["window"] == identity)
        .filter_map(|reading| {
            let at = moment(reading["at"].as_str()?)?;
            let used = reading["usedPercent"].as_f64()? as f32;
            (at >= start).then(|| (x(at), used))
        })
        .collect();
    line.push((x(now).min(1.0), used as f32));

    let hours = length / 3600;
    let span = if hours < 24 { format!("{hours}H") } else { format!("{}D", hours / 24) };
    let short = match scoped {
        true => format!("{} {span}", label.to_uppercase()),
        false => span,
    };
    if scoped {
        label = format!("{label} {}", if hours < 24 { "session" } else { "week" });
    }
    Some(Column {
        short,
        label,
        used,
        even,
        burn_per_hour: window["recentBurnPercentPerHour"].as_f64(),
        band: Band::of(used, even),
        resets_in: format!("resets in {}", left((resets_at - now).num_seconds())),
        line,
    })
}

fn moment(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text).ok().map(|at| at.with_timezone(&Utc))
}

fn left(seconds: i64) -> String {
    let minutes = seconds.max(0) / 60;
    match (minutes / 1440, minutes / 60 % 24, minutes % 60) {
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

fn escape(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Follows `/v1/changes` on a thread of its own, and hands over a new [`Screen`] at once, whenever
/// `limits` or `usage` changed, and at least every [`CLOCK`]. A daemon that goes away is asked
/// again every second; one that comes back new says that everything changed.
pub fn watch(folder: PathBuf, since: u64, mut changed: impl FnMut(Screen) + Send + 'static) {
    #[cfg(unix)]
    thread::spawn(move || {
        let socket = folder.join(pacer_api::SOCKET);
        let mut since = Some(since);
        let mut asked = Instant::now();
        let mut ask_again = |since: &mut Option<u64>, asked: &mut Instant| {
            *asked = Instant::now();
            if let Some(screen) = load(&folder) {
                *since = Some(screen.revision.max(since.unwrap_or(0)));
                changed(screen);
            }
        };
        // Once at once: what changed between the caller's load and this connection.
        ask_again(&mut since, &mut asked);
        loop {
            let path = match since {
                Some(revision) => format!("/v1/changes?since={revision}"),
                None => "/v1/changes".to_owned(),
            };
            let line = UnixStream::connect(&socket);
            let line = line.and_then(|mut line| {
                line.set_read_timeout(Some(Duration::from_secs(5)))?;
                line.write_all(format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes())?;
                Ok(line)
            });
            if let Ok(line) = line {
                let mut lines = BufReader::new(line);
                let mut text = String::new();
                loop {
                    text.clear();
                    match lines.read_line(&mut text) {
                        Ok(0) => break,
                        Ok(_) => {}
                        Err(error)
                            if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                        Err(_) => break,
                    }
                    if let Some(data) = text.strip_prefix("data: ") {
                        let event: Value = serde_json::from_str(data.trim()).unwrap_or_default();
                        if let Some(revision) = event["revision"].as_u64() {
                            since = Some(revision);
                        }
                        let topics = event["topics"].as_array().cloned().unwrap_or_default();
                        if topics.iter().any(|topic| topic == "limits" || topic == "usage") {
                            ask_again(&mut since, &mut asked);
                            continue;
                        }
                    }
                    if asked.elapsed() >= CLOCK {
                        ask_again(&mut since, &mut asked);
                    }
                }
            }
            // Gone: whoever comes next may be another daemon, which has its own revisions.
            since = None;
            thread::sleep(Duration::from_secs(1));
        }
    });
}

fn epoch_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|it| it.as_millis()).unwrap_or(0)
}

fn since_launch() -> Option<u128> {
    let launched: u128 = std::env::var("PROTO_T0_MS").ok()?.parse().ok()?;
    Some(epoch_ms().saturating_sub(launched))
}

/// Says once, on stderr, how long after `PROTO_T0_MS` the program's `main` began.
pub fn mark_main() {
    if let Some(ms) = since_launch() {
        eprintln!("proto: main-ms={ms}");
    }
}

static FIRST_FRAME: AtomicBool = AtomicBool::new(false);

/// Says once, on stderr, how long after `PROTO_T0_MS` the first frame with data was drawn.
pub fn mark_first_frame() {
    if !FIRST_FRAME.swap(true, Ordering::SeqCst) {
        match since_launch() {
            Some(ms) => eprintln!("proto: first-frame-ms={ms}"),
            None => eprintln!("proto: first-frame"),
        }
    }
}

pub fn first_frame_marked() -> bool {
    FIRST_FRAME.load(Ordering::SeqCst)
}

/// Charts as SVG path commands, for the toolkits that draw a chart from a path (Slint's `Path`,
/// the web view's `<svg>`): x and y from 0 to 1000, y down.
pub mod svg {
    /// The used line.
    pub fn used(line: &[(f32, f32)]) -> String {
        let mut out = String::new();
        for (nth, &(x, y)) in line.iter().enumerate() {
            let verb = if nth == 0 { 'M' } else { 'L' };
            out.push_str(&format!("{verb} {:.1} {:.1} ", x * 1000.0, 1000.0 - y * 10.0));
        }
        out
    }

    /// The even line from 0% at the start to 100% at the reset, in dashes: Slint's `Path` has
    /// no dash pattern of its own.
    pub fn even_dashes() -> String {
        let mut out = String::new();
        let dashes = 40;
        for nth in 0..dashes {
            let from = nth as f32 / dashes as f32;
            let to = from + 0.55 / dashes as f32;
            out.push_str(&format!(
                "M {:.1} {:.1} L {:.1} {:.1} ",
                from * 1000.0,
                1000.0 - from * 1000.0,
                to * 1000.0,
                1000.0 - to * 1000.0
            ));
        }
        out
    }

    /// Lines at 0, 25, 50, 75 and 100%.
    pub fn grid() -> String {
        let rows = [0.0f32, 250.0, 500.0, 750.0, 1000.0];
        rows.iter().map(|y| format!("M 0 {y:.1} L 1000 {y:.1} ")).collect()
    }
}
