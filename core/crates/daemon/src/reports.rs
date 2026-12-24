//! What tells Pacer's makers, where the program has that (`core/docs/reports.md`): its two
//! switches are the settings `telemetry.crashes` and `telemetry.usage`. The daemon knows
//! nothing of how it tells, only when to let it know, and `/v1/reports/carried`, where the Mac
//! app says that it has carried its own switches into the settings.

use std::io;

use pacer_api::{Carried, SCHEMA_VERSION, Settings};
use pacer_domain::settings::SettingName;
use serde_json::Value;

use crate::http::Request;
use crate::hub::Hub;
use crate::routes::Reply;

/// What may be done at [`pacer_api::CARRIED`].
pub const METHODS: &str = "GET, PUT";

/// Given by whoever runs the daemon, where there is code that sends.
pub trait Reports: Send + Sync {
    /// A switch is to be turned off, before that is stored. Nothing more may be sent under it,
    /// and what waits under it must be gone, when this returns, also when the store does not
    /// take the change then: an "off" holds at once, whatever becomes of it.
    fn turning_off(&self, name: &SettingName);

    /// A switch was changed in the store. What is off now must send nothing from here on, and
    /// what waits under it must be gone, when this returns: whoever changed it hears that it is
    /// done only then.
    fn changed(&self, name: &SettingName);

    /// Whether the switches hold here yet. The program in the Mac app sends nothing until the
    /// app has carried its own; everywhere else they hold from the start.
    fn is_carried(&self) -> bool;

    /// The app has carried them, or found that there was nothing to carry.
    fn carry(&self) -> io::Result<()>;
}

/// Whether `name` is one of the two switches.
pub(crate) fn is_switch(name: &SettingName) -> bool {
    matches!(
        name,
        SettingName::TelemetryCrashes | SettingName::TelemetryUsage
    )
}

/// What holds while the switches do not hold yet is that nothing is sent: both are off until
/// then, also one that somebody turned on, as a no that only the app knows may be later.
pub fn switch_as_done(setting: &mut pacer_api::Setting, is_carried: bool) {
    let is_switch = [SettingName::TelemetryCrashes, SettingName::TelemetryUsage]
        .iter()
        .any(|it| it.word() == setting.name);
    if is_switch && !is_carried {
        setting.value = Some(Value::Bool(false));
    }
}

/// The same of all of them.
pub fn switches_as_done(mut settings: Settings, is_carried: bool) -> Settings {
    for setting in &mut settings.settings {
        switch_as_done(setting, is_carried);
    }
    settings
}

/// `/v1/reports/carried`: `GET` says whether the app has, `PUT` says that it has. At the
/// socket alone, as only the app on this computer can know.
pub(crate) fn answer(hub: &Hub, request: &Request) -> Reply {
    if request.method == "PUT"
        && let Err(error) = hub.reports_carry()
    {
        hub.say(&format!(
            "What the app said of its switches was not kept: {error}."
        ));
        return Reply::not_now();
    }
    Reply::json(&Carried {
        schema_version: SCHEMA_VERSION,
        carried: hub.reports_carried(),
    })
}
