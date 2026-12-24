// SPDX-License-Identifier: MIT
//! The tray's icon: a ring, filled clockwise from the top as far as the limit is used, in its
//! band's colour, on a grey track. Drawn here, so it needs no file and no theme.

use crate::band::{Band, Rgb};

/// The track, which reads on light and on dark panels.
const TRACK: Rgb = Rgb(142, 142, 147);

/// RGBA, not premultiplied, `size` × `size`, row by row.
pub fn ring(size: u32, look: Option<(f64, Band)>) -> Vec<u8> {
    let share = look.map_or(0.0, |(used, _)| (used / 100.0).clamp(0.0, 1.0));
    // A panel is dark more often than not: the brighter of the two colours.
    let fill = look.map_or(TRACK, |(_, band)| band.rgb(true));
    ring_of(size, share, fill)
}

/// A ring filled `share` of the way round in `fill`.
pub fn ring_of(size: u32, share: f64, fill: Rgb) -> Vec<u8> {
    let size_f = f64::from(size);
    let outer = size_f / 2.0 - size_f * 0.06;
    let inner = outer - (size_f * 0.2).max(2.0);
    const SAMPLES: u32 = 4;
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for row in 0..size {
        for column in 0..size {
            let (mut filled, mut track) = (0u32, 0u32);
            for sub_y in 0..SAMPLES {
                for sub_x in 0..SAMPLES {
                    let x = f64::from(column) + (f64::from(sub_x) + 0.5) / f64::from(SAMPLES);
                    let y = f64::from(row) + (f64::from(sub_y) + 0.5) / f64::from(SAMPLES);
                    let (dx, dy) = (x - size_f / 2.0, y - size_f / 2.0);
                    let distance = (dx * dx + dy * dy).sqrt();
                    if distance < inner || distance > outer {
                        continue;
                    }
                    // Clockwise from twelve o'clock, as a share of the whole turn.
                    let turn =
                        dx.atan2(-dy).rem_euclid(std::f64::consts::TAU) / std::f64::consts::TAU;
                    if turn <= share {
                        filled += 1;
                    } else {
                        track += 1;
                    }
                }
            }
            let all = f64::from(SAMPLES * SAMPLES);
            let (filled, track) = (f64::from(filled) / all, f64::from(track) * 0.55 / all);
            let alpha = filled + track;
            if alpha <= 0.0 {
                pixels.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let mix = |a: u8, b: u8| {
                ((f64::from(a) * filled + f64::from(b) * track) / alpha).round() as u8
            };
            pixels.extend_from_slice(&[
                mix(fill.0, TRACK.0),
                mix(fill.1, TRACK.1),
                mix(fill.2, TRACK.2),
                (alpha.min(1.0) * 255.0).round() as u8,
            ]);
        }
    }
    pixels
}

/// The same as ARGB32 in network byte order, as a StatusNotifierItem wants it.
pub fn argb(rgba: &[u8]) -> Vec<u8> {
    let (pixels, _) = rgba.as_chunks::<4>();
    pixels
        .iter()
        .flat_map(|[red, green, blue, alpha]| [*alpha, *red, *green, *blue])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha_at(pixels: &[u8], size: u32, x: u32, y: u32) -> u8 {
        pixels[((y * size + x) * 4 + 3) as usize]
    }

    #[test]
    fn the_ring_is_filled_as_far_as_the_limit_is_used() {
        let size = 32;
        let quarter = ring(size, Some((25.0, Band::Green)));
        assert_eq!(quarter.len(), (size * size * 4) as usize);
        // The middle is empty, the ring is not.
        assert_eq!(alpha_at(&quarter, size, 16, 16), 0);
        assert!(alpha_at(&quarter, size, 16, 3) > 0);
        // Right of the top is filled green; left of it is the track.
        let green = Band::Green.rgb(true);
        let at = |x: u32, y: u32| {
            let i = ((y * size + x) * 4) as usize;
            (quarter[i], quarter[i + 1], quarter[i + 2])
        };
        assert_eq!(at(27, 9), (green.0, green.1, green.2));
        assert_eq!(at(4, 9), (TRACK.0, TRACK.1, TRACK.2));
        assert_eq!(argb(&[1, 2, 3, 4]), [4, 1, 2, 3]);
    }
}
