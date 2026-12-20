//! UserNotifications. The system goes by the app that a program is in: its name, its icon and
//! what the person allowed it. The daemon is in `Pacer.app/Contents/MacOS`, so it is all of
//! that (`docs/research/macos-background-agent.md`).

mod main_queue;

use std::ffi::{OsStr, c_void};
use std::io;
use std::path::PathBuf;
use std::ptr::{self, NonNull};
use std::sync::mpsc::{Receiver, sync_channel};
use std::time::Duration;

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, ClassType, DefinedClass, define_class, msg_send};
use objc2_foundation::{NSArray, NSBundle, NSDictionary, NSError, NSSet, NSString, NSURL};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationAction, UNNotificationActionIcon, UNNotificationActionOptions,
    UNNotificationCategory, UNNotificationCategoryOptions, UNNotificationInterruptionLevel,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
    UNNotificationSettings, UNNotificationSound, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};
use pacer_domain::UtcMs;
use pacer_domain::settings::SettingName;
use pacer_ports::{Notice, Notifier, OnPressed, Permission, PlatformError, Pressed};

use super::MUTE;
use crate::commands;

/// Another process of the system's answers within milliseconds.
const PATIENCE: Duration = Duration::from_secs(5);
/// And for a person, who may be getting coffee. The question stays after that.
const TO_DECIDE: Duration = Duration::from_secs(2 * 60);

/// `UNErrorCodeNotificationsNotAllowed`
const NOT_ALLOWED: isize = 1;

/// As the Mac app names its own, or the system would show those of one without its buttons.
const WITH_MUTE: &str = "pacer.window";
const PLAIN: &str = "pacer.alert";
const PRESSED_MUTE: &str = "pacer.mute";
const PRESSED_OPEN: &str = "pacer.open";
/// The setting that a notice's button sets, and its value.
const MUTES: &str = "pacer.mutes";
const UNTIL: &str = "pacer.until";

#[derive(Debug, Default)]
pub struct SystemNotifier(());

/// What the app knows by that a person wants it, who is to have it in front (`NoticeURL` in
/// Swift). The app alone could have been opened by a script.
const PRESSED: &str = "pacer://notice";

/// Brings the app up that this program is in, with its window.
pub fn open_app() {
    if let Some((app, _)) = app() {
        // It only asks the system to, and that takes no time to speak of.
        let words = [OsStr::new("-a"), app.as_os_str(), OsStr::new(PRESSED)];
        let _ = commands::run(OsStr::new("/usr/bin/open"), &words, &[], PATIENCE);
    }
}

/// Does `work`, on a thread called `name` where this program is in an app: what was pressed on
/// a notice is told to the main thread alone, which has to be free for it.
pub fn hear_presses_during<T: Send>(name: &str, work: impl FnOnce() -> T + Send) -> io::Result<T> {
    match app() {
        Some(_) => main_queue::serve_during(name, work),
        None => Ok(work()),
    }
}

/// The folder of the app that this program is in, and the identifier of that.
fn app() -> Option<(PathBuf, Retained<NSString>)> {
    // None where the app was taken away before anybody asked, which `NSBundle::mainBundle`
    // takes for a mistake and panics over.
    // SAFETY: it takes nothing, and returns a bundle or null.
    let bundle: Option<Retained<NSBundle>> = unsafe { msg_send![NSBundle::class(), mainBundle] };
    let bundle = bundle?;
    let id = bundle.bundleIdentifier()?;
    let path = PathBuf::from(bundle.bundlePath().to_string());
    let is_app = path.extension().is_some_and(|it| it == "app");
    is_app.then_some((path, id))
}

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    /// An array of `NSURL`s that is the caller's, or null where there is no such app.
    fn LSCopyApplicationURLsForBundleIdentifier(
        id: *const c_void,
        error: *mut c_void,
    ) -> *mut c_void;
}

/// Where the system knows apps with this identifier.
fn apps_called(id: &NSString) -> Vec<PathBuf> {
    let id: *const NSString = id;
    // SAFETY: an `NSString` is a `CFString`, it outlives the call, and no error is wanted.
    let found = unsafe { LSCopyApplicationURLsForBundleIdentifier(id.cast(), ptr::null_mut()) };
    // SAFETY: a `CFArray` is an `NSArray`, this one is of URLs, and it is ours to let go.
    let found: Option<Retained<NSArray<NSURL>>> = unsafe { Retained::from_raw(found.cast()) };
    let paths = found.iter().flat_map(|found| found.iter());
    let paths = paths.filter_map(|url| url.path());
    paths.map(|path| PathBuf::from(path.to_string())).collect()
}

/// The system ends a program that asks for this and that it does not know as part of an app,
/// with an exception that nobody can catch. So everything is made sure of before.
fn center() -> Result<Retained<UNUserNotificationCenter>, PlatformError> {
    let (app, id) = app().ok_or(PlatformError::Unavailable(
        "a Mac shows notices only of an app, and this program is in none",
    ))?;
    let known = apps_called(&id);
    // The same folder can have several paths.
    let app = app.canonicalize();
    let is_it = |it: &PathBuf| matches!((&app, it.canonicalize()), (Ok(a), Ok(b)) if *a == b);
    match known.iter().any(is_it) {
        true => Ok(UNUserNotificationCenter::currentNotificationCenter()),
        false => Err(PlatformError::Unavailable(
            "macOS does not know the app that this program is in",
        )),
    }
}

fn failed(error: &NSError) -> PlatformError {
    match error.code() {
        NOT_ALLOWED => PlatformError::Denied,
        code => PlatformError::Failed {
            what: "showing a notice",
            code: i32::try_from(code).ok(),
        },
    }
}

/// What a block was called with.
fn answer<T>(told: &Receiver<T>, patience: Duration) -> Result<T, PlatformError> {
    told.recv_timeout(patience)
        .map_err(|_| PlatformError::TooSlow)
}

impl Notifier for SystemNotifier {
    fn permission(&self) -> Result<Permission, PlatformError> {
        let center = center()?;
        let (tell, told) = sync_channel(1);
        let block = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
            // SAFETY: the system passes one that lives for as long as the block runs.
            let status = unsafe { settings.as_ref() }.authorizationStatus();
            let _ = tell.try_send(status);
        });
        center.getNotificationSettingsWithCompletionHandler(&block);
        Ok(match answer(&told, PATIENCE)? {
            UNAuthorizationStatus::NotDetermined => Permission::NotAsked,
            UNAuthorizationStatus::Denied => Permission::Denied,
            _ => Permission::Granted,
        })
    }

    fn ask(&self) -> Result<Permission, PlatformError> {
        let center = center()?;
        let (tell, told) = sync_channel(1);
        let block = RcBlock::new(move |_: Bool, _: *mut NSError| {
            let _ = tell.try_send(());
        });
        let options = UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound;
        center.requestAuthorizationWithOptions_completionHandler(options, &block);
        // Whatever it is told, the settings say how things are, also if nobody decided.
        let _ = answer(&told, TO_DECIDE);
        self.permission()
    }

    fn post(&self, notice: &Notice) -> Result<(), PlatformError> {
        let center = center()?;
        center.setNotificationCategories(&categories());
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&notice.title));
        content.setBody(&NSString::from_str(&notice.body));
        let category = match &notice.mute {
            Some(mute) => {
                // SAFETY: texts alone, which a property list can have.
                unsafe { content.setUserInfo(&for_the_app(mute)) };
                WITH_MUTE
            }
            None => PLAIN,
        };
        content.setCategoryIdentifier(&NSString::from_str(category));
        if notice.is_quiet {
            content.setInterruptionLevel(UNNotificationInterruptionLevel::Passive);
        } else {
            content.setSound(Some(&UNNotificationSound::defaultSound()));
            content.setInterruptionLevel(UNNotificationInterruptionLevel::Active);
        }
        let id = NSString::from_str(&notice.id);
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &id, &content, None, // now
        );
        let (tell, told) = sync_channel(1);
        let block = RcBlock::new(move |error: *mut NSError| {
            // SAFETY: null, or one that lives for as long as the block runs.
            let error = unsafe { error.as_ref() }.map(failed);
            let _ = tell.try_send(error);
        });
        center.addNotificationRequest_withCompletionHandler(&request, Some(&block));
        answer(&told, PATIENCE)?.map_or(Ok(()), Err)
    }

    fn withdraw(&self, id: &str) -> Result<(), PlatformError> {
        let id = NSArray::from_retained_slice(&[NSString::from_str(id)]);
        center()?.removeDeliveredNotificationsWithIdentifiers(&id);
        Ok(())
    }

    fn listen(&self, pressed: OnPressed) {
        let Ok(center) = center() else {
            return;
        };
        center.setNotificationCategories(&categories());
        // The system does not keep it, and nothing here ends before the process does.
        let listener = Box::leak(Box::new(Listener::new(pressed)));
        center.setDelegate(Some(ProtocolObject::from_ref(&**listener)));
    }
}

/// What the button sets, for the app: macOS 15 tells that alone of the press while it runs
/// (`NoticePress` in Swift).
fn for_the_app((name, until): &(SettingName, UtcMs)) -> Retained<NSDictionary> {
    let (name, until) = (name.key(), until.0.to_string());
    let words = [name, until].map(|it| NSString::from_str(&it));
    let keys = [MUTES, UNTIL].map(NSString::from_str);
    let texts = NSDictionary::from_retained_objects(&[&*keys[0], &*keys[1]], &words);
    // SAFETY: every dictionary of texts is one of objects.
    unsafe { Retained::cast_unchecked(texts) }
}

/// The buttons that notices have, for the app's own too: whoever says it last says it for
/// both.
fn categories() -> Retained<NSSet<UNNotificationCategory>> {
    let action = |id: &str, title: &str, icon: &str, options| {
        let icon = UNNotificationActionIcon::iconWithSystemImageName(&NSString::from_str(icon));
        UNNotificationAction::actionWithIdentifier_title_options_icon(
            &NSString::from_str(id),
            &NSString::from_str(title),
            options,
            Some(&icon),
        )
    };
    let none = UNNotificationActionOptions::empty();
    let mute = action(PRESSED_MUTE, MUTE, "bell.slash", none);
    let open = action(
        PRESSED_OPEN,
        "Open Pacer",
        "gauge.with.dots.needle.33percent",
        UNNotificationActionOptions::Foreground,
    );
    let category = |id: &str, actions: &[Retained<UNNotificationAction>]| {
        UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
            &NSString::from_str(id),
            &NSArray::from_retained_slice(actions),
            &NSArray::new(),
            UNNotificationCategoryOptions::empty(),
        )
    };
    let with_mute = category(WITH_MUTE, &[mute, open.clone()]);
    NSSet::from_retained_slice(&[with_mute, category(PLAIN, &[open])])
}

define_class!(
    /// Hears what is done with a notice.
    // SAFETY: an `NSObject` asks nothing of what is made of it, and this has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "PacerNoticeListener"]
    #[ivars = OnPressed]
    struct Listener;

    // SAFETY: it asks for nothing.
    unsafe impl NSObjectProtocol for Listener {}

    // SAFETY: both are as the protocol has them. Each calls the block once, as it has to.
    unsafe impl UNUserNotificationCenterDelegate for Listener {
        /// Also while the app is in front, for which the system would leave it out.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _: &UNUserNotificationCenter,
            _: &UNNotification,
            show: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            show.call((UNNotificationPresentationOptions::Banner
                | UNNotificationPresentationOptions::List
                | UNNotificationPresentationOptions::Sound,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn was_pressed(
            &self,
            _: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            done: &DynBlock<dyn Fn()>,
        ) {
            // Any other is a press on the notice itself: one that only goes away is not told.
            let pressed = match response.actionIdentifier().to_string().as_str() {
                PRESSED_MUTE => Pressed::Mute,
                _ => Pressed::Open,
            };
            let id = response.notification().request().identifier();
            (self.ivars())(pressed, &id.to_string());
            done.call(());
        }
    }
);

impl Listener {
    fn new(pressed: OnPressed) -> Retained<Self> {
        let new = Self::alloc().set_ivars(pressed);
        // SAFETY: `init` of an `NSObject` takes nothing and returns it.
        unsafe { msg_send![super(new), init] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This test is in no app, so it can show nothing, whatever it calls.
    #[test]
    fn a_program_in_no_app_is_told_so_and_lives() {
        let notifier = SystemNotifier::default();
        assert_eq!(app(), None);
        open_app();
        notifier.listen(Box::new(|_, _| {}));
        let refused = [
            notifier.permission().map(drop),
            notifier.ask().map(drop),
            notifier.post(&Notice::default()),
            notifier.withdraw("limit/a"),
        ];
        for refused in refused {
            assert!(matches!(refused, Err(PlatformError::Unavailable(_))));
        }
    }

    #[test]
    fn the_app_is_told_what_the_button_sets() {
        let told = for_the_app(&(SettingName::AlertsOn, UtcMs(1_766_300_000_000)));
        let text = |key: &str| {
            let text = told.objectForKey(&NSString::from_str(key)).unwrap();
            text.downcast::<NSString>().unwrap().to_string()
        };
        assert_eq!([text(MUTES), text(UNTIL)], ["alerts.on", "1766300000000"]);
    }

    #[test]
    fn it_finds_the_apps_that_the_system_knows() {
        let finder = apps_called(&NSString::from_str("com.apple.finder"));
        assert!(finder.iter().all(|it| it.ends_with("Finder.app")) && !finder.is_empty());
        let nobodys = NSString::from_str("com.example.acme.nothing");
        assert!(apps_called(&nobodys).is_empty());
    }

    #[test]
    fn the_buttons_are_the_apps() {
        let categories = categories();
        let mut told: Vec<_> = categories
            .iter()
            .map(|it| {
                let actions = it.actions();
                let titles = actions.iter().map(|it| it.title().to_string());
                (it.identifier().to_string(), titles.collect::<Vec<_>>())
            })
            .collect();
        told.sort();
        let open = || "Open Pacer".to_owned();
        assert_eq!(
            told,
            [
                (PLAIN.to_owned(), vec![open()]),
                (WITH_MUTE.to_owned(), vec![MUTE.to_owned(), open()]),
            ]
        );
    }
}
