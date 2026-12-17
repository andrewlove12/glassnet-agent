//! The GlassNet logo for the notification area and the panel window. It is the official NetKit app icon
//! (`assets/AppIcon-1024.png`, the same file as NetKit/Assets.xcassets/AppIcon.appiconset/AppIcon-1024.png) scaled
//! down by `installer/windows/make_icon.py`. The scaled pixels are baked in as raw RGBA, so the tray needs no image
//! decoder. The same source makes `assets/glassnet.ico`, which build.rs embeds in glassnet-tray.exe.

/// Notification-area size (Windows draws 16 to 32 px at normal DPI).
pub const TRAY_SIZE: u32 = 32;
/// Panel window title-bar size.
pub const PANEL_SIZE: u32 = 64;

const TRAY_RGBA: &[u8] = include_bytes!("../assets/logo-32.rgba");
const PANEL_RGBA: &[u8] = include_bytes!("../assets/logo-64.rgba");

/// RGBA pixels for the notification-area icon (`TRAY_SIZE` square).
pub fn tray_rgba() -> Vec<u8> {
    TRAY_RGBA.to_vec()
}

/// RGBA pixels for the panel window icon (`PANEL_SIZE` square).
pub fn panel_rgba() -> Vec<u8> {
    PANEL_RGBA.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads the frame sizes listed in an ICO directory (a 0 width or height byte means 256).
    fn ico_sizes(ico: &[u8]) -> Vec<u32> {
        assert_eq!(&ico[0..4], &[0, 0, 1, 0], "ICO header (reserved 0, type 1)");
        let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
        (0..count)
            .map(|i| {
                let e = 6 + i * 16;
                assert_eq!(ico[e], ico[e + 1], "square icon frames");
                if ico[e] == 0 {
                    256
                } else {
                    ico[e] as u32
                }
            })
            .collect()
    }

    #[test]
    fn embedded_ico_has_every_size_windows_asks_for() {
        let ico = include_bytes!("../assets/glassnet.ico");
        let sizes = ico_sizes(ico);
        for want in [16, 20, 24, 32, 40, 48, 64, 256] {
            assert!(sizes.contains(&want), "missing {want}px frame in {sizes:?}");
        }
    }

    #[test]
    fn ico_256_frame_is_a_png() {
        let ico = include_bytes!("../assets/glassnet.ico");
        let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
        let mut found = false;
        for i in 0..count {
            let e = 6 + i * 16;
            if ico[e] != 0 {
                continue;
            }
            let len = u32::from_le_bytes([ico[e + 8], ico[e + 9], ico[e + 10], ico[e + 11]]) as usize;
            let off = u32::from_le_bytes([ico[e + 12], ico[e + 13], ico[e + 14], ico[e + 15]]) as usize;
            assert!(off + len <= ico.len(), "frame lies inside the file");
            assert_eq!(&ico[off..off + 8], b"\x89PNG\r\n\x1a\n", "256px frame is PNG");
            found = true;
        }
        assert!(found, "no 256px frame");
    }

    #[test]
    fn raw_logos_match_their_sizes_and_are_opaque() {
        for (px, size) in [(tray_rgba(), TRAY_SIZE), (panel_rgba(), PANEL_SIZE)] {
            assert_eq!(px.len(), (size * size * 4) as usize);
            // The official icon is an opaque square: every alpha byte is 255.
            assert!(px.chunks_exact(4).all(|p| p[3] == 255), "alpha must be opaque");
        }
    }

    #[test]
    fn logo_is_the_official_icon_background_at_the_corner() {
        // The 1024 PNG's corner is RGB 234,237,248. Resampling can move a channel by a step, so allow 2.
        let px = tray_rgba();
        for (got, want) in px[0..3].iter().zip([234i32, 237, 248]) {
            assert!((*got as i32 - want).abs() <= 2, "corner {:?}", &px[0..3]);
        }
    }

    #[test]
    fn source_png_is_the_1024_official_icon() {
        let png = include_bytes!("../assets/AppIcon-1024.png");
        assert_eq!(&png[0..8], b"\x89PNG\r\n\x1a\n");
        // IHDR width and height, big-endian, right after the chunk header.
        assert_eq!(u32::from_be_bytes([png[16], png[17], png[18], png[19]]), 1024);
        assert_eq!(u32::from_be_bytes([png[20], png[21], png[22], png[23]]), 1024);
    }
}
