use std::collections::HashMap;

use cpui::{Bitmap, Rect, Scrollbar, Sizing, Style, Ui};
use cpui_icons::IconName;

use crate::contracts::{
    format_bytes_compact, format_rate, format_tokens, format_usd, local_day_int, now_unix_secs,
    shift_day_int, ymd_from_day_int, AiGroupRow, AiHeatmapDay, AiLedgerSnapshot, AiTimeRange,
    AppRankingRow, DelayStatus, KernelState, LiveRates, ProxiesSnapshot, ProxyMode,
};
use crate::ui::ai_view::{
    heatmap_level, HEATMAP_HOVER_SCALE, HEATMAP_SELECT_SCALE, HEAT_LEVEL_ALPHA,
};
use crate::ui::theme::{Palette, RADIUS_CONTROL, RADIUS_PANEL};
use crate::ui::vendor_icons::{render_vendor_icon, resolve_model_icon, resolve_tool_icon};
use crate::ui::widgets::{
    cicada_mark, delay_color, hairline_divider, signal_bars, sorted_visible_groups, status_dot,
};

const POPOVER_STRIP_DAYS: usize = 30;
const POPOVER_STRIP_GAP: f32 = 3.0;
const POPOVER_STRIP_PAD: f32 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PopoverTab {
    #[default]
    Traffic,
    Token,
    Proxies,
    Control,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PopoverAiListTab {
    #[default]
    Models,
    Tools,
}

#[derive(Debug, Default)]
pub struct PopoverViewState {
    pub tab: PopoverTab,
    pub expanded_group: Option<String>,
    pub ai_list_tab: PopoverAiListTab,
    pub strip_rect: Rect,
    pub hovered_strip_day: Option<i32>,
}

pub enum PopoverAction {
    None,
    Refresh,
    OpenMainWindow,
    OpenSettings,
    OpenAiSettings,
    OpenConnections,
    SetMode(ProxyMode),
    SelectNode { group: String, node: String },
    SelectAiRange(AiTimeRange),
    SelectAiDay(Option<i32>),
    ToggleSystemProxy(bool),
    ToggleTun(bool),
    ToggleTraySpeed(bool),
    TestGroupDelay(String),
    Quit,
}

#[allow(clippy::too_many_arguments)]
pub fn render_popover_view(
    ui: &mut Ui<'_>,
    state: &mut PopoverViewState,
    proxies: &ProxiesSnapshot,
    ranking: &[AppRankingRow],
    icons: &HashMap<i64, Bitmap>,
    mode: &mut ProxyMode,
    sys_proxy: &mut bool,
    tun_enabled: &mut bool,
    show_tray_speed: &mut bool,
    kernel_state: &KernelState,
    rates: LiveRates,
    active_conn_count: usize,
    ai_enabled: bool,
    ai_ledger: &AiLedgerSnapshot,
    ai_range: AiTimeRange,
    ai_selected_day: Option<i32>,
    p: Palette,
) -> PopoverAction {
    let mut action = PopoverAction::None;

    let visible_groups = sorted_visible_groups(proxies, *mode);

    if state.expanded_group.is_none()
        || !visible_groups
            .iter()
            .any(|g| state.expanded_group.as_deref() == Some(g.name.as_str()))
    {
        state.expanded_group = visible_groups.first().map(|g| g.name.clone());
    }

    let node_count = visible_groups
        .first()
        .map(|g| g.all.len())
        .unwrap_or(0);

    ui.column()
        .style(Style::column().fill().bg(p.s2))
        .children(|ui| {
            // Header bar (Magpie popover style)
            ui.row()
                .style(
                    Style::row()
                        .w_fill()
                        .h(46.0)
                        .px(14.0)
                        .items_center()
                        .justify_between(),
                )
                .children(|ui| {
                    ui.row()
                        .style(Style::row().items_center().gap(8.0))
                        .children(|ui| {
                            cicada_mark(ui, 18.0, p.t1);
                            ui.text("Cicada").font_semibold().text_color(p.t1);
                        });

                    ui.row()
                        .style(Style::row().items_center().gap(2.0))
                        .children(|ui| {
                            if ui
                                .button("")
                                .ghost()
                                .small()
                                .icon(IconName::Refresh)
                                .tooltip("刷新")
                                .clicked()
                            {
                                action = PopoverAction::Refresh;
                            }
                            if ui
                                .button("")
                                .ghost()
                                .small()
                                .icon(IconName::ExternalLink)
                                .tooltip("打开主窗口")
                                .clicked()
                            {
                                action = PopoverAction::OpenMainWindow;
                            }
                            if ui
                                .button("")
                                .ghost()
                                .small()
                                .icon(IconName::Settings)
                                .tooltip("设置")
                                .clicked()
                            {
                                action = PopoverAction::OpenSettings;
                            }
                        });
                });

            // Segmented Tabs: 流量 | Token | 代理 N | 控制
            ui.row()
                .style(Style::row().w_fill().px(14.0).pb(10.0))
                .children(|ui| {
                    ui.segmented(&mut state.tab)
                        .small()
                        .w_fill()
                        .children(|g| {
                            g.item(PopoverTab::Traffic, "流量");
                            g.item(PopoverTab::Token, "Token");
                            if node_count > 0 {
                                g.item(PopoverTab::Proxies, "代理")
                                    .badge(format!("{node_count}"));
                            } else {
                                g.item(PopoverTab::Proxies, "代理");
                            }
                            g.item(PopoverTab::Control, "控制");
                        });
                });

            hairline_divider(ui, p);

            // Body area
            match state.tab {
                PopoverTab::Proxies => {
                    ui.column()
                        .style(Style::column().fill().p(10.0).gap(8.0))
                        .children(|ui| {
                            // Compact mode bar
                            if ui.segmented(mode).small().w_fill().children(|g| {
                                g.item(ProxyMode::Rule, ProxyMode::Rule.label());
                                g.item(ProxyMode::Global, ProxyMode::Global.label());
                                g.item(ProxyMode::Direct, ProxyMode::Direct.label());
                            }) {
                                action = PopoverAction::SetMode(*mode);
                            }

                            if visible_groups.is_empty() {
                                ui.column()
                                    .style(
                                        Style::column()
                                            .fill()
                                            .items_center()
                                            .justify_center(),
                                    )
                                    .children(|ui| {
                                        ui.empty("未连接内核").icon(IconName::Globe);
                                    });
                                return;
                            }

                            // Group pill switcher
                            if visible_groups.len() > 1 {
                                ui.scroll()
                                    .style(Style::row().w_fill().gap(6.0))
                                    .scrollbar(Scrollbar::Never)
                                    .children(|ui| {
                                        for g in &visible_groups {
                                            let active = state.expanded_group.as_deref()
                                                == Some(g.name.as_str());
                                            let (_, resp) = ui
                                                .row()
                                                .style(
                                                    Style::row()
                                                        .h(24.0)
                                                        .px(9.0)
                                                        .items_center()
                                                        .bg(if active {
                                                            p.accent_wash
                                                        } else {
                                                            p.s3
                                                        })
                                                        .rounded(RADIUS_CONTROL),
                                                )
                                                .children_with_response(|ui| {
                                                    ui.text(&g.name)
                                                        .text_sm()
                                                        .text_color(if active {
                                                            p.accent
                                                        } else {
                                                            p.t2
                                                        });
                                                });
                                            if resp.clicked() {
                                                state.expanded_group = Some(g.name.clone());
                                            }
                                        }
                                    });
                            }

                            if let Some(group) = state.expanded_group.as_deref().and_then(|n| {
                                visible_groups.iter().copied().find(|g| g.name == n)
                            }) {
                                let total_nodes = group.all.len();
                                // Virtualized node list so subscriptions with hundreds of nodes
                                // only lay out the ~6 visible rows inside the popover.
                                ui.column()
                                    .style(
                                        Style::column()
                                            .fill()
                                            .bg(p.s3)
                                            .rounded(RADIUS_PANEL),
                                    )
                                    .children(|ui| {
                                        ui.list(total_nodes)
                                            .row_height(41.0)
                                            .fill()
                                            .scrollbar(Scrollbar::Hover)
                                            .show(|ui, idx| {
                                                let Some(node_arc) = group.all.get(idx) else {
                                                    return;
                                                };
                                                let node_name = node_arc.as_ref();
                                                let is_now = group.now == node_name;
                                                let meta = proxies.nodes.get(node_name);
                                                let delay = meta
                                                    .map(|m| m.delay)
                                                    .unwrap_or(DelayStatus::Untested);
                                                let testing = meta.is_some_and(|m| m.testing);
                                                let flag = meta.and_then(|m| m.region_flag);
                                                let proto =
                                                    meta.map(|m| m.protocol_badge).unwrap_or("NODE");

                                                ui.column()
                                                    .style(Style::column().w_fill())
                                                    .children(|ui| {
                                                        let (_, resp) = ui
                                                            .row()
                                                            .style(
                                                                Style::row()
                                                                    .w_fill()
                                                                    .h(40.0)
                                                                    .px(12.0)
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .gap(8.0)
                                                                    .bg(if is_now {
                                                                        p.accent_wash
                                                                    } else {
                                                                        p.s3
                                                                    }),
                                                            )
                                                            .children_with_response(|ui| {
                                                                ui.row()
                                                                    .style(
                                                                        Style::row()
                                                                            .w_fill()
                                                                            .items_center()
                                                                            .gap(6.0),
                                                                    )
                                                                    .children(|ui| {
                                                                        status_dot(
                                                                            ui,
                                                                            6.0,
                                                                            if is_now {
                                                                                p.accent
                                                                            } else {
                                                                                p.t3.alpha(0.25)
                                                                            },
                                                                        );
                                                                        if let Some(flag_emoji) =
                                                                            flag
                                                                        {
                                                                            ui.text(flag_emoji)
                                                                                .text_sm();
                                                                        }
                                                                        ui.text(node_name)
                                                                            .text_sm()
                                                                            .text_color(if is_now {
                                                                                p.t1
                                                                            } else {
                                                                                p.t2
                                                                            })
                                                                            .truncate();
                                                                    });

                                                                ui.row()
                                                                    .style(
                                                                        Style::row()
                                                                            .items_center()
                                                                            .gap(6.0),
                                                                    )
                                                                    .children(|ui| {
                                                                        ui.text(proto)
                                                                            .text_sm()
                                                                            .text_color(p.t3);
                                                                        signal_bars(
                                                                            ui, delay, testing, p,
                                                                        );
                                                                        if testing {
                                                                            ui.spinner().size(11.0);
                                                                        } else {
                                                                            match delay {
                                                                                DelayStatus::Ok(
                                                                                    ms,
                                                                                ) => {
                                                                                    ui.text(format!(
                                                                                        "{ms}ms"
                                                                                    ))
                                                                                    .text_sm()
                                                                                    .text_color(
                                                                                        delay_color(
                                                                                            delay,
                                                                                            p,
                                                                                        ),
                                                                                    );
                                                                                }
                                                                                DelayStatus::Timeout => {
                                                                                    ui.text("超时")
                                                                                        .text_sm()
                                                                                        .text_color(
                                                                                            p.timeout,
                                                                                        );
                                                                                }
                                                                                DelayStatus::Untested => {}
                                                                            }
                                                                        }
                                                                    });
                                                            });

                                                        if resp.clicked() {
                                                            action = PopoverAction::SelectNode {
                                                                group: group.name.clone(),
                                                                node: node_name.to_string(),
                                                            };
                                                        }
                                                        if idx + 1 < total_nodes {
                                                            hairline_divider(ui, p);
                                                        }
                                                    });
                                            });
                                    });

                                ui.row()
                                    .style(Style::row().w_fill().justify_end())
                                    .children(|ui| {
                                        if ui
                                            .button("测速当前组")
                                            .ghost()
                                            .small()
                                            .icon(IconName::Zap)
                                            .clicked()
                                        {
                                            action =
                                                PopoverAction::TestGroupDelay(group.name.clone());
                                        }
                                    });
                            }
                        });
                }
                PopoverTab::Token => {
                    render_popover_token_tab(
                        ui,
                        state,
                        ai_enabled,
                        ai_ledger,
                        ai_range,
                        ai_selected_day,
                        p,
                        &mut action,
                    );
                }
                PopoverTab::Traffic => {
                    ui.scroll()
                        .fill()
                        .scrollbar(Scrollbar::Hover)
                        .children(|ui| {
                            ui.column()
                                .style(Style::column().w_fill().p(10.0).gap(8.0))
                                .children(|ui| {
                                    // Live rate tiles
                                    ui.row().style(Style::row().w_fill().gap(8.0)).children(|ui| {
                                        ui.column()
                                            .style(
                                                Style::column()
                                                    .fill()
                                                    .bg(p.s3)
                                                    .rounded(RADIUS_PANEL)
                                                    .p(10.0)
                                                    .gap(4.0),
                                            )
                                            .children(|ui| {
                                                ui.row()
                                                    .style(Style::row().items_center().gap(4.0))
                                                    .children(|ui| {
                                                        ui.icon(IconName::ArrowUp)
                                                            .size(12.0)
                                                            .text_color(p.up);
                                                        ui.text("上行").text_sm().text_color(p.t3);
                                                    });
                                                ui.text(format_rate(rates.up_bps))
                                                    .font_semibold()
                                                    .text_color(p.t1);
                                            });

                                        ui.column()
                                            .style(
                                                Style::column()
                                                    .fill()
                                                    .bg(p.s3)
                                                    .rounded(RADIUS_PANEL)
                                                    .p(10.0)
                                                    .gap(4.0),
                                            )
                                            .children(|ui| {
                                                ui.row()
                                                    .style(Style::row().items_center().gap(4.0))
                                                    .children(|ui| {
                                                        ui.icon(IconName::ArrowDown)
                                                            .size(12.0)
                                                            .text_color(p.down);
                                                        ui.text("下行").text_sm().text_color(p.t3);
                                                    });
                                                ui.text(format_rate(rates.down_bps))
                                                    .font_semibold()
                                                    .text_color(p.t1);
                                            });
                                    });

                                    // Top today apps list
                                    let top_apps = ranking.iter().take(7).collect::<Vec<_>>();
                                    let max_b = top_apps
                                        .iter()
                                        .map(|r| r.total_bytes())
                                        .max()
                                        .unwrap_or(1)
                                        .max(1);

                                    ui.column()
                                        .style(Style::column().w_fill().bg(p.s3).rounded(RADIUS_PANEL))
                                        .children(|ui| {
                                            if top_apps.is_empty() {
                                                ui.column()
                                                    .style(Style::column().w_fill().py(28.0).items_center())
                                                    .children(|ui| {
                                                        ui.text("暂无今日流量")
                                                            .text_sm()
                                                            .text_color(p.t3);
                                                    });
                                            } else {
                                                for (idx, row) in top_apps.iter().enumerate() {
                                                    let frac = (row.total_bytes() as f64 / max_b as f64)
                                                        as f32;
                                                    ui.row()
                                                        .style(
                                                            Style::row()
                                                                .w_fill()
                                                                .h(44.0)
                                                                .px(12.0)
                                                                .gap(10.0)
                                                                .items_center(),
                                                        )
                                                        .children(|ui| {
                                                            ui.row()
                                                                .style(
                                                                    Style::row()
                                                                        .w(20.0)
                                                                        .h(20.0)
                                                                        .items_center()
                                                                        .justify_center(),
                                                                )
                                                                .children(|ui| {
                                                                    if let Some(bmp) =
                                                                        icons.get(&row.app_id)
                                                                    {
                                                                        ui.image(bmp).size(20.0, 20.0);
                                                                    } else {
                                                                        let fallback = match row
                                                                            .category
                                                                            .as_str()
                                                                        {
                                                                            "cli" => IconName::Terminal,
                                                                            "unattributed" => {
                                                                                IconName::Zap
                                                                            }
                                                                            "system" => IconName::Cpu,
                                                                            _ => IconName::Package,
                                                                        };
                                                                        ui.icon(fallback)
                                                                            .size(15.0)
                                                                            .text_color(p.t3);
                                                                    }
                                                                });

                                                            ui.column()
                                                                .style(Style::column().w_fill().gap(4.0))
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
                                                                            ui.text(&row.display_name)
                                                                                .text_sm()
                                                                                .text_color(p.t1)
                                                                                .truncate();
                                                                            ui.text(
                                                                                format_bytes_compact(
                                                                                    row.total_bytes(),
                                                                                ),
                                                                            )
                                                                            .text_sm()
                                                                            .text_color(p.t2);
                                                                        });
                                                                    ui.canvas(Sizing::FILL, 3.0)
                                                                        .paint(|pt| {
                                                                            let (cw, ch) = pt.size();
                                                                            pt.rounded(
                                                                                Rect::new(
                                                                                    0.0, 0.0, cw, ch,
                                                                                ),
                                                                                1.5,
                                                                                p.s1,
                                                                            );
                                                                            pt.rounded(
                                                                                Rect::new(
                                                                                    0.0,
                                                                                    0.0,
                                                                                    (cw * frac).max(2.0),
                                                                                    ch,
                                                                                ),
                                                                                1.5,
                                                                                p.accent.alpha(0.85),
                                                                            );
                                                                        });
                                                                });
                                                        });
                                                    if idx + 1 < top_apps.len() {
                                                        hairline_divider(ui, p);
                                                    }
                                                }
                                            }
                                        });
                                });
                        });
                }
                PopoverTab::Control => {
                    ui.scroll()
                        .fill()
                        .scrollbar(Scrollbar::Hover)
                        .children(|ui| {
                            ui.column()
                                .style(Style::column().w_fill().p(10.0).gap(8.0))
                                .children(|ui| {
                                    ui.column()
                                        .style(Style::column().w_fill().bg(p.s3).rounded(RADIUS_PANEL))
                                        .children(|ui| {
                                            pop_row(ui, p, "内核", |ui| {
                                                status_dot(
                                                    ui,
                                                    7.0,
                                                    if kernel_state.is_connected() {
                                                        p.ok
                                                    } else {
                                                        p.danger
                                                    },
                                                );
                                                ui.text(kernel_state.short_label())
                                                    .text_sm()
                                                    .text_color(p.t2);
                                            });
                                            hairline_divider(ui, p);
                                            pop_row(ui, p, "系统代理", |ui| {
                                                if ui.switch(sys_proxy, "").changed() {
                                                    action =
                                                        PopoverAction::ToggleSystemProxy(*sys_proxy);
                                                }
                                            });
                                            hairline_divider(ui, p);
                                            pop_row(ui, p, "TUN 模式", |ui| {
                                                if ui
                                                    .switch(tun_enabled, "")
                                                    .disabled(!*sys_proxy)
                                                    .changed()
                                                {
                                                    action = PopoverAction::ToggleTun(*tun_enabled);
                                                }
                                            });
                                            hairline_divider(ui, p);
                                            pop_row(ui, p, "菜单栏网速", |ui| {
                                                if ui.switch(show_tray_speed, "").changed() {
                                                    action = PopoverAction::ToggleTraySpeed(
                                                        *show_tray_speed,
                                                    );
                                                }
                                            });
                                            hairline_divider(ui, p);
                                            let (_, conn_resp) = ui
                                                .row()
                                                .style(
                                                    Style::row()
                                                        .w_fill()
                                                        .h(42.0)
                                                        .px(14.0)
                                                        .items_center()
                                                        .justify_between(),
                                                )
                                                .children_with_response(|ui| {
                                                    ui.text("活跃连接").text_sm().text_color(p.t1);
                                                    ui.row()
                                                        .style(Style::row().items_center().gap(6.0))
                                                        .children(|ui| {
                                                            ui.text(format!("{active_conn_count}"))
                                                                .text_sm()
                                                                .text_color(p.t2);
                                                            ui.icon(IconName::ChevronRight)
                                                                .size(13.0)
                                                                .text_color(p.t3);
                                                        });
                                                });
                                            if conn_resp.clicked() {
                                                action = PopoverAction::OpenConnections;
                                            }
                                        });
                                });
                        });
                }
            }

            hairline_divider(ui, p);

            // Footer bar (Magpie popover style)
            ui.row()
                .style(
                    Style::row()
                        .w_fill()
                        .h(38.0)
                        .px(14.0)
                        .items_center()
                        .justify_between(),
                )
                .children(|ui| {
                    ui.row()
                        .style(Style::row().items_center().gap(6.0))
                        .children(|ui| {
                            status_dot(
                                ui,
                                6.0,
                                if kernel_state.is_connected() {
                                    p.ok
                                } else {
                                    p.danger
                                },
                            );
                            ui.text(format!(
                                "↑{}  ↓{}",
                                format_rate(rates.up_bps),
                                format_rate(rates.down_bps)
                            ))
                            .text_sm()
                            .text_color(p.t3);
                        });

                    if ui.button("退出").ghost().small().clicked() {
                        action = PopoverAction::Quit;
                    }
                });
        });

    action
}

fn pop_row(ui: &mut Ui<'_>, p: Palette, label: &str, right: impl FnOnce(&mut Ui<'_>)) {
    ui.row()
        .style(
            Style::row()
                .w_fill()
                .h(42.0)
                .px(14.0)
                .items_center()
                .justify_between(),
        )
        .children(|ui| {
            ui.text(label).text_sm().text_color(p.t1);
            ui.row()
                .style(Style::row().items_center().gap(6.0))
                .children(right);
        });
}

#[allow(clippy::too_many_arguments)]
fn render_popover_token_tab(
    ui: &mut Ui<'_>,
    state: &mut PopoverViewState,
    ai_enabled: bool,
    ledger: &AiLedgerSnapshot,
    ai_range: AiTimeRange,
    ai_selected_day: Option<i32>,
    p: Palette,
    action: &mut PopoverAction,
) {
    if !ai_enabled {
        ui.column()
            .style(Style::column().fill().p(10.0))
            .children(|ui| {
                ui.row()
                    .style(
                        Style::row()
                            .w_fill()
                            .bg(p.s3)
                            .rounded(RADIUS_PANEL)
                            .px(14.0)
                            .py(12.0)
                            .items_center()
                            .justify_between(),
                    )
                    .children(|ui| {
                        ui.text("AI 统计已关闭").text_sm().text_color(p.t2);
                        if ui.button("前往设置").small().clicked() {
                            *action = PopoverAction::OpenAiSettings;
                        }
                    });
            });
        return;
    }

    let t = &ledger.totals;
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
    let sum_bar = inp.saturating_add(cache_all).saturating_add(out_all).max(1) as f32;

    let cost_txt = if t.cost_usd.is_some() {
        format_usd(t.cost_usd, t.unpriced_count)
    } else if t.unpriced_count > 0 {
        "未计价".to_string()
    } else {
        "—".to_string()
    };
    let req_txt = t
        .request_count
        .map(|n| format!("{n} 次"))
        .unwrap_or_else(|| format!("{} 批", t.row_count));
    let hit_txt = t
        .cache_hit_pct()
        .map(|v| format!("{v:.1}%"))
        .unwrap_or_else(|| "—".to_string());

    let scope_label = if let Some(day) = ai_selected_day {
        let (_, m, d) = ymd_from_day_int(day);
        format!("{m:02}/{d:02}")
    } else {
        match ai_range {
            AiTimeRange::Today => "今日".to_string(),
            AiTimeRange::Days7 => "近 7 天".to_string(),
            AiTimeRange::Days30 => "近 30 天".to_string(),
            AiTimeRange::Days90 => "近 90 天".to_string(),
        }
    };

    ui.scroll()
        .fill()
        .scrollbar(Scrollbar::Hover)
        .children(|ui| {
            ui.column()
                .style(Style::column().w_fill().p(10.0).gap(8.0))
                .children(|ui| {
                    // 1. Hero summary card
                    ui.column()
                        .style(
                            Style::column()
                                .w_fill()
                                .bg(p.s3)
                                .rounded(RADIUS_PANEL)
                                .px(12.0)
                                .pt(10.0)
                                .pb(12.0)
                                .gap(10.0),
                        )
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
                                    ui.text(scope_label).text_sm().text_color(p.t3);
                                    let mut seg_range = if ai_selected_day.is_some() {
                                        None
                                    } else {
                                        Some(ai_range)
                                    };
                                    if ui
                                        .segmented(&mut seg_range)
                                        .small()
                                        .children(|g| {
                                            g.item(Some(AiTimeRange::Today), "今日");
                                            g.item(Some(AiTimeRange::Days7), "7d");
                                            g.item(Some(AiTimeRange::Days30), "30d");
                                        })
                                    {
                                        if let Some(next_r) = seg_range {
                                            *action = PopoverAction::SelectAiRange(next_r);
                                        }
                                    }
                                });

                            ui.row()
                                .style(
                                    Style::row()
                                        .w_fill()
                                        .items_end()
                                        .justify_between()
                                        .gap(8.0),
                                )
                                .children(|ui| {
                                    ui.text(format_tokens(tok_total))
                                        .text_size(22.0)
                                        .font_semibold()
                                        .tabular_nums(true)
                                        .text_color(p.t1);
                                    ui.column()
                                        .style(Style::column().items_end().gap(2.0))
                                        .children(|ui| {
                                            ui.text(cost_txt)
                                                .text_size(13.5)
                                                .font_semibold()
                                                .tabular_nums(true)
                                                .text_color(p.t1);
                                            ui.text(format!("{req_txt} · 命中 {hit_txt}"))
                                                .text_size(11.0)
                                                .tabular_nums(true)
                                                .text_color(p.t3);
                                        });
                                });

                            // Composition bar + single-line breakdown
                            ui.column()
                                .style(Style::column().w_fill().gap(6.0))
                                .children(|ui| {
                                    let track_bg = p.hover_wash;
                                    let c_in = p.danger;
                                    let c_cr = p.accent;
                                    let c_out = p.down;
                                    ui.canvas(Sizing::FILL, 4.0)
                                        .pointer_events_none()
                                        .paint(move |pt| {
                                            let (w, h) = pt.size();
                                            pt.rounded(
                                                Rect::new(0.0, 0.0, w, h),
                                                h * 0.5,
                                                track_bg,
                                            );
                                            if tok_total <= 0 {
                                                return;
                                            }
                                            let segs = [
                                                (inp as f32 / sum_bar, c_in),
                                                (cache_all as f32 / sum_bar, c_cr),
                                                (out_all as f32 / sum_bar, c_out),
                                            ];
                                            let mut x = 0.0;
                                            let active_cnt =
                                                segs.iter().filter(|(f, _)| *f > 0.0).count();
                                            let gap = if active_cnt > 1 { 1.0 } else { 0.0 };
                                            for (idx, (frac, col)) in segs.iter().enumerate() {
                                                if *frac <= 0.0 {
                                                    continue;
                                                }
                                                let raw_w = if idx + 1 == segs.len() {
                                                    (w - x).max(0.0)
                                                } else {
                                                    (w * *frac).max(2.0).min((w - x).max(0.0))
                                                };
                                                let dw = (raw_w - gap).max(1.0);
                                                pt.rounded(
                                                    Rect::new(x, 0.0, dw, h),
                                                    h * 0.5,
                                                    *col,
                                                );
                                                x += raw_w;
                                            }
                                        });

                                    ui.row()
                                        .style(Style::row().w_fill().justify_between().gap(6.0))
                                        .children(|ui| {
                                            pop_comp_item(ui, p.danger, "入", inp, p);
                                            pop_comp_item(ui, p.accent, "缓", cache_all, p);
                                            pop_comp_item(ui, p.down, "出", out_all, p);
                                        });
                                });
                        });

                    // 2. 30-day activity strip
                    render_popover_30d_strip(
                        ui,
                        state,
                        &ledger.heatmap,
                        ai_range,
                        ai_selected_day,
                        p,
                        action,
                    );

                    // 3. Model / Tool two-line rows
                    render_popover_ai_list(
                        ui,
                        state,
                        &ledger.by_model,
                        &ledger.by_source,
                        p,
                    );
                });
        });
}

fn pop_comp_item(ui: &mut Ui<'_>, dot: cpui::Color, label: &str, tokens: i64, p: Palette) {
    ui.row()
        .style(Style::row().items_center().gap(4.0))
        .children(|ui| {
            status_dot(ui, 5.0, dot);
            ui.text(label).text_size(11.0).text_color(p.t3);
            ui.text(format_tokens(tokens))
                .text_size(11.0)
                .font_medium()
                .tabular_nums(true)
                .text_color(p.t1);
        });
}

fn render_popover_30d_strip(
    ui: &mut Ui<'_>,
    state: &mut PopoverViewState,
    heatmap: &[AiHeatmapDay],
    ai_range: AiTimeRange,
    ai_selected_day: Option<i32>,
    p: Palette,
    action: &mut PopoverAction,
) {
    let today = local_day_int(now_unix_secs());
    let start_day = shift_day_int(today, -(POPOVER_STRIP_DAYS as i32 - 1));
    let map: HashMap<i32, &AiHeatmapDay> = heatmap.iter().map(|d| (d.day, d)).collect();

    let mut days = [0_i32; POPOVER_STRIP_DAYS];
    let mut vals = [0_i64; POPOVER_STRIP_DAYS];
    let mut reqs: [Option<i64>; POPOVER_STRIP_DAYS] = [None; POPOVER_STRIP_DAYS];
    let mut max_val = 0_i64;
    for k in 0..POPOVER_STRIP_DAYS {
        let day = shift_day_int(start_day, k as i32);
        days[k] = day;
        if let Some(entry) = map.get(&day) {
            let v = entry.total_tokens.max(0);
            vals[k] = v;
            reqs[k] = entry.request_count;
            if v > max_val {
                max_val = v;
            }
        }
    }

    // Hit-test pointer against previous frame strip rect
    let mut next_hover: Option<i32> = None;
    if state.strip_rect.w > POPOVER_STRIP_PAD * 2.0 + 30.0 {
        if let Some((px, py)) = ui.pointer() {
            let r = state.strip_rect;
            if px >= r.x && px <= r.x + r.w && py >= r.y && py <= r.y + r.h {
                let inner_w = (r.w - POPOVER_STRIP_PAD * 2.0).max(1.0);
                let pitch = (inner_w + POPOVER_STRIP_GAP) / POPOVER_STRIP_DAYS as f32;
                let col = ((px - r.x - POPOVER_STRIP_PAD) / pitch) as i32;
                if col >= 0 && (col as usize) < POPOVER_STRIP_DAYS {
                    next_hover = Some(days[col as usize]);
                }
            }
        }
    }
    state.hovered_strip_day = next_hover;

    let hover_readout = next_hover.map(|day| {
        let idx = days.iter().position(|&d| d == day);
        let (_, m, d) = ymd_from_day_int(day);
        if let Some(k) = idx {
            let req_str = match reqs[k] {
                Some(n) => format!("{n} 次"),
                None if vals[k] == 0 => "0 次".to_string(),
                None => "—".to_string(),
            };
            format!("{m:02}/{d:02} · {} · {req_str}", format_tokens(vals[k]))
        } else {
            format!("{m:02}/{d:02} · 0 · 0 次")
        }
    });

    let est_w = state.strip_rect.w.max(324.0);
    let est_cell = ((est_w - POPOVER_STRIP_PAD * 2.0 - (POPOVER_STRIP_DAYS as f32 - 1.0) * POPOVER_STRIP_GAP)
        / POPOVER_STRIP_DAYS as f32)
        .clamp(6.0, 11.0);
    let strip_h = est_cell + POPOVER_STRIP_PAD * 2.0;

    ui.column()
        .style(
            Style::column()
                .w_fill()
                .bg(p.s3)
                .rounded(RADIUS_PANEL)
                .px(12.0)
                .py(9.0)
                .gap(6.0),
        )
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
                    ui.text("30 天").text_sm().text_color(p.t3);
                    if let Some(rd) = hover_readout {
                        ui.text(rd)
                            .text_size(11.0)
                            .tabular_nums(true)
                            .text_color(p.t2)
                            .truncate();
                    }
                });

            let hovered_day = state.hovered_strip_day;
            let active_span = match ai_range {
                AiTimeRange::Today => 1,
                AiTimeRange::Days7 => 7,
                AiTimeRange::Days30 | AiTimeRange::Days90 => POPOVER_STRIP_DAYS,
            };
            let accent = p.accent;
            let zero_base = p.t1;

            let resp = ui
                .canvas(Sizing::FILL, strip_h)
                .track_pointer()
                .paint(move |pt| {
                    let (w, h) = pt.size();
                    let inner_w = (w - POPOVER_STRIP_PAD * 2.0).max(1.0);
                    let cell_s = ((inner_w - (POPOVER_STRIP_DAYS as f32 - 1.0) * POPOVER_STRIP_GAP)
                        / POPOVER_STRIP_DAYS as f32)
                        .max(4.0);
                    let pitch = cell_s + POPOVER_STRIP_GAP;
                    let y = (h - cell_s) * 0.5;
                    let radius = (cell_s * 0.28).clamp(1.5, 3.0);

                    let mut hover_cell: Option<(f32, usize, bool)> = None;
                    let mut select_cell: Option<f32> = None;

                    for k in 0..POPOVER_STRIP_DAYS {
                        let day = days[k];
                        let x = POPOVER_STRIP_PAD + k as f32 * pitch;
                        let lvl = heatmap_level(vals[k], max_val);
                        let is_hov = hovered_day == Some(day);
                        let is_sel = ai_selected_day == Some(day);
                        if is_hov {
                            hover_cell = Some((x, lvl, is_sel));
                            continue;
                        }
                        if is_sel {
                            select_cell = Some(x);
                            continue;
                        }
                        let in_scope = if ai_selected_day.is_some() {
                            false
                        } else {
                            k >= POPOVER_STRIP_DAYS - active_span
                        };
                        let dim = if in_scope { 1.0 } else { 0.35 };
                        let col = if lvl == 0 {
                            zero_base.alpha(HEAT_LEVEL_ALPHA[0] * dim)
                        } else {
                            accent.alpha(HEAT_LEVEL_ALPHA[lvl] * dim)
                        };
                        pt.rounded(Rect::new(x, y, cell_s, cell_s), radius, col);
                    }

                    if let Some(x) = select_cell {
                        let sc = cell_s * HEATMAP_SELECT_SCALE;
                        let dx = (sc - cell_s) * 0.5;
                        pt.rounded(
                            Rect::new(x - dx, y - dx, sc, sc),
                            radius + 0.4,
                            accent,
                        );
                    }

                    if let Some((x, lvl, is_sel)) = hover_cell {
                        let sc = cell_s * HEATMAP_HOVER_SCALE;
                        let dx = (sc - cell_s) * 0.5;
                        let col = if is_sel {
                            accent
                        } else if lvl == 0 {
                            zero_base.alpha(0.16)
                        } else {
                            accent.alpha((HEAT_LEVEL_ALPHA[lvl] + 0.14).min(1.0))
                        };
                        pt.rounded(
                            Rect::new(x - dx, y - dx, sc, sc),
                            radius + 0.5,
                            col,
                        );
                    }
                });
            state.strip_rect = resp.rect();

            if resp.clicked() {
                if let Some(day) = state.hovered_strip_day {
                    let next = if ai_selected_day == Some(day) {
                        None
                    } else {
                        Some(day)
                    };
                    *action = PopoverAction::SelectAiDay(next);
                }
            }
        });
}

fn render_popover_ai_list(
    ui: &mut Ui<'_>,
    state: &mut PopoverViewState,
    models: &[AiGroupRow],
    tools: &[AiGroupRow],
    p: Palette,
) {
    let is_models = state.ai_list_tab == PopoverAiListTab::Models;
    let rows = if is_models { models } else { tools };
    let sum_tok: i64 = rows
        .iter()
        .map(|r| r.totals.total_tokens().max(0))
        .sum::<i64>()
        .max(1);

    ui.column()
        .style(Style::column().w_fill().bg(p.s3).rounded(RADIUS_PANEL))
        .children(|ui| {
            ui.row()
                .style(Style::row().w_fill().px(12.0).pt(8.0).pb(4.0))
                .children(|ui| {
                    ui.segmented(&mut state.ai_list_tab).small().children(|g| {
                        g.item(PopoverAiListTab::Models, "模型");
                        g.item(PopoverAiListTab::Tools, "工具");
                    });
                });

            if rows.is_empty() {
                ui.column()
                    .style(Style::column().w_fill().py(22.0).items_center())
                    .children(|ui| {
                        ui.text("暂无记录").text_sm().text_color(p.t3);
                    });
                return;
            }

            let visible_rows: Vec<&AiGroupRow> = rows
                .iter()
                .filter(|r| r.totals.total_tokens() > 0)
                .collect();
            if visible_rows.is_empty() {
                ui.column()
                    .style(Style::column().w_fill().py(22.0).items_center())
                    .children(|ui| {
                        ui.text("暂无记录").text_sm().text_color(p.t3);
                    });
                return;
            }

            for (idx, row) in visible_rows.iter().enumerate() {
                if idx > 0 {
                    ui.row()
                        .style(Style::row().w_fill().px(12.0))
                        .children(|ui| hairline_divider(ui, p));
                }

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

                let cost_txt = if row.totals.cost_usd.is_some() {
                    format_usd(row.totals.cost_usd, row.totals.unpriced_count)
                } else if row.totals.unpriced_count > 0 {
                    "未计价".to_string()
                } else {
                    "—".to_string()
                };

                let icon = if is_models {
                    resolve_model_icon(&row.provider, &row.key)
                } else {
                    resolve_tool_icon(&row.key)
                };

                ui.column()
                    .style(Style::column().w_fill().px(12.0).py(8.0).gap(2.0))
                    .children(|ui| {
                        // Line 1: icon + name | total + share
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
                                    .style(Style::row().fill().items_center().gap(6.0))
                                    .children(|ui| {
                                        render_vendor_icon(
                                            ui,
                                            icon,
                                            &row.label,
                                            13.0,
                                            p.t2,
                                            p.accent_wash,
                                            p.accent,
                                        );
                                        ui.text(&row.label)
                                            .text_sm()
                                            .font_medium()
                                            .text_color(p.t1)
                                            .truncate();
                                    });
                                ui.row()
                                    .style(Style::row().items_baseline().gap(6.0))
                                    .children(|ui| {
                                        ui.text(format_tokens(tot))
                                            .text_sm()
                                            .font_semibold()
                                            .tabular_nums(true)
                                            .text_color(p.t1);
                                        ui.text(format!("{pct:.0}%"))
                                            .text_size(11.0)
                                            .tabular_nums(true)
                                            .text_color(p.t3);
                                    });
                            });

                        // Line 2: input / cache / output | cost
                        ui.row()
                            .style(
                                Style::row()
                                    .w_fill()
                                    .pl(19.0)
                                    .items_center()
                                    .justify_between()
                                    .gap(8.0),
                            )
                            .children(|ui| {
                                ui.text(format!(
                                    "入 {}  缓 {}  出 {}",
                                    format_tokens(inp),
                                    format_tokens(cache),
                                    format_tokens(out),
                                ))
                                .text_size(11.0)
                                .tabular_nums(true)
                                .text_color(p.t3)
                                .truncate();
                                ui.text(cost_txt)
                                    .text_size(11.0)
                                    .tabular_nums(true)
                                    .text_color(p.t3);
                            });
                    });
            }
        });
}
