use std::sync::OnceLock;

use cpui::Bitmap;

use crate::contracts::ProxyMode;
use crate::platform::TrayStatus;

pub const TRAY_ICON_PNG: &[u8] = include_bytes!("../../assets/tray-icon-36.png");
pub const APP_ICON_PNG: &[u8] = include_bytes!("../../assets/app-icon-144.png");

const EMERALD_RGB: [u8; 3] = [0x30, 0xD1, 0x58];
const AMBER_RGB: [u8; 3] = [0xFF, 0x9F, 0x0A];

/// Maps tray status into the unified 5-state code shared across macOS, Windows, and Linux:
/// - `0`: disconnected (dimmed monochrome)
/// - `1`: idle / connected without system proxy or TUN (monochrome)
/// - `2`: system proxy active (emerald green)
/// - `3`: TUN active (amber orange)
/// - `4`: both active (amber `C` + cutout emerald dot)
pub fn tray_icon_state_code(status: &TrayStatus) -> u8 {
    if !status.connected {
        0
    } else if status.tun_enabled && status.system_proxy {
        4
    } else if status.tun_enabled {
        3
    } else if status.system_proxy {
        2
    } else {
        1
    }
}

pub fn tray_tooltip_text(state: u8, mode: ProxyMode) -> String {
    match state {
        0 => "Cicada · 未连接".to_string(),
        2 => format!("Cicada · 系统代理（{}）", mode.label()),
        3 => format!("Cicada · TUN 模式（{}）", mode.label()),
        4 => format!("Cicada · 系统代理 + TUN（{}）", mode.label()),
        _ => format!("Cicada · 待机（{}）", mode.label()),
    }
}

fn base_mask() -> &'static (u32, u32, Vec<u8>) {
    static BASE: OnceLock<(u32, u32, Vec<u8>)> = OnceLock::new();
    BASE.get_or_init(|| {
        if let Ok(bmp) = Bitmap::from_png(TRAY_ICON_PNG) {
            let (w, h) = bmp.size();
            (w, h, bmp.rgba().to_vec())
        } else {
            (36, 36, vec![0; 36 * 36 * 4])
        }
    })
}

/// Renders a crisp 36x36 straight-RGBA8 tray icon for state `0..=4`.
/// `dark_surface` selects light (`#F5F5F7`) vs dark (`#1C1C1E`) monochrome glyph for states 0/1.
pub fn render_tray_rgba(state: u8, dark_surface: bool) -> (u32, u32, Vec<u8>) {
    let (w, h, base) = base_mask();
    let (w, h) = (*w, *h);
    let mut out = vec![0u8; (w as usize) * (h as usize) * 4];

    let mono_rgb: [u8; 3] = if dark_surface {
        [0xF5, 0xF5, 0xF7]
    } else {
        [0x1C, 0x1C, 0x1E]
    };
    let (rgb, alpha_scale) = match state {
        0 => (mono_rgb, 0.38_f32),
        1 => (mono_rgb, 1.0_f32),
        2 => (EMERALD_RGB, 1.0_f32),
        _ => (AMBER_RGB, 1.0_f32),
    };

    for (dst, src) in out
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(base.as_chunks::<4>().0.iter())
    {
        let a = ((src[3] as f32) * alpha_scale).round().clamp(0.0, 255.0) as u8;
        if a > 0 {
            dst[0] = rgb[0];
            dst[1] = rgb[1];
            dst[2] = rgb[2];
            dst[3] = a;
        }
    }

    // State 4 (System Proxy + TUN): punch a crisp cutout ring and draw emerald dot inside `C` opening.
    // Coordinates match `macos_bridge.m` (`18pt @2x = 36px`, center x = 15.05*2 = 30.1, y = 9.0*2 = 18.0).
    if state == 4 && w > 0 && h > 0 {
        let sx = w as f32 / 18.0;
        let sy = h as f32 / 18.0;
        let cx = 15.05 * sx;
        let cy = 9.0 * sy;
        let cutout_r = 3.05 * sx.min(sy);
        let dot_r = 2.25 * sx.min(sy);

        for y in 0..h {
            for x in 0..w {
                let dx = (x as f32 + 0.5) - cx;
                let dy = (y as f32 + 0.5) - cy;
                let dist = (dx * dx + dy * dy).sqrt();
                let idx = ((y * w + x) as usize) * 4;
                if dist <= dot_r + 0.6 {
                    let cov = ((dot_r + 0.5 - dist).clamp(0.0, 1.0) * 255.0).round() as u8;
                    if cov > 0 {
                        out[idx] = EMERALD_RGB[0];
                        out[idx + 1] = EMERALD_RGB[1];
                        out[idx + 2] = EMERALD_RGB[2];
                        out[idx + 3] = cov;
                    }
                } else if dist <= cutout_r + 0.5 {
                    let keep = (dist - (cutout_r - 0.5)).clamp(0.0, 1.0);
                    out[idx + 3] = ((out[idx + 3] as f32) * keep).round() as u8;
                }
            }
        }
    }

    (w, h, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_all_five_tray_states_distinctly() {
        let icons: Vec<_> = (0..=4).map(|s| render_tray_rgba(s, true)).collect();
        for (state, (w, h, rgba)) in icons.iter().enumerate() {
            assert_eq!((*w, *h), (36, 36));
            assert_eq!(rgba.len(), 36 * 36 * 4);
            assert!(
                rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 0),
                "state {state} must have visible pixels"
            );
        }
        assert_ne!(icons[0].2, icons[1].2);
        assert_ne!(icons[2].2, icons[3].2);
        assert_ne!(icons[3].2, icons[4].2);
    }
}
