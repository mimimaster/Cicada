use std::collections::HashMap;

use cpui::{Bitmap, Rect, Scrollbar, Style, Ui};
use cpui_icons::IconName;

use crate::contracts::{
    format_bytes_compact, format_rate, AppRankingRow, DelayStatus, KernelState, LiveRates,
    ProxiesSnapshot, ProxyMode,
};
use crate::ui::theme::{Palette, RADIUS_CONTROL, RADIUS_PANEL};
use crate::ui::widgets::{
    cicada_mark, delay_color, hairline_divider, signal_bars, sorted_visible_groups, status_dot,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PopoverTab {
    #[default]
    Traffic,
    Proxies,
    Control,
}

#[derive(Debug, Default)]
pub struct PopoverViewState {
    pub tab: PopoverTab,
    pub expanded_group: Option<String>,
}

pub enum PopoverAction {
    None,
    Refresh,
    OpenMainWindow,
    OpenSettings,
    OpenConnections,
    SetMode(ProxyMode),
    SelectNode { group: String, node: String },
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

            // Segmented Tabs: 流量 | 代理 N | 控制
            ui.row()
                .style(Style::row().w_fill().px(14.0).pb(10.0))
                .children(|ui| {
                    ui.segmented(&mut state.tab)
                        .small()
                        .w_fill()
                        .children(|g| {
                            g.item(PopoverTab::Traffic, "流量");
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
                                                if ui.switch(tun_enabled, "").changed() {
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

use cpui::Sizing;
