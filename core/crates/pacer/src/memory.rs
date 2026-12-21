//! The daemon's memory, said in the log once an hour, so that growth over days can be seen
//! by whoever reads it. Nothing is sent anywhere.

use pacer_daemon::Errand;
use pacer_domain::UtcMs;
use pacer_platform_native::process;

const HOUR: i64 = 60 * 60 * 1000;

/// Says it at the first turn and then every hour. Where the system does not tell, never.
pub fn errand() -> Errand {
    let mut hourly = Hourly::default();
    Box::new(move |hub| {
        if let Some(line) = hourly.turn(hub.clock().now(), process::memory) {
            hub.say(&line);
        }
    })
}

#[derive(Default)]
struct Hourly {
    due: Option<i64>,
}

impl Hourly {
    fn turn(&mut self, now: UtcMs, memory: impl FnOnce() -> Option<(u64, u64)>) -> Option<String> {
        // A clock that was set back must not put it off for longer.
        let due = self.due.map_or(now.0, |due| due.min(now.0 + HOUR));
        if due > now.0 {
            self.due = Some(due);
            return None;
        }
        self.due = Some(now.0 + HOUR);
        let (now, peak) = memory()?;
        Some(format!("Memory: {now} MB in use, {peak} MB at the most."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_said_at_once_and_then_every_hour() {
        let mut hourly = Hourly::default();
        let memory = || Some((40, 55));
        let said = hourly.turn(UtcMs(1_000), memory);
        assert_eq!(
            said.as_deref(),
            Some("Memory: 40 MB in use, 55 MB at the most.")
        );
        assert_eq!(hourly.turn(UtcMs(1_000 + HOUR - 1), memory), None);
        assert!(hourly.turn(UtcMs(1_000 + HOUR), memory).is_some());
    }

    #[test]
    fn a_clock_set_back_does_not_silence_it() {
        let mut hourly = Hourly::default();
        let memory = || Some((1, 2));
        assert!(hourly.turn(UtcMs(10 * HOUR), memory).is_some());
        assert!(hourly.turn(UtcMs(HOUR), memory).is_none());
        assert!(hourly.turn(UtcMs(2 * HOUR), memory).is_some());
    }

    #[test]
    fn where_the_system_does_not_say_it_nothing_is_written() {
        assert_eq!(Hourly::default().turn(UtcMs(0), || None), None);
    }
}
