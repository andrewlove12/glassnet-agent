//! The GlassNet shield, drawn in code (no image file): a solid indigo shield (#7C86FF) on a transparent square.
//! Used for the tray icon and the panel window's icon.

/// The accent colour the mark is drawn in.
pub const ACCENT: [u8; 3] = [0x7C, 0x86, 0xFF];

/// RGBA pixels for a `size` x `size` shield. The top is flat, the sides are straight down to the middle, then the
/// shield tapers to a point at the bottom. Anti-aliasing is left out on purpose: the mark is small.
pub fn shield_rgba(size: u32) -> Vec<u8> {
    let mut px = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let fx = (x as f32 + 0.5) / size as f32;
            let fy = (y as f32 + 0.5) / size as f32;
            if shield_contains(fx, fy) {
                px.extend_from_slice(&[ACCENT[0], ACCENT[1], ACCENT[2], 0xFF]);
            } else {
                px.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    px
}

/// Point test in unit coordinates (0..1 on both axes).
fn shield_contains(x: f32, y: f32) -> bool {
    const TOP: f32 = 0.08;
    const MIDDLE: f32 = 0.5;
    const POINT: f32 = 0.94;
    const HALF_WIDTH: f32 = 0.36;
    if !(TOP..=POINT).contains(&y) {
        return false;
    }
    if y <= MIDDLE {
        return (x - 0.5).abs() <= HALF_WIDTH;
    }
    let t = (y - MIDDLE) / (POINT - MIDDLE);
    (x - 0.5).abs() <= HALF_WIDTH * (1.0 - t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shield_is_drawn_in_the_accent_colour() {
        let size = 64u32;
        let px = shield_rgba(size);
        assert_eq!(px.len(), (size * size * 4) as usize);
        let at = |x: u32, y: u32| {
            let i = ((y * size + x) * 4) as usize;
            [px[i], px[i + 1], px[i + 2], px[i + 3]]
        };
        assert_eq!(at(32, 20), [0x7C, 0x86, 0xFF, 0xFF], "centre is the shield");
        assert_eq!(at(0, 0), [0, 0, 0, 0], "corner is transparent");
        assert_eq!(at(32, 63), [0, 0, 0, 0], "below the point is transparent");
        assert_eq!(at(2, 32), [0, 0, 0, 0], "beside the shield is transparent");
    }
}
