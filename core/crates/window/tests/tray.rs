// SPDX-License-Identifier: MIT
//! The tray on Linux as a desktop's panel sees it: this test is the panel. It stands in for the
//! StatusNotifierWatcher on the session bus, comes after the tray has started, lets it register,
//! reads its menu back over dbusmenu, and presses Quit Pacer. Without a session bus (`dbus-run-session -- cargo test`
//! gives one) there is nothing to read, and it says so and passes.

#![cfg(target_os = "linux")]
// A panel waits for what it asks; so does this one.
#![allow(clippy::disallowed_methods)]

use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pacer_window::band::Band;
use pacer_window::screen::{TrayBlock, TrayView};
use pacer_window::tray::{Action, Tray};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedValue, Value};

#[derive(Clone, Default)]
struct Watcher {
    items: Arc<Mutex<Vec<String>>>,
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    fn register_status_notifier_item(
        &self,
        service: &str,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) {
        // An item gives its bus name, or only its path, and is then the sender.
        let name = match (service.starts_with('/'), header.sender()) {
            (true, Some(sender)) => sender.to_string(),
            _ => service.to_owned(),
        };
        if let Ok(mut items) = self.items.lock() {
            items.push(name);
        }
    }

    fn register_status_notifier_host(&self, _service: &str) {}

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.items
            .lock()
            .map(|items| items.clone())
            .unwrap_or_default()
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }
}

type Layout = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

/// Width, height and ARGB pixels.
type Pixmap = (i32, i32, Vec<u8>);

/// Its icon's name, its pixmaps, its title and what it says.
type ToolTip = (String, Vec<Pixmap>, String, String);

fn label(props: &HashMap<String, OwnedValue>) -> Option<String> {
    let value = props.get("label")?;
    String::try_from(value.try_clone().ok()?).ok()
}

fn wait_for<T>(mut found: impl FnMut() -> Option<T>) -> Option<T> {
    for _ in 0..100 {
        if let Some(it) = found() {
            return Some(it);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

#[test]
fn a_panel_reads_the_menu_and_presses_quit() {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        eprintln!("no session bus: run it under `dbus-run-session -- cargo test`");
        return;
    }
    // Before the desktop's panel: the tray waits for one, and says it is not shown, so that
    // closing the window would end the program rather than leave nothing to come back to.
    let (pressed, presses) = mpsc::channel();
    let tray = Tray::start(move |action| {
        let _ = pressed.send(action);
    })
    .expect("a tray");
    assert!(!tray.is_shown(), "shown with no panel");

    let bus = Connection::session().expect("the session bus");
    let watcher = Watcher::default();
    bus.object_server()
        .at("/StatusNotifierWatcher", watcher.clone())
        .expect("the watcher served");
    bus.request_name("org.kde.StatusNotifierWatcher")
        .expect("the watcher's name");
    let view = TrayView {
        icon: Some((44.0, Band::Green)),
        label: "44%".to_owned(),
        tooltip: "7-day 44% · resets in 4 days".to_owned(),
        notice: None,
        blocks: vec![TrayBlock {
            header: Some("Acme · signed in".to_owned()),
            rows: vec!["5H  37%".to_owned(), "7D  44%".to_owned()],
            caption: Some("7-day resets in 4 days".to_owned()),
        }],
        today: Some("Today  $12.3".to_owned()),
    };
    tray.show(&view);

    let item =
        wait_for(|| watcher.items.lock().ok()?.first().cloned()).expect("the tray registered");
    assert!(
        wait_for(|| tray.is_shown().then_some(())).is_some(),
        "not shown once the panel came"
    );
    let menu =
        Proxy::new(&bus, item.as_str(), "/MenuBar", "com.canonical.dbusmenu").expect("its menu");
    // The tray's thread takes the new view in its own time.
    let rows = wait_for(|| {
        let (_revision, (_, _, children)): (u32, Layout) = menu
            .call("GetLayout", &(0i32, -1i32, Vec::<String>::new()))
            .ok()?;
        let rows: Vec<(i32, String)> = children
            .into_iter()
            .filter_map(|child| {
                let (id, props, _) = Layout::try_from(child).ok()?;
                let kind = props
                    .get("type")
                    .and_then(|kind| String::try_from(kind.try_clone().ok()?).ok());
                let text = match kind.as_deref() {
                    Some("separator") => "—".to_owned(),
                    _ => label(&props).unwrap_or_default(),
                };
                Some((id, text))
            })
            .collect();
        (rows.iter().any(|(_, text)| text == "Today  $12.3")).then_some(rows)
    })
    .expect("the menu's rows");
    let texts: Vec<&str> = rows.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "Acme · signed in",
            "5H  37%",
            "7D  44%",
            "7-day resets in 4 days",
            "—",
            "Today  $12.3",
            "—",
            "Open Pacer",
            "Settings…",
            "—",
            "Quit Pacer",
        ]
    );

    let item_proxy = Proxy::new(
        &bus,
        item.as_str(),
        "/StatusNotifierItem",
        "org.kde.StatusNotifierItem",
    )
    .expect("the item");
    let pixmaps: Vec<Pixmap> = item_proxy.get_property("IconPixmap").expect("an icon");
    assert!(
        pixmaps.iter().any(|(width, height, data)| *width == 22
            && *height == 22
            && data.len() == 22 * 22 * 4)
    );
    let tip: ToolTip = item_proxy.get_property("ToolTip").expect("a tooltip");
    assert_eq!(tip.3, "7-day 44% · resets in 4 days");

    let quit = rows
        .iter()
        .find(|(_, text)| text == "Quit Pacer")
        .map(|(id, _)| *id)
        .expect("Quit Pacer");
    let _: () = menu
        .call("Event", &(quit, "clicked", Value::from(0i32), 0u32))
        .expect("pressed");
    assert_eq!(
        presses.recv_timeout(Duration::from_secs(5)),
        Ok(Action::Quit)
    );

    // A tray that nobody asks anything has no thread that wakes. zbus gives what blocks to the
    // pool of the `blocking` crate, which ends a thread that had nothing to do for half a
    // second, up to 1.6. From 1.7.0 it ends one only above its limit of threads, so the last
    // one stays and wakes every half second for as long as the program runs: 2 of the 2.3
    // times a second that a pacer-window with nothing to do woke. Cargo.lock holds it at 1.6.2
    // (`cargo update -p blocking --precise 1.6.2`), and this fails when an update moves it.
    std::thread::sleep(Duration::from_millis(1500));
    let tasks = std::fs::read_dir("/proc/self/task").expect("this process's threads");
    let names = tasks
        .flatten()
        .filter_map(|task| std::fs::read_to_string(task.path().join("comm")).ok());
    let waiting: Vec<String> = names
        .map(|name| name.trim().to_owned())
        .filter(|name| name.starts_with("blocking-"))
        .collect();
    assert!(
        waiting.is_empty(),
        "idle threads that wake twice a second: {waiting:?}"
    );
}
