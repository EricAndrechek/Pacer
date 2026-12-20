//! Where nobody has written yet how notices are shown.

use pacer_ports::{Notice, Notifier, OnPressed, Permission, PlatformError};

#[derive(Debug, Default)]
pub struct SystemNotifier(());

const NOWHERE: PlatformError = PlatformError::Unavailable("Pacer cannot show notices here");

pub fn open_app() {}

impl Notifier for SystemNotifier {
    fn permission(&self) -> Result<Permission, PlatformError> {
        Err(NOWHERE)
    }

    fn ask(&self) -> Result<Permission, PlatformError> {
        Err(NOWHERE)
    }

    fn post(&self, _: &Notice) -> Result<(), PlatformError> {
        Err(NOWHERE)
    }

    fn withdraw(&self, _: &str) -> Result<(), PlatformError> {
        Err(NOWHERE)
    }

    fn listen(&self, _: OnPressed) {}
}
