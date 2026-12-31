use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use cpui::{Bitmap, Color, Rect, Style, Ui};

use crate::contracts::{DelayStatus, ProxiesSnapshot, ProxyGroup, ProxyMode};
pub use crate::contracts::{is_info_node_name, protocol_badge_text};
use crate::ui::theme::{Palette, RADIUS_PANEL};

const BRAND_MARK_PNG: &[u8] = include_bytes!("../../assets/brand-mark-64.png");

fn tinted_brand_mark(color: Color) -> Option<Bitmap> {
    static BASE: OnceLock<Option<Bitmap>> = OnceLock::new();
    static CACHE: OnceLock<Mutex<HashMap<[u8; 4], Bitmap>>> = OnceLock::new();

    let base = BASE
        .get_or_init(|| Bitmap::from_png(BRAND_MARK_PNG).ok())
        .as_ref()?;
    let r = (color.r.clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (color.g.clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (color.b.clamp(0.0, 1.0) * 255.0).round() as u8;
    let a = (color.a.clamp(0.0, 1.0) * 255.0).round() as u8;
    let key = [r, g, b, a];

    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(bmp) = guard.get(&key) {
            return Some(bmp.clone());
        }
    }

    let (w, h) = base.size();
    let src = base.rgba();
    let mut out = Vec::with_capacity(src.len());
    for px in src.as_chunks::<4>().0 {
        let out_a = ((u16::from(px[3]) * u16::from(a) + 127) / 255) as u8;
        out.extend_from_slice(&[r, g, b, out_a]);
    }
    let bmp = Bitmap::from_rgba(w, h, out)?;
    if let Ok(mut guard) = cache.lock() {
        // Bound cache to active theme variants so cycling themes never accumulates bitmaps.
        if guard.len() >= 4 {
            guard.clear();
        }
        guard.insert(key, bmp.clone());
    }
    Some(bmp)
}

/// Crisp polished C + cicada-wing brand mark tinted dynamically to the active UI foreground color.
pub fn cicada_mark(ui: &mut Ui<'_>, size: f32, color: Color) {
    if let Some(bmp) = tinted_brand_mark(color) {
        ui.image(&bmp).size(size, size);
    }
}

/// Small solid status dot (kernel state / active node indicator).
pub fn status_dot(ui: &mut Ui<'_>, size: f32, color: Color) {
    ui.canvas(size, size).pointer_events_none().paint(|pt| {
        pt.rounded(Rect::new(0.0, 0.0, size, size), size * 0.5, color);
    });
}

/// Delay color (<150ms ok, <400ms warn, >=400ms amber danger, timeout coral-red).
pub fn delay_color(status: DelayStatus, p: Palette) -> Color {
    match status {
        DelayStatus::Ok(ms) if ms < 150 => p.ok,
        DelayStatus::Ok(ms) if ms < 400 => p.warn,
        DelayStatus::Ok(_) => p.danger,
        DelayStatus::Timeout => p.timeout,
        DelayStatus::Untested => p.t3.alpha(0.42),
    }
}

/// Magpie-style compact 3-bar signal strength indicator (or minimal linear `×` on timeout).
pub fn signal_bars(ui: &mut Ui<'_>, status: DelayStatus, testing: bool, p: Palette) {
    if !testing && status.is_timeout() {
        ui.canvas(12.0, 11.0).pointer_events_none().paint(|pt| {
            let color = p.timeout;
            pt.line((2.5, 2.0), (9.5, 9.0), 1.35, color);
            pt.line((9.5, 2.0), (2.5, 9.0), 1.35, color);
        });
        return;
    }
    let active_bars = if testing {
        0
    } else {
        match status {
            DelayStatus::Ok(ms) if ms < 150 => 3,
            DelayStatus::Ok(ms) if ms < 400 => 2,
            DelayStatus::Ok(_) => 1,
            DelayStatus::Untested | DelayStatus::Timeout => 0,
        }
    };
    let lit = delay_color(status, p);
    let dim = p.t3.alpha(0.24);
    ui.canvas(14.0, 11.0).pointer_events_none().paint(|pt| {
        let bw = 2.6_f32;
        let gap = 2.2_f32;
        let heights = [4.0_f32, 7.2_f32, 10.4_f32];
        for (i, bh) in heights.into_iter().enumerate() {
            let x = i as f32 * (bw + gap);
            let y = 11.0 - bh;
            let color = if i < active_bars { lit } else { dim };
            pt.rounded(Rect::new(x, y, bw, bh), 1.0, color);
        }
    });
}

/// Ultra-faint 1px horizontal divider inside grouped flat panels (Magpie style).
pub fn hairline_divider(ui: &mut Ui<'_>, p: Palette) {
    ui.canvas(cpui::Sizing::FILL, 1.0)
        .pointer_events_none()
        .paint(|pt| {
            let (w, _) = pt.size();
            pt.line((0.0, 0.5), (w, 0.5), 1.0, p.hairline);
        });
}

/// Flat borderless grouped panel (`s3`, continuous subtle rounding).
pub fn grouped_panel(ui: &mut Ui<'_>, p: Palette, children: impl FnOnce(&mut Ui<'_>)) {
    ui.column()
        .style(Style::column().w_fill().bg(p.s3).rounded(RADIUS_PANEL))
        .children(children);
}

/// Magpie-style single-row setting item with crisp alignment.
pub fn setting_row(ui: &mut Ui<'_>, p: Palette, label: &str, right: impl FnOnce(&mut Ui<'_>)) {
    ui.row()
        .style(
            Style::row()
                .w_fill()
                .min_h(48.0)
                .px(16.0)
                .py(10.0)
                .items_center()
                .justify_between()
                .gap(16.0),
        )
        .children(|ui| {
            ui.text(label).text_sm().text_color(p.t1);
            ui.row()
                .style(Style::row().items_center().gap(8.0))
                .children(right);
        });
}

/// Compact Chinese group type tag (zero allocations).
pub fn group_type_label(raw: &str) -> &'static str {
    if raw.eq_ignore_ascii_case("selector") {
        "手动"
    } else if raw.eq_ignore_ascii_case("urltest") {
        "自动"
    } else if raw.eq_ignore_ascii_case("fallback") {
        "回退"
    } else if raw.eq_ignore_ascii_case("loadbalance") {
        "均衡"
    } else if raw.eq_ignore_ascii_case("relay") {
        "链式"
    } else {
        "策略"
    }
}

/// Filters and sorts visible strategy groups consistently across main view and tray popover:
/// `GLOBAL` first in Global mode, then `Selector` (manual), `URLTest`, `Fallback`, `LoadBalance`.
pub fn sorted_visible_groups(
    proxies: &ProxiesSnapshot,
    mode: ProxyMode,
) -> Vec<&ProxyGroup> {
    let mut visible: Vec<&ProxyGroup> = proxies
        .groups
        .iter()
        .filter(|g| mode == ProxyMode::Global || g.name != "GLOBAL")
        .collect();
    visible.sort_by_key(|g| {
        let rank = if mode == ProxyMode::Global && g.name == "GLOBAL" {
            0
        } else if g.group_type.eq_ignore_ascii_case("selector") {
            1
        } else if g.group_type.eq_ignore_ascii_case("urltest") {
            2
        } else if g.group_type.eq_ignore_ascii_case("fallback") {
            3
        } else if g.group_type.eq_ignore_ascii_case("loadbalance") {
            4
        } else {
            5
        };
        (rank, g.name.as_str())
    });
    visible
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_groups_with_selector_first_and_global_only_in_global_mode() {
        let snap = ProxiesSnapshot {
            groups: vec![
                ProxyGroup {
                    name: "故障转移".to_string(),
                    group_type: "Fallback".to_string(),
                    ..Default::default()
                },
                ProxyGroup {
                    name: "自动选择".to_string(),
                    group_type: "URLTest".to_string(),
                    ..Default::default()
                },
                ProxyGroup {
                    name: "主策略".to_string(),
                    group_type: "Selector".to_string(),
                    ..Default::default()
                },
                ProxyGroup {
                    name: "GLOBAL".to_string(),
                    group_type: "Selector".to_string(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let rule_names: Vec<&str> = sorted_visible_groups(&snap, ProxyMode::Rule)
            .into_iter()
            .map(|g| g.name.as_str())
            .collect();
        assert_eq!(rule_names, vec!["主策略", "自动选择", "故障转移"]);

        let global_names: Vec<&str> = sorted_visible_groups(&snap, ProxyMode::Global)
            .into_iter()
            .map(|g| g.name.as_str())
            .collect();
        assert_eq!(
            global_names,
            vec!["GLOBAL", "主策略", "自动选择", "故障转移"]
        );
    }

    #[test]
    fn detects_airport_info_nodes() {
        assert!(is_info_node_name("剩余流量：47.25 GB"));
        assert!(is_info_node_name("套餐到期：2027-01-12"));
        assert!(is_info_node_name("Expire: 2027-01-12"));
        assert!(!is_info_node_name("OCI-Chuncheon-HY2"));
        assert!(!is_info_node_name("🇯🇵 日本直连01"));
    }
}
