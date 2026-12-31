use std::collections::HashMap;
use std::net::IpAddr;

use cpui::{Bitmap, Color, Rect, Scrollbar, Sizing, Style, Ui};
use cpui_icons::IconName;

use crate::contracts::{
    contains_ignore_ascii_case, format_bucket_label, format_bytes, format_bytes_compact,
    AppDetailData, AppRankingRow, BucketGranularity, RouteBreakdownRow, RouteFilter, TimeRange,
    TimelineData,
};
use crate::ui::chart::{
    traffic_chart, update_traffic_chart_hover, TrafficChartState, TrafficChartStyle,
};
use crate::ui::theme::{Palette, RADIUS_CARD, RADIUS_PANEL};
use crate::ui::widgets::{hairline_divider, status_dot};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DetailTab {
    #[default]
    Hosts,
    Routes,
    SubProcesses,
}

#[derive(Debug)]
pub struct TrafficViewState {
    pub range: TimeRange,
    pub route_filter: RouteFilter,
    pub selected_bucket: Option<i64>,
    pub selected_app_id: Option<i64>,
    pub split_width: f32,
    pub chart_style: TrafficChartStyle,
    pub detail_tab: DetailTab,
    pub app_search: String,
    pub host_search: String,
    pub main_chart: TrafficChartState,
    pub hovered_app_id: Option<i64>,
    pub hovered_host_idx: Option<usize>,
    pub hovered_sub_idx: Option<usize>,
}

impl Default for TrafficViewState {
    fn default() -> Self {
        Self {
            range: TimeRange::default(),
            route_filter: RouteFilter::default(),
            selected_bucket: None,
            selected_app_id: None,
            split_width: 340.0,
            chart_style: TrafficChartStyle::default(),
            detail_tab: DetailTab::default(),
            app_search: String::new(),
            host_search: String::new(),
            main_chart: TrafficChartState::default(),
            hovered_app_id: None,
            hovered_host_idx: None,
            hovered_sub_idx: None,
        }
    }
}

pub enum TrafficAction {
    None,
    Reload,
    SelectApp(i64),
    CopyRule(String),
}

struct SummaryMetrics {
    volume_label: &'static str,
    total_bytes: u64,
    total_up: u64,
    total_down: u64,
    proxy_pct: u32,
    proxy_ratio: f32,
    app_count: usize,
    conn_count: u64,
    peak_label: String,
    peak_bytes: u64,
}

pub fn render_traffic_view(
    ui: &mut Ui<'_>,
    state: &mut TrafficViewState,
    timeline: &TimelineData,
    ranking: &[AppRankingRow],
    detail: Option<&AppDetailData>,
    icons: &HashMap<i64, Bitmap>,
    p: Palette,
) -> TrafficAction {
    let mut action = TrafficAction::None;
    let metrics = compute_summary_metrics(
        timeline,
        ranking,
        state.selected_bucket,
        state.range.granularity(),
    );

    ui.column()
        .style(Style::column().fill().px(18.0).pt(8.0).pb(14.0).gap(10.0))
        .children(|ui| {
            merge_action(&mut action, render_top_bar(ui, state, timeline, p));
            render_summary_strip(ui, &metrics, p);
            merge_action(&mut action, render_chart_section(ui, state, timeline, p));

            let mut split_width = state.split_width;
            ui.resizable(&mut split_width)
                .min(280.0)
                .max(480.0)
                .first(|ui| {
                    let act = render_app_ranking_panel(ui, state, ranking, icons, p);
                    merge_action(&mut action, act);
                })
                .second(|ui| {
                    let act = render_app_detail_panel(ui, state, ranking, detail, icons, p);
                    merge_action(&mut action, act);
                });
            state.split_width = split_width;
        });

    action
}

fn merge_action(current: &mut TrafficAction, next: TrafficAction) {
    if matches!(*current, TrafficAction::None) {
        *current = next;
    }
}

fn compute_summary_metrics(
    timeline: &TimelineData,
    ranking: &[AppRankingRow],
    selected_bucket: Option<i64>,
    default_gran: BucketGranularity,
) -> SummaryMetrics {
    let (volume_label, total_up, total_down) = if selected_bucket.is_some() {
        let up: u64 = ranking.iter().map(|r| r.up_bytes).sum();
        let down: u64 = ranking.iter().map(|r| r.down_bytes).sum();
        ("所选时段", up, down)
    } else {
        ("总流量", timeline.total_up, timeline.total_down)
    };
    let total_bytes = total_up.saturating_add(total_down);
    let proxy_bytes: u64 = ranking.iter().map(|r| r.proxy_bytes).sum();
    let ranking_total: u64 = ranking.iter().map(AppRankingRow::total_bytes).sum();
    let (proxy_ratio, proxy_pct) = if ranking_total > 0 {
        let ratio = (proxy_bytes as f64 / ranking_total as f64).clamp(0.0, 1.0);
        (ratio as f32, (ratio * 100.0).round() as u32)
    } else {
        (0.0, 0)
    };
    let conn_count: u64 = ranking.iter().map(|r| r.conn_count).sum();
    let gran = timeline.granularity.unwrap_or(default_gran);
    let (peak_label, peak_bytes) = timeline
        .points
        .iter()
        .max_by_key(|pt| pt.up_bytes.saturating_add(pt.down_bytes))
        .and_then(|pt| {
            let total = pt.up_bytes.saturating_add(pt.down_bytes);
            if total > 0 {
                Some((format_bucket_label(pt.key, gran), total))
            } else {
                None
            }
        })
        .unwrap_or_else(|| ("—".to_string(), 0));

    SummaryMetrics {
        volume_label,
        total_bytes,
        total_up,
        total_down,
        proxy_pct,
        proxy_ratio,
        app_count: ranking.len(),
        conn_count,
        peak_label,
        peak_bytes,
    }
}

fn render_top_bar(
    ui: &mut Ui<'_>,
    state: &mut TrafficViewState,
    timeline: &TimelineData,
    p: Palette,
) -> TrafficAction {
    let mut action = TrafficAction::None;

    ui.row()
        .style(
            Style::row()
                .w_fill()
                .items_center()
                .justify_between()
                .gap(12.0),
        )
        .children(|ui| {
            ui.row()
                .style(Style::row().items_center().gap(8.0))
                .children(|ui| {
                    let r_changed = ui.segmented(&mut state.range).small().children(|g| {
                        g.item(TimeRange::Hour1, TimeRange::Hour1.label());
                        g.item(TimeRange::Today, TimeRange::Today.label());
                        g.item(TimeRange::Days7, TimeRange::Days7.label());
                        g.item(TimeRange::Days30, TimeRange::Days30.label());
                    });
                    if r_changed {
                        state.selected_bucket = None;
                        action = TrafficAction::Reload;
                    }

                    let f_changed = ui.segmented(&mut state.route_filter).small().children(|g| {
                        g.item(RouteFilter::All, RouteFilter::All.label());
                        g.item(RouteFilter::Proxy, RouteFilter::Proxy.label());
                        g.item(RouteFilter::Direct, RouteFilter::Direct.label());
                    });
                    if f_changed {
                        action = TrafficAction::Reload;
                    }

                    if let Some(bucket) = state.selected_bucket {
                        let gran = state.range.granularity();
                        let label = format_bucket_label(bucket, gran);
                        if ui.button(label).small().icon_end(IconName::Close).clicked() {
                            state.selected_bucket = None;
                            action = TrafficAction::Reload;
                        }
                    }
                });

            ui.row()
                .style(Style::row().items_center().gap(12.0))
                .children(|ui| {
                    ui.segmented(&mut state.chart_style).small().children(|g| {
                        g.item(TrafficChartStyle::Area, "曲线");
                        g.item(TrafficChartStyle::Bar, "柱图");
                    });

                    ui.row()
                        .style(Style::row().items_center().gap(10.0))
                        .children(|ui| {
                            ui.row()
                                .style(Style::row().items_center().gap(3.0))
                                .children(|ui| {
                                    ui.icon(IconName::ArrowUp).size(12.0).text_color(p.up);
                                    ui.text(format_bytes_compact(timeline.total_up))
                                        .text_sm()
                                        .font_medium()
                                        .tabular_nums(true)
                                        .text_color(p.t1);
                                });
                            ui.row()
                                .style(Style::row().items_center().gap(3.0))
                                .children(|ui| {
                                    ui.icon(IconName::ArrowDown).size(12.0).text_color(p.down);
                                    ui.text(format_bytes_compact(timeline.total_down))
                                        .text_sm()
                                        .font_medium()
                                        .tabular_nums(true)
                                        .text_color(p.t1);
                                });
                        });
                });
        });

    action
}

fn render_summary_strip(ui: &mut Ui<'_>, m: &SummaryMetrics, p: Palette) {
    ui.row().style(Style::row().w_fill().gap(8.0)).children(|ui| {
        summary_tile(ui, m.volume_label, p, |ui| {
            ui.text(format_bytes(m.total_bytes))
                .font_semibold()
                .tabular_nums(true)
                .text_color(p.t1)
                .truncate();
            ui.row()
                .style(Style::row().items_center().gap(8.0))
                .children(|ui| {
                    ui.text(format!("↑ {}", format_bytes_compact(m.total_up)))
                        .text_sm()
                        .tabular_nums(true)
                        .text_color(p.up);
                    ui.text(format!("↓ {}", format_bytes_compact(m.total_down)))
                        .text_sm()
                        .tabular_nums(true)
                        .text_color(p.down);
                });
        });

        summary_tile(ui, "代理占比", p, |ui| {
            ui.text(format!("{}%", m.proxy_pct))
                .font_semibold()
                .tabular_nums(true)
                .text_color(p.t1);
            ui.row().style(Style::row().w_fill().pt(4.0)).children(|ui| {
                split_proportion_bar(ui, if m.total_bytes > 0 { 1.0 } else { 0.0 }, m.proxy_ratio, p);
            });
        });

        summary_tile(ui, "活跃应用", p, |ui| {
            ui.text(format!("{}", m.app_count))
                .font_semibold()
                .tabular_nums(true)
                .text_color(p.t1);
            ui.text(format!("{} 连接", m.conn_count))
                .text_sm()
                .tabular_nums(true)
                .text_color(p.t2)
                .truncate();
        });

        summary_tile(ui, "峰值时段", p, |ui| {
            ui.text(&m.peak_label)
                .font_semibold()
                .tabular_nums(true)
                .text_color(p.t1)
                .truncate();
            ui.text(if m.peak_bytes > 0 {
                format_bytes_compact(m.peak_bytes)
            } else {
                "—".to_string()
            })
            .text_sm()
            .tabular_nums(true)
            .text_color(p.t2);
        });
    });
}

fn summary_tile(
    ui: &mut Ui<'_>,
    label: &str,
    p: Palette,
    body: impl FnOnce(&mut Ui<'_>),
) {
    ui.column()
        .style(
            Style::column()
                .w_fill()
                .bg(p.s3)
                .rounded(RADIUS_CARD)
                .px(12.0)
                .py(8.0)
                .gap(3.0),
        )
        .children(|ui| {
            ui.text(label).text_sm().text_color(p.t3);
            body(ui);
        });
}

fn render_chart_section(
    ui: &mut Ui<'_>,
    state: &mut TrafficViewState,
    timeline: &TimelineData,
    p: Palette,
) -> TrafficAction {
    let mut action = TrafficAction::None;
    update_traffic_chart_hover(ui, &mut state.main_chart, timeline, state.chart_style);
    let gran = timeline.granularity.unwrap_or_else(|| state.range.granularity());
    let max_total = timeline
        .points
        .iter()
        .map(|pt| pt.up_bytes.saturating_add(pt.down_bytes))
        .max()
        .unwrap_or(0);

    let active_pt = state
        .main_chart
        .hovered_index
        .and_then(|i| timeline.points.get(i))
        .or_else(|| {
            state
                .selected_bucket
                .and_then(|b| timeline.points.iter().find(|pt| pt.key == b))
        });

    ui.column()
        .style(Style::column().w_fill().gap(4.0))
        .children(|ui| {
            // External readout bar above the chart canvas
            ui.row()
                .style(
                    Style::row()
                        .w_fill()
                        .h(18.0)
                        .px(4.0)
                        .items_center()
                        .justify_between(),
                )
                .children(|ui| {
                    if let Some(pt) = active_pt {
                        let sum = pt.up_bytes.saturating_add(pt.down_bytes);
                        ui.row()
                            .style(Style::row().items_center().gap(10.0))
                            .children(|ui| {
                                ui.text(format_bucket_label(pt.key, gran))
                                    .text_sm()
                                    .font_medium()
                                    .tabular_nums(true)
                                    .text_color(p.t1);
                                ui.text(format!("↑ {}", format_bytes_compact(pt.up_bytes)))
                                    .text_sm()
                                    .tabular_nums(true)
                                    .text_color(p.up);
                                ui.text(format!("↓ {}", format_bytes_compact(pt.down_bytes)))
                                    .text_sm()
                                    .tabular_nums(true)
                                    .text_color(p.down);
                                ui.text(format!("合计 {}", format_bytes_compact(sum)))
                                    .text_sm()
                                    .tabular_nums(true)
                                    .text_color(p.t2);
                            });
                    } else {
                        ui.row()
                            .style(Style::row().items_center().gap(10.0))
                            .children(|ui| {
                                legend_dot(ui, "上行", p.up, p.t3);
                                legend_dot(ui, "下行", p.down, p.t3);
                            });
                    }

                    if max_total > 0 {
                        ui.text(format!("峰值 {}", format_bytes_compact(max_total)))
                            .text_sm()
                            .tabular_nums(true)
                            .text_color(p.t3);
                    }
                });

            if let Some(new_bucket) = traffic_chart(
                ui,
                &mut state.main_chart,
                timeline,
                state.selected_bucket,
                state.chart_style,
                148.0,
                p,
            ) {
                state.selected_bucket = new_bucket;
                action = TrafficAction::Reload;
            }
        });

    action
}

fn legend_dot(ui: &mut Ui<'_>, label: &str, dot_color: Color, text_color: Color) {
    ui.row()
        .style(Style::row().items_center().gap(4.0))
        .children(|ui| {
            status_dot(ui, 6.0, dot_color);
            ui.text(label).text_sm().text_color(text_color);
        });
}

fn render_app_ranking_panel(
    ui: &mut Ui<'_>,
    state: &mut TrafficViewState,
    ranking: &[AppRankingRow],
    icons: &HashMap<i64, Bitmap>,
    p: Palette,
) -> TrafficAction {
    let mut action = TrafficAction::None;
    let prev_hover = state.hovered_app_id;
    let mut next_hover: Option<i64> = None;

    ui.column()
        .style(
            Style::column()
                .fill()
                .mr(6.0)
                .bg(p.s3)
                .rounded(RADIUS_PANEL)
                .pl(8.0)
                .pr(0.0)
                .py(8.0)
                .gap(8.0),
        )
        .children(|ui| {
            ui.row()
                .style(Style::row().w_fill().pr(14.0))
                .children(|ui| {
                    ui.text_input(&mut state.app_search)
                        .small()
                        .icon(IconName::Search)
                        .placeholder("搜索应用")
                        .clearable()
                        .w_fill();
                });

            let query = state.app_search.trim();
            let filtered: Option<Vec<usize>> = if query.is_empty() {
                None
            } else {
                Some(
                    ranking
                        .iter()
                        .enumerate()
                        .filter_map(|(idx, row)| {
                            contains_ignore_ascii_case(&row.display_name, query).then_some(idx)
                        })
                        .collect(),
                )
            };
            let visible_len = filtered.as_ref().map_or(ranking.len(), Vec::len);

            let max_app_bytes = ranking
                .iter()
                .map(AppRankingRow::total_bytes)
                .max()
                .unwrap_or(1)
                .max(1);

            if ranking.is_empty() {
                ui.column()
                    .style(Style::column().fill().items_center().justify_center())
                    .children(|ui| {
                        ui.empty("暂无流量记录").icon(IconName::History);
                    });
            } else if visible_len == 0 {
                ui.column()
                    .style(Style::column().fill().items_center().justify_center())
                    .children(|ui| {
                        ui.empty("无匹配应用").icon(IconName::Search);
                    });
            } else {
                ui.list(visible_len)
                    .row_height(42.0)
                    .fill()
                    .scrollbar(Scrollbar::Scroll)
                    .scrollbar_gutter()
                    .show(|ui, list_idx| {
                        let row_idx = filtered
                            .as_ref()
                            .and_then(|v| v.get(list_idx).copied())
                            .unwrap_or(list_idx);
                        let Some(row) = ranking.get(row_idx) else {
                            return;
                        };
                        let selected = state.selected_app_id == Some(row.app_id);
                        let is_hovered = prev_hover == Some(row.app_id);
                        let row_bg = if selected {
                            Some(p.select_wash)
                        } else if is_hovered {
                            Some(p.hover_wash)
                        } else {
                            None
                        };
                        let total_ratio = (row.total_bytes() as f64 / max_app_bytes as f64) as f32;
                        let proxy_frac = row.proxy_ratio();
                        let mut copy_btn_hovered = false;

                        let mut row_style = Style::row()
                            .w_fill()
                            .h(40.0)
                            .px(8.0)
                            .gap(8.0)
                            .items_center()
                            .rounded(6.0);
                        if let Some(bg) = row_bg {
                            row_style = row_style.bg(bg);
                        }

                        let (_, resp) = ui
                            .row()
                            .style(row_style)
                            .children_with_response(|ui| {
                                render_app_icon(ui, row, icons, 20.0, p);

                                ui.column()
                                    .style(Style::column().w_fill().gap(5.0))
                                    .children(|ui| {
                                        ui.row()
                                            .style(
                                                Style::row()
                                                    .w_fill()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap(6.0),
                                            )
                                            .children(|ui| {
                                                ui.text(&row.display_name)
                                                    .text_sm()
                                                    .font_medium()
                                                    .text_color(if row.is_unattributed() {
                                                        p.t2
                                                    } else {
                                                        p.t1
                                                    })
                                                    .truncate();

                                                ui.row()
                                                    .style(Style::row().items_center().gap(4.0))
                                                    .children(|ui| {
                                                        if is_hovered && !row.is_unattributed() {
                                                            let btn = ui
                                                                .button("复制")
                                                                .ghost()
                                                                .small()
                                                                .icon(IconName::Copy)
                                                                .icon_only()
                                                                .tooltip("复制 PROCESS-NAME 规则")
                                                                .response();
                                                            copy_btn_hovered = btn.hovered();
                                                            if btn.clicked() {
                                                                let rule = format!(
                                                                    "PROCESS-NAME,{},DIRECT",
                                                                    row.display_name
                                                                );
                                                                action =
                                                                    copy_rule_with_action(ui, rule);
                                                            }
                                                        }

                                                        ui.text(format!(
                                                            "↑{}",
                                                            format_bytes_compact(row.up_bytes)
                                                        ))
                                                        .text_sm()
                                                        .tabular_nums(true)
                                                        .text_color(p.up);
                                                        ui.text(format!(
                                                            "↓{}",
                                                            format_bytes_compact(row.down_bytes)
                                                        ))
                                                        .text_sm()
                                                        .tabular_nums(true)
                                                        .text_color(p.down);
                                                    });
                                            });

                                        split_proportion_bar(ui, total_ratio, proxy_frac, p);
                                    });
                            });

                        if resp.hovered() || copy_btn_hovered {
                            next_hover = Some(row.app_id);
                        }

                        if !row.is_unattributed() {
                            ui.context_menu(&resp).children(|ui| {
                                if ui
                                    .menu_item("复制 PROCESS-NAME 规则")
                                    .icon(IconName::Copy)
                                    .clicked()
                                {
                                    let rule = format!("PROCESS-NAME,{},DIRECT", row.display_name);
                                    action = copy_rule_with_action(ui, rule);
                                }
                            });
                        }

                        if resp.clicked() && matches!(action, TrafficAction::None) {
                            if state.selected_app_id != Some(row.app_id) {
                                state.host_search.clear();
                                state.hovered_host_idx = None;
                                state.hovered_sub_idx = None;
                            }
                            state.selected_app_id = Some(row.app_id);
                            action = TrafficAction::SelectApp(row.app_id);
                        }
                    });
            }
        });

    if next_hover != prev_hover {
        state.hovered_app_id = next_hover;
        ui.request_repaint();
    }

    action
}

fn render_app_detail_panel(
    ui: &mut Ui<'_>,
    state: &mut TrafficViewState,
    ranking: &[AppRankingRow],
    detail: Option<&AppDetailData>,
    icons: &HashMap<i64, Bitmap>,
    p: Palette,
) -> TrafficAction {
    let mut action = TrafficAction::None;

    ui.column()
        .style(Style::column().fill().pl(12.0).py(4.0).gap(10.0))
        .children(|ui| {
            let selected_row = state
                .selected_app_id
                .and_then(|id| ranking.iter().find(|r| r.app_id == id));

            let (Some(app_row), Some(det)) = (selected_row, detail) else {
                ui.column()
                    .style(Style::column().fill().items_center().justify_center())
                    .children(|ui| {
                        ui.icon(IconName::Details).size(20.0).text_color(p.t3);
                    });
                return;
            };

            // App header (clean metric summary, no redundant mini-chart)
            ui.row()
                .style(
                    Style::row()
                        .w_fill()
                        .items_center()
                        .justify_between()
                        .gap(10.0),
                )
                .children(|ui| {
                    ui.row()
                        .style(Style::row().w_fill().items_center().gap(8.0))
                        .children(|ui| {
                            render_app_icon(ui, app_row, icons, 22.0, p);
                            ui.text(&app_row.display_name)
                                .font_semibold()
                                .text_color(p.t1)
                                .truncate();
                        });
                    ui.row()
                        .style(Style::row().items_center().gap(8.0))
                        .children(|ui| {
                            ui.text(format!("↑{}", format_bytes_compact(app_row.up_bytes)))
                                .text_sm()
                                .tabular_nums(true)
                                .text_color(p.up);
                            ui.text(format!("↓{}", format_bytes_compact(app_row.down_bytes)))
                                .text_sm()
                                .tabular_nums(true)
                                .text_color(p.down);
                            ui.text(format!("{} 连接", app_row.conn_count))
                                .text_sm()
                                .tabular_nums(true)
                                .text_color(p.t3);
                            if !app_row.is_unattributed()
                                && ui
                                    .button("复制")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Copy)
                                    .icon_only()
                                    .tooltip("复制 PROCESS-NAME 规则")
                                    .clicked()
                            {
                                let rule =
                                    format!("PROCESS-NAME,{},DIRECT", app_row.display_name);
                                action = copy_rule_with_action(ui, rule);
                            }
                        });
                });

            ui.tabs(
                &mut state.detail_tab,
                &[
                    (DetailTab::Hosts, "域名"),
                    (DetailTab::Routes, "节点与规则"),
                    (DetailTab::SubProcesses, "子进程"),
                ],
            )
            .line();

            match state.detail_tab {
                DetailTab::Hosts => {
                    let act = render_hosts_tab(ui, state, app_row, det, p);
                    merge_action(&mut action, act);
                }
                DetailTab::Routes => render_routes_tab(ui, &det.route_breakdown, p),
                DetailTab::SubProcesses => {
                    let act = render_sub_processes_tab(ui, state, det, p);
                    merge_action(&mut action, act);
                }
            }
        });

    action
}

fn render_hosts_tab(
    ui: &mut Ui<'_>,
    state: &mut TrafficViewState,
    app_row: &AppRankingRow,
    det: &AppDetailData,
    p: Palette,
) -> TrafficAction {
    let mut action = TrafficAction::None;
    let prev_hover = state.hovered_host_idx;
    let mut next_hover: Option<usize> = None;

    ui.row()
        .style(Style::row().w_fill().pr(14.0))
        .children(|ui| {
            ui.text_input(&mut state.host_search)
                .small()
                .icon(IconName::Search)
                .placeholder("搜索域名 / 节点 / 规则")
                .clearable()
                .w_fill();
        });

    let query = state.host_search.trim();
    let filtered: Option<Vec<usize>> = if query.is_empty() {
        None
    } else {
        Some(
            det.hosts
                .iter()
                .enumerate()
                .filter_map(|(idx, h)| {
                    (contains_ignore_ascii_case(&h.host, query)
                        || contains_ignore_ascii_case(&h.proxy_node, query)
                        || contains_ignore_ascii_case(&h.rule, query)
                        || contains_ignore_ascii_case(&h.sub_process, query))
                    .then_some(idx)
                })
                .collect(),
        )
    };
    let visible_len = filtered.as_ref().map_or(det.hosts.len(), Vec::len);

    if det.hosts.is_empty() {
        ui.column()
            .style(Style::column().fill().items_center().justify_center())
            .children(|ui| {
                ui.empty("无域名明细").icon(IconName::Globe);
            });
    } else if visible_len == 0 {
        ui.column()
            .style(Style::column().fill().items_center().justify_center())
            .children(|ui| {
                ui.empty("无匹配域名").icon(IconName::Search);
            });
    } else {
        ui.list(visible_len)
            .row_height(48.0)
            .fill()
            .scrollbar(Scrollbar::Scroll)
            .scrollbar_gutter()
            .show(|ui, list_idx| {
                let host_idx = filtered
                    .as_ref()
                    .and_then(|v| v.get(list_idx).copied())
                    .unwrap_or(list_idx);
                let Some(h) = det.hosts.get(host_idx) else {
                    return;
                };
                let is_hovered = prev_hover == Some(host_idx);
                let mut copy_hovered = false;
                let host_label = if h.host.is_empty() {
                    "未知主机"
                } else {
                    &h.host
                };
                let route_tag = if h.route_type != 1 || h.proxy_node.is_empty() {
                    "直连"
                } else {
                    &h.proxy_node
                };

                ui.column()
                    .style(Style::column().w_fill())
                    .children(|ui| {
                        let mut row_style = Style::row()
                            .w_fill()
                            .h(47.0)
                            .px(6.0)
                            .gap(8.0)
                            .items_center()
                            .rounded(6.0);
                        if is_hovered {
                            row_style = row_style.bg(p.hover_wash);
                        }
                        let (_, resp) = ui
                            .row()
                            .style(row_style)
                            .children_with_response(|ui| {
                                ui.column()
                                    .style(Style::column().w_fill().gap(3.0))
                                    .children(|ui| {
                                        ui.text(host_label)
                                            .text_sm()
                                            .font_medium()
                                            .text_color(if h.host.is_empty() {
                                                p.t2
                                            } else {
                                                p.t1
                                            })
                                            .truncate();

                                        ui.row()
                                            .style(Style::row().w_fill().items_center().gap(6.0))
                                            .children(|ui| {
                                                let (tag_bg, tag_fg) = if h.route_type == 1 {
                                                    (p.accent_wash, p.accent)
                                                } else {
                                                    (p.ok_wash, p.ok)
                                                };
                                                ui.row()
                                                    .style(
                                                        Style::row()
                                                            .px(5.0)
                                                            .h(16.0)
                                                            .items_center()
                                                            .bg(tag_bg)
                                                            .rounded(4.0),
                                                    )
                                                    .children(|ui| {
                                                        ui.text(route_tag)
                                                            .text_sm()
                                                            .text_color(tag_fg)
                                                            .truncate();
                                                    });

                                                if !h.rule.is_empty() {
                                                    ui.text(&h.rule)
                                                        .text_sm()
                                                        .text_color(p.t3)
                                                        .truncate();
                                                }
                                                if !h.sub_process.is_empty()
                                                    && h.sub_process != app_row.display_name
                                                {
                                                    ui.text(&h.sub_process)
                                                        .text_sm()
                                                        .text_color(p.t3)
                                                        .truncate();
                                                }
                                            });
                                    });

                                ui.row()
                                    .style(Style::row().items_center().gap(6.0))
                                    .children(|ui| {
                                        if is_hovered && !h.host.is_empty() {
                                            let rule_kind = host_rule_kind(&h.host);
                                            let btn = ui
                                                .button("复制")
                                                .ghost()
                                                .small()
                                                .icon(IconName::Copy)
                                                .icon_only()
                                                .tooltip(format!("复制 {rule_kind} 规则"))
                                                .response();
                                            copy_hovered = btn.hovered();
                                            if btn.clicked() {
                                                action = copy_rule_with_action(
                                                    ui,
                                                    format_host_rule(&h.host),
                                                );
                                            }
                                        }

                                        ui.text(format!(
                                            "↑{} ↓{}",
                                            format_bytes_compact(h.up_bytes),
                                            format_bytes_compact(h.down_bytes)
                                        ))
                                        .text_sm()
                                        .tabular_nums(true)
                                        .text_color(p.t2);
                                    });
                            });

                        if resp.hovered() || copy_hovered {
                            next_hover = Some(host_idx);
                        }

                        if !h.host.is_empty() {
                            let rule_kind = host_rule_kind(&h.host);
                            ui.context_menu(&resp).children(|ui| {
                                if ui
                                    .menu_item(format!("复制 {rule_kind} 规则"))
                                    .icon(IconName::Copy)
                                    .clicked()
                                {
                                    action = copy_rule_with_action(ui, format_host_rule(&h.host));
                                }
                                if ui.menu_item("复制目标").icon(IconName::Globe).clicked() {
                                    action = copy_rule_with_action(ui, h.host.clone());
                                }
                            });
                        }

                        if list_idx + 1 < visible_len {
                            hairline_divider(ui, p);
                        }
                    });
            });
    }

    if next_hover != prev_hover {
        state.hovered_host_idx = next_hover;
        ui.request_repaint();
    }

    action
}

fn render_routes_tab(ui: &mut Ui<'_>, routes: &[RouteBreakdownRow], p: Palette) {
    if routes.is_empty() {
        ui.column()
            .style(Style::column().fill().items_center().justify_center())
            .children(|ui| {
                ui.empty("暂无节点与规则统计").icon(IconName::GitBranch);
            });
        return;
    }

    let total_all: u64 = routes
        .iter()
        .map(RouteBreakdownRow::total_bytes)
        .sum::<u64>()
        .max(1);

    ui.list(routes.len())
        .row_height(48.0)
        .fill()
        .scrollbar(Scrollbar::Scroll)
        .scrollbar_gutter()
        .show(|ui, idx| {
            let Some(r) = routes.get(idx) else {
                return;
            };
            let total = r.total_bytes();
            let share = (total as f64 / total_all as f64).clamp(0.0, 1.0);
            let pct = share * 100.0;
            let is_proxy = r.route_type == 1;
            let node_name = if !is_proxy || r.proxy_node.is_empty() {
                "直连"
            } else {
                &r.proxy_node
            };
            let accent = if is_proxy { p.accent } else { p.ok };

            ui.column()
                .style(Style::column().w_fill().h(48.0).px(4.0).justify_center().gap(6.0))
                .children(|ui| {
                    ui.row()
                        .style(
                            Style::row()
                                .w_fill()
                                .items_center()
                                .justify_between()
                                .gap(8.0),
                        )
                        .children(|ui| {
                            ui.row()
                                .style(Style::row().w_fill().items_center().gap(6.0))
                                .children(|ui| {
                                    status_dot(ui, 6.0, accent);
                                    ui.text(node_name)
                                        .text_sm()
                                        .font_medium()
                                        .text_color(p.t1)
                                        .truncate();
                                    if !r.rule.is_empty() {
                                        ui.text(&r.rule).text_sm().text_color(p.t3).truncate();
                                    }
                                });

                            ui.row()
                                .style(Style::row().items_center().gap(8.0))
                                .children(|ui| {
                                    ui.text(format!("{pct:.1}%"))
                                        .text_sm()
                                        .tabular_nums(true)
                                        .text_color(p.t2);
                                    ui.text(format_bytes_compact(total))
                                        .text_sm()
                                        .font_medium()
                                        .tabular_nums(true)
                                        .text_color(p.t1);
                                });
                        });

                    single_proportion_bar(ui, share as f32, accent, p);
                });
        });
}

fn render_sub_processes_tab(
    ui: &mut Ui<'_>,
    state: &mut TrafficViewState,
    det: &AppDetailData,
    p: Palette,
) -> TrafficAction {
    let mut action = TrafficAction::None;
    let prev_hover = state.hovered_sub_idx;
    let mut next_hover: Option<usize> = None;

    if det.sub_processes.is_empty() {
        ui.column()
            .style(Style::column().fill().items_center().justify_center())
            .children(|ui| {
                ui.empty("无子进程明细").icon(IconName::Cpu);
            });
        return action;
    }

    let max_sub_bytes = det
        .sub_processes
        .iter()
        .map(|sp| sp.up_bytes.saturating_add(sp.down_bytes))
        .max()
        .unwrap_or(1)
        .max(1);

    ui.list(det.sub_processes.len())
        .row_height(46.0)
        .fill()
        .scrollbar(Scrollbar::Scroll)
        .scrollbar_gutter()
        .show(|ui, idx| {
            let Some(sp) = det.sub_processes.get(idx) else {
                return;
            };
            let total = sp.up_bytes.saturating_add(sp.down_bytes);
            let ratio = (total as f64 / max_sub_bytes as f64).clamp(0.0, 1.0) as f32;
            let is_hovered = prev_hover == Some(idx);
            let mut copy_hovered = false;
            let proc_label = if sp.sub_process.is_empty() {
                "未知进程"
            } else {
                &sp.sub_process
            };

            let mut col_style = Style::column()
                .w_fill()
                .h(44.0)
                .px(6.0)
                .justify_center()
                .gap(5.0)
                .rounded(6.0);
            if is_hovered {
                col_style = col_style.bg(p.hover_wash);
            }

            let (_, resp) = ui
                .column()
                .style(col_style)
                .children_with_response(|ui| {
                    ui.row()
                        .style(
                            Style::row()
                                .w_fill()
                                .items_center()
                                .justify_between()
                                .gap(8.0),
                        )
                        .children(|ui| {
                            ui.row()
                                .style(Style::row().w_fill().items_center().gap(6.0))
                                .children(|ui| {
                                    ui.icon(IconName::Terminal).size(13.0).text_color(p.t3);
                                    ui.text(proc_label)
                                        .text_sm()
                                        .font_medium()
                                        .text_color(p.t1)
                                        .truncate();
                                });

                            ui.row()
                                .style(Style::row().items_center().gap(6.0))
                                .children(|ui| {
                                    if is_hovered && !sp.sub_process.is_empty() {
                                        let btn = ui
                                            .button("复制")
                                            .ghost()
                                            .small()
                                            .icon(IconName::Copy)
                                            .icon_only()
                                            .tooltip("复制 PROCESS-NAME 规则")
                                            .response();
                                        copy_hovered = btn.hovered();
                                        if btn.clicked() {
                                            let rule =
                                                format!("PROCESS-NAME,{},DIRECT", sp.sub_process);
                                            action = copy_rule_with_action(ui, rule);
                                        }
                                    }

                                    ui.text(format!(
                                        "↑{} ↓{}",
                                        format_bytes_compact(sp.up_bytes),
                                        format_bytes_compact(sp.down_bytes)
                                    ))
                                    .text_sm()
                                    .tabular_nums(true)
                                    .text_color(p.t2);

                                    ui.text(format_bytes_compact(total))
                                        .text_sm()
                                        .font_medium()
                                        .tabular_nums(true)
                                        .text_color(p.t1);
                                });
                        });

                    single_proportion_bar(ui, ratio, p.accent, p);
                });

            if resp.hovered() || copy_hovered {
                next_hover = Some(idx);
            }

            if !sp.sub_process.is_empty() {
                ui.context_menu(&resp).children(|ui| {
                    if ui
                        .menu_item("复制 PROCESS-NAME 规则")
                        .icon(IconName::Copy)
                        .clicked()
                    {
                        let rule = format!("PROCESS-NAME,{},DIRECT", sp.sub_process);
                        action = copy_rule_with_action(ui, rule);
                    }
                });
            }
        });

    if next_hover != prev_hover {
        state.hovered_sub_idx = next_hover;
        ui.request_repaint();
    }

    action
}

fn render_app_icon(
    ui: &mut Ui<'_>,
    row: &AppRankingRow,
    icons: &HashMap<i64, Bitmap>,
    size: f32,
    p: Palette,
) {
    ui.row()
        .style(
            Style::row()
                .w(size)
                .h(size)
                .items_center()
                .justify_center(),
        )
        .children(|ui| {
            if let Some(bmp) = icons.get(&row.app_id) {
                ui.image(bmp).size(size, size);
            } else {
                let fallback = match row.category.as_str() {
                    "cli" => IconName::Terminal,
                    "unattributed" => IconName::Zap,
                    "system" => IconName::Cpu,
                    _ => IconName::Package,
                };
                ui.icon(fallback).size((size - 4.0).max(12.0)).text_color(p.t3);
            }
        });
}

fn split_proportion_bar(ui: &mut Ui<'_>, total_ratio: f32, proxy_frac: f32, p: Palette) {
    let total_ratio = total_ratio.clamp(0.0, 1.0);
    let proxy_frac = proxy_frac.clamp(0.0, 1.0);
    ui.canvas(Sizing::FILL, 2.5)
        .pointer_events_none()
        .paint(move |pt| {
            let (cw, ch) = pt.size();
            if cw <= 1.0 {
                return;
            }
            let r = ch * 0.5;
            pt.rounded(Rect::new(0.0, 0.0, cw, ch), r, p.hairline);
            if total_ratio <= 0.0 {
                return;
            }
            let fill_w = (cw * total_ratio).max(2.5).min(cw);
            let proxy_w = fill_w * proxy_frac;
            if proxy_w >= 1.5 {
                pt.rounded(Rect::new(0.0, 0.0, proxy_w, ch), r, p.accent);
            }
            let direct_w = fill_w - proxy_w;
            if direct_w >= 1.5 {
                let dx = if proxy_w >= 1.5 { proxy_w + 1.0 } else { 0.0 };
                let dw = (fill_w - dx).max(1.5);
                if dx < fill_w {
                    pt.rounded(Rect::new(dx, 0.0, dw, ch), r, p.ok);
                }
            }
        });
}

fn single_proportion_bar(ui: &mut Ui<'_>, ratio: f32, color: Color, p: Palette) {
    let ratio = ratio.clamp(0.0, 1.0);
    ui.canvas(Sizing::FILL, 2.5)
        .pointer_events_none()
        .paint(move |pt| {
            let (cw, ch) = pt.size();
            if cw <= 1.0 {
                return;
            }
            let r = ch * 0.5;
            pt.rounded(Rect::new(0.0, 0.0, cw, ch), r, p.hairline);
            if ratio > 0.0 {
                let fill_w = (cw * ratio).max(2.5).min(cw);
                pt.rounded(Rect::new(0.0, 0.0, fill_w, ch), r, color);
            }
        });
}

fn host_rule_kind(host: &str) -> &'static str {
    if host.parse::<IpAddr>().is_ok() {
        "IP-CIDR"
    } else {
        "DOMAIN-SUFFIX"
    }
}

fn format_host_rule(host: &str) -> String {
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => format!("IP-CIDR,{ip}/32,DIRECT"),
        Ok(IpAddr::V6(ip)) => format!("IP-CIDR,{ip}/128,DIRECT"),
        Err(_) => format!("DOMAIN-SUFFIX,{host},DIRECT"),
    }
}

fn copy_rule_with_action(ui: &mut Ui<'_>, rule: String) -> TrafficAction {
    ui.copy_text(&rule);
    TrafficAction::CopyRule(rule)
}
