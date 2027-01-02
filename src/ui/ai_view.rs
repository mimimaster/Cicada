use std::collections::HashMap;

use cpui::{Color, Font, Rect, Scrollbar, Sizing, Style, Ui};
use cpui_icons::IconName;

use crate::contracts::{
    format_bytes, format_tokens, format_usd, local_day_int, now_unix_secs, shift_day_int,
    weekday_mon0, ymd_from_day_int, AiDomainTrafficSummary, AiEventRecord, AiGroupRow,
    AiHeatmapDay, AiLedgerSnapshot, AiReconcileReport, AiTimeRange,
};
use crate::ui::theme::{Palette, RADIUS_PANEL};
use crate::ui::vendor_icons::{render_vendor_icon, resolve_model_icon, resolve_tool_icon};
use crate::ui::widgets::{grouped_panel, hairline_divider, status_dot};

const PAGE_PAD_X: f32 = 18.0;
const ICON_SIZE: f32 = 14.0;
const HEATMAP_WEEKS: usize = 53;
const HEATMAP_ROWS: usize = 7;
const HEATMAP_LABEL_W: f32 = 20.0;
const HEATMAP_HEADER_H: f32 = 18.0;
const HEATMAP_GAP: f32 = 3.0;
const HEATMAP_EDGE_PAD: f32 = 4.0;
pub(crate) const HEATMAP_HOVER_SCALE: f32 = 1.3;
pub(crate) const HEATMAP_SELECT_SCALE: f32 = 1.2;
pub(crate) const HEAT_LEVEL_ALPHA: [f32; 5] = [0.06, 0.22, 0.44, 0.70, 0.95];
const LEDGER_BAR_W: f32 = 88.0;
const LEDGER_COL_W: f32 = 64.0;
const LEDGER_PCT_W: f32 = 44.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AiSubView {
    #[default]
    LocalTools,
    CustomDomains,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LedgerTab {
    #[default]
    Models,
    Tools,
}

#[derive(Debug, Default)]
pub struct AiViewState {
    pub sub_view: AiSubView,
    pub range: AiTimeRange,
    pub selected_day: Option<i32>,
    pub ledger_tab: LedgerTab,
    pub show_possible_pairs: bool,
    pub heatmap_rect: Rect,
    pub hovered_day: Option<i32>,
    pub hovered_ledger_row: Option<usize>,
}

pub enum AiAction {
    None,
    ChangeRange(AiTimeRange),
    SelectDay(Option<i32>),
    ScanNow { force_unpause: bool },
    OpenAiSettings,
    RecordDecision {
        local: Box<AiEventRecord>,
        domain: Box<AiEventRecord>,
        verdict: String,
    },
}

#[derive(Clone, Copy)]
struct AiColors {
    accent: Color,
    accent_wash: Color,
    input: Color,
    cache: Color,
    output: Color,
    heat: [Color; 5],
    heat_hover_zero: Color,
    tip_bg: Color,
    tip_fg: Color,
}

impl AiColors {
    fn for_theme(is_dark: bool, p: Palette) -> Self {
        Self {
            accent: p.accent,
            accent_wash: p.accent_wash,
            input: p.danger,
            cache: p.accent,
            output: p.down,
            heat: [
                p.t1.alpha(HEAT_LEVEL_ALPHA[0]),
                p.accent.alpha(HEAT_LEVEL_ALPHA[1]),
                p.accent.alpha(HEAT_LEVEL_ALPHA[2]),
                p.accent.alpha(HEAT_LEVEL_ALPHA[3]),
                p.accent.alpha(HEAT_LEVEL_ALPHA[4]),
            ],
            heat_hover_zero: p.t1.alpha(0.14),
            tip_bg: p.t1,
            tip_fg: if is_dark {
                Color::hex(0x18181b)
            } else {
                Color::hex(0xfcfbf9)
            },
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_ai_view(
    ui: &mut Ui<'_>,
    state: &mut AiViewState,
    ai_enabled: bool,
    paused_after_clear: bool,
    scanning: bool,
    local_ledger: &AiLedgerSnapshot,
    domain_ledger: &AiLedgerSnapshot,
    domain_traffic: &[AiDomainTrafficSummary],
    reconcile: Option<&AiReconcileReport>,
    last_error: Option<&str>,
    p: Palette,
) -> AiAction {
    let mut action = AiAction::None;
    let is_dark = ui.theme().is_dark();
    let colors = AiColors::for_theme(is_dark, p);

    ui.column()
        .style(Style::column().fill().pt(8.0).gap(10.0))
        .children(|ui| {
            // Fixed top header bar
            ui.row()
                .style(
                    Style::row()
                        .w_fill()
                        .px(PAGE_PAD_X)
                        .items_center()
                        .justify_between()
                        .gap(8.0),
                )
                .children(|ui| {
                    ui.row()
                        .style(Style::row().items_center().gap(8.0))
                        .children(|ui| {
                            let prev_sub = state.sub_view;
                            ui.segmented(&mut state.sub_view).small().children(|g| {
                                g.item(AiSubView::LocalTools, "本机工具");
                                g.item(AiSubView::CustomDomains, "自定义域名");
                            });
                            if state.sub_view != prev_sub {
                                state.hovered_day = None;
                                state.hovered_ledger_row = None;
                            }
                            let prev_range = state.range;
                            ui.segmented(&mut state.range).small().children(|g| {
                                g.item(AiTimeRange::Today, AiTimeRange::Today.label());
                                g.item(AiTimeRange::Days7, AiTimeRange::Days7.label());
                                g.item(AiTimeRange::Days30, AiTimeRange::Days30.label());
                                g.item(AiTimeRange::Days90, AiTimeRange::Days90.label());
                            });
                            if state.range != prev_range {
                                state.selected_day = None;
                                action = AiAction::ChangeRange(state.range);
                            }
                            if let Some(day) = state.selected_day {
                                let (_, m, d) = ymd_from_day_int(day);
                                if ui
                                    .button(format!("{m:02}/{d:02} ×"))
                                    .ghost()
                                    .small()
                                    .tooltip("清除单日筛选")
                                    .clicked()
                                {
                                    state.selected_day = None;
                                    action = AiAction::SelectDay(None);
                                }
                            }
                        });

                    ui.row()
                        .style(Style::row().items_center().gap(6.0))
                        .children(|ui| {
                            if paused_after_clear && ai_enabled {
                                if ui.button("恢复采集").primary().small().clicked() {
                                    action = AiAction::ScanNow {
                                        force_unpause: true,
                                    };
                                }
                            }
                            if scanning {
                                let _ = ui.button("扫描中").ghost().small().loading(true);
                            } else if ui
                                .button("")
                                .ghost()
                                .small()
                                .icon(IconName::Refresh)
                                .tooltip("立即扫描")
                                .clicked()
                            {
                                action = AiAction::ScanNow {
                                    force_unpause: false,
                                };
                            }
                            if ui
                                .button("")
                                .ghost()
                                .small()
                                .icon(IconName::Settings)
                                .tooltip("AI 统计设置")
                                .clicked()
                            {
                                action = AiAction::OpenAiSettings;
                            }
                        });
                });

            if !ai_enabled {
                ui.column()
                    .style(Style::column().w_fill().px(PAGE_PAD_X).pb(14.0))
                    .children(|ui| {
                        grouped_panel(ui, p, |ui| {
                            ui.row()
                                .style(
                                    Style::row()
                                        .w_fill()
                                        .px(14.0)
                                        .py(12.0)
                                        .items_center()
                                        .justify_between(),
                                )
                                .children(|ui| {
                                    ui.text("AI 统计已关闭").text_sm().text_color(p.t2);
                                    if ui.button("前往设置").small().clicked() {
                                        action = AiAction::OpenAiSettings;
                                    }
                                });
                        });
                    });
                return;
            }

            if let Some(err) = last_error.filter(|s| !s.is_empty()) {
                ui.column()
                    .style(Style::column().w_fill().px(PAGE_PAD_X))
                    .children(|ui| {
                        ui.row()
                            .style(
                                Style::row()
                                    .w_fill()
                                    .px(10.0)
                                    .py(6.0)
                                    .bg(p.danger_wash)
                                    .rounded(RADIUS_PANEL)
                                    .items_center()
                                    .gap(7.0),
                            )
                            .children(|ui| {
                                status_dot(ui, 6.0, p.danger);
                                ui.text(err).text_size(11.5).text_color(p.danger).truncate();
                            });
                    });
            }

            if let Some(rep) = reconcile {
                ui.column()
                    .style(Style::column().w_fill().px(PAGE_PAD_X))
                    .children(|ui| {
                        render_reconcile_strip(ui, state, rep, p, &mut action);
                    });
            }

            ui.scroll()
                .fill()
                .scrollbar(Scrollbar::Hover)
                .children(|ui| {
                    ui.column()
                        .style(
                            Style::column()
                                .w_fill()
                                .px(PAGE_PAD_X)
                                .pt(4.0)
                                .pb(16.0)
                                .gap(12.0),
                        )
                        .children(|ui| match state.sub_view {
                            AiSubView::LocalTools => {
                                render_hero_summary(ui, local_ledger, false, colors, p);
                                render_heatmap_card(
                                    ui,
                                    state,
                                    &local_ledger.heatmap,
                                    local_ledger.active_days,
                                    local_ledger.streak_days,
                                    colors,
                                    p,
                                    &mut action,
                                );
                                render_ledger_card(
                                    ui,
                                    state,
                                    &local_ledger.by_model,
                                    "工具",
                                    &local_ledger.by_source,
                                    colors,
                                    p,
                                );
                            }
                            AiSubView::CustomDomains => {
                                render_hero_summary(ui, domain_ledger, true, colors, p);
                                render_domain_traffic_section(ui, domain_traffic, p);
                                if !domain_ledger.by_model.is_empty()
                                    || !domain_ledger.by_source.is_empty()
                                {
                                    render_ledger_card(
                                        ui,
                                        state,
                                        &domain_ledger.by_model,
                                        "站点",
                                        &domain_ledger.by_source,
                                        colors,
                                        p,
                                    );
                                }
                            }
                        });
                });
        });

    action
}

/// Borderless hero metrics sitting directly on the page surface + single composition bar.
fn render_hero_summary(
    ui: &mut Ui<'_>,
    snap: &AiLedgerSnapshot,
    is_domain: bool,
    colors: AiColors,
    p: Palette,
) {
    let t = &snap.totals;
    let tok_total = t.total_tokens();
    let inp = t.input_tokens.max(0);
    let cache_all = t
        .cache_read_tokens
        .max(0)
        .saturating_add(t.cache_write_tokens.max(0));
    let out_all = t
        .output_tokens
        .max(0)
        .saturating_add(t.reasoning_tokens.max(0));

    let req_sub = t
        .request_count
        .map(|n| format!("{n} 次"))
        .unwrap_or_else(|| format!("{} 批", t.row_count));
    let cost_text = if t.cost_usd.is_some() {
        format_usd(t.cost_usd, t.unpriced_count)
    } else if t.unpriced_count > 0 {
        "未计价".to_string()
    } else {
        "—".to_string()
    };
    let cost_note = if is_domain && t.raw_quota.is_some() && t.cost_usd.is_none() {
        Some(format!("配额 {}", t.raw_quota.unwrap_or(0)))
    } else if t.unpriced_count > 0 {
        Some(format!("{} 未计价", t.unpriced_count))
    } else if snap.undated.total_tokens() > 0 {
        Some(format!("无日期 {}", format_tokens(snap.undated.total_tokens())))
    } else {
        None
    };
    let hit_txt = t
        .cache_hit_pct()
        .map(|v| format!("{v:.1}%"))
        .unwrap_or_else(|| "—".to_string());

    let sum_bar = inp.saturating_add(cache_all).saturating_add(out_all).max(1) as f32;
    let pct_in = (inp as f32 * 100.0 / sum_bar).clamp(0.0, 100.0);
    let pct_cr = (cache_all as f32 * 100.0 / sum_bar).clamp(0.0, 100.0);
    let pct_out = (out_all as f32 * 100.0 / sum_bar).clamp(0.0, 100.0);

    ui.column()
        .style(Style::column().w_fill().px(4.0).gap(11.0))
        .children(|ui| {
            // 3 primary numbers directly on page background
            ui.row()
                .style(Style::row().w_fill().items_end().gap(36.0).flex_wrap())
                .children(|ui| {
                    ui.column().style(Style::column().gap(2.0)).children(|ui| {
                        ui.text("总 Token").text_size(11.0).text_color(p.t3);
                        ui.row()
                            .style(Style::row().items_end().gap(7.0))
                            .children(|ui| {
                                ui.text(format_tokens(tok_total))
                                    .text_size(24.0)
                                    .font_semibold()
                                    .tabular_nums(true)
                                    .text_color(p.t1);
                                ui.text(req_sub)
                                    .text_size(11.0)
                                    .tabular_nums(true)
                                    .text_color(p.t3);
                            });
                    });

                    ui.column().style(Style::column().gap(2.0)).children(|ui| {
                        ui.text(if is_domain { "账单费用" } else { "估算费用" })
                            .text_size(11.0)
                            .text_color(p.t3);
                        ui.row()
                            .style(Style::row().items_end().gap(7.0))
                            .children(|ui| {
                                ui.text(cost_text)
                                    .text_size(24.0)
                                    .font_semibold()
                                    .tabular_nums(true)
                                    .text_color(p.t1);
                                if let Some(note) = cost_note {
                                    ui.text(note)
                                        .text_size(11.0)
                                        .tabular_nums(true)
                                        .text_color(p.t3);
                                }
                            });
                    });

                    ui.column().style(Style::column().gap(2.0)).children(|ui| {
                        ui.text("缓存命中").text_size(11.0).text_color(p.t3);
                        ui.text(hit_txt)
                            .text_size(24.0)
                            .font_semibold()
                            .tabular_nums(true)
                            .text_color(p.t1);
                    });
                });

            // Single 6px rounded composition bar + inline legend
            ui.column()
                .style(Style::column().w_fill().gap(6.0))
                .children(|ui| {
                    let track_bg = p.hover_wash;
                    let c_in = colors.input;
                    let c_cr = colors.cache;
                    let c_out = colors.output;
                    ui.canvas(Sizing::FILL, 6.0)
                        .pointer_events_none()
                        .paint(move |pt| {
                            let (w, h) = pt.size();
                            pt.rounded(Rect::new(0.0, 0.0, w, h), h * 0.5, track_bg);
                            if tok_total <= 0 {
                                return;
                            }
                            let segs = [
                                (inp as f32 / sum_bar, c_in),
                                (cache_all as f32 / sum_bar, c_cr),
                                (out_all as f32 / sum_bar, c_out),
                            ];
                            let mut x = 0.0;
                            let active_count = segs.iter().filter(|(f, _)| *f > 0.0).count();
                            let gap = if active_count > 1 { 1.5 } else { 0.0 };
                            for (idx, (frac, col)) in segs.iter().enumerate() {
                                if *frac <= 0.0 {
                                    continue;
                                }
                                let raw_w = if idx + 1 == segs.len() {
                                    (w - x).max(0.0)
                                } else {
                                    (w * *frac).max(3.0).min((w - x).max(0.0))
                                };
                                let draw_w = (raw_w - gap).max(1.5);
                                pt.rounded(Rect::new(x, 0.0, draw_w, h), h * 0.5, *col);
                                x += raw_w;
                            }
                        });

                    ui.row()
                        .style(Style::row().w_fill().items_center().gap(18.0).flex_wrap())
                        .children(|ui| {
                            comp_legend_item(ui, colors.input, "输入", inp, pct_in, p);
                            comp_legend_item(ui, colors.cache, "缓存", cache_all, pct_cr, p);
                            comp_legend_item(ui, colors.output, "输出", out_all, pct_out, p);
                        });
                });
        });
}

fn comp_legend_item(
    ui: &mut Ui<'_>,
    dot: Color,
    label: &str,
    tokens: i64,
    pct: f32,
    p: Palette,
) {
    ui.row()
        .style(Style::row().items_center().gap(5.0))
        .children(|ui| {
            status_dot(ui, 5.5, dot);
            ui.text(label).text_size(11.0).text_color(p.t3);
            ui.text(format_tokens(tokens))
                .text_size(11.5)
                .font_medium()
                .tabular_nums(true)
                .text_color(p.t1);
            ui.text(format!("{pct:.1}%"))
                .text_size(11.0)
                .tabular_nums(true)
                .text_color(p.t3);
        });
}

/// Borderless 53-week activity heatmap: subtle hover scale-up (no black stroke)
/// and floating token + request tooltip anchored to the hovered cell.
#[allow(clippy::too_many_arguments)]
fn render_heatmap_card(
    ui: &mut Ui<'_>,
    state: &mut AiViewState,
    heatmap: &[AiHeatmapDay],
    active_days: i64,
    streak_days: i64,
    colors: AiColors,
    p: Palette,
    action: &mut AiAction,
) {
    let today = local_day_int(now_unix_secs());
    let today_wd = weekday_mon0(today);
    let start_day = shift_day_int(today, -((HEATMAP_WEEKS as i32 - 1) * 7 + today_wd));

    let map: HashMap<i32, &AiHeatmapDay> = heatmap.iter().map(|d| (d.day, d)).collect();
    let max_val = heatmap
        .iter()
        .map(|d| d.total_tokens.max(0))
        .max()
        .unwrap_or(0);

    // Resolve hover cell before painting so scale & floating tooltip stay same-frame synced.
    let mut next_hover_day: Option<i32> = None;
    if state.heatmap_rect.w > HEATMAP_LABEL_W + HEATMAP_EDGE_PAD + 20.0 {
        let grid_w = (state.heatmap_rect.w - HEATMAP_LABEL_W - HEATMAP_EDGE_PAD).max(1.0);
        let pitch = grid_w / HEATMAP_WEEKS as f32;
        if let Some((px, py)) = ui.pointer() {
            let rx = px - (state.heatmap_rect.x + HEATMAP_LABEL_W);
            let ry = py - (state.heatmap_rect.y + HEATMAP_HEADER_H);
            if rx >= 0.0 && ry >= 0.0 && ry < HEATMAP_ROWS as f32 * pitch {
                let col = (rx / pitch) as i32;
                let row = (ry / pitch) as i32;
                if col >= 0
                    && col < HEATMAP_WEEKS as i32
                    && row >= 0
                    && row < HEATMAP_ROWS as i32
                {
                    let day = shift_day_int(start_day, col * 7 + row);
                    if day <= today {
                        next_hover_day = Some(day);
                    }
                }
            }
        }
    }
    state.hovered_day = next_hover_day;

    let est_grid_w = (state.heatmap_rect.w - HEATMAP_LABEL_W - HEATMAP_EDGE_PAD).max(640.0);
    let est_pitch = (est_grid_w / HEATMAP_WEEKS as f32).clamp(8.5, 16.0);
    let canvas_h = HEATMAP_HEADER_H + HEATMAP_ROWS as f32 * est_pitch + HEATMAP_EDGE_PAD;

    grouped_panel(ui, p, |ui| {
        ui.column()
            .style(Style::column().w_fill().px(14.0).pt(10.0).pb(10.0).gap(7.0))
            .children(|ui| {
                ui.row()
                    .style(Style::row().w_fill().items_center().justify_between().gap(8.0))
                    .children(|ui| {
                        ui.text("活跃度")
                            .text_size(12.0)
                            .font_semibold()
                            .text_color(p.t1);
                        ui.text(format!("{active_days} 天活跃 · 连续 {streak_days} 天"))
                            .text_size(11.0)
                            .tabular_nums(true)
                            .text_color(p.t3);
                    });

                let mut cell_vals = vec![0_i64; HEATMAP_WEEKS * HEATMAP_ROWS];
                let mut cell_reqs: Vec<Option<i64>> = vec![None; HEATMAP_WEEKS * HEATMAP_ROWS];
                let mut cell_days = vec![0_i32; HEATMAP_WEEKS * HEATMAP_ROWS];
                for col in 0..HEATMAP_WEEKS {
                    for row in 0..HEATMAP_ROWS {
                        let idx = col * HEATMAP_ROWS + row;
                        let day = shift_day_int(start_day, (col * 7 + row) as i32);
                        cell_days[idx] = day;
                        if let Some(entry) = map.get(&day) {
                            cell_vals[idx] = entry.total_tokens.max(0);
                            cell_reqs[idx] = entry.request_count;
                        }
                    }
                }
                let selected_day = state.selected_day;
                let hovered_day = state.hovered_day;
                let heat = colors.heat;
                let label_col = p.t3;

                let resp = ui
                    .canvas(Sizing::FILL, canvas_h)
                    .track_pointer()
                    .paint(move |pt| {
                        let (w, _) = pt.size();
                        if w <= HEATMAP_LABEL_W + HEATMAP_EDGE_PAD + 40.0 {
                            return;
                        }
                        let grid_w = w - HEATMAP_LABEL_W - HEATMAP_EDGE_PAD;
                        let pitch = grid_w / HEATMAP_WEEKS as f32;
                        let cell_s = (pitch - HEATMAP_GAP).max(4.0);
                        let radius = (cell_s * 0.24).clamp(1.5, 3.0);
                        let font = Font::ui(10.0);

                        // Weekday labels (`一`, `三`, `五`).
                        for (row, lbl) in [(0usize, "一"), (2, "三"), (4, "五")] {
                            let y = HEATMAP_HEADER_H + row as f32 * pitch + (cell_s - 10.0) * 0.5;
                            pt.text(font, (0.0, y), lbl, label_col);
                        }

                        // Month labels; skip `col == 0` when late in the month so `1月` renders cleanly.
                        let mut prev_month = -1;
                        let mut last_label_x = -60.0_f32;
                        for col in 0..HEATMAP_WEEKS {
                            let d0 = cell_days[col * HEATMAP_ROWS];
                            let (_, m, d) = ymd_from_day_int(d0);
                            if (col == 0 || d <= 7) && m != prev_month {
                                let skip_dec_edge = col == 0 && d > 24;
                                let x = HEATMAP_LABEL_W + col as f32 * pitch;
                                if !skip_dec_edge && x - last_label_x >= 30.0 {
                                    pt.text(font, (x, 0.0), format!("{m}月"), label_col);
                                    last_label_x = x;
                                }
                                prev_month = m;
                            }
                        }

                        // Pass 1: base cells
                        let mut hover_cell: Option<(f32, f32, usize, i32, i64, Option<i64>)> = None;
                        let mut select_cell: Option<(f32, f32)> = None;
                        for col in 0..HEATMAP_WEEKS {
                            for row in 0..HEATMAP_ROWS {
                                let idx = col * HEATMAP_ROWS + row;
                                let day = cell_days[idx];
                                if day > today {
                                    continue;
                                }
                                let v = cell_vals[idx];
                                let lvl = heatmap_level(v, max_val);
                                let x = HEATMAP_LABEL_W + col as f32 * pitch;
                                let y = HEATMAP_HEADER_H + row as f32 * pitch;
                                if hovered_day == Some(day) {
                                    hover_cell = Some((x, y, lvl, day, v, cell_reqs[idx]));
                                    continue;
                                }
                                if selected_day == Some(day) {
                                    select_cell = Some((x, y));
                                    continue;
                                }
                                pt.rounded(Rect::new(x, y, cell_s, cell_s), radius, heat[lvl]);
                            }
                        }

                        // Pass 2: selected cell (scaled gently, no black stroke)
                        if let Some((x, y)) = select_cell {
                            let scaled = cell_s * HEATMAP_SELECT_SCALE;
                            let dx = (scaled - cell_s) * 0.5;
                            pt.rounded(
                                Rect::new(x - dx, y - dx, scaled, scaled),
                                radius + 0.5,
                                colors.accent,
                            );
                        }

                        // Pass 3: hovered cell (scaled gently, no black stroke) + floating tooltip
                        if let Some((x, y, lvl, day, v, reqs_opt)) = hover_cell {
                            let scaled = cell_s * HEATMAP_HOVER_SCALE;
                            let dx = (scaled - cell_s) * 0.5;
                            let hover_col = if selected_day == Some(day) {
                                colors.accent
                            } else if lvl == 0 {
                                colors.heat_hover_zero
                            } else {
                                colors
                                    .accent
                                    .alpha((HEAT_LEVEL_ALPHA[lvl] + 0.12).min(1.0))
                            };
                            pt.rounded(
                                Rect::new(x - dx, y - dx, scaled, scaled),
                                radius + 0.6,
                                hover_col,
                            );

                            let (yr, mo, dy) = ymd_from_day_int(day);
                            let req_str = match reqs_opt {
                                Some(n) => format!("{n} 次"),
                                None if v == 0 => "0 次".to_string(),
                                None => "—".to_string(),
                            };
                            let tip_text = format!(
                                "{yr}-{mo:02}-{dy:02} · {} Token · {req_str}",
                                format_tokens(v)
                            );
                            let tip_font = Font::ui(10.5);
                            let text_w = pt.measure(tip_font, &tip_text);
                            let tip_w = text_w + 14.0;
                            let tip_h = 20.0;
                            let tip_x = (x + cell_s * 0.5 - tip_w * 0.5)
                                .clamp(HEATMAP_LABEL_W, (w - tip_w - 2.0).max(HEATMAP_LABEL_W));
                            let above_y = y - tip_h - 6.0;
                            let tip_y = if above_y >= 0.0 {
                                above_y
                            } else {
                                y + cell_s + 6.0
                            };
                            pt.rounded(Rect::new(tip_x, tip_y, tip_w, tip_h), 5.0, colors.tip_bg);
                            pt.text(tip_font, (tip_x + 7.0, tip_y + 3.5), tip_text, colors.tip_fg);
                        }
                    });
                state.heatmap_rect = resp.rect();

                if resp.clicked() {
                    if let Some(day) = state.hovered_day {
                        let next = if state.selected_day == Some(day) {
                            None
                        } else {
                            Some(day)
                        };
                        state.selected_day = next;
                        *action = AiAction::SelectDay(next);
                    }
                }
            });
    });
}

pub(crate) fn heatmap_level(val: i64, max_val: i64) -> usize {
    if val <= 0 || max_val <= 0 {
        return 0;
    }
    let ratio = val as f64 / max_val as f64;
    if ratio < 0.18 {
        1
    } else if ratio < 0.42 {
        2
    } else if ratio < 0.72 {
        3
    } else {
        4
    }
}

/// Unified borderless ledger table switching between `模型` and `工具`/`站点`,
/// displaying stacked usage bar, input, cache, output, total tokens, share, and cost.
fn render_ledger_card(
    ui: &mut Ui<'_>,
    state: &mut AiViewState,
    models: &[AiGroupRow],
    tool_label: &str,
    tools: &[AiGroupRow],
    colors: AiColors,
    p: Palette,
) {
    let prev_tab = state.ledger_tab;
    grouped_panel(ui, p, |ui| {
        ui.column()
            .style(Style::column().w_fill().px(14.0).pt(10.0).pb(10.0).gap(6.0))
            .children(|ui| {
                ui.row()
                    .style(Style::row().w_fill().items_center().justify_between())
                    .children(|ui| {
                        ui.segmented(&mut state.ledger_tab).small().children(|g| {
                            g.item(LedgerTab::Models, "模型");
                            g.item(LedgerTab::Tools, tool_label);
                        });
                    });
                if state.ledger_tab != prev_tab {
                    state.hovered_ledger_row = None;
                }

                let is_models = state.ledger_tab == LedgerTab::Models;
                let rows = if is_models { models } else { tools };

                if rows.is_empty() {
                    ui.row()
                        .style(Style::row().w_fill().px(6.0).py(12.0))
                        .children(|ui| {
                            ui.text("暂无记录").text_size(11.5).text_color(p.t3);
                        });
                    return;
                }

                // Column header row
                ui.row()
                    .style(Style::row().w_fill().px(6.0).pt(2.0).pb(2.0).gap(10.0))
                    .children(|ui| {
                        ui.row().style(Style::row().fill());
                        ui.row().style(Style::row().w(LEDGER_BAR_W));
                        ledger_header_cell(ui, LEDGER_COL_W, "输入", p);
                        ledger_header_cell(ui, LEDGER_COL_W, "缓存", p);
                        ledger_header_cell(ui, LEDGER_COL_W, "输出", p);
                        ledger_header_cell(ui, LEDGER_COL_W, "总计", p);
                        ledger_header_cell(ui, LEDGER_PCT_W, "占比", p);
                        ledger_header_cell(ui, LEDGER_COL_W, "费用", p);
                    });

                let sum_tok: i64 = rows
                    .iter()
                    .map(|r| r.totals.total_tokens().max(0))
                    .sum::<i64>()
                    .max(1);
                let max_tok: i64 = rows
                    .iter()
                    .map(|r| r.totals.total_tokens().max(0))
                    .max()
                    .unwrap_or(1)
                    .max(1);

                let mut next_hover: Option<usize> = None;
                for (i, row) in rows.iter().enumerate() {
                    if render_ledger_row(
                        ui,
                        row,
                        is_models,
                        state.hovered_ledger_row == Some(i),
                        sum_tok,
                        max_tok,
                        colors,
                        p,
                    ) {
                        next_hover = Some(i);
                    }
                }
                state.hovered_ledger_row = next_hover;
            });
    });
}

fn ledger_header_cell(ui: &mut Ui<'_>, width: f32, label: &str, p: Palette) {
    ui.row()
        .style(Style::row().w(width).justify_end())
        .children(|ui| {
            ui.text(label).text_size(11.0).text_color(p.t3);
        });
}

fn ledger_value_cell(
    ui: &mut Ui<'_>,
    width: f32,
    text: String,
    color: Color,
    medium: bool,
) {
    ui.row()
        .style(Style::row().w(width).justify_end())
        .children(|ui| {
            let t = ui
                .text(text)
                .text_size(11.5)
                .tabular_nums(true)
                .text_color(color);
            if medium {
                t.font_medium();
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn render_ledger_row(
    ui: &mut Ui<'_>,
    row: &AiGroupRow,
    is_models: bool,
    hovered: bool,
    sum_tok: i64,
    max_tok: i64,
    colors: AiColors,
    p: Palette,
) -> bool {
    let inp = row.totals.input_tokens.max(0);
    let cache = row
        .totals
        .cache_read_tokens
        .max(0)
        .saturating_add(row.totals.cache_write_tokens.max(0));
    let out = row
        .totals
        .output_tokens
        .max(0)
        .saturating_add(row.totals.reasoning_tokens.max(0));
    let tot = row.totals.total_tokens().max(0);
    let pct = tot as f32 * 100.0 / sum_tok as f32;
    let bar_frac = (tot as f32 / max_tok as f32).clamp(0.0, 1.0);

    let (cost_txt, cost_muted) = if row.totals.cost_usd.is_some() {
        (
            format_usd(row.totals.cost_usd, row.totals.unpriced_count),
            false,
        )
    } else if row.totals.unpriced_count > 0 {
        ("未计价".to_string(), true)
    } else {
        ("—".to_string(), true)
    };

    let icon = if is_models {
        resolve_model_icon(&row.provider, &row.key)
    } else {
        resolve_tool_icon(&row.key)
    };

    let mut row_style = Style::row()
        .w_fill()
        .min_h(28.0)
        .px(6.0)
        .rounded(6.0)
        .items_center()
        .gap(10.0);
    if hovered {
        row_style = row_style.bg(p.hover_wash);
    }

    let (_, resp) = ui.row().style(row_style).children_with_response(|ui| {
        // Icon + Name
        ui.row()
            .style(Style::row().fill().items_center().gap(7.0))
            .children(|ui| {
                render_vendor_icon(
                    ui,
                    icon,
                    &row.label,
                    ICON_SIZE,
                    p.t2,
                    colors.accent_wash,
                    colors.accent,
                );
                ui.text(&row.label)
                    .text_size(12.0)
                    .font_medium()
                    .text_color(p.t1)
                    .truncate();
            });

        // Stacked mini composition bar (length = relative volume, color = input/cache/output)
        let track_bg = p.hover_wash;
        let c_in = colors.input;
        let c_cr = colors.cache;
        let c_out = colors.output;
        ui.canvas(LEDGER_BAR_W, 6.0)
            .pointer_events_none()
            .paint(move |pt| {
                let (w, h) = pt.size();
                pt.rounded(Rect::new(0.0, 0.0, w, h), h * 0.5, track_bg);
                if tot <= 0 {
                    return;
                }
                let fill_w = (w * bar_frac).max(4.0);
                let tot_f = tot as f32;
                let segs = [
                    (inp as f32 / tot_f, c_in),
                    (cache as f32 / tot_f, c_cr),
                    (out as f32 / tot_f, c_out),
                ];
                let mut x = 0.0;
                for (idx, (frac, col)) in segs.iter().enumerate() {
                    if *frac <= 0.0 {
                        continue;
                    }
                    let sw = if idx + 1 == segs.len() {
                        (fill_w - x).max(0.0)
                    } else {
                        (fill_w * *frac).max(1.5).min((fill_w - x).max(0.0))
                    };
                    let gap = if x + sw < fill_w - 0.5 { 1.0 } else { 0.0 };
                    let dw = (sw - gap).max(1.0);
                    pt.rounded(Rect::new(x, 0.0, dw, h), h * 0.5, *col);
                    x += sw;
                }
            });

        ledger_value_cell(ui, LEDGER_COL_W, format_tokens(inp), p.t2, false);
        ledger_value_cell(ui, LEDGER_COL_W, format_tokens(cache), p.t2, false);
        ledger_value_cell(ui, LEDGER_COL_W, format_tokens(out), p.t2, false);
        ledger_value_cell(ui, LEDGER_COL_W, format_tokens(tot), p.t1, true);
        ledger_value_cell(ui, LEDGER_PCT_W, format!("{pct:.0}%"), p.t3, false);
        ledger_value_cell(
            ui,
            LEDGER_COL_W,
            cost_txt,
            if cost_muted { p.t3 } else { p.t1 },
            !cost_muted,
        );
    });

    resp.hovered()
}

fn render_reconcile_strip(
    ui: &mut Ui<'_>,
    state: &mut AiViewState,
    rep: &AiReconcileReport,
    p: Palette,
    action: &mut AiAction,
) {
    grouped_panel(ui, p, |ui| {
        ui.row()
            .style(
                Style::row()
                    .w_fill()
                    .px(12.0)
                    .py(7.0)
                    .items_center()
                    .justify_between()
                    .gap(10.0),
            )
            .children(|ui| {
                ui.row()
                    .style(Style::row().items_center().gap(14.0))
                    .children(|ui| {
                        let ref_text = if rep.net_min_tokens == rep.net_max_tokens {
                            format_tokens(rep.net_max_tokens)
                        } else {
                            format!(
                                "{} ~ {}",
                                format_tokens(rep.net_min_tokens),
                                format_tokens(rep.net_max_tokens)
                            )
                        };
                        ui.row()
                            .style(Style::row().items_center().gap(5.0))
                            .children(|ui| {
                                ui.text("合计参考").text_size(10.5).text_color(p.t3);
                                ui.text(ref_text)
                                    .text_size(12.0)
                                    .font_semibold()
                                    .text_color(p.t1);
                            });
                        ui.row()
                            .style(Style::row().items_center().gap(5.0))
                            .children(|ui| {
                                ui.text("重复").text_size(10.5).text_color(p.t3);
                                ui.text(format!(
                                    "{} ({} 笔)",
                                    format_tokens(rep.confirmed_deduct_tokens),
                                    rep.confirmed_count
                                ))
                                .text_size(11.5)
                                .text_color(p.ok);
                            });
                        ui.row()
                            .style(Style::row().items_center().gap(5.0))
                            .children(|ui| {
                                ui.text("可能重复").text_size(10.5).text_color(p.t3);
                                ui.text(format!(
                                    "{} ({} 对)",
                                    format_tokens(rep.possible_deduct_max_tokens),
                                    rep.possible_pairs.len()
                                ))
                                .text_size(11.5)
                                .text_color(if rep.possible_pairs.is_empty() {
                                    p.t2
                                } else {
                                    p.warn
                                });
                            });
                        if rep.incomplete_scope {
                            ui.text("范围不完整").text_size(10.5).text_color(p.warn);
                        }
                    });

                if !rep.possible_pairs.is_empty() {
                    let label = if state.show_possible_pairs {
                        "收起"
                    } else {
                        "核对"
                    };
                    if ui.button(label).ghost().small().clicked() {
                        state.show_possible_pairs = !state.show_possible_pairs;
                    }
                }
            });

        if state.show_possible_pairs && !rep.possible_pairs.is_empty() {
            for pair in rep.possible_pairs.iter().take(30) {
                hairline_divider(ui, p);
                ui.row()
                    .style(
                        Style::row()
                            .w_fill()
                            .px(12.0)
                            .py(6.0)
                            .items_center()
                            .justify_between()
                            .gap(10.0),
                    )
                    .children(|ui| {
                        ui.row()
                            .style(Style::row().fill().items_center().gap(8.0))
                            .children(|ui| {
                                ui.column()
                                    .style(Style::column().fill().gap(1.0))
                                    .children(|ui| {
                                        ui.text(format!(
                                            "{} · {}",
                                            pair.local.source_label, pair.local.model_raw
                                        ))
                                        .text_size(11.5)
                                        .text_color(p.t1)
                                        .truncate();
                                        ui.text(format!(
                                            "入 {} · 出 {} · 思 {}",
                                            format_tokens(
                                                pair.local.input_tokens
                                                    + pair.local.cache_read_tokens
                                            ),
                                            format_tokens(pair.local.output_tokens),
                                            format_tokens(pair.local.reasoning_tokens),
                                        ))
                                        .text_size(10.5)
                                        .text_color(p.t3);
                                    });
                                ui.text(format!("{:+}s", pair.ts_diff_secs))
                                    .text_size(10.5)
                                    .text_color(p.t3);
                                ui.column()
                                    .style(Style::column().fill().gap(1.0))
                                    .children(|ui| {
                                        ui.text(format!(
                                            "{} · {}",
                                            pair.domain.source_label, pair.domain.model_raw
                                        ))
                                        .text_size(11.5)
                                        .text_color(p.t1)
                                        .truncate();
                                        ui.text(format!(
                                            "入 {} · 出 {} · {}",
                                            format_tokens(
                                                pair.domain.input_tokens
                                                    + pair.domain.cache_read_tokens
                                            ),
                                            format_tokens(pair.domain.output_tokens),
                                            pair.reason,
                                        ))
                                        .text_size(10.5)
                                        .text_color(p.t3);
                                    });
                            });
                        ui.row()
                            .style(Style::row().items_center().gap(5.0))
                            .children(|ui| {
                                if ui.button("重复").small().clicked() {
                                    *action = AiAction::RecordDecision {
                                        local: Box::new(pair.local.clone()),
                                        domain: Box::new(pair.domain.clone()),
                                        verdict: "duplicate".to_string(),
                                    };
                                }
                                if ui.button("独立").ghost().small().clicked() {
                                    *action = AiAction::RecordDecision {
                                        local: Box::new(pair.local.clone()),
                                        domain: Box::new(pair.domain.clone()),
                                        verdict: "separate".to_string(),
                                    };
                                }
                            });
                    });
            }
        }
    });
}

fn render_domain_traffic_section(
    ui: &mut Ui<'_>,
    traffic: &[AiDomainTrafficSummary],
    p: Palette,
) {
    ui.column()
        .style(Style::column().w_fill().gap(4.0))
        .children(|ui| {
            ui.row()
                .style(
                    Style::row()
                        .w_fill()
                        .px(4.0)
                        .pt(2.0)
                        .justify_between(),
                )
                .children(|ui| {
                    ui.text("出口流量")
                        .text_size(11.0)
                        .font_semibold()
                        .text_color(p.t2);
                    ui.text("保留 30 天").text_size(10.5).text_color(p.t3);
                });
            grouped_panel(ui, p, |ui| {
                if traffic.is_empty() {
                    ui.row()
                        .style(Style::row().w_fill().p(12.0).justify_center())
                        .children(|ui| {
                            ui.text("尚未配置自定义监控域名")
                                .text_size(11.5)
                                .text_color(p.t3);
                        });
                    return;
                }
                for (idx, item) in traffic.iter().enumerate() {
                    if idx > 0 {
                        hairline_divider(ui, p);
                    }
                    ui.column()
                        .style(Style::column().w_fill().px(12.0).py(7.0).gap(4.0))
                        .children(|ui| {
                            ui.row()
                                .style(
                                    Style::row()
                                        .w_fill()
                                        .justify_between()
                                        .items_center()
                                        .gap(8.0),
                                )
                                .children(|ui| {
                                    ui.row()
                                        .style(Style::row().items_center().gap(7.0))
                                        .children(|ui| {
                                            render_vendor_icon(
                                                ui,
                                                resolve_tool_icon("domain:"),
                                                &item.label,
                                                ICON_SIZE,
                                                p.t1,
                                                p.accent_wash,
                                                p.accent,
                                            );
                                            ui.text(&item.label)
                                                .text_size(12.0)
                                                .font_medium()
                                                .text_color(p.t1);
                                            ui.text(&item.domain_pattern)
                                                .text_size(10.5)
                                                .text_color(p.t3);
                                        });
                                    ui.text(format!(
                                        "↑ {} · ↓ {} · {} 连接",
                                        format_bytes(item.up_bytes),
                                        format_bytes(item.down_bytes),
                                        item.conn_count
                                    ))
                                    .text_size(11.0)
                                    .text_color(p.t2);
                                });
                            if !item.apps.is_empty() {
                                ui.row()
                                    .style(Style::row().w_fill().gap(10.0).flex_wrap())
                                    .children(|ui| {
                                        for app in item.apps.iter().take(8) {
                                            ui.text(format!(
                                                "{} {}",
                                                app.display_name,
                                                format_bytes(app.up_bytes + app.down_bytes)
                                            ))
                                            .text_size(10.5)
                                            .text_color(p.t3);
                                        }
                                    });
                            }
                        });
                }
            });
        });
}


