//! The heartbeat of a program that switches this machine's login (R1), read from the
//! file it writes.

use std::fs;

use pacer_domain::UtcMs;
use pacer_domain::gate::Heartbeat;
use serde_json::Value;

use super::words::moment;
use super::{Env, pace_folder};

/// Nothing when there is no switcher, or what it wrote cannot be read or is old.
pub fn read(env: &Env, now: UtcMs) -> Option<Heartbeat> {
    let named = env.get("PACE_ROTATION").map(Into::into);
    let path = named.unwrap_or_else(|| pace_folder(env).join("rotation.json"));
    let beat: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let texts = beat["targets"].as_array().map_or(&[][..], Vec::as_slice);
    let heartbeat = Heartbeat {
        updated: moment(beat["updatedAt"].as_str()?)?,
        active: beat["active"].as_str().unwrap_or_default().to_owned(),
        holding: beat["holding"].as_bool().unwrap_or(false),
        targets: texts
            .iter()
            .filter_map(|target| Some(target.as_str()?.to_owned()))
            .collect(),
        next_room: beat["nextRoomAt"].as_str().and_then(moment),
    };
    heartbeat.is_fresh(now).then_some(heartbeat)
}
