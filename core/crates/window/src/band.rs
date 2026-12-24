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
