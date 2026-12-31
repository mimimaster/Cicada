use cpui::{Scrollbar, Style, Tone, Ui};
use cpui_icons::IconName;

use crate::contracts::{format_bytes_compact, ProfileEntry};
use crate::ui::theme::{Palette, RADIUS_PANEL};
use crate::ui::widgets::{hairline_divider, status_dot};

#[derive(Debug, Default)]
pub struct ProfilesViewState {
    pub url_input: String,
    pub name_input: String,
}

pub enum ProfilesAction {
    None,
    AddRemote { name: String, url: String },
    ImportVerge,
    Activate(String),
    Refresh(String),
    Delete(String),
    OpenProfileFile(String),
    OpenOverrideFile,
}

pub fn render_profiles_view(
    ui: &mut Ui<'_>,
    state: &mut ProfilesViewState,
    profiles: &[ProfileEntry],
    active_id: Option<&str>,
    has_verge_dir: bool,
    p: Palette,
) -> ProfilesAction {
    let mut action = ProfilesAction::None;

    ui.column()
        .style(Style::column().fill().px(20.0).pt(8.0).pb(16.0).gap(12.0))
        .children(|ui| {
            // Import strip
            ui.row()
                .style(
                    Style::row()
                        .w_fill()
                        .bg(p.s3)
                        .rounded(RADIUS_PANEL)
                        .p(10.0)
                        .items_center()
                        .gap(8.0),
                )
                .children(|ui| {
                    ui.text_input(&mut state.name_input)
                        .placeholder("名称")
                        .w(120.0);
                    ui.text_input(&mut state.url_input)
                        .placeholder("https://...")
                        .w_fill();
                    if ui.button("导入").primary().small().clicked()
                        && !state.url_input.trim().is_empty()
                    {
                        action = ProfilesAction::AddRemote {
                            name: state.name_input.clone(),
                            url: state.url_input.clone(),
                        };
                        state.name_input.clear();
                        state.url_input.clear();
                    }
                    if has_verge_dir && ui.button("迁移 Verge").small().clicked() {
                        action = ProfilesAction::ImportVerge;
                    }
                    if ui
                        .button("")
                        .ghost()
                        .small()
                        .icon(IconName::Edit)
                        .tooltip("编辑 override.yaml")
                        .clicked()
                    {
                        action = ProfilesAction::OpenOverrideFile;
                    }
                });

            // Flat Magpie-style grouped profile list
            if profiles.is_empty() {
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
                        ui.empty("暂无配置").icon(IconName::FileConfig);
                    });
            } else {
                ui.scroll()
                    .fill()
                    .scrollbar(Scrollbar::Hover)
                    .children(|ui| {
                        ui.column()
                            .style(Style::column().w_fill().bg(p.s3).rounded(RADIUS_PANEL))
                            .children(|ui| {
                                for (idx, entry) in profiles.iter().enumerate() {
                                    let is_active = active_id == Some(entry.id.as_str());
                                    let bg = if is_active { p.accent_wash } else { p.s3 };
                                    let quota_fraction = match (
                                        entry.upload_used,
                                        entry.download_used,
                                        entry.total_quota,
                                    ) {
                                        (Some(u), Some(d), Some(tot)) if tot > 0 => {
                                            Some((u.saturating_add(d) as f64 / tot as f64).clamp(0.0, 1.0))
                                        }
                                        _ => None,
                                    };

                                    let (_, resp) = ui
                                        .row()
                                        .style(
                                            Style::row()
                                                .w_fill()
                                                .min_h(58.0)
                                                .px(16.0)
                                                .py(10.0)
                                                .gap(12.0)
                                                .items_center()
                                                .justify_between()
                                                .bg(bg),
                                        )
                                        .children_with_response(|ui| {
                                            ui.row()
                                                .style(
                                                    Style::row()
                                                        .w_fill()
                                                        .items_center()
                                                        .gap(12.0),
                                                )
                                                .children(|ui| {
                                                    status_dot(
                                                        ui,
                                                        8.0,
                                                        if is_active {
                                                            p.accent
                                                        } else {
                                                            p.t3.alpha(0.28)
                                                        },
                                                    );
                                                    ui.column()
                                                        .style(Style::column().w_fill().gap(4.0))
                                                        .children(|ui| {
                                                            ui.row()
                                                                .style(
                                                                    Style::row()
                                                                        .items_center()
                                                                        .gap(8.0),
                                                                )
                                                                .children(|ui| {
                                                                    ui.text(&entry.name)
                                                                        .text_sm()
                                                                        .font_medium()
                                                                        .text_color(p.t1)
                                                                        .truncate();
                                                                    if is_active {
                                                                        ui.badge("使用中")
                                                                            .tone(Tone::Accent);
                                                                    }
                                                                    let kind = if entry.url.is_some()
                                                                    {
                                                                        "订阅"
                                                                    } else {
                                                                        "本地"
                                                                    };
                                                                    ui.text(kind)
                                                                        .text_sm()
                                                                        .text_color(p.t3);
                                                                });

                                                            if let (
                                                                Some(u),
                                                                Some(d),
                                                                Some(tot),
                                                                Some(frac),
                                                            ) = (
                                                                entry.upload_used,
                                                                entry.download_used,
                                                                entry.total_quota,
                                                                quota_fraction,
                                                            ) {
                                                                ui.row()
                                                                    .style(
                                                                        Style::row()
                                                                            .items_center()
                                                                            .gap(10.0),
                                                                    )
                                                                    .children(|ui| {
                                                                        ui.progress(frac)
                                                                            .w(180.0);
                                                                        ui.text(format!(
                                                                            "{} / {}",
                                                                            format_bytes_compact(
                                                                                u.saturating_add(d)
                                                                            ),
                                                                            format_bytes_compact(
                                                                                tot
                                                                            )
                                                                        ))
                                                                        .text_sm()
                                                                        .text_color(p.t3);
                                                                    });
                                                            }
                                                        });
                                                });

                                            ui.row()
                                                .style(Style::row().items_center().gap(4.0))
                                                .children(|ui| {
                                                    if entry.url.is_some()
                                                        && ui
                                                            .button("")
                                                            .ghost()
                                                            .small()
                                                            .icon(IconName::Refresh)
                                                            .tooltip("更新订阅")
                                                            .clicked()
                                                    {
                                                        action =
                                                            ProfilesAction::Refresh(entry.id.clone());
                                                    }
                                                    if ui
                                                        .button("")
                                                        .ghost()
                                                        .small()
                                                        .icon(IconName::ExternalLink)
                                                        .tooltip("打开配置文件")
                                                        .clicked()
                                                    {
                                                        action = ProfilesAction::OpenProfileFile(
                                                            entry.id.clone(),
                                                        );
                                                    }
                                                    if ui
                                                        .button("")
                                                        .ghost()
                                                        .small()
                                                        .icon(IconName::Trash)
                                                        .tooltip("删除")
                                                        .clicked()
                                                    {
                                                        action =
                                                            ProfilesAction::Delete(entry.id.clone());
                                                    }
                                                });
                                        });

                                    if resp.clicked() && matches!(action, ProfilesAction::None) {
                                        action = ProfilesAction::Activate(entry.id.clone());
                                    }

                                    if idx + 1 < profiles.len() {
                                        hairline_divider(ui, p);
                                    }
                                }
                            });
                    });
            }
        });

    action
}
