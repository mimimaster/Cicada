use std::cmp::Ordering;

use cpui::{Align, Scrollbar, Sort, SortDirection, Style, TableColumn, Ui};
use cpui_icons::IconName;

use crate::contracts::{
    contains_ignore_ascii_case, DelayStatus, ProxiesSnapshot, ProxyGroup, ProxyMode,
};
use crate::ui::theme::{Palette, RADIUS_CARD, RADIUS_CONTROL, RADIUS_PANEL, SIDEBAR_WIDTH};
use crate::ui::widgets::{delay_color, is_info_node_name, signal_bars, sorted_visible_groups, status_dot};

const GRID_MIN_COL_WIDTH: f32 = 224.0;
const GRID_GAP: f32 = 10.0;
const GRID_CARD_HEIGHT: f32 = 62.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProxyLayoutMode {
    #[default]
    Grid,
    List,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProxySortMode {
    #[default]
    Default,
    Delay,
    Name,
}

#[derive(Debug, Default)]
pub struct ProxyViewState {
    pub selected_group: Option<String>,
    pub search: String,
    pub layout_mode: ProxyLayoutMode,
    pub sort_mode: ProxySortMode,
    pub hide_info_nodes: bool,
    pub table_sort: Option<Sort>,
    pub hovered_delay_node: Option<String>,

    // Measured width of the grid viewport for virtualized row column count.
    grid_width: f32,

    // Cached filtered/sorted node indices into `active_group.all`.
    cached_rev: u64,
    cached_group: String,
    cached_search: String,
    cached_sort: ProxySortMode,
    cached_hide_info: bool,
    cached_layout: ProxyLayoutMode,
    cached_table_sort: Option<Sort>,
    cached_indices: Vec<usize>,
}

impl ProxyViewState {
    pub fn clear_cache(&mut self) {
        self.cached_rev = 0;
        self.cached_group.clear();
        self.cached_group.shrink_to_fit();
        self.cached_search.clear();
        self.cached_search.shrink_to_fit();
        self.cached_indices.clear();
        self.cached_indices.shrink_to_fit();
        self.hovered_delay_node = None;
    }

    fn ensure_filtered_nodes(&mut self, proxies: &ProxiesSnapshot, group: &ProxyGroup) {
        if self.cached_rev == proxies.revision
            && self.cached_group == group.name
            && self.cached_search == self.search
            && self.cached_sort == self.sort_mode
            && self.cached_hide_info == self.hide_info_nodes
            && self.cached_layout == self.layout_mode
            && self.cached_table_sort == self.table_sort
            && self.cached_indices.len() <= group.all.len()
        {
            return;
        }

        let q = self.search.trim().to_ascii_lowercase();
        self.cached_indices.clear();
        self.cached_indices.reserve(group.all.len());

        for (i, name) in group.all.iter().enumerate() {
            let meta = proxies.nodes.get(name.as_ref());
            if self.hide_info_nodes {
                let is_info = meta
                    .map(|m| m.is_info_node)
                    .unwrap_or_else(|| is_info_node_name(name));
                if is_info {
                    continue;
                }
            }
            if !q.is_empty() {
                let proto = meta.map(|m| m.node_type.as_str()).unwrap_or("");
                let badge = meta.map(|m| m.protocol_badge).unwrap_or("NODE");
                if !contains_ignore_ascii_case(name, &q)
                    && !contains_ignore_ascii_case(proto, &q)
                    && !contains_ignore_ascii_case(badge, &q)
                {
                    continue;
                }
            }
            self.cached_indices.push(i);
        }

        match self.sort_mode {
            ProxySortMode::Default => {}
            ProxySortMode::Delay => {
                self.cached_indices.sort_unstable_by(|&ia, &ib| {
                    let a = group.all[ia].as_ref();
                    let b = group.all[ib].as_ref();
                    let da = proxies
                        .nodes
                        .get(a)
                        .map(|m| m.delay.sort_key())
                        .unwrap_or(DelayStatus::Untested.sort_key());
                    let db = proxies
                        .nodes
                        .get(b)
                        .map(|m| m.delay.sort_key())
                        .unwrap_or(DelayStatus::Untested.sort_key());
                    da.cmp(&db).then_with(|| a.cmp(b))
                });
            }
            ProxySortMode::Name => {
                self.cached_indices
                    .sort_unstable_by(|&ia, &ib| group.all[ia].cmp(&group.all[ib]));
            }
        }

        if self.layout_mode == ProxyLayoutMode::List {
            if let Some(sort) = self.table_sort {
                self.cached_indices.sort_unstable_by(|&ia, &ib| {
                    let a = group.all[ia].as_ref();
                    let b = group.all[ib].as_ref();
                    let ord = match sort.column {
                        0 => a.cmp(b),
                        1 => {
                            let pa = proxies
                                .nodes
                                .get(a)
                                .map(|m| m.protocol_badge)
                                .unwrap_or("NODE");
                            let pb = proxies
                                .nodes
                                .get(b)
                                .map(|m| m.protocol_badge)
                                .unwrap_or("NODE");
                            pa.cmp(pb).then_with(|| a.cmp(b))
                        }
                        2 => {
                            let da = proxies
                                .nodes
                                .get(a)
                                .map(|m| m.delay.sort_key())
                                .unwrap_or(DelayStatus::Untested.sort_key());
                            let db = proxies
                                .nodes
                                .get(b)
                                .map(|m| m.delay.sort_key())
                                .unwrap_or(DelayStatus::Untested.sort_key());
                            da.cmp(&db).then_with(|| a.cmp(b))
                        }
                        _ => Ordering::Equal,
                    };
                    match sort.direction {
                        SortDirection::Ascending => ord,
                        SortDirection::Descending => ord.reverse(),
                    }
                });
            }
        }

        self.cached_rev = proxies.revision;
        self.cached_group.clear();
        self.cached_group.push_str(&group.name);
        self.cached_search.clear();
        self.cached_search.push_str(&self.search);
        self.cached_sort = self.sort_mode;
        self.cached_hide_info = self.hide_info_nodes;
        self.cached_layout = self.layout_mode;
        self.cached_table_sort = self.table_sort;
    }
}

pub enum ProxyAction {
    None,
    SetMode(ProxyMode),
    ToggleSystemProxy(bool),
    ToggleTun(bool),
    SelectNode { group: String, node: String },
    TestGroupDelay(String),
    TestNodeDelay(String),
    CopyNodeName(String),
}

pub fn render_proxy_view(
    ui: &mut Ui<'_>,
    state: &mut ProxyViewState,
    proxies: &ProxiesSnapshot,
    mode: &mut ProxyMode,
    sys_proxy: &mut bool,
    tun_enabled: &mut bool,
    p: Palette,
) -> ProxyAction {
    let mut action = ProxyAction::None;

    let visible_groups = sorted_visible_groups(proxies, *mode);

    let selection_valid = state
        .selected_group
        .as_deref()
        .is_some_and(|sel| visible_groups.iter().any(|g| g.name == sel));
    if !selection_valid {
        state.selected_group = if *mode == ProxyMode::Global {
            visible_groups
                .iter()
                .find(|g| g.name == "GLOBAL")
                .or_else(|| visible_groups.first())
                .map(|g| g.name.clone())
        } else {
            visible_groups.first().map(|g| g.name.clone())
        };
    }

    let active_group = state
        .selected_group
        .as_deref()
        .and_then(|name| visible_groups.iter().copied().find(|g| g.name == name));

    ui.column()
        .style(Style::column().fill().px(18.0).pt(6.0).pb(14.0).gap(10.0))
        .children(|ui| {
            // Row 1: Mode | System Proxy & TUN switches
            ui.row()
                .style(
                    Style::row()
                        .w_fill()
                        .items_center()
                        .justify_between()
                        .gap(12.0),
                )
                .children(|ui| {
                    let changed = ui.segmented(mode).small().children(|g| {
                        g.item(ProxyMode::Rule, ProxyMode::Rule.label());
                        g.item(ProxyMode::Global, ProxyMode::Global.label());
                        g.item(ProxyMode::Direct, ProxyMode::Direct.label());
                    });
                    if changed {
                        action = ProxyAction::SetMode(*mode);
                    }

                    ui.row()
                        .style(Style::row().items_center().gap(14.0))
                        .children(|ui| {
                            if ui.switch(sys_proxy, "系统代理").changed() {
                                action = ProxyAction::ToggleSystemProxy(*sys_proxy);
                            }
                            if ui
                                .switch(tun_enabled, "TUN")
                                .disabled(!*sys_proxy)
                                .changed()
                            {
                                action = ProxyAction::ToggleTun(*tun_enabled);
                            }
                        });
                });

            // Horizontal slim group pills
            if !visible_groups.is_empty() {
                ui.scroll()
                    .style(Style::row().w_fill().gap(8.0))
                    .scrollbar(Scrollbar::Never)
                    .children(|ui| {
                        for group in &visible_groups {
                            let is_active =
                                state.selected_group.as_deref() == Some(group.name.as_str());
                            let bg = if is_active { p.accent_wash } else { p.s3 };
                            let (_, resp) = ui
                                .row()
                                .style(
                                    Style::row()
                                        .h(32.0)
                                        .px(12.0)
                                        .gap(8.0)
                                        .items_center()
                                        .bg(bg)
                                        .border(
                                            if is_active { 1.0 } else { 0.0 },
                                            p.accent.alpha(0.36),
                                        )
                                        .rounded(RADIUS_CONTROL),
                                )
                                .children_with_response(|ui| {
                                    ui.text(&group.name)
                                        .text_sm()
                                        .font_medium()
                                        .text_color(if is_active { p.accent } else { p.t1 })
                                        .truncate();
                                    ui.text(format!("{}", group.all.len()))
                                        .text_sm()
                                        .text_color(p.t3);
                                });
                            if resp.clicked() {
                                state.selected_group = Some(group.name.clone());
                            }
                        }
                    });
            }

            // Row 2: search | sort (默认/延迟) | grid/list | filter | test delay
            let any_testing = active_group.is_some_and(|g| {
                g.all
                    .iter()
                    .any(|n| proxies.nodes.get(n.as_ref()).is_some_and(|m| m.testing))
            });

            ui.row()
                .style(
                    Style::row()
                        .w_fill()
                        .items_center()
                        .justify_between()
                        .gap(10.0),
                )
                .children(|ui| {
                    ui.text_input(&mut state.search)
                        .placeholder("搜索节点")
                        .icon(IconName::Search)
                        .clearable()
                        .w(210.0);

                    ui.row()
                        .style(Style::row().items_center().gap(6.0))
                        .children(|ui| {
                            ui.segmented(&mut state.sort_mode).small().children(|g| {
                                g.item(ProxySortMode::Default, "默认");
                                g.item(ProxySortMode::Delay, "延迟");
                            });

                            ui.segmented(&mut state.layout_mode).small().children(|g| {
                                g.item(ProxyLayoutMode::Grid, "")
                                    .icon(IconName::Modules)
                                    .tooltip("卡片");
                                g.item(ProxyLayoutMode::List, "")
                                    .icon(IconName::List)
                                    .tooltip("列表");
                            });

                            let filter_btn = ui
                                .button(if state.hide_info_nodes {
                                    "已过滤"
                                } else {
                                    ""
                                })
                                .small()
                                .ghost()
                                .icon(if state.hide_info_nodes {
                                    IconName::EyeOff
                                } else {
                                    IconName::Filter
                                })
                                .tooltip("隐藏流量/到期提示节点");
                            if filter_btn.clicked() {
                                state.hide_info_nodes = !state.hide_info_nodes;
                            }

                            if any_testing {
                                ui.spinner().size(14.0);
                            } else if ui.button("测速").small().icon(IconName::Zap).clicked() {
                                if let Some(ref g) = state.selected_group {
                                    action = ProxyAction::TestGroupDelay(g.clone());
                                }
                            }
                        });
                });

            // 4. Filter & sort active group nodes (cached across frames)
            let Some(group) = active_group else {
                ui.column()
                    .style(
                        Style::column()
                            .fill()
                            .bg(p.s3)
                            .rounded(RADIUS_PANEL)
                            .items_center()
                            .justify_center(),
                    )
                    .children(|ui| {
                        ui.empty("未连接内核").icon(IconName::Globe);
                    });
                return;
            };

            state.ensure_filtered_nodes(proxies, group);
            let node_count = state.cached_indices.len();

            if node_count == 0 {
                ui.column()
                    .style(
                        Style::column()
                            .fill()
                            .bg(p.s3)
                            .rounded(RADIUS_PANEL)
                            .items_center()
                            .justify_center(),
                    )
                    .children(|ui| {
                        ui.empty("无匹配节点").icon(IconName::Search);
                    });
                return;
            }

            match state.layout_mode {
                ProxyLayoutMode::Grid => {
                    // Virtualized multi-column grid via `ui.list` so only visible rows are laid out.
                    let avail_w = if state.grid_width > 64.0 {
                        state.grid_width
                    } else {
                        (ui.window_size().0 - SIDEBAR_WIDTH - 36.0).max(GRID_MIN_COL_WIDTH)
                    };
                    let cols = ((avail_w + GRID_GAP) / (GRID_MIN_COL_WIDTH + GRID_GAP))
                        .floor()
                        .max(1.0) as usize;
                    let row_count = node_count.div_ceil(cols);

                    let (_, area_resp) = ui
                        .column()
                        .style(Style::column().fill())
                        .children_with_response(|ui| {
                            let indices = &state.cached_indices;
                            let hovered_node = &mut state.hovered_delay_node;
                            ui.list(row_count)
                                .row_height(GRID_CARD_HEIGHT + GRID_GAP)
                                .fill()
                                .scrollbar(Scrollbar::Hover)
                                .show(|ui, row_idx| {
                                    let start = row_idx * cols;
                                    ui.row()
                                        .style(
                                            Style::row()
                                                .w_fill()
                                                .h(GRID_CARD_HEIGHT)
                                                .gap(GRID_GAP),
                                        )
                                        .children(|ui| {
                                            for col_idx in 0..cols {
                                                let item_pos = start + col_idx;
                                                let Some(&orig_idx) = indices.get(item_pos) else {
                                                    // Invisible filler cell keeps trailing row cards aligned.
                                                    ui.column()
                                                        .style(Style::column().fill())
                                                        .children(|_| {});
                                                    continue;
                                                };
                                                let Some(node_arc) = group.all.get(orig_idx) else {
                                                    continue;
                                                };
                                                let node_name = node_arc.as_ref();
                                                let is_now = group.now == node_name;
                                                let meta = proxies.nodes.get(node_name);
                                                let proto =
                                                    meta.map(|m| m.protocol_badge).unwrap_or("NODE");
                                                let flag = meta.and_then(|m| m.region_flag);
                                                let delay = meta
                                                    .map(|m| m.delay)
                                                    .unwrap_or(DelayStatus::Untested);
                                                let testing = meta.is_some_and(|m| m.testing);

                                                let bg = if is_now { p.accent_wash } else { p.s3 };
                                                let border = if is_now {
                                                    p.accent.alpha(0.42)
                                                } else {
                                                    p.s3
                                                };

                                                let mut test_single = false;
                                                let (_, resp) = ui
                                                    .column()
                                                    .style(
                                                        Style::column()
                                                            .fill()
                                                            .h(GRID_CARD_HEIGHT)
                                                            .px(12.0)
                                                            .py(9.0)
                                                            .justify_between()
                                                            .bg(bg)
                                                            .border(
                                                                if is_now { 1.0 } else { 0.0 },
                                                                border,
                                                            )
                                                            .rounded(RADIUS_CARD),
                                                    )
                                                    .children_with_response(|ui| {
                                                        ui.row()
                                                            .style(
                                                                Style::row()
                                                                    .w_fill()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .gap(6.0),
                                                            )
                                                            .children(|ui| {
                                                                ui.row()
                                                                    .style(
                                                                        Style::row()
                                                                            .w_fill()
                                                                            .items_center()
                                                                            .gap(5.0),
                                                                    )
                                                                    .children(|ui| {
                                                                        if let Some(flag_emoji) =
                                                                            flag
                                                                        {
                                                                            ui.text(flag_emoji)
                                                                                .text_sm();
                                                                        }
                                                                        ui.text(node_name)
                                                                            .text_sm()
                                                                            .font_medium()
                                                                            .text_color(if is_now {
                                                                                p.t1
                                                                            } else {
                                                                                p.t2
                                                                            })
                                                                            .truncate();
                                                                    });
                                                                if is_now {
                                                                    status_dot(ui, 7.0, p.accent);
                                                                }
                                                            });

                                                        ui.row()
                                                            .style(
                                                                Style::row()
                                                                    .w_fill()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .gap(6.0),
                                                            )
                                                            .children(|ui| {
                                                                ui.row()
                                                                    .style(
                                                                        Style::row()
                                                                            .h(18.0)
                                                                            .px(6.0)
                                                                            .items_center()
                                                                            .bg(if is_now {
                                                                                p.accent.alpha(0.14)
                                                                            } else {
                                                                                p.t3.alpha(0.10)
                                                                            })
                                                                            .rounded(4.0),
                                                                    )
                                                                    .children(|ui| {
                                                                        ui.text(proto)
                                                                            .text_sm()
                                                                            .text_color(
                                                                                if is_now {
                                                                                    p.accent
                                                                                } else {
                                                                                    p.t3
                                                                                },
                                                                            );
                                                                    });

                                                                let delay_hovered = hovered_node
                                                                    .as_deref()
                                                                    == Some(node_name);
                                                                let (_, delay_resp) = ui
                                                                    .row()
                                                                    .style(
                                                                        Style::row()
                                                                            .items_center()
                                                                            .gap(5.0)
                                                                            .px(5.0)
                                                                            .py(2.0)
                                                                            .bg(if delay_hovered {
                                                                                p.hover_wash
                                                                            } else {
                                                                                p.s1.alpha(0.0)
                                                                            })
                                                                            .rounded(4.0),
                                                                    )
                                                                    .children_with_response(
                                                                        |ui| {
                                                                            signal_bars(
                                                                                ui, delay, testing,
                                                                                p,
                                                                            );
                                                                            if testing {
                                                                                ui.spinner()
                                                                                    .size(12.0);
                                                                            } else {
                                                                                match delay {
                                                                                    DelayStatus::Ok(ms) => {
                                                                                        ui.text(format!(
                                                                                            "{ms} ms"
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
                                                                                    DelayStatus::Untested => {
                                                                                        ui.text("—")
                                                                                            .text_sm()
                                                                                            .text_color(
                                                                                                p.t3,
                                                                                            );
                                                                                    }
                                                                                }
                                                                            }
                                                                        },
                                                                    );
                                                                ui.tooltip(
                                                                    &delay_resp,
                                                                    "点击单独测速",
                                                                );
                                                                if delay_resp.hovered() {
                                                                    if !delay_hovered {
                                                                        *hovered_node = Some(
                                                                            node_name.to_string(),
                                                                        );
                                                                    }
                                                                } else if delay_hovered {
                                                                    *hovered_node = None;
                                                                }
                                                                if delay_resp.clicked() {
                                                                    test_single = true;
                                                                }
                                                            });
                                                    });

                                                ui.context_menu(&resp).children(|ui| {
                                                    if ui
                                                        .menu_item("切换到此节点")
                                                        .icon(IconName::Check)
                                                        .clicked()
                                                    {
                                                        action = ProxyAction::SelectNode {
                                                            group: group.name.clone(),
                                                            node: node_name.to_string(),
                                                        };
                                                    }
                                                    if ui
                                                        .menu_item("单独测速")
                                                        .icon(IconName::Zap)
                                                        .clicked()
                                                    {
                                                        action = ProxyAction::TestNodeDelay(
                                                            node_name.to_string(),
                                                        );
                                                    }
                                                    ui.menu_separator();
                                                    if ui
                                                        .menu_item("复制节点名称")
                                                        .icon(IconName::Copy)
                                                        .clicked()
                                                    {
                                                        ui.copy_text(node_name);
                                                        action = ProxyAction::CopyNodeName(
                                                            node_name.to_string(),
                                                        );
                                                    }
                                                });

                                                if test_single {
                                                    action = ProxyAction::TestNodeDelay(
                                                        node_name.to_string(),
                                                    );
                                                } else if resp.clicked()
                                                    && matches!(action, ProxyAction::None)
                                                {
                                                    action = ProxyAction::SelectNode {
                                                        group: group.name.clone(),
                                                        node: node_name.to_string(),
                                                    };
                                                }
                                            }
                                        });
                                });
                        });
                    let measured_w = area_resp.rect().w;
                    if measured_w > 64.0 {
                        state.grid_width = measured_w;
                    }
                }
                ProxyLayoutMode::List => {
                    let cols = [
                        TableColumn::new("节点").w_fill().sortable(),
                        TableColumn::new("协议").w(96.0).sortable(),
                        TableColumn::new("延迟")
                            .w(116.0)
                            .align(Align::End)
                            .sortable(),
                    ];

                    ui.column()
                        .style(
                            Style::column()
                                .fill()
                                .bg(p.s3)
                                .rounded(RADIUS_PANEL)
                                .p(6.0),
                        )
                        .children(|ui| {
                            let indices = &state.cached_indices;
                            let mut selected_row = indices
                                .iter()
                                .position(|&i| group.all.get(i).is_some_and(|n| n.as_ref() == group.now));
                            let tbl = ui
                                .table(&cols, node_count)
                                .row_height(38.0)
                                .h_fill()
                                .selected(&mut selected_row)
                                .sort(&mut state.table_sort)
                                .scrollbar(Scrollbar::Hover)
                                .show(|row, idx| {
                                    let Some(&orig_idx) = indices.get(idx) else {
                                        return;
                                    };
                                    let Some(node_arc) = group.all.get(orig_idx) else {
                                        return;
                                    };
                                    let node_name = node_arc.as_ref();
                                    let is_now = group.now == node_name;
                                    let meta = proxies.nodes.get(node_name);
                                    let proto = meta.map(|m| m.protocol_badge).unwrap_or("NODE");
                                    let flag = meta.and_then(|m| m.region_flag);
                                    let delay =
                                        meta.map(|m| m.delay).unwrap_or(DelayStatus::Untested);
                                    let testing = meta.is_some_and(|m| m.testing);

                                    let r_resp = row.response();
                                    row.cell(|ui| {
                                        ui.row()
                                            .style(Style::row().items_center().gap(6.0))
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
                                                if let Some(flag_emoji) = flag {
                                                    ui.text(flag_emoji).text_sm();
                                                }
                                                ui.text(node_name)
                                                    .text_sm()
                                                    .text_color(if is_now { p.t1 } else { p.t2 })
                                                    .truncate();
                                            });
                                    });
                                    row.cell(|ui| {
                                        ui.text(proto).text_sm().text_color(p.t3);
                                    });
                                    row.cell(|ui| {
                                        let (_, delay_resp) = ui
                                            .row()
                                            .style(
                                                Style::row()
                                                    .w_fill()
                                                    .items_center()
                                                    .justify_end()
                                                    .gap(6.0),
                                            )
                                            .children_with_response(|ui| {
                                                signal_bars(ui, delay, testing, p);
                                                if testing {
                                                    ui.spinner().size(12.0);
                                                } else {
                                                    match delay {
                                                        DelayStatus::Ok(ms) => {
                                                            ui.text(format!("{ms} ms"))
                                                                .text_sm()
                                                                .text_color(delay_color(delay, p));
                                                        }
                                                        DelayStatus::Timeout => {
                                                            ui.text("超时")
                                                                .text_sm()
                                                                .text_color(p.timeout);
                                                        }
                                                        DelayStatus::Untested => {
                                                            ui.text("—").text_sm().text_color(p.t3);
                                                        }
                                                    }
                                                }
                                            });
                                        ui.tooltip(&delay_resp, "点击单独测速");
                                        if delay_resp.clicked() {
                                            action =
                                                ProxyAction::TestNodeDelay(node_name.to_string());
                                        }
                                        ui.context_menu(&r_resp).children(|ui| {
                                            if ui
                                                .menu_item("切换到此节点")
                                                .icon(IconName::Check)
                                                .clicked()
                                            {
                                                action = ProxyAction::SelectNode {
                                                    group: group.name.clone(),
                                                    node: node_name.to_string(),
                                                };
                                            }
                                            if ui
                                                .menu_item("单独测速")
                                                .icon(IconName::Zap)
                                                .clicked()
                                            {
                                                action = ProxyAction::TestNodeDelay(
                                                    node_name.to_string(),
                                                );
                                            }
                                            ui.menu_separator();
                                            if ui
                                                .menu_item("复制节点名称")
                                                .icon(IconName::Copy)
                                                .clicked()
                                            {
                                                ui.copy_text(node_name);
                                                action = ProxyAction::CopyNodeName(
                                                    node_name.to_string(),
                                                );
                                            }
                                        });
                                    });
                                });

                            // Only switch on explicit double-click / Enter (`activated`), never on
                            // keyboard highlight movement across rows.
                            if let Some(idx) = tbl.activated() {
                                if matches!(action, ProxyAction::None) {
                                    if let Some(&orig_idx) = state.cached_indices.get(idx) {
                                        if let Some(node_arc) = group.all.get(orig_idx) {
                                            if node_arc.as_ref() != group.now {
                                                action = ProxyAction::SelectNode {
                                                    group: group.name.clone(),
                                                    node: node_arc.as_ref().to_string(),
                                                };
                                            }
                                        }
                                    }
                                }
                            }
                        });
                }
            }
        });

    action
}
