// SPDX-License-Identifier: MIT
//! How full is how full: the Mac's `UsageBand`, and the colours a Mac gives its system colours.

/// The Mac's `UsageBand`: below 50 green, below 75 yellow, below 90 orange, red from there. A
/// level on a boundary takes the warmer one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Band {
    Green,
    Yellow,
    Orange,
    Red,
}

impl Band {
    pub fn of(used: f64) -> Band {
        if used < 50.0 {
            Band::Green
        } else if used < 75.0 {
            Band::Yellow
        } else if used < 90.0 {
            Band::Orange
        } else {
            Band::Red
        }
    }

    /// The colour of AppKit's `systemGreen` and the others, which SwiftUI's `.green` is, in
    /// light and in dark.
    pub fn rgb(self, dark: bool) -> Rgb {
        match (self, dark) {
            (Band::Green, false) => Rgb(40, 205, 65),
            (Band::Green, true) => Rgb(50, 215, 75),
            (Band::Yellow, false) => Rgb(255, 204, 0),
            (Band::Yellow, true) => Rgb(255, 214, 10),
            (Band::Orange, false) => Rgb(255, 149, 0),
            (Band::Orange, true) => Rgb(255, 159, 10),
            (Band::Red, false) => Rgb(255, 59, 48),
            (Band::Red, true) => Rgb(255, 69, 58),
        }
    }
}

/// The Mac's `PaceBand`, which colours the used line of a pace chart by where it is against the
/// even pace at the same moment: red from 90% used or more than 15 points above the pace, yellow
/// more than `TOLERANCE` points above it, green more than `TOLERANCE` below it, and otherwise on
/// pace, which the Mac draws in its primary colour (dark in light mode, light in dark mode).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaceBand {
    Green,
    OnPace,
    Yellow,
    Red,
}

/// The Mac's `PaceBand` tolerance, in points of the window.
pub const TOLERANCE: f64 = 5.0;

impl PaceBand {
    /// `used` and `pace` are 0 to 100. The red ceiling is checked first, as on the Mac.
    pub fn of(used: f64, pace: f64) -> PaceBand {
        if used >= 90.0 || used > pace + 15.0 {
            PaceBand::Red
        } else if used > pace + TOLERANCE {
            PaceBand::Yellow
        } else if used < pace - TOLERANCE {
            PaceBand::Green
        } else {
            PaceBand::OnPace
        }
    }
}

/// `systemBlue`: the even pace, solid, as on the Mac's dashboard.
pub fn even_blue(dark: bool) -> Rgb {
    if dark {
        Rgb(10, 132, 255)
    } else {
        Rgb(0, 122, 255)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pace_bands_are_the_macs() {
        // Pace 40: green below 35, on pace from 35 to 45 (both ends), yellow above 45, red above
        // 55 (40 + 15).
        assert_eq!(PaceBand::of(34.9, 40.0), PaceBand::Green);
        assert_eq!(PaceBand::of(35.0, 40.0), PaceBand::OnPace);
        assert_eq!(PaceBand::of(40.0, 40.0), PaceBand::OnPace);
        assert_eq!(PaceBand::of(45.0, 40.0), PaceBand::OnPace);
        assert_eq!(PaceBand::of(45.1, 40.0), PaceBand::Yellow);
        assert_eq!(PaceBand::of(55.0, 40.0), PaceBand::Yellow);
        assert_eq!(PaceBand::of(55.1, 40.0), PaceBand::Red);
        // At pace 0 (a fresh window): 5 is still on pace, 5.1 yellow, 15.1 red.
        assert_eq!(PaceBand::of(5.0, 0.0), PaceBand::OnPace);
        assert_eq!(PaceBand::of(5.1, 0.0), PaceBand::Yellow);
        assert_eq!(PaceBand::of(15.0, 0.0), PaceBand::Yellow);
        assert_eq!(PaceBand::of(15.1, 0.0), PaceBand::Red);
        // From 90% used it is red whatever the pace says, 90 itself included.
        assert_eq!(PaceBand::of(89.9, 95.0), PaceBand::OnPace);
        assert_eq!(PaceBand::of(90.0, 100.0), PaceBand::Red);
        assert_eq!(PaceBand::of(90.0, 90.0), PaceBand::Red);
        // Far behind the pace is green.
        assert_eq!(PaceBand::of(10.0, 80.0), PaceBand::Green);
    }

    #[test]
    fn the_bands_are_the_macs() {
        assert_eq!(Band::of(0.0), Band::Green);
        assert_eq!(Band::of(49.9), Band::Green);
        assert_eq!(Band::of(50.0), Band::Yellow);
        assert_eq!(Band::of(74.9), Band::Yellow);
        assert_eq!(Band::of(75.0), Band::Orange);
        assert_eq!(Band::of(89.9), Band::Orange);
        assert_eq!(Band::of(90.0), Band::Red);
        assert_eq!(Band::of(130.0), Band::Red);
    }
}
