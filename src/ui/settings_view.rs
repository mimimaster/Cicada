use std::path::PathBuf;
use std::sync::OnceLock;

use cpui::{FileDialog, Font, Rect, Scrollbar, Style, Ui};
use cpui_icons::IconName;

use crate::contracts::{
    local_ymdhmin, AccentPreset, AiPricingMetaRow, AiSourceStatusRow, CustomAiDomainConfig,
    CustomDomainAdapter, CustomFontEntry, KernelState, PanelStyle, PricingUpdateMode, ThemeMode,
};
use crate::storage::ai_secrets::AiSecrets;
use crate::storage::fonts::{is_custom_font_id, SYSTEM_MONO_FONTS, SYSTEM_UI_FONTS};
use crate::storage::settings::{
    WINDOW_OPACITY_MAX_PCT, WINDOW_OPACITY_MIN_PCT, WINDOW_OPACITY_STEP_PCT,
};
use crate::storage::AppSettings;
use crate::ui::theme::{accent_swatch, Palette};
use crate::ui::widgets::{grouped_panel, hairline_divider, setting_row, status_dot};

const UI_FONT_DIALOG_KEY: &str = "cicada-upload-ui-font";
const MONO_FONT_DIALOG_KEY: &str = "cicada-upload-mono-font";
const AI_DOMAIN_DIALOG_KEY: &str = "cicada-ai-domain-dialog";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsSection {
    #[default]
    Appearance,
    Ai,
    General,
}

impl SettingsSection {
    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "外观",
            Self::Ai => "AI 统计",
            Self::General => "通用",
        }
    }
}

#[derive(Debug, Default)]
pub struct AiDomainForm {
    pub editing_id: Option<String>,
    pub domain: String,
    pub label: String,
    pub adapter: CustomDomainAdapter,
    pub base_url: String,
    pub api_user_id: String,
    pub token_input: String,
    pub has_saved_token: bool,
    pub quota_per_usd_input: String,
    pub multiplier_input: String,
    pub open_requested: bool,
    pub test_message: Option<(bool, String)>,
}

#[derive(Debug, Default)]
pub struct SettingsViewState {
    pub section: SettingsSection,
    pub confirm_clear: bool,
    pub confirm_clear_ai: bool,
    pub custom_pricing_url_draft: String,
    pub custom_pricing_url_loaded: bool,
    pub domain_form: AiDomainForm,
}

pub enum SettingsAction {
    None,
    SaveSettings,
    OpacityChanged,
    ToggleFindProcessMode,
    TogglePanelStyle,
    ImportUiFont(PathBuf),
    ImportMonoFont(PathBuf),
    DeleteCustomFont(String),
    FontSelectionChanged,
    ReconnectKernel,
    InstallTunService,
    UninstallTunService,
    ClearHistory,
    ClearAiData,
    RefreshAiPricing,
    OpenCustomPricingFile,
    SaveAiDomain {
        cfg: CustomAiDomainConfig,
        new_token: Option<String>,
    },
    DeleteAiDomain(String),
    TestAiDomain {
        cfg: CustomAiDomainConfig,
        token_override: Option<String>,
    },
    SyncAiDomain(String),
    OpenDataDir,
    OpenOnboarding,
    CheckForUpdates,
    OpenUpdateDialog,
}

#[allow(clippy::too_many_arguments)]
pub fn render_settings_view(
    ui: &mut Ui<'_>,
    state: &mut SettingsViewState,
    settings: &mut AppSettings,
    ai_secrets: &AiSecrets,
    ai_pricing_meta: &[AiPricingMetaRow],
    ai_source_states: &[AiSourceStatusRow],
    custom_fonts: &[CustomFontEntry],
    kernel_state: &KernelState,
    tun_installed: bool,
    update_checking: bool,
    available_version: Option<&str>,
    p: Palette,
) -> SettingsAction {
    let mut action = SettingsAction::None;
    let is_dark = ui.theme().is_dark();

    // Poll file dialogs for font upload
    if let Some([path]) = ui.file_dialog_result(UI_FONT_DIALOG_KEY) {
        action = SettingsAction::ImportUiFont(path.clone());
    }
    if let Some([path]) = ui.file_dialog_result(MONO_FONT_DIALOG_KEY) {
        action = SettingsAction::ImportMonoFont(path.clone());
    }

    ui.scroll()
        .fill()
        .scrollbar(Scrollbar::Hover)
        .children(|ui| {
            ui.column()
                .style(Style::column().w_fill().px(20.0).pt(10.0).pb(20.0).gap(14.0))
                .children(|ui| match state.section {
                    SettingsSection::Appearance => {
                        grouped_panel(ui, p, |ui| {
                            setting_row(ui, p, "材质", |ui| {
                                let changed = ui
                                    .segmented(&mut settings.panel_style)
                                    .small()
                                    .children(|g| {
                                        g.item(PanelStyle::Standard, PanelStyle::Standard.label());
                                        g.item(
                                            PanelStyle::LiquidGlass,
                                            PanelStyle::LiquidGlass.label(),
                                        );
                                    });
                                if changed {
                                    action = SettingsAction::TogglePanelStyle;
                                }
                            });

                            hairline_divider(ui, p);

                            setting_row(ui, p, "不透明度", |ui| {
                                let opacity = settings.active_opacity_pct_mut();
                                let changed = ui
                                    .slider(
                                        opacity,
                                        WINDOW_OPACITY_MIN_PCT..=WINDOW_OPACITY_MAX_PCT,
                                    )
                                    .step(WINDOW_OPACITY_STEP_PCT)
                                    .w(160.0)
                                    .changed();
                                let pct = *opacity;
                                ui.row()
                                    .style(Style::row().w(38.0).justify_end())
                                    .children(|ui| {
                                        ui.text(format!("{pct}%")).text_sm().text_color(p.t2);
                                    });
                                if changed {
                                    action = SettingsAction::OpacityChanged;
                                }
                            });

                            hairline_divider(ui, p);

                            setting_row(ui, p, "外观", |ui| {
                                let changed = ui
                                    .segmented(&mut settings.theme_mode)
                                    .small()
                                    .children(|g| {
                                        g.item(ThemeMode::System, ThemeMode::System.label());
                                        g.item(ThemeMode::Light, ThemeMode::Light.label());
                                        g.item(ThemeMode::Dark, ThemeMode::Dark.label());
                                    });
                                if changed {
                                    action = SettingsAction::SaveSettings;
                                }
                            });

                            hairline_divider(ui, p);

                            setting_row(ui, p, "强调色", |ui| {
                                ui.row().style(Style::row().items_center().gap(8.0)).children(
                                    |ui| {
                                        for preset in AccentPreset::ALL {
                                            let selected = settings.accent_preset == preset;
                                            let (swatch, _, _) = accent_swatch(preset, is_dark);
                                            let (_, resp) = ui
                                                .row()
                                                .style(
                                                    Style::row()
                                                        .size(24.0, 24.0)
                                                        .items_center()
                                                        .justify_center()
                                                        .rounded(12.0)
                                                        .border(
                                                            if selected { 1.8 } else { 0.0 },
                                                            p.t1.alpha(0.75),
                                                        ),
                                                )
                                                .children_with_response(|ui| {
                                                    let dot_size =
                                                        if selected { 16.0 } else { 18.0 };
                                                    ui.canvas(dot_size, dot_size)
                                                        .pointer_events_none()
                                                        .paint(|pt| {
                                                            pt.rounded(
                                                                Rect::new(
                                                                    0.0, 0.0, dot_size, dot_size,
                                                                ),
                                                                dot_size * 0.5,
                                                                swatch,
                                                            );
                                                        });
                                                });
                                            ui.tooltip(&resp, preset.label());
                                            if resp.clicked() && !selected {
                                                settings.accent_preset = preset;
                                                action = SettingsAction::SaveSettings;
                                            }
                                        }
                                    },
                                );
                            });

                            hairline_divider(ui, p);

                            setting_row(ui, p, "文字大小", |ui| {
                                let changed = ui
                                    .segmented(&mut settings.ui_scale_pct)
                                    .small()
                                    .children(|g| {
                                        g.item(90_u16, "90%");
                                        g.item(100_u16, "100%");
                                        g.item(110_u16, "110%");
                                        g.item(120_u16, "120%");
                                    });
                                if changed {
                                    action = SettingsAction::SaveSettings;
                                }
                            });

                            hairline_divider(ui, p);

                            // Interface font row + upload + live preview
                            font_setting_row(
                                ui,
                                p,
                                "界面字体",
                                &mut settings.ui_font,
                                SYSTEM_UI_FONTS,
                                custom_fonts,
                                UI_FONT_DIALOG_KEY,
                                false,
                                &mut action,
                            );

                            hairline_divider(ui, p);

                            // Monospace font row + upload + live preview
                            font_setting_row(
                                ui,
                                p,
                                "等宽字体",
                                &mut settings.mono_font,
                                SYSTEM_MONO_FONTS,
                                custom_fonts,
                                MONO_FONT_DIALOG_KEY,
                                true,
                                &mut action,
                            );
                        });
                    }
                    SettingsSection::Ai => {
                        render_ai_settings_section(
                            ui,
                            state,
                            settings,
                            ai_secrets,
                            ai_pricing_meta,
                            ai_source_states,
                            p,
                            &mut action,
                        );
                    }
                    SettingsSection::General => {
                        grouped_panel(ui, p, |ui| {
                            setting_row(ui, p, "内核", |ui| {
                                let color = if kernel_state.is_connected() {
                                    p.ok
                                } else {
                                    p.danger
                                };
                                status_dot(ui, 7.0, color);
                                ui.text(kernel_state.short_label())
                                    .text_sm()
                                    .text_color(p.t1);
                                if ui
                                    .button("")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Refresh)
                                    .tooltip("重新探测")
                                    .clicked()
                                {
                                    action = SettingsAction::ReconnectKernel;
                                }
                            });

                            hairline_divider(ui, p);

                            setting_row(ui, p, "提权 TUN 服务", |ui| {
                                if tun_installed {
                                    if ui.button("卸载").ghost().small().clicked() {
                                        action = SettingsAction::UninstallTunService;
                                    }
                                } else if ui.button("安装").small().clicked() {
                                    action = SettingsAction::InstallTunService;
                                }
                            });

                            hairline_divider(ui, p);

                            setting_row(ui, p, "菜单栏实时网速", |ui| {
                                let changed = ui
                                    .segmented(&mut settings.show_tray_speed)
                                    .small()
                                    .children(|g| {
                                        g.item(false, "关闭");
                                        g.item(true, "开启");
                                    });
                                if changed {
                                    action = SettingsAction::SaveSettings;
                                }
                            });

                            hairline_divider(ui, p);

                            setting_row(ui, p, "进程归因模式", |ui| {
                                let changed = ui
                                    .segmented(&mut settings.find_process_always)
                                    .small()
                                    .children(|g| {
                                        g.item(false, "默认");
                                        g.item(true, "始终");
                                    });
                                if changed {
                                    action = SettingsAction::ToggleFindProcessMode;
                                }
                            });

                            hairline_divider(ui, p);

                            setting_row(ui, p, "采样间隔", |ui| {
                                let changed = ui
                                    .segmented(&mut settings.sample_interval_ms)
                                    .small()
                                    .children(|g| {
                                        g.item(500_u64, "0.5s");
                                        g.item(1000_u64, "1s");
                                        g.item(2000_u64, "2s");
                                    });
                                if changed {
                                    action = SettingsAction::SaveSettings;
                                }
                            });

                            hairline_divider(ui, p);

                            setting_row(ui, p, "本地数据", |ui| {
                                if ui
                                    .button("")
                                    .ghost()
                                    .small()
                                    .icon(IconName::FolderOpen)
                                    .tooltip("打开数据目录")
                                    .clicked()
                                {
                                    action = SettingsAction::OpenDataDir;
                                }
                                if state.confirm_clear {
                                    if ui.button("确认清空").danger().small().clicked() {
                                        state.confirm_clear = false;
                                        action = SettingsAction::ClearHistory;
                                    }
                                    if ui.button("取消").ghost().small().clicked() {
                                        state.confirm_clear = false;
                                    }
                                } else if ui.button("清空统计").small().clicked() {
                                    state.confirm_clear = true;
                                }
                            });

                            hairline_divider(ui, p);

                            setting_row(ui, p, "初始化向导", |ui| {
                                if ui.button("打开").small().clicked() {
                                    action = SettingsAction::OpenOnboarding;
                                }
                            });

                            hairline_divider(ui, p);

                            setting_row(ui, p, "自动检查更新", |ui| {
                                let changed = ui
                                    .segmented(&mut settings.auto_check_updates)
                                    .small()
                                    .children(|g| {
                                        g.item(false, "关闭");
                                        g.item(true, "开启");
                                    });
                                if changed {
                                    action = SettingsAction::SaveSettings;
                                }
                            });

                            hairline_divider(ui, p);

                            setting_row(ui, p, "版本", |ui| {
                                ui.text(format!("Cicada v{}", env!("CARGO_PKG_VERSION")))
                                    .text_sm()
                                    .text_color(p.t2);
                                if let Some(ver) = available_version {
                                    if ui
                                        .button(format!("更新至 v{ver}"))
                                        .primary()
                                        .small()
                                        .clicked()
                                    {
                                        action = SettingsAction::OpenUpdateDialog;
                                    }
                                } else if update_checking {
                                    let _ = ui.button("检查中").ghost().small().loading(true);
                                } else if ui.button("检查更新").ghost().small().clicked() {
                                    action = SettingsAction::CheckForUpdates;
                                }
                            });
                        });
                    }
                });
        });

    render_ai_domain_dialog(ui, state, p, &mut action);
    action
}

fn render_ai_settings_section(
    ui: &mut Ui<'_>,
    state: &mut SettingsViewState,
    settings: &mut AppSettings,
    ai_secrets: &AiSecrets,
    ai_pricing_meta: &[AiPricingMetaRow],
    ai_source_states: &[AiSourceStatusRow],
    p: Palette,
    action: &mut SettingsAction,
) {
    if !state.custom_pricing_url_loaded {
        state.custom_pricing_url_draft = settings
            .ai
            .custom_pricing_url
            .clone()
            .unwrap_or_default();
        state.custom_pricing_url_loaded = true;
    }

    // 1. Collection group
    grouped_panel(ui, p, |ui| {
        setting_row(ui, p, "本地 AI 统计", |ui| {
            let changed = ui
                .segmented(&mut settings.ai.enabled)
                .small()
                .children(|g| {
                    g.item(false, "关闭");
                    g.item(true, "开启");
                });
            if changed {
                *action = SettingsAction::SaveSettings;
            }
        });

        hairline_divider(ui, p);

        setting_row(ui, p, "扫描间隔", |ui| {
            let changed = ui
                .segmented(&mut settings.ai.scan_interval_secs)
                .small()
                .children(|g| {
                    g.item(60_u64, "1m");
                    g.item(300_u64, "5m");
                    g.item(900_u64, "15m");
                    g.item(0_u64, "仅手动");
                });
            if changed {
                *action = SettingsAction::SaveSettings;
            }
        });

        hairline_divider(ui, p);

        setting_row(ui, p, "隐藏窗口降频", |ui| {
            let changed = ui
                .segmented(&mut settings.ai.hidden_scan_interval_secs)
                .small()
                .children(|g| {
                    g.item(0_u64, "暂停");
                    g.item(900_u64, "15m");
                    g.item(1800_u64, "30m");
                });
            if changed {
                *action = SettingsAction::SaveSettings;
            }
        });

        hairline_divider(ui, p);

        setting_row(ui, p, "走本地代理", |ui| {
            let changed = ui
                .segmented(&mut settings.ai.use_cicada_proxy_for_ai)
                .small()
                .children(|g| {
                    g.item(false, "直连");
                    g.item(true, "优先代理");
                });
            if changed {
                *action = SettingsAction::SaveSettings;
            }
        });

        hairline_divider(ui, p);

        setting_row(ui, p, "AI 统计数据", |ui| {
            if state.confirm_clear_ai {
                if ui.button("确认清空").danger().small().clicked() {
                    state.confirm_clear_ai = false;
                    *action = SettingsAction::ClearAiData;
                }
                if ui.button("取消").ghost().small().clicked() {
                    state.confirm_clear_ai = false;
                }
            } else if ui.button("清空 AI 统计").small().clicked() {
                state.confirm_clear_ai = true;
            }
        });
    });

    // 2. Pricing group
    grouped_panel(ui, p, |ui| {
        setting_row(ui, p, "价格表模式", |ui| {
            let changed = ui
                .segmented(&mut settings.ai.pricing_mode)
                .small()
                .children(|g| {
                    g.item(
                        PricingUpdateMode::AutoRealtime,
                        PricingUpdateMode::AutoRealtime.label(),
                    );
                    g.item(
                        PricingUpdateMode::ManualOnly,
                        PricingUpdateMode::ManualOnly.label(),
                    );
                    g.item(
                        PricingUpdateMode::OfflineTableOnly,
                        PricingUpdateMode::OfflineTableOnly.label(),
                    );
                });
            if changed {
                *action = SettingsAction::SaveSettings;
            }
        });

        hairline_divider(ui, p);

        setting_row(ui, p, "自定义价格 URL", |ui| {
            ui.text_input(&mut state.custom_pricing_url_draft)
                .placeholder("可选 HTTPS JSON")
                .w(210.0);
            if ui.button("应用").ghost().small().clicked() {
                let v = state.custom_pricing_url_draft.trim().to_string();
                settings.ai.custom_pricing_url = if v.is_empty() { None } else { Some(v) };
                *action = SettingsAction::SaveSettings;
            }
        });

        hairline_divider(ui, p);

        setting_row(ui, p, "价格表操作", |ui| {
            let summary = if ai_pricing_meta.is_empty() {
                "内置表".to_string()
            } else {
                let live = ai_pricing_meta.iter().filter(|m| m.tier == "L1_live").count();
                let models: i64 = ai_pricing_meta.iter().map(|m| m.model_count).sum();
                format!("{models} 模型 · {live} 实时源")
            };
            ui.text(summary).text_size(11.0).text_color(p.t3);
            if ui
                .button("")
                .ghost()
                .small()
                .icon(IconName::FolderOpen)
                .tooltip("打开自定义价格表")
                .clicked()
            {
                *action = SettingsAction::OpenCustomPricingFile;
            }
            if ui
                .button("")
                .ghost()
                .small()
                .icon(IconName::Refresh)
                .tooltip("立即刷新价格表")
                .clicked()
            {
                *action = SettingsAction::RefreshAiPricing;
            }
        });
    });

    // 3. Custom domains group
    grouped_panel(ui, p, |ui| {
        setting_row(ui, p, "自定义监控域名", |ui| {
            if ui
                .button("添加")
                .small()
                .icon(IconName::Plus)
                .clicked()
            {
                state.domain_form = AiDomainForm {
                    adapter: CustomDomainAdapter::NewApiLog,
                    multiplier_input: "1.0".to_string(),
                    open_requested: true,
                    ..Default::default()
                };
            }
        });

        let domains_snapshot = settings.ai.custom_domains.clone();
        for dom in &domains_snapshot {
            hairline_divider(ui, p);
            ui.row()
                .style(
                    Style::row()
                        .w_fill()
                        .min_h(48.0)
                        .px(16.0)
                        .py(8.0)
                        .items_center()
                        .justify_between()
                        .gap(10.0),
                )
                .children(|ui| {
                    ui.row()
                        .style(Style::row().items_center().gap(8.0))
                        .children(|ui| {
                            status_dot(ui, 6.0, if dom.enabled { p.ok } else { p.t3 });
                            ui.column()
                                .style(Style::column().gap(1.0))
                                .children(|ui| {
                                    ui.text(if dom.label.trim().is_empty() {
                                        &dom.domain
                                    } else {
                                        &dom.label
                                    })
                                    .text_sm()
                                    .text_color(p.t1);
                                    ui.text(format!(
                                        "{} · {}",
                                        dom.domain,
                                        dom.adapter.label()
                                    ))
                                    .text_size(11.0)
                                    .text_color(p.t3);
                                });
                        });

                    ui.row()
                        .style(Style::row().items_center().gap(4.0))
                        .children(|ui| {
                            if dom.adapter == CustomDomainAdapter::NewApiLog {
                                if ui
                                    .button("")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Refresh)
                                    .tooltip("立即同步")
                                    .clicked()
                                {
                                    *action = SettingsAction::SyncAiDomain(dom.id.clone());
                                }
                            }
                            if ui
                                .button("")
                                .ghost()
                                .small()
                                .icon(IconName::Edit)
                                .tooltip("编辑")
                                .clicked()
                            {
                                state.domain_form = AiDomainForm {
                                    editing_id: Some(dom.id.clone()),
                                    domain: dom.domain.clone(),
                                    label: dom.label.clone(),
                                    adapter: dom.adapter,
                                    base_url: dom.base_url.clone().unwrap_or_default(),
                                    api_user_id: dom.api_user_id.clone().unwrap_or_default(),
                                    token_input: String::new(), // Never echo saved tokens.
                                    has_saved_token: ai_secrets.has(&dom.id),
                                    quota_per_usd_input: dom
                                        .quota_per_usd
                                        .map(|q| format!("{q:.0}"))
                                        .unwrap_or_default(),
                                    multiplier_input: format!("{}", dom.price_multiplier),
                                    open_requested: true,
                                    test_message: None,
                                };
                            }
                            if ui
                                .button("")
                                .ghost()
                                .small()
                                .icon(IconName::Trash)
                                .tooltip("删除")
                                .clicked()
                            {
                                *action = SettingsAction::DeleteAiDomain(dom.id.clone());
                            }
                        });
                });
        }
    });

    // 4. Experimental cross-layer reconcile group
    grouped_panel(ui, p, |ui| {
        setting_row(ui, p, "跨源去重参考（实验）", |ui| {
            let changed = ui
                .segmented(&mut settings.ai.experimental_reconcile)
                .small()
                .children(|g| {
                    g.item(false, "关闭");
                    g.item(true, "开启");
                });
            if changed {
                *action = SettingsAction::SaveSettings;
            }
        });
        if settings.ai.experimental_reconcile {
            hairline_divider(ui, p);
            setting_row(ui, p, "向后时间容差", |ui| {
                let changed = ui
                    .segmented(&mut settings.ai.reconcile_after_secs)
                    .small()
                    .children(|g| {
                        g.item(60_i64, "60s");
                        g.item(120_i64, "120s");
                        g.item(180_i64, "180s");
                    });
                if changed {
                    *action = SettingsAction::SaveSettings;
                }
            });
        }
    });

    // 5. Source sync status (moved off main AI usage page for clean layout)
    if !ai_source_states.is_empty() {
        grouped_panel(ui, p, |ui| {
            for (idx, st) in ai_source_states.iter().enumerate() {
                if idx > 0 {
                    hairline_divider(ui, p);
                }
                let status_txt = if let Some(ref e) = st.last_error {
                    e.clone()
                } else if st.last_ok_ts > 0 {
                    let (_, mo, d, h, m) = local_ymdhmin(st.last_ok_ts);
                    format!("{mo:02}/{d:02} {h:02}:{m:02} · {} 条", st.event_count)
                } else {
                    "等待同步".to_string()
                };
                ui.row()
                    .style(
                        Style::row()
                            .w_fill()
                            .min_h(36.0)
                            .px(16.0)
                            .py(6.0)
                            .items_center()
                            .justify_between()
                            .gap(10.0),
                    )
                    .children(|ui| {
                        ui.row()
                            .style(Style::row().items_center().gap(7.0))
                            .children(|ui| {
                                status_dot(
                                    ui,
                                    6.0,
                                    if st.last_error.is_some() { p.warn } else { p.ok },
                                );
                                ui.text(&st.source_id).text_sm().text_color(p.t1);
                            });
                        ui.text(status_txt)
                            .text_size(11.0)
                            .text_color(if st.last_error.is_some() { p.warn } else { p.t3 })
                            .truncate();
                    });
            }
        });
    }
}

fn render_ai_domain_dialog(
    ui: &mut Ui<'_>,
    state: &mut SettingsViewState,
    p: Palette,
    action: &mut SettingsAction,
) {
    if state.domain_form.open_requested {
        state.domain_form.open_requested = false;
        ui.open_dialog(AI_DOMAIN_DIALOG_KEY);
    }

    let mut close_dialog = false;
    let is_edit = state.domain_form.editing_id.is_some();
    let title = if is_edit {
        "编辑监控域名"
    } else {
        "添加监控域名"
    };

    ui.dialog(AI_DOMAIN_DIALOG_KEY)
        .title(title)
        .children(|ui| {
            ui.column()
                .style(Style::column().w(420.0).gap(10.0))
                .children(|ui| {
                    ui.text_input(&mut state.domain_form.domain)
                        .placeholder("域名，如 api.example.com 或 *.example.com")
                        .w_fill();
                    ui.text_input(&mut state.domain_form.label)
                        .placeholder("显示名称（可选）")
                        .w_fill();
                    ui.row()
                        .style(Style::row().w_fill().items_center().justify_between())
                        .children(|ui| {
                            ui.text("采集模式").text_sm().text_color(p.t2);
                            ui.segmented(&mut state.domain_form.adapter)
                                .small()
                                .children(|g| {
                                    g.item(
                                        CustomDomainAdapter::TrafficOnly,
                                        CustomDomainAdapter::TrafficOnly.label(),
                                    );
                                    g.item(
                                        CustomDomainAdapter::NewApiLog,
                                        CustomDomainAdapter::NewApiLog.label(),
                                    );
                                });
                        });

                    if state.domain_form.adapter == CustomDomainAdapter::NewApiLog {
                        ui.text_input(&mut state.domain_form.base_url)
                            .placeholder("HTTPS 站点地址（留空则 https://域名）")
                            .w_fill();
                        ui.text_input(&mut state.domain_form.api_user_id)
                            .placeholder("New-Api-User ID（可选）")
                            .w_fill();
                        let tok_placeholder = if state.domain_form.has_saved_token {
                            "已保存，留空表示不修改"
                        } else {
                            "System Access Token"
                        };
                        ui.text_input(&mut state.domain_form.token_input)
                            .placeholder(tok_placeholder)
                            .password()
                            .revealable()
                            .w_fill();
                        if state.domain_form.token_input.trim().starts_with("sk-") {
                            ui.text("此处需填写站点 System Access Token，而非 sk- API Key")
                                .text_size(11.0)
                                .text_color(p.warn);
                        }
                        ui.row()
                            .style(Style::row().w_fill().gap(8.0))
                            .children(|ui| {
                                ui.text_input(&mut state.domain_form.quota_per_usd_input)
                                    .placeholder("quota/USD（留空自动探测）")
                                    .w_fill();
                                ui.text_input(&mut state.domain_form.multiplier_input)
                                    .placeholder("估价倍率 1.0")
                                    .w(110.0);
                            });
                    }

                    if let Some((ok, ref msg)) = state.domain_form.test_message {
                        ui.text(msg)
                            .text_size(11.0)
                            .text_color(if ok { p.ok } else { p.danger });
                    }

                    ui.row()
                        .style(Style::row().w_fill().justify_end().gap(8.0).pt(4.0))
                        .children(|ui| {
                            if state.domain_form.adapter == CustomDomainAdapter::NewApiLog
                                && ui.button("测试连接").ghost().small().clicked()
                            {
                                let cfg = build_domain_config_from_form(&state.domain_form);
                                let tok = {
                                    let t = state.domain_form.token_input.trim().to_string();
                                    if t.is_empty() { None } else { Some(t) }
                                };
                                *action = SettingsAction::TestAiDomain {
                                    cfg,
                                    token_override: tok,
                                };
                            }
                            if ui.button("取消").ghost().small().clicked() {
                                close_dialog = true;
                            }
                            let can_save = !state.domain_form.domain.trim().is_empty();
                            if ui
                                .button("保存")
                                .primary()
                                .small()
                                .disabled(!can_save)
                                .clicked()
                            {
                                let cfg = build_domain_config_from_form(&state.domain_form);
                                let new_tok = {
                                    let t = state.domain_form.token_input.trim().to_string();
                                    if t.is_empty() { None } else { Some(t) }
                                };
                                *action = SettingsAction::SaveAiDomain {
                                    cfg,
                                    new_token: new_tok,
                                };
                                state.domain_form.token_input.clear();
                                close_dialog = true;
                            }
                        });
                });
        });

    if close_dialog {
        ui.close_dialog(AI_DOMAIN_DIALOG_KEY);
    }
}

fn build_domain_config_from_form(form: &AiDomainForm) -> CustomAiDomainConfig {
    let id = form.editing_id.clone().unwrap_or_else(|| {
        format!(
            "d-{}",
            crate::contracts::now_unix_secs()
        )
    });
    let base_url = {
        let s = form.base_url.trim().to_string();
        if s.is_empty() { None } else { Some(s) }
    };
    let api_user_id = {
        let s = form.api_user_id.trim().to_string();
        if s.is_empty() { None } else { Some(s) }
    };
    let quota_per_usd = form
        .quota_per_usd_input
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|q| q.is_finite() && *q > 0.0);
    let price_multiplier = form
        .multiplier_input
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|m| m.is_finite() && *m > 0.0)
        .unwrap_or(1.0);
    CustomAiDomainConfig {
        id,
        domain: form.domain.trim().to_string(),
        label: form.label.trim().to_string(),
        enabled: true,
        include_in_total: true,
        adapter: form.adapter,
        base_url,
        api_user_id,
        quota_per_usd,
        price_multiplier,
    }
}

fn available_system_fonts(mono: bool) -> &'static [(&'static str, &'static str)] {
    static UI_AVAIL: OnceLock<Vec<(&'static str, &'static str)>> = OnceLock::new();
    static MONO_AVAIL: OnceLock<Vec<(&'static str, &'static str)>> = OnceLock::new();
    if mono {
        MONO_AVAIL.get_or_init(|| {
            SYSTEM_MONO_FONTS
                .iter()
                .filter(|(_, _, path)| std::path::Path::new(path).is_file())
                .map(|&(id, name, _)| (id, name))
                .collect()
        })
    } else {
        UI_AVAIL.get_or_init(|| {
            SYSTEM_UI_FONTS
                .iter()
                .filter(|(_, _, path)| std::path::Path::new(path).is_file())
                .map(|&(id, name, _)| (id, name))
                .collect()
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn font_setting_row(
    ui: &mut Ui<'_>,
    p: Palette,
    label: &str,
    current: &mut Option<String>,
    _system_presets: &[(&str, &str, &str)],
    custom_fonts: &[CustomFontEntry],
    dialog_key: &str,
    mono_preview: bool,
    action: &mut SettingsAction,
) {
    let sys_fonts = available_system_fonts(mono_preview);
    let mut options: Vec<(Option<String>, String)> =
        Vec::with_capacity(1 + sys_fonts.len() + custom_fonts.len());
    options.push((None, "系统默认".to_string()));
    for &(id, name) in sys_fonts {
        options.push((Some(id.to_string()), name.to_string()));
    }
    for cf in custom_fonts {
        options.push((Some(cf.file_name.clone()), cf.display_name.clone()));
    }

    let is_custom = current.as_deref().is_some_and(is_custom_font_id);

    ui.row()
        .style(
            Style::row()
                .w_fill()
                .px(16.0)
                .py(12.0)
                .items_start()
                .justify_between()
                .gap(16.0),
        )
        .children(|ui| {
            ui.row()
                .style(Style::row().h(28.0).items_center())
                .children(|ui| {
                    ui.text(label).text_sm().text_color(p.t1);
                });

            ui.column()
                .style(Style::column().items_end().gap(6.0))
                .children(|ui| {
                    ui.row()
                        .style(Style::row().items_center().gap(6.0))
                        .children(|ui| {
                            if ui
                                .select(current, &options)
                                .small()
                                .w(180.0)
                                .changed()
                            {
                                *action = SettingsAction::FontSelectionChanged;
                            }

                            if ui
                                .button("上传")
                                .small()
                                .icon(IconName::Upload)
                                .tooltip("上传 .ttf / .otf / .ttc 字体")
                                .clicked()
                            {
                                ui.show_file_dialog(
                                    dialog_key,
                                    FileDialog::open_file()
                                        .title("选择字体文件")
                                        .filter("字体文件", &["ttf", "otf", "ttc"]),
                                );
                            }

                            if is_custom {
                                if let Some(file_name) = current.clone() {
                                    if ui
                                        .button("")
                                        .ghost()
                                        .small()
                                        .icon(IconName::Trash)
                                        .tooltip("删除当前上传字体")
                                        .clicked()
                                    {
                                        *action = SettingsAction::DeleteCustomFont(file_name);
                                    }
                                }
                            }
                        });

                    // Clean live preview matching Magpie Screenshot 1
                    ui.canvas(230.0, 18.0).pointer_events_none().paint(|pt| {
                        let f = if mono_preview {
                            Font::mono(12.0)
                        } else {
                            Font::ui(12.0)
                        };
                        pt.text(f, (0.0, 1.0), "Aa 0123 · 中文", p.t2);
                    });
                });
        });
}
