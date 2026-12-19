//! Numbers as rough as they need to be. The steps are those of the Mac app's
//! `TelemetryBands`, so that one chart can have both.

/// The smallest power of two that is not smaller, and 0 for nothing: sizes and times.
pub fn power_of_two(number: u64) -> u64 {
    match number {
        0 => 0,
        number => number.min(1 << 40).next_power_of_two(),
    }
}

/// Exact up to 10, and then the next of 20, 50, 100, 200, 500 and so on.
pub fn count(number: usize) -> u64 {
    const STEPS: [usize; 12] = [
        20, 50, 100, 200, 500, 1_000, 2_000, 5_000, 10_000, 20_000, 50_000, 100_000,
    ];
    let step = STEPS.into_iter().find(|step| number <= *step);
    match number {
        0..=10 => number as u64,
        _ => step.unwrap_or(200_000) as u64,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_those_of_the_mac() {
        let sizes = [0, 1, 2, 3, 1000, 1024, 1025, u64::MAX].map(power_of_two);
        assert_eq!(sizes, [0, 1, 2, 4, 1024, 1024, 2048, 1 << 40]);
        let counts = [0, 7, 10, 11, 20, 21, 4_999, 100_001].map(count);
        assert_eq!(counts, [0, 7, 10, 20, 20, 50, 5_000, 200_000]);
    }
}
