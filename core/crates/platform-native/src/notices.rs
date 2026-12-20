//! Shows a notice to whoever is at this computer, in the way of its system: on a Mac under
//! the name of the app that this program is in, on a Linux through the desktop that runs.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod nowhere;

#[cfg(target_os = "linux")]
pub use linux::{SystemNotifier, open_app};
#[cfg(target_os = "macos")]
pub use mac::{SystemNotifier, hear_presses_during, open_app};
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub use nowhere::{SystemNotifier, open_app};

/// Does `work`. What is pressed comes on its own here.
#[cfg(not(target_os = "macos"))]
pub fn hear_presses_during<T: Send>(
    _: &str,
    work: impl FnOnce() -> T + Send,
) -> std::io::Result<T> {
    Ok(work())
}

/// The word on the button, as the Mac app always had it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const MUTE: &str = "Mute until reset";
