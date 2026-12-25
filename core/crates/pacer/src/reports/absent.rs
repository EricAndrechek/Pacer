//! In the place of `reports` in a program without network code (`--no-default-features`):
//! nothing is told, nothing is noted, and no code of it is here.

use std::ffi::OsString;
use std::io;

use pacer_domain::gate::End;
use pacer_engine::Freshness;
use pacer_platform_native::Locations;
use pacer_ports::StoreError;

use crate::Failure;
use crate::gate::Passed;
use crate::open::Pacer;

pub fn begin() {}

pub fn end(_code: u8) {}

pub fn handed_on(
    _word: &str,
    _code: u8,
    _ms: u64,
    _variable: &dyn Fn(&str) -> Option<std::ffi::OsString>,
) {
}

pub fn pause_ended(_end: &End) {}

pub fn feedback(_text: &str, _verdict: Option<&str>) -> Passed {
    Passed::ToNobody
}

/// That code is not here either.
pub fn clean(_text: &str, _home: &str) -> Option<String> {
    None
}

pub fn store_failed(_error: &StoreError) {}

#[cfg(feature = "self-update")]
pub fn update_failed(_error: &pacer_update::UpdateError) {}

pub fn trial_panic(_here: &str) {}

pub fn off_by_variable() -> Option<&'static str> {
    None
}

/// There is no switch to turn off.
pub fn off_by(_variable: impl Fn(&str) -> Option<OsString>) -> Option<&'static str> {
    None
}

pub fn is_told(_here: &Locations) -> bool {
    false
}

pub fn has_switch_on(_here: &Locations) -> bool {
    false
}

pub fn turn_off(_here: &Locations) -> Result<Option<String>, Failure> {
    Ok(None)
}

/// Nothing waits for an app, as nothing is sent.
pub fn is_carried(_here: &Locations) -> bool {
    true
}

pub fn carry(_here: &Locations) -> io::Result<()> {
    Ok(())
}

/// The settings say what they say, and nothing reads them here. Not a unit struct, so that it is
/// made as the other one is (`Told::default()`).
#[derive(Debug, Default, Clone)]
pub struct Told(());

pub fn follow_store(
    _here: &Locations,
    _store: &dyn pacer_ports::Store,
    _told: &Told,
    _set: pacer_daemon::Set<'_>,
) {
}

pub fn lower(_here: &Locations, _name: &pacer_domain::settings::SettingName) {}

pub fn follow_switch(
    _here: &Locations,
    _store: &dyn pacer_ports::Store,
    _told: &Told,
    _name: &pacer_domain::settings::SettingName,
) {
}

/// What another build has left is not known here.
pub fn forget(_here: &Locations) -> io::Result<bool> {
    Ok(false)
}

pub fn run(_words: Vec<OsString>) -> Result<String, Failure> {
    Ok("This Pacer was built without the code that sends anything, so it sends nothing.\n".into())
}

pub struct Telling;

impl Telling {
    pub fn start(_here: &Locations, _say: fn(&str)) -> Self {
        Self
    }

    pub fn knows(&self, _pacer: &Pacer) {}

    pub fn before(&self) {}

    pub fn after(&self, _fresh: &Freshness) {}
}
