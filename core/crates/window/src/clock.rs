// SPDX-License-Identifier: MIT
//! The one place that reads the system's clock and waits. The engine's crates take a `Clock`
//! from `pacer-platform-native` instead (core/clippy.toml); the window may use no crate of
//! Pacer's but `pacer-api` and `pacer-domain`, so it reads the clock here, and nowhere else.
#![allow(clippy::disallowed_methods)]

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{Offset, TimeZone};
use pacer_domain::UtcMs;

use crate::words::Local;

pub fn now() -> UtcMs {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    UtcMs(since.map_or(0, |since| since.as_millis() as i64))
}

/// A monotonic moment, for deadlines.
pub fn instant() -> std::time::Instant {
    std::time::Instant::now()
}

pub fn sleep(time: Duration) {
    std::thread::sleep(time);
}

/// This computer's time zone, as the system says it at each moment.
pub struct System;

impl Local for System {
    fn minutes_east(&self, at: UtcMs) -> i64 {
        let Some(moment) = chrono::Utc.timestamp_millis_opt(at.0).single() else {
            return 0;
        };
        let offset = chrono::Local.offset_from_utc_datetime(&moment.naive_utc());
        i64::from(offset.fix().local_minus_utc()) / 60
    }
}

/// Whether this person's clock has twelve hours.
pub fn hour12() -> bool {
    let locale = ["LC_ALL", "LC_TIME", "LANG"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()));
    locale.is_some_and(|locale| crate::words::hour12_in(&locale))
}
