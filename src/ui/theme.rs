use cpui::{Color, Theme};

use crate::contracts::{AccentPreset, PanelStyle, ThemeMode};

// Centralized layout tokens
pub const SIDEBAR_WIDTH: f32 = 204.0;
pub const SIDEBAR_COLLAPSED_WIDTH: f32 = 52.0;
pub const HEADER_HEIGHT: f32 = 28.0;
pub const MAIN_WIDTH: f32 = 1040.0;
pub const MAIN_HEIGHT: f32 = 680.0;
pub const MAIN_MIN_WIDTH: f32 = 820.0;
pub const MAIN_MIN_HEIGHT: f32 = 540.0;
pub const POPOVER_WIDTH: f32 = 368.0;
pub const POPOVER_HEIGHT: f32 = 496.0;
pub const RADIUS_CONTROL: f32 = 6.0;
pub const RADIUS_CARD: f32 = 8.0;
pub const RADIUS_PANEL: f32 = 10.0;
pub const RADIUS_POPOVER: f32 = 14.0;

/// Stepped flat Inkstone palette aligned with `inkstone-kit` and Magpie's calm dark/light chrome.
/// Regions separate by subtle surface tone steps and ultra-faint internal hairlines — zero nested
/// bordered boxes and zero heavy drop shadows.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub s1: Color,
    pub s2: Color,
    pub s3: Color,
    pub s4: Color,
    pub t1: Color,
    pub t2: Color,
    pub t3: Color,
    pub hairline: Color,
    pub hairline_strong: Color,
    pub accent: Color,
    pub accent_lift: Color,
    pub accent_wash: Color,
    pub on_accent: Color,
    pub up: Color,
    pub down: Color,
    pub hover_wash: Color,
    pub select_wash: Color,
    pub danger: Color,
    pub danger_wash: Color,
    pub timeout: Color,
    pub ok: Color,
    pub ok_wash: Color,
    pub warn: Color,
    pub warn_wash: Color,
}

pub fn accent_swatch(preset: AccentPreset, is_dark: bool) -> (Color, Color, Color) {
    // (base, lift, on_accent) — calm modern palette matching Magpie (zero red/vermillion).
    if is_dark {
        match preset {
            AccentPreset::Indigo => (
                Color::hex(0x6e72f2),
                Color::hex(0x888cf6),
                Color::hex(0xffffff),
            ),
            AccentPreset::Azure => (
                Color::hex(0x4d9de0),
                Color::hex(0x6db1ea),
                Color::hex(0x0a1826),
            ),
            AccentPreset::Teal => (
                Color::hex(0x3cb3a8),
                Color::hex(0x5ac4ba),
                Color::hex(0x071f1d),
            ),
            AccentPreset::Pine => (
                Color::hex(0x52b07d),
                Color::hex(0x6fc295),
                Color::hex(0x0b1f14),
            ),
            AccentPreset::Amber => (
                Color::hex(0xd9a441),
                Color::hex(0xe5b864),
                Color::hex(0x211604),
            ),
            AccentPreset::Slate => (
                Color::hex(0x8a919e),
                Color::hex(0xa1a8b5),
                Color::hex(0x111214),
            ),
        }
    } else {
        match preset {
            AccentPreset::Indigo => (
                Color::hex(0x4f52c9),
                Color::hex(0x6366db),
                Color::hex(0xffffff),
            ),
            AccentPreset::Azure => (
                Color::hex(0x266fae),
                Color::hex(0x3784c4),
                Color::hex(0xffffff),
            ),
            AccentPreset::Teal => (
                Color::hex(0x1e837a),
                Color::hex(0x2a998f),
                Color::hex(0xffffff),
            ),
            AccentPreset::Pine => (
                Color::hex(0x2f7a52),
                Color::hex(0x3f9165),
                Color::hex(0xffffff),
            ),
            AccentPreset::Amber => (
                Color::hex(0xa3711a),
                Color::hex(0xbd8726),
                Color::hex(0xffffff),
            ),
            AccentPreset::Slate => (
                Color::hex(0x535a66),
                Color::hex(0x666e7d),
                Color::hex(0xffffff),
            ),
        }
    }
}

pub fn paper_palette(preset: AccentPreset) -> Palette {
    let (accent, accent_lift, on_accent) = accent_swatch(preset, false);
    Palette {
        s1: Color::hex(0xefeeeb),
        s2: Color::hex(0xf6f5f2),
        s3: Color::hex(0xfcfbf9),
        s4: Color::hex(0xffffff),
        t1: Color::hex(0x1b1b19),
        t2: Color::hex(0x52514e),
        t3: Color::hex(0x787773),
        hairline: Color::hex(0x1b1b19).alpha(0.065),
        hairline_strong: Color::hex(0x1b1b19).alpha(0.12),
        accent,
        accent_lift,
        accent_wash: accent.alpha(0.11),
        on_accent,
        up: Color::hex(0x2f6fb5),
        down: Color::hex(0x2e8569),
        hover_wash: Color::hex(0x1b1b19).alpha(0.042),
        select_wash: Color::hex(0x1b1b19).alpha(0.075),
        danger: Color::hex(0x9e6a1b),
        danger_wash: Color::hex(0x9e6a1b).alpha(0.11),
        timeout: Color::hex(0xc93b37),
        ok: Color::hex(0x2f7a52),
        ok_wash: Color::hex(0x2f7a52).alpha(0.11),
        warn: Color::hex(0x266fae),
        warn_wash: Color::hex(0x266fae).alpha(0.11),
    }
}

pub fn ink_palette(preset: AccentPreset) -> Palette {
    let (accent, accent_lift, on_accent) = accent_swatch(preset, true);
    Palette {
        s1: Color::hex(0x131314),
        s2: Color::hex(0x19191b),
        s3: Color::hex(0x212124),
        s4: Color::hex(0x2a2a2e),
        t1: Color::hex(0xecebe8),
        t2: Color::hex(0xa8a7a3),
        t3: Color::hex(0x7e7d7a),
        hairline: Color::hex(0xffffff).alpha(0.06),
        hairline_strong: Color::hex(0xffffff).alpha(0.12),
        accent,
        accent_lift,
        accent_wash: accent.alpha(0.15),
        on_accent,
        up: Color::hex(0x6aa6e8),
        down: Color::hex(0x52b08d),
        hover_wash: Color::hex(0xffffff).alpha(0.05),
        select_wash: Color::hex(0xffffff).alpha(0.09),
        danger: Color::hex(0xc99a4b),
        danger_wash: Color::hex(0xc99a4b).alpha(0.15),
        timeout: Color::hex(0xf0655d),
        ok: Color::hex(0x52b07d),
        ok_wash: Color::hex(0x52b07d).alpha(0.14),
        warn: Color::hex(0x6aa6e8),
        warn_wash: Color::hex(0x6aa6e8).alpha(0.14),
    }
}

pub fn glass_paper_palette(preset: AccentPreset) -> Palette {
    let (accent, accent_lift, on_accent) = accent_swatch(preset, false);
    // Feather-light translucent overlays so native macOS Liquid Glass refraction shines through.
    Palette {
        s1: Color::hex(0x000000).alpha(0.055),
        s2: Color::hex(0xffffff).alpha(0.04),
        s3: Color::hex(0xffffff).alpha(0.24),
        s4: Color::hex(0xffffff).alpha(0.48),
        t1: Color::hex(0x111114),
        t2: Color::hex(0x3c3c43),
        t3: Color::hex(0x63636a),
        hairline: Color::hex(0x000000).alpha(0.075),
        hairline_strong: Color::hex(0x000000).alpha(0.14),
        accent,
        accent_lift,
        accent_wash: accent.alpha(0.16),
        on_accent,
        up: Color::hex(0x2867ad),
        down: Color::hex(0x26795e),
        hover_wash: Color::hex(0x000000).alpha(0.055),
        select_wash: Color::hex(0x000000).alpha(0.09),
        danger: Color::hex(0x9e6a1b),
        danger_wash: Color::hex(0x9e6a1b).alpha(0.14),
        timeout: Color::hex(0xc93b37),
        ok: Color::hex(0x2a724d),
        ok_wash: Color::hex(0x2a724d).alpha(0.14),
        warn: Color::hex(0x266fae),
        warn_wash: Color::hex(0x266fae).alpha(0.14),
    }
}

pub fn glass_ink_palette(preset: AccentPreset) -> Palette {
    let (accent, accent_lift, on_accent) = accent_swatch(preset, true);
    Palette {
        s1: Color::hex(0x000000).alpha(0.20),
        s2: Color::hex(0x121214).alpha(0.18),
        s3: Color::hex(0xffffff).alpha(0.085),
        s4: Color::hex(0xffffff).alpha(0.14),
        t1: Color::hex(0xf5f5f7),
        t2: Color::hex(0xc8c8ce),
        t3: Color::hex(0x9a9aa2),
        hairline: Color::hex(0xffffff).alpha(0.085),
        hairline_strong: Color::hex(0xffffff).alpha(0.16),
        accent,
        accent_lift,
        accent_wash: accent.alpha(0.26),
        on_accent,
        up: Color::hex(0x74b0f0),
        down: Color::hex(0x5ec29d),
        hover_wash: Color::hex(0xffffff).alpha(0.085),
        select_wash: Color::hex(0xffffff).alpha(0.13),
        danger: Color::hex(0xd9a857),
        danger_wash: Color::hex(0xd9a857).alpha(0.22),
        timeout: Color::hex(0xf0655d),
        ok: Color::hex(0x5cc48c),
        ok_wash: Color::hex(0x5cc48c).alpha(0.22),
        warn: Color::hex(0x74b0f0),
        warn_wash: Color::hex(0x74b0f0).alpha(0.22),
    }
}

pub fn palette_for_style(is_dark: bool, preset: AccentPreset, style: PanelStyle) -> Palette {
    match style {
        PanelStyle::Standard => {
            if is_dark {
                ink_palette(preset)
            } else {
                paper_palette(preset)
            }
        }
        PanelStyle::LiquidGlass => {
            if is_dark {
                glass_ink_palette(preset)
            } else {
                glass_paper_palette(preset)
            }
        }
    }
}

pub fn themes_for_style(mode: ThemeMode, preset: AccentPreset, style: PanelStyle) -> (Theme, Theme) {
    let (light, dark) = match style {
        PanelStyle::Standard => (paper_theme(preset), ink_theme(preset)),
        PanelStyle::LiquidGlass => (glass_paper_theme(preset), glass_ink_theme(preset)),
    };
    match mode {
        ThemeMode::System => (light, dark),
        ThemeMode::Light => (light, light),
        ThemeMode::Dark => (dark, dark),
    }
}

pub fn glass_paper_theme(preset: AccentPreset) -> Theme {
    let p = glass_paper_palette(preset);
    let mut t = paper_theme(preset);
    // Keep white RGB with alpha 0 so `Theme::is_dark()` remains false for light glass text AA.
    t.background = Color::hex(0xffffff).alpha(0.0);
    t.surface = p.s4;
    // Keep a non-black RGB base because cpui's `Style::item` overrides alpha via `theme.muted.alpha(lit)`.
    t.muted = Color::hex(0xe4e4e8);
    t.foreground = p.t1;
    t.muted_foreground = p.t3;
    t.border = p.hairline;
    t.border_strong = p.hairline_strong;
    t.accent = p.accent;
    t.selection = p.accent_wash;
    t.secondary = p.s1;
    t.secondary_foreground = p.t2;
    t.danger = p.danger;
    t.success = p.ok;
    t.warning = p.warn;
    t.shadow = Color::hex(0x000000).alpha(0.0);
    t
}

pub fn glass_ink_theme(preset: AccentPreset) -> Theme {
    let p = glass_ink_palette(preset);
    let mut t = ink_theme(preset);
    t.background = Color::hex(0x000000).alpha(0.0);
    t.surface = Color::hex(0xffffff).alpha(0.16);
    // Keep a matte slate RGB base because cpui's `Style::item` overrides alpha via `theme.muted.alpha(lit)`.
    t.muted = Color::hex(0x32323a);
    t.foreground = p.t1;
    t.muted_foreground = p.t3;
    t.border = p.hairline;
    t.border_strong = p.hairline_strong;
    t.accent = p.accent;
    t.selection = p.accent_wash;
    t.secondary = p.s4;
    t.secondary_foreground = p.t2;
    t.danger = p.danger;
    t.success = p.ok;
    t.warning = p.warn;
    t.shadow = Color::hex(0x000000).alpha(0.0);
    t
}

pub fn palette_for(is_dark: bool, preset: AccentPreset) -> Palette {
    palette_for_style(is_dark, preset, PanelStyle::Standard)
}

pub fn themes_for(mode: ThemeMode, preset: AccentPreset) -> (Theme, Theme) {
    themes_for_style(mode, preset, PanelStyle::Standard)
}

pub fn paper_theme(preset: AccentPreset) -> Theme {
    let p = paper_palette(preset);
    let mut t = Theme::light();
    t.background = p.s2;
    t.surface = p.s3;
    t.muted = p.s1;
    t.foreground = p.t1;
    t.muted_foreground = p.t3;
    t.border = p.hairline;
    t.border_strong = p.hairline_strong;
    t.accent = p.accent;
    t.accent_hover = p.accent_lift;
    t.accent_active = p.accent;
    t.accent_foreground = p.on_accent;
    t.secondary = p.s1;
    t.secondary_foreground = p.t2;
    t.danger = p.danger;
    t.danger_hover = p.danger;
    t.danger_active = p.danger;
    t.danger_foreground = Color::hex(0xffffff);
    t.success = p.ok;
    t.warning = p.warn;
    t.ring = p.accent.alpha(0.45);
    t.selection = p.accent_wash;
    t.shadow = Color::hex(0x000000).alpha(0.0);
    t.radius_sm = 5.0;
    t.radius = RADIUS_CONTROL;
    t.radius_lg = RADIUS_PANEL;
    t.row_height = 40.0;
    t.control_height_sm = 26.0;
    t.control_height = 30.0;
    t
}

pub fn ink_theme(preset: AccentPreset) -> Theme {
    let p = ink_palette(preset);
    let mut t = Theme::dark();
    t.background = p.s2;
    t.surface = p.s3;
    t.muted = p.s1;
    t.foreground = p.t1;
    t.muted_foreground = p.t3;
    t.border = p.hairline;
    t.border_strong = p.hairline_strong;
    t.accent = p.accent;
    t.accent_hover = p.accent_lift;
    t.accent_active = p.accent;
    t.accent_foreground = p.on_accent;
    t.secondary = p.s4;
    t.secondary_foreground = p.t2;
    t.danger = p.danger;
    t.danger_hover = p.danger;
    t.danger_active = p.danger;
    t.danger_foreground = Color::hex(0x1c0b07);
    t.success = p.ok;
    t.warning = p.warn;
    t.ring = p.accent.alpha(0.45);
    t.selection = p.accent_wash;
    t.shadow = Color::hex(0x000000).alpha(0.0);
    t.radius_sm = 5.0;
    t.radius = RADIUS_CONTROL;
    t.radius_lg = RADIUS_PANEL;
    t.row_height = 40.0;
    t.control_height_sm = 26.0;
    t.control_height = 30.0;
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glass_paper_theme_reports_light_luminance_and_mode_overrides_work() {
        assert!(!glass_paper_theme(AccentPreset::Indigo).is_dark());
        assert!(glass_ink_theme(AccentPreset::Indigo).is_dark());
        assert_ne!(
            glass_paper_theme(AccentPreset::Indigo).muted.alpha(1.0),
            Color::hex(0x000000)
        );
        assert_ne!(
            glass_ink_theme(AccentPreset::Indigo).muted.alpha(1.0),
            Color::hex(0x000000)
        );
        let (l, d) =
            themes_for_style(ThemeMode::Light, AccentPreset::Indigo, PanelStyle::LiquidGlass);
        assert!(!l.is_dark() && !d.is_dark());
        let (l, d) =
            themes_for_style(ThemeMode::Dark, AccentPreset::Indigo, PanelStyle::LiquidGlass);
        assert!(l.is_dark() && d.is_dark());
    }
}
