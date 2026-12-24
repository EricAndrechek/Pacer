//! `/v1/settings/<name>/<about>…`: one setting, to read, to change and to take back.

use pacer_api::SETTING;
use pacer_domain::settings::SettingName;
use serde_json::Value;

use crate::http::{self, Line, Request};
use crate::hub::Hub;
use crate::reports;
use crate::routes::{Refused, Reply, decoded};

/// What may be done at such a path.
pub const METHODS: &str = "GET, PUT, DELETE";

/// Far more than a collection of every project there is.
const LONGEST: usize = 1024 * 1024;

/// Does what `request` asks for, and answers with the setting as it stands then.
pub fn answer(line: &mut dyn Line, hub: &Hub, request: &mut Request, path: &str) -> Reply {
    done(line, hub, request, path).unwrap_or_else(|refused| refused)
}

fn done(line: &mut dyn Line, hub: &Hub, request: &mut Request, path: &str) -> Result<Reply, Reply> {
    let rest = path.strip_prefix(SETTING).unwrap_or_default();
    let mut parts = rest.split('/').map(decoded);
    let word = parts.next().unwrap_or_default();
    let about: Vec<_> = parts.collect();
    // Before the value is read: whoever has the name wrong hears of that.
    if let Err(why) = SettingName::of(&word, &about) {
        return Err(Reply::text(404, format!("{why}\n")));
    }
    let value = match request.method.as_str() {
        "PUT" => Some(value(line, hub, request)?),
        _ => None,
    };
    let understood = hub.ask(|answers| {
        let understood = answers.understand(&word, about, value)?;
        understood.map_err(Refused::misasked)
    });
    let (name, value) = understood?;
    if request.method != "GET" {
        // Off at once, also when the store does not take it now: a no is never lost to a store
        // that is busy or full.
        if reports::is_switch(&name) && value == Some(Value::Bool(false)) {
            hub.reports_turning_off(&name);
        }
        hub.change(name.clone(), value)?;
        match name {
            // Whoever turns it on wants to hear whether it is.
            SettingName::ApiPort => hub.wait_for_port(),
            // There are other folders to read now, or fewer to watch.
            SettingName::DesktopFolders => hub.look_again(),
            // Whoever turns one is told that it is done once that holds for what is sent.
            _ if reports::is_switch(&name) => hub.reports_changed(&name),
            _ => {}
        }
    }
    let mut setting = hub.ask(|answers| Ok(answers.one_setting(&name)?))?;
    reports::switch_as_done(&mut setting.setting, hub.reports_carried());
    Ok(Reply::json(&setting.with_port(&hub.port())))
}

fn value(line: &mut dyn Line, hub: &Hub, request: &mut Request) -> Result<Value, Reply> {
    let refused = |why: http::Refused| why.reply().unwrap_or_else(Reply::not_yet);
    let length = request.length(LONGEST).map_err(refused)?;
    let body = http::body(line, hub.clock(), request, length).map_err(refused)?;
    serde_json::from_slice(&body)
        .map_err(|why| Reply::text(400, format!("The value is no JSON: {why}\n")))
}
