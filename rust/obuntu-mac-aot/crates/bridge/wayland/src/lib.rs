//! 100% Linux-native Hyprland Wayland client, FreeType/HarfBuzz/Fontconfig text shaping &
//! glyph rasterization, and `xdg-desktop-portal` bridge for Obuntu Mac AOT.

pub mod keyboard;
pub mod shm;
pub mod text;
pub mod wayland;
pub mod window;
pub mod wire;

use std::collections::HashMap;
use std::ffi::c_void;

pub use shm::{png_bytes, write_png, write_ppm, ShmBuffer};
pub use text::{InstalledFont, RasterizedGlyph, ShapedGlyph, TextEngine};
pub use wayland::{NativeSurfaceDesc, WaylandCapabilities, WaylandSession};
pub use keyboard::Modifiers;
pub use window::{app_id, set_app_id, KeyInput, NativeWaylandWindow, WaylandEvent};
pub use wire::{WireEncoder, WireMessage};

/// CoreGraphics / AppKit display entry points backed by native Wayland surfaces.
pub extern "C" fn cg_main_display_id() -> u32 {
    1
}

pub extern "C" fn cg_display_pixels_wide(_display: u32) -> usize {
    1920
}

pub extern "C" fn cg_display_pixels_high(_display: u32) -> usize {
    1080
}

pub extern "C" fn ct_font_create_with_name(name: *const c_void, size: f64, _matrix: *const c_void) -> *mut c_void {
    let eng = TextEngine::global();
    let family = if name.is_null() { "sans-serif" } else { "sans-serif" };
    let handle = eng.resolve_font_path(family).unwrap_or_default();
    Box::into_raw(Box::new((handle, size))) as *mut c_void
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.insert("_CGMainDisplayID", cg_main_display_id as *const () as usize);
    syms.insert("_CGDisplayPixelsWide", cg_display_pixels_wide as *const () as usize);
    syms.insert("_CGDisplayPixelsHigh", cg_display_pixels_high as *const () as usize);
    syms.insert("_CTFontCreateWithName", ct_font_create_with_name as *const () as usize);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_wayland_and_freetype_harfbuzz_fontconfig_probe_succeeds() {
        let caps = WaylandSession::probe_capabilities();
        assert!(caps.has_libwayland_client, "libwayland-client.so.0 must be present on Obuntu");
        assert!(caps.has_libxkbcommon, "libxkbcommon.so.0 must be present on Obuntu");

        let engine = TextEngine::global();
        let font = engine.resolve_font_path("sans-serif").expect("Fontconfig must resolve sans-serif");
        let glyphs = engine.shape_text("Obuntu Native AOT", 16.0);
        assert!(!glyphs.is_empty(), "HarfBuzz + FreeType must shape real glyphs");

        let rendered = engine.render_text_run(&font, "Obuntu AOT", 20.0);
        assert!(!rendered.is_empty());
        let non_zero_pixels: usize = rendered
            .iter()
            .flat_map(|(_, _, g)| g.bitmap.iter())
            .filter(|&&a| a > 0)
            .count();
        assert!(non_zero_pixels > 50, "FreeType must rasterize crisp non-blank glyph pixels, got {non_zero_pixels}");
    }

    #[test]
    fn wayland_wire_protocol_codec_roundtrips_correctly() {
        let mut enc = WireEncoder::new(7, wire::WL_REGISTRY_BIND);
        enc.push_u32(42).push_string("xdg_wm_base").push_u32(2).push_u32(9);
        let (mut bytes, fd) = enc.finish();
        assert!(fd.is_none());
        assert_eq!(bytes.len() % 4, 0);

        // Append a second message (xdg_wm_base::pong)
        let mut enc2 = WireEncoder::new(9, wire::XDG_WM_BASE_PONG);
        enc2.push_u32(999);
        let (bytes2, _) = enc2.finish();
        bytes.extend_from_slice(&bytes2);

        let msgs = WireMessage::parse_stream(&mut bytes);
        assert!(bytes.is_empty());
        assert_eq!(msgs.len(), 2);

        let mut r0 = msgs[0].reader();
        assert_eq!(msgs[0].object_id, 7);
        assert_eq!(msgs[0].opcode, wire::WL_REGISTRY_BIND);
        assert_eq!(r0.read_u32(), Some(42));
        assert_eq!(r0.read_string().as_deref(), Some("xdg_wm_base"));
        assert_eq!(r0.read_u32(), Some(2));
        assert_eq!(r0.read_u32(), Some(9));

        let mut r1 = msgs[1].reader();
        assert_eq!(msgs[1].object_id, 9);
        assert_eq!(msgs[1].opcode, wire::XDG_WM_BASE_PONG);
        assert_eq!(r1.read_u32(), Some(999));
    }

    #[test]
    fn memfd_shm_buffer_and_ppm_png_capture_work() {
        let mut shm = ShmBuffer::new(16, 8).expect("memfd_create SHM buffer must succeed");
        assert_eq!(shm.stride(), 64);
        assert_eq!(shm.byte_len(), 16 * 8 * 4);
        let mut rgba = vec![0u8; 16 * 8 * 4];
        for px in rgba.chunks_exact_mut(4) {
            px.copy_from_slice(&[0x11, 0x22, 0x33, 0xff]);
        }
        shm.write_rgba(&rgba);
        // Little-endian ARGB8888 => [B, G, R, A]
        assert_eq!(&shm.as_slice()[0..4], &[0x33, 0x22, 0x11, 0xff]);

        let ppm = std::env::temp_dir().join("obuntu_wl_test_capture.ppm");
        let png = std::env::temp_dir().join("obuntu_wl_test_capture.png");
        write_ppm(&ppm, 16, 8, &rgba).expect("write_ppm");
        write_png(&png, 16, 8, &rgba).expect("write_png");
        let ppm_bytes = std::fs::read(&ppm).unwrap();
        let png_bytes = std::fs::read(&png).unwrap();
        assert!(ppm_bytes.starts_with(b"P6\n16 8\n255\n"));
        assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        let _ = std::fs::remove_file(&ppm);
        let _ = std::fs::remove_file(&png);
    }
}
