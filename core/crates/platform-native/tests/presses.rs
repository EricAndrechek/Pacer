//! Whether the main thread hears what macOS tells it alone, as it does what was pressed on a
//! notice. It does where the program is in an app, so this one starts itself again in one.

#![allow(clippy::unwrap_used, clippy::panic, clippy::disallowed_methods)]

#[cfg(target_os = "macos")]
#[path = "presses/mac.rs"]
mod mac;

fn main() {
    let here = std::thread::current().id();
    #[cfg(target_os = "macos")]
    if mac::is_in_app() {
        return mac::in_an_app();
    }
    let work = || (std::thread::current().id(), 7);
    let done = pacer_platform_native::hear_presses_during("work", work);
    assert_eq!(done.unwrap(), (here, 7), "in no app nothing is different");
    #[cfg(target_os = "macos")]
    mac::start_in_an_app();
}
