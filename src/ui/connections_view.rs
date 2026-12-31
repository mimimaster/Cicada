use std::cmp::Ordering;

use cpui::{Align, Scrollbar, Sort, SortDirection, Style, TableColumn, Tone, Ui};
use cpui_icons::IconName;

use crate::contracts::{
    contains_ignore_ascii_case, format_bytes_compact, ActiveConnection, RouteFilter,
};
use crate::ui::theme::{Palette, RADIUS_PANEL};

#[derive(Debug, Default)]
pub struct ConnectionsViewState {
    pub filter: String,
    pub route_filter: RouteFilter,
    pub sort: Option<Sort>,
    pub selected_row: Option<usize>,

    // Cached filtered/sorted row indices so hover/scroll frames do zero re-filtering & re-sorting.
    cached_rev: u64,
    cached_len: usize,
    cached_filter: String,
    cached_route: RouteFilter,
    cached_sort: Option<Sort>,
    cached_indices: Vec<usize>,
}

impl ConnectionsViewState {
    pub fn clear_cache(&mut self) {
        self.cached_rev = 0;
        self.cached_len = 0;
        self.cached_filter.clear();
        self.cached_filter.shrink_to_fit();
        self.cached_indices.clear();
        self.cached_indices.shrink_to_fit();
    }

    fn ensure_filtered_indices(&mut self, conns: &[ActiveConnection], rev: u64) {
        if self.cached_rev == rev
            && self.cached_len == conns.len()
            && self.cached_filter == self.filter
            && self.cached_route == self.route_filter
            && self.cached_sort == self.sort
        {
            return;
        }

        let q = self.filter.trim().to_ascii_lowercase();
        self.cached_indices.clear();
        self.cached_indices.reserve(conns.len());

        for (i, c) in conns.iter().enumerate() {
            match self.route_filter {
                RouteFilter::All => {}
                RouteFilter::Proxy if !c.is_proxy => continue,
                RouteFilter::Direct if c.is_proxy => continue,
                _ => {}
            }
            if !q.is_empty() {
                let matched = contains_ignore_ascii_case(&c.host, &q)
                    || contains_ignore_ascii_case(&c.app_display_name, &q)
                    || c.destination_ip.contains(&q)
                    || contains_ignore_ascii_case(&c.rule, &q)
                    || c.chains
                        .iter()
                        .any(|ch| contains_ignore_ascii_case(ch, &q));
                if !matched {
                    continue;
                }
            }
            self.cached_indices.push(i);
        }

        if let Some(sort) = self.sort {
            self.cached_indices.sort_unstable_by(|&ia, &ib| {
                let a = &conns[ia];
                let b = &conns[ib];
                let ord = match sort.column {
                    0 => {
                        let ta = if !a.host.is_empty() {
                            &a.host
                        } else {
                            &a.destination_ip
                        };
                        let tb = if !b.host.is_empty() {
                            &b.host
                        } else {
                            &b.destination_ip
                        };
                        a.app_display_name
                            .cmp(&b.app_display_name)
                            .then_with(|| ta.cmp(tb))
                    }
                    1 => {
                        let ca = a.chains.first().map(String::as_str).unwrap_or("");
                        let cb = b.chains.first().map(String::as_str).unwrap_or("");
                        ca.cmp(cb)
                    }
                    2 => a.rule.cmp(&b.rule),
                    3 => a.upload.cmp(&b.upload),
                    4 => a.download.cmp(&b.download),
                    _ => Ordering::Equal,
                };
                match sort.direction {
                    SortDirection::Ascending => ord,
                    SortDirection::Descending => ord.reverse(),
                }
            });
        } else {
            self.cached_indices.sort_unstable_by_key(|&i| {
                let c = &conns[i];
                std::cmp::Reverse(c.upload.saturating_add(c.download))
            });
        }

        self.cached_rev = rev;
        self.cached_len = conns.len();
        self.cached_filter.clear();
        self.cached_filter.push_str(&self.filter);
        self.cached_route = self.route_filter;
        self.cached_sort = self.sort;
    }
}

pub enum ConnectionsAction {
    None,
    CloseOne(String),
    CloseAll,
    CopyText(String),
}

pub fn render_connections_view(
    ui: &mut Ui<'_>,
    state: &mut ConnectionsViewState,
    conns: &[ActiveConnection],
    conns_rev: u64,
    p: Palette,
) -> ConnectionsAction {
    let mut action = ConnectionsAction::None;
    state.ensure_filtered_indices(conns, conns_rev);
    let filtered_len = state.cached_indices.len();

    ui.column()
        .style(Style::column().fill().px(20.0).pt(8.0).pb(16.0).gap(12.0))
        .children(|ui| {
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
                        .style(Style::row().items_center().gap(8.0))
                        .children(|ui| {
                            ui.text_input(&mut state.filter)
                                .placeholder("搜索域名 / 应用 / 节点 / 规则")
                                .icon(IconName::Search)
                                .clearable()
                                .w(270.0);

                            ui.segmented(&mut state.route_filter)
                                .small()
                                .children(|g| {
                                    g.item(RouteFilter::All, RouteFilter::All.label());
                                    g.item(RouteFilter::Proxy, RouteFilter::Proxy.label());
                                    g.item(RouteFilter::Direct, RouteFilter::Direct.label());
                                });
                        });

                    ui.row()
                        .style(Style::row().items_center().gap(8.0))
                        .children(|ui| {
                            ui.badge(format!("{filtered_len}")).tone(Tone::Neutral);
                            if ui
                                .button("全部断开")
                                .ghost()
                                .small()
                                .icon(IconName::Trash)
                                .clicked()
                            {
                                action = ConnectionsAction::CloseAll;
                            }
                        });
                });

            ui.column()
                .style(
                    Style::column()
                        .fill()
                        .bg(p.s3)
                        .rounded(RADIUS_PANEL)
                        .p(6.0),
                )
                .children(|ui| {
                    if filtered_len == 0 {
                        ui.column()
                            .style(Style::column().fill().items_center().justify_center())
                            .children(|ui| {
                                ui.empty("无活跃连接").icon(IconName::ArrowLeftRight);
                            });
                    } else {
                        let cols = [
                            TableColumn::new("应用 / 目标").w_fill().sortable(),
                            TableColumn::new("节点").w(160.0).sortable(),
                            TableColumn::new("规则").w(140.0).sortable(),
                            TableColumn::new("↑ 上传")
                                .w(82.0)
                                .align(Align::End)
                                .sortable(),
                            TableColumn::new("↓ 下载")
                                .w(82.0)
                                .align(Align::End)
                                .sortable(),
                            TableColumn::new("").w(40.0).align(Align::Center),
                        ];

                        let indices = &state.cached_indices;
                        ui.table(&cols, filtered_len)
                            .row_height(46.0)
                            .h_fill()
                            .selected(&mut state.selected_row)
                            .sort(&mut state.sort)
                            .scrollbar(Scrollbar::Hover)
                            .show(|row, idx| {
                                let Some(&orig_idx) = indices.get(idx) else {
                                    return;
                                };
                                let Some(c) = conns.get(orig_idx) else {
                                    return;
                                };
                                let target = if !c.host.is_empty() {
                                    c.host.as_str()
                                } else {
                                    c.destination_ip.as_str()
                                };
                                let chain_label =
                                    c.chains.first().map(String::as_str).unwrap_or("");
                                let r_resp = row.response();

                                row.cell(|ui| {
                                    ui.column().style(Style::column().gap(2.0)).children(|ui| {
                                        ui.text(format!("{target}:{}", c.destination_port))
                                            .text_sm()
                                            .text_color(p.t1)
                                            .truncate();
                                        ui.text(&c.app_display_name)
                                            .text_sm()
                                            .text_color(p.t3)
                                            .truncate();
                                    });
                                });
                                row.cell(|ui| {
                                    let (bg, fg) = if c.is_proxy {
                                        (p.accent_wash, p.accent)
                                    } else {
                                        (p.ok_wash, p.ok)
                                    };
                                    ui.row()
                                        .style(
                                            Style::row()
                                                .h(20.0)
                                                .px(7.0)
                                                .items_center()
                                                .bg(bg)
                                                .rounded(4.0),
                                        )
                                        .children(|ui| {
                                            ui.text(chain_label)
                                                .text_sm()
                                                .text_color(fg)
                                                .truncate();
                                        });
                                });
                                row.cell(|ui| {
                                    ui.text(&c.rule).text_sm().text_color(p.t2).truncate();
                                });
                                row.cell(|ui| {
                                    ui.text(format_bytes_compact(c.upload))
                                        .text_sm()
                                        .text_color(p.up);
                                });
                                row.cell(|ui| {
                                    ui.text(format_bytes_compact(c.download))
                                        .text_sm()
                                        .text_color(p.down);
                                });
                                row.cell(|ui| {
                                    if ui
                                        .button("")
                                        .ghost()
                                        .small()
                                        .icon(IconName::Close)
                                        .tooltip("断开连接")
                                        .clicked()
                                    {
                                        action = ConnectionsAction::CloseOne(c.id.clone());
                                    }

                                    ui.context_menu(&r_resp).children(|ui| {
                                        if ui
                                            .menu_item("断开连接")
                                            .icon(IconName::Close)
                                            .danger()
                                            .clicked()
                                        {
                                            action = ConnectionsAction::CloseOne(c.id.clone());
                                        }
                                        ui.menu_separator();
                                        if ui
                                            .menu_item("复制目标域名/IP")
                                            .icon(IconName::Copy)
                                            .clicked()
                                        {
                                            ui.copy_text(target);
                                            action = ConnectionsAction::CopyText(target.to_string());
                                        }
                                        if !c.host.is_empty()
                                            && ui
                                                .menu_item("复制 DOMAIN-SUFFIX 规则")
                                                .icon(IconName::Copy)
                                                .clicked()
                                        {
                                            let rule = format!("DOMAIN-SUFFIX,{},DIRECT", c.host);
                                            ui.copy_text(&rule);
                                            action = ConnectionsAction::CopyText(rule);
                                        }
                                        if ui
                                            .menu_item("复制 PROCESS-NAME 规则")
                                            .icon(IconName::Copy)
                                            .clicked()
                                        {
                                            let rule = format!(
                                                "PROCESS-NAME,{},DIRECT",
                                                c.app_display_name
                                            );
                                            ui.copy_text(&rule);
                                            action = ConnectionsAction::CopyText(rule);
                                        }
                                    });
                                });
                            });
                    }
                });
        });

    action
}
