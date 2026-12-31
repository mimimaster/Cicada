use std::path::PathBuf;
use std::sync::OnceLock;

use cpui::{FileDialog, Font, Rect, Scrollbar, Style, Ui};
use cpui_icons::IconName;

use crate::contracts::{AccentPreset, CustomFontEntry, KernelState, PanelStyle, ThemeMode};
use crate::storage::fonts::{is_custom_font_id, SYSTEM_MONO_FONTS, SYSTEM_UI_FONTS};
use crate::storage::settings::{
    WINDOW_OPACITY_MAX_PCT, WINDOW_OPACITY_MIN_PCT, WINDOW_OPACITY_STEP_PCT,
};
use crate::storage::AppSettings;
use crate::ui::theme::{accent_swatch, Palette};
use crate::ui::widgets::{grouped_panel, hairline_divider, setting_row, status_dot};

const UI_FONT_DIALOG_KEY: &str = "cicada-upload-ui-font";
const MONO_FONT_DIALOG_KEY: &str = "cicada-upload-mono-font";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsSection {
    #[default]
    Appearance,
    General,
}

impl SettingsSection {
    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "外观",
            Self::General => "通用",
        }
    }
}

#[derive(Debug, Default)]
pub struct SettingsViewState {
    pub section: SettingsSection,
    pub confirm_clear: bool,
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

    action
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
