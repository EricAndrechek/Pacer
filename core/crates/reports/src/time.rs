//! Times as the two services read them.

use pacer_domain::{UtcMs, Zone};

/// `2026-12-19T01:02:03.004Z`
pub fn rfc3339(at: UtcMs) -> String {
    let day = Zone::utc().day_of(at);
    let ms = at.0.rem_euclid(24 * 60 * 60 * 1000);
    let (seconds, ms) = (ms / 1000, ms % 1000);
    let (hour, minute, second) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    format!("{day}T{hour:02}:{minute:02}:{second:02}.{ms:03}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_is_written_to_the_millisecond() {
        assert_eq!(rfc3339(UtcMs(0)), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            rfc3339(UtcMs(1_798_160_523_004)),
            "2026-12-25T01:02:03.004Z"
        );
    }
}
