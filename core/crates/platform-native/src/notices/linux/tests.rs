//! On a bus that the test starts for itself, with somebody on it who answers as a desktop
//! does. Nobody is shown anything. Without a `dbus-daemon` there is nothing to try it with.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};

use pacer_domain::UtcMs;
use pacer_domain::settings::SettingName;
use zbus::OwnedVariant;

use super::*;

struct Bus {
    daemon: Child,
    address: String,
}

impl Bus {
    #[allow(clippy::disallowed_methods)] // this crate is where programs are started
    fn start() -> Option<Self> {
        let mut daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .spawn()
            .ok()?;
        let mut address = String::new();
        let mut out = BufReader::new(daemon.stdout.take().unwrap());
        out.read_line(&mut address).unwrap();
        Some(Self {
            daemon,
            address: address.trim().to_owned(),
        })
    }

    fn notifier(&self) -> SystemNotifier {
        SystemNotifier {
            address: Some(self.address.clone()),
            ..SystemNotifier::default()
        }
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

type Asked = (
    String,
    u32,
    String,
    String,
    String,
    Vec<String>,
    HashMap<String, OwnedVariant>,
    i32,
);

/// Gives each notice the next number, and says here what it was asked.
fn desktop(bus: &Bus, can: &'static [&'static str]) -> (Connection, Receiver<String>) {
    let builder = Builder::address(bus.address.as_str()).name(NAME);
    let desktop = block_on(builder.build()).unwrap();
    let (tell, asked) = channel();
    let mut calls = MessageStream::from(&desktop);
    let answers = desktop.clone();
    thread::spawn(move || {
        let mut last = 6_u32;
        let mut next = || block_on(poll_fn(|cx| Pin::new(&mut calls).poll_next(cx)));
        while let Some(Ok(call)) = next() {
            let header = call.header();
            if call.message_type() != Type::MethodCall {
                continue;
            }
            let member = header.member().unwrap().to_string();
            let told = match member.as_str() {
                "GetCapabilities" => block_on(answers.reply(&header, &can)),
                "Notify" => {
                    let body = call.body();
                    let (app, replaces, _, title, text, buttons, hints, until): Asked =
                        body.deserialize().unwrap();
                    let urgency = u8::try_from(&*hints["urgency"]).unwrap();
                    let _ = tell.send(format!(
                        "{app} {replaces} {title}: {text} {buttons:?} {urgency} {until}"
                    ));
                    last += 1;
                    block_on(answers.reply(&header, &last))
                }
                _ => {
                    let (number,): (u32,) = call.body().deserialize().unwrap();
                    let _ = tell.send(format!("{member} {number}"));
                    block_on(answers.reply(&header, &()))
                }
            };
            told.unwrap();
        }
    });
    (desktop, asked)
}

fn notice(id: &str) -> Notice {
    Notice {
        id: id.to_owned(),
        title: "Pacer".to_owned(),
        body: "A & <B>".to_owned(),
        ..Notice::default()
    }
}

#[test]
fn a_notice_is_shown_replaced_muted_and_taken_away() {
    let Some(bus) = Bus::start() else {
        return;
    };
    let notifier = bus.notifier();
    let nowhere = PlatformError::Unavailable("no desktop runs here that shows them");
    assert_eq!(notifier.permission(), Err(nowhere.clone()));
    assert_eq!(notifier.post(&notice("a")), Err(nowhere));

    let (heard, presses) = channel();
    notifier.listen(Box::new(move |what, id: &str| {
        let _ = heard.send((what, id.to_owned()));
    }));
    let (desktop, asked) = desktop(&bus, &["body", "actions", "body-markup"]);
    let asked = || asked.recv_timeout(PATIENCE).unwrap();
    assert_eq!(notifier.permission(), Ok(Permission::Granted));
    notifier.post(&notice("a")).unwrap();
    assert_eq!(asked(), "Pacer 0 Pacer: A &amp; &lt;B&gt; [] 1 -1");
    let muted = Notice {
        mute: Some((SettingName::AlertsOn, UtcMs(0))), // any
        is_quiet: true,
        ..notice("a")
    };
    notifier.post(&muted).unwrap();
    let body = "A &amp; &lt;B&gt;";
    let buttons = r#"["mute", "Mute until reset"]"#;
    assert_eq!(asked(), format!("Pacer 7 Pacer: {body} {buttons} 0 -1"));
    notifier.post(&notice("b")).unwrap();
    asked();

    // What is pressed on another program's is not ours to know.
    for number in [99_u32, 8] {
        let press = (number, PRESSED_MUTE);
        let to_all = None::<&str>;
        let pressed = desktop.emit_signal(to_all, PATH, NAME, "ActionInvoked", &press);
        block_on(pressed).unwrap();
    }
    let press = presses.recv_timeout(PATIENCE).unwrap();
    assert_eq!(press, (Pressed::Mute, "a".to_owned()));

    notifier.withdraw("never").unwrap();
    notifier.withdraw("a").unwrap();
    assert_eq!(asked(), "CloseNotification 8");
    notifier.withdraw("a").unwrap();

    // It ends, and another one begins.
    block_on(desktop.release_name(NAME)).unwrap();
    assert!(notifier.post(&notice("c")).is_err());
    block_on(desktop.request_name(NAME)).unwrap();
    notifier.post(&notice("c")).unwrap();
    assert_eq!(asked(), format!("Pacer 0 Pacer: {body} [] 1 -1"));
    assert!(presses.try_recv().is_err());
}

#[test]
fn a_text_is_as_the_desktop_reads_it() {
    let Some(bus) = Bus::start() else {
        return;
    };
    let (_desktop, asked) = desktop(&bus, &["body"]);
    bus.notifier().post(&notice("a")).unwrap();
    let asked = asked.recv_timeout(PATIENCE).unwrap();
    assert_eq!(asked, "Pacer 0 Pacer: A & <B> [] 1 -1");
}

#[test]
fn where_there_is_no_bus_nothing_can_be_shown() {
    let notifier = SystemNotifier {
        address: Some("unix:path=/nowhere/bus".to_owned()),
        ..SystemNotifier::default()
    };
    let nowhere = PlatformError::Unavailable("no desktop runs here that shows them");
    assert_eq!(notifier.ask(), Err(nowhere));
    notifier.listen(Box::new(|_, _| {}));
    assert_eq!(notifier.withdraw("a"), Ok(()));
}
