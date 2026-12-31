use std::path::PathBuf;

use cpui::{Bitmap, Color, FileDialog, Rect, Style, Ui};
use cpui_icons::IconName;

use crate::contracts::{
    AccentPreset, ClashClientKind, DetectedClashSource, KernelState, PanelStyle, ThemeMode,
    VergeImportReport,
};
use crate::storage::settings::{
    WINDOW_OPACITY_MAX_PCT, WINDOW_OPACITY_MIN_PCT, WINDOW_OPACITY_STEP_PCT,
};
use crate::storage::AppSettings;
use crate::ui::theme::{accent_swatch, Palette, RADIUS_CARD, RADIUS_CONTROL, RADIUS_PANEL};
use crate::ui::widgets::status_dot;

const APP_ICON_PNG: &[u8] = include_bytes!("../../assets/app-icon-144.png");
const CUSTOM_DIR_DIALOG_KEY: &str = "cicada-onboarding-clash-dir";
const LOCAL_YAML_DIALOG_KEY: &str = "cicada-onboarding-local-yaml";
const LEFT_RAIL_WIDTH: f32 = 276.0;
const STAGE_WIDTH: f32 = 500.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnboardingStep {
    #[default]
    Source,
    Takeover,
    Appearance,
}

impl OnboardingStep {
    const ALL: [Self; 3] = [Self::Source, Self::Takeover, Self::Appearance];

    fn index(self) -> usize {
        match self {
            Self::Source => 0,
            Self::Takeover => 1,
            Self::Appearance => 2,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Source => "配置",
            Self::Takeover => "网络",
            Self::Appearance => "外观",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SourceChoice {
    #[default]
    ClashMigrate,
    SubscriptionOrFile,
    AttachOnly,
}

#[derive(Clone)]
pub struct OnboardingState {
    pub step: OnboardingStep,
    pub choice: SourceChoice,
    pub detected_sources: Vec<DetectedClashSource>,
    pub selected_source_idx: usize,
    pub sub_url: String,
    pub busy: bool,
    pub busy_label: String,
    pub import_report: Option<VergeImportReport>,
    pub imported_single_name: Option<String>,
    pub error: Option<String>,
    pub hero_icon: Option<Bitmap>,
}

impl Default for OnboardingState {
    fn default() -> Self {
        Self {
            step: OnboardingStep::Source,
            choice: SourceChoice::ClashMigrate,
            detected_sources: Vec::new(),
            selected_source_idx: 0,
            sub_url: String::new(),
            busy: false,
            busy_label: String::new(),
            import_report: None,
            imported_single_name: None,
            error: None,
            hero_icon: None,
        }
    }
}

impl OnboardingState {
    pub fn with_detected(sources: Vec<DetectedClashSource>, has_external: bool) -> Self {
        let choice = if !sources.is_empty() {
            SourceChoice::ClashMigrate
        } else if has_external {
            SourceChoice::AttachOnly
        } else {
            SourceChoice::SubscriptionOrFile
        };
        Self {
            choice,
            detected_sources: sources,
            hero_icon: Bitmap::from_png(APP_ICON_PNG).ok(),
            ..Self::default()
        }
    }

    pub fn release_assets(&mut self) {
        self.hero_icon = None;
    }

    pub fn selected_source(&self) -> Option<&DetectedClashSource> {
        self.detected_sources.get(self.selected_source_idx)
    }

    pub fn has_imported(&self) -> bool {
        self.import_report.is_some() || self.imported_single_name.is_some()
    }
}

pub enum OnboardingAction {
    None,
    PickCustomClashDir(PathBuf),
    ImportClash {
        dir: PathBuf,
        kind: ClashClientKind,
    },
    ImportSubscription {
        url: String,
    },
    ImportLocalYaml(PathBuf),
    ReconnectKernel,
    ToggleSystemProxy(bool),
    InstallTunService,
    TogglePanelStyle,
    OpacityChanged,
    SaveAppearance,
    Finish,
    Skip,
}

#[allow(clippy::too_many_arguments)]
pub fn render_onboarding_view(
    ui: &mut Ui<'_>,
    state: &mut OnboardingState,
    settings: &mut AppSettings,
    kernel_state: &KernelState,
    sys_proxy: &mut bool,
    tun_installed: bool,
    existing_profile_count: usize,
    _traffic_left: f32,
    top_h: f32,
    p: Palette,
) -> OnboardingAction {
    let mut action = OnboardingAction::None;
    let is_dark = ui.theme().is_dark();

    if let Some([path]) = ui.file_dialog_result(CUSTOM_DIR_DIALOG_KEY) {
        action = OnboardingAction::PickCustomClashDir(path.clone());
    }
    if let Some([path]) = ui.file_dialog_result(LOCAL_YAML_DIALOG_KEY) {
        action = OnboardingAction::ImportLocalYaml(path.clone());
    }

    ui.row()
        .style(Style::row().fill().bg(p.s2))
        .children(|ui| {
            // Left identity & vertical step rail (seamless match with main app sidebar chrome)
            render_left_rail(ui, state, kernel_state, top_h, p);

            // Subtle 1px vertical separator
            ui.row()
                .style(Style::row().w(1.0).h_fill().bg(p.hairline))
                .children(|_| {});

            // Right spacious stage — vertically centered focal content
            ui.column()
                .style(Style::column().fill())
                .children(|ui| {
                    // Top bar aligned to traffic-light centerline with quiet Skip action
                    ui.row()
                        .style(
                            Style::row()
                                .w_fill()
                                .h(top_h)
                                .pr(16.0)
                                .items_center()
                                .justify_end()
                                .gap(8.0),
                        )
                        .drag_window()
                        .children(|ui| {
                            if ui.button("跳过").ghost().small().clicked() && !state.busy {
                                action = OnboardingAction::Skip;
                            }
                            #[cfg(not(target_os = "macos"))]
                            {
                                if ui
                                    .button("最小化")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Minus)
                                    .icon_only()
                                    .tooltip("最小化")
                                    .clicked()
                                {
                                    ui.minimize_window();
                                }
                                let maximized = ui.window_maximized();
                                let max_icon = if maximized {
                                    IconName::WindowRestore
                                } else {
                                    IconName::WindowMaximize
                                };
                                if ui
                                    .button(if maximized { "还原" } else { "最大化" })
                                    .ghost()
                                    .small()
                                    .icon(max_icon)
                                    .icon_only()
                                    .maximize_button()
                                    .tooltip(if maximized { "还原" } else { "最大化" })
                                    .clicked()
                                {
                                    ui.set_window_maximized(!maximized);
                                }
                                if ui
                                    .button("关闭")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Close)
                                    .icon_only()
                                    .tooltip("关闭窗口")
                                    .clicked()
                                {
                                    ui.close_window();
                                }
                            }
                        });

                    // Centered stage
                    ui.column()
                        .style(
                            Style::column()
                                .fill()
                                .items_center()
                                .justify_center()
                                .px(32.0)
                                .pb(24.0),
                        )
                        .children(|ui| {
                            ui.column()
                                .style(Style::column().w(STAGE_WIDTH).gap(20.0))
                                .children(|ui| {
                                    match state.step {
                                        OnboardingStep::Source => {
                                            render_source_step(
                                                ui,
                                                state,
                                                kernel_state,
                                                existing_profile_count,
                                                p,
                                                &mut action,
                                            );
                                        }
                                        OnboardingStep::Takeover => {
                                            render_takeover_step(
                                                ui,
                                                settings,
                                                kernel_state,
                                                sys_proxy,
                                                tun_installed,
                                                p,
                                                &mut action,
                                            );
                                        }
                                        OnboardingStep::Appearance => {
                                            render_appearance_step(
                                                ui,
                                                settings,
                                                is_dark,
                                                p,
                                                &mut action,
                                            );
                                        }
                                    }

                                    render_footer(ui, state, p, &mut action);
                                });
                        });
                });
        });

    action
}

fn render_left_rail(
    ui: &mut Ui<'_>,
    state: &mut OnboardingState,
    kernel_state: &KernelState,
    top_h: f32,
    p: Palette,
) {
    ui.column()
        .style(Style::column().w(LEFT_RAIL_WIDTH).h_fill().bg(p.s1))
        .children(|ui| {
            // Reserve exact traffic-light safe zone
            ui.row()
                .style(Style::row().w_fill().h(top_h))
                .drag_window()
                .children(|_| {});

            // Centered hero icon + wordmark + minimal 3-step rail
            ui.column()
                .style(
                    Style::column()
                        .fill()
                        .items_center()
                        .justify_center()
                        .px(28.0)
                        .pb(20.0)
                        .gap(32.0),
                )
                .children(|ui| {
                    // AppIcon hero + Cicada brand wordmark
                    ui.column()
                        .style(Style::column().items_center().gap(10.0))
                        .children(|ui| {
                            if state.hero_icon.is_none() {
                                state.hero_icon = Bitmap::from_png(APP_ICON_PNG).ok();
                            }
                            if let Some(ref bmp) = state.hero_icon {
                                ui.image(bmp).size(74.0, 74.0);
                            }
                            ui.text("Cicada")
                                .text_size(19.0)
                                .font_semibold()
                                .text_color(p.t1);
                        });

                    // Minimal vertical 3-step progress rail
                    ui.column()
                        .style(Style::column().w(168.0).gap(4.0))
                        .children(|ui| {
                            let cur_idx = state.step.index();
                            for step in OnboardingStep::ALL {
                                let idx = step.index();
                                let active = idx == cur_idx;
                                let done = idx < cur_idx;
                                let row_bg = if active {
                                    p.accent_wash
                                } else {
                                    p.s1.alpha(0.0)
                                };
                                let fg = if active {
                                    p.accent
                                } else if done {
                                    p.t1
                                } else {
                                    p.t3
                                };
                                let (_, resp) = ui
                                    .row()
                                    .style(
                                        Style::row()
                                            .w_fill()
                                            .h(34.0)
                                            .px(12.0)
                                            .rounded(RADIUS_CARD)
                                            .bg(row_bg)
                                            .items_center()
                                            .gap(10.0),
                                    )
                                    .children_with_response(|ui| {
                                        if done {
                                            paint_icon(ui, IconName::Check, 13.0, p.ok);
                                        } else {
                                            let dot_sz = if active { 6.5 } else { 5.0 };
                                            let dot_col = if active {
                                                p.accent
                                            } else {
                                                p.t3.alpha(0.42)
                                            };
                                            ui.row()
                                                .style(
                                                    Style::row()
                                                        .size(13.0, 13.0)
                                                        .items_center()
                                                        .justify_center(),
                                                )
                                                .children(|ui| {
                                                    status_dot(ui, dot_sz, dot_col);
                                                });
                                        }
                                        if active {
                                            ui.text(step.label())
                                                .text_sm()
                                                .font_semibold()
                                                .text_color(fg);
                                        } else {
                                            ui.text(step.label()).text_sm().text_color(fg);
                                        }
                                    });
                                if resp.clicked() && !state.busy && idx <= cur_idx {
                                    state.step = step;
                                }
                            }
                        });
                });

            // Quiet bottom kernel anchor (mirrors main sidebar footer)
            ui.row()
                .style(
                    Style::row()
                        .w_fill()
                        .h(38.0)
                        .px(16.0)
                        .items_center()
                        .gap(7.0),
                )
                .children(|ui| {
                    let dot = if kernel_state.is_connected() {
                        p.ok
                    } else {
                        p.t3.alpha(0.45)
                    };
                    status_dot(ui, 6.0, dot);
                    ui.text(kernel_state.short_label())
                        .text_size(11.5)
                        .truncate()
                        .text_color(p.t3);
                });
        });
}

fn render_source_step(
    ui: &mut Ui<'_>,
    state: &mut OnboardingState,
    kernel_state: &KernelState,
    existing_profile_count: usize,
    p: Palette,
    action: &mut OnboardingAction,
) {
    ui.row()
        .style(Style::row().w_fill().items_center().justify_between())
        .children(|ui| {
            ui.text("选择配置")
                .text_size(22.0)
                .font_semibold()
                .text_color(p.t1);
            if existing_profile_count > 0 && !state.has_imported() {
                ui.text(format!("本地已有 {existing_profile_count} 份"))
                    .text_size(12.0)
                    .text_color(p.t3);
            }
        });

    ui.column()
        .style(Style::column().w_fill().gap(12.0))
        .children(|ui| {
            // Bento Hero Card: Clash One-Click Migration
            let clash_sel = state.choice == SourceChoice::ClashMigrate;
            let mut pick_custom_dir = false;
            let (_, hero_resp) = ui
                .column()
                .style(bento_tile_style(p, clash_sel).w_fill().p(16.0).gap(12.0))
                .children_with_response(|ui| {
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
                                .style(Style::row().items_center().gap(12.0))
                                .children(|ui| {
                                    icon_chip(
                                        ui,
                                        IconName::Download,
                                        if clash_sel { p.accent } else { p.s4 },
                                        if clash_sel { p.on_accent } else { p.t2 },
                                    );
                                    ui.column()
                                        .style(Style::column().gap(2.0))
                                        .children(|ui| {
                                            ui.text("从 Clash 迁移")
                                                .text_size(14.5)
                                                .font_semibold()
                                                .text_color(p.t1);
                                            if let Some(src) = state.selected_source() {
                                                let mut meta = vec![src.kind.label().to_string()];
                                                if src.has_merged_snapshot {
                                                    meta.push("完整快照".to_string());
                                                }
                                                if src.profile_count > 0 {
                                                    meta.push(format!("{} 订阅", src.profile_count));
                                                }
                                                if src.geo_db_count > 0 {
                                                    meta.push(format!("{} Geo", src.geo_db_count));
                                                }
                                                ui.text(meta.join(" · "))
                                                    .text_size(11.5)
                                                    .text_color(if clash_sel {
                                                        p.accent
                                                    } else {
                                                        p.t3
                                                    });
                                            } else {
                                                ui.text("未自动检测到")
                                                    .text_size(11.5)
                                                    .text_color(p.t3);
                                            }
                                        });
                                });

                            ui.row()
                                .style(Style::row().items_center().gap(6.0))
                                .children(|ui| {
                                    if ui
                                        .button("")
                                        .ghost()
                                        .small()
                                        .icon(IconName::FolderOpen)
                                        .tooltip("选择 Clash 配置目录")
                                        .clicked()
                                        && !state.busy
                                    {
                                        pick_custom_dir = true;
                                        ui.show_file_dialog(
                                            CUSTOM_DIR_DIALOG_KEY,
                                            FileDialog::open_folder().title("选择 Clash 配置目录"),
                                        );
                                    }
                                    if clash_sel {
                                        status_dot(ui, 6.5, p.accent);
                                    }
                                });
                        });

                    // Multi-client switcher chips when >1 Clash client is installed
                    if clash_sel && state.detected_sources.len() > 1 {
                        ui.row()
                            .style(Style::row().w_fill().gap(6.0))
                            .children(|ui| {
                                for idx in 0..state.detected_sources.len() {
                                    let active = idx == state.selected_source_idx;
                                    let label = state.detected_sources[idx].kind.label();
                                    let (_, r) = ui
                                        .row()
                                        .style(
                                            Style::row()
                                                .px(9.0)
                                                .h(22.0)
                                                .rounded(RADIUS_CONTROL)
                                                .bg(if active { p.accent } else { p.s4 })
                                                .items_center(),
                                        )
                                        .children_with_response(|ui| {
                                            ui.text(label).text_size(11.5).text_color(if active {
                                                p.on_accent
                                            } else {
                                                p.t2
                                            });
                                        });
                                    if r.clicked() && !state.busy {
                                        state.selected_source_idx = idx;
                                    }
                                }
                            });
                    }
                });
            if hero_resp.clicked() || pick_custom_dir {
                state.choice = SourceChoice::ClashMigrate;
            }

            // Bento 2-Column Row: Subscription/YAML + Companion Mode
            ui.row()
                .style(Style::row().w_fill().gap(12.0))
                .children(|ui| {
                    let sub_sel = state.choice == SourceChoice::SubscriptionOrFile;
                    let (_, sub_resp) = ui
                        .column()
                        .style(
                            bento_tile_style(p, sub_sel)
                                .w(244.0)
                                .p(16.0)
                                .justify_between()
                                .gap(16.0),
                        )
                        .children_with_response(|ui| {
                            ui.row()
                                .style(Style::row().w_fill().items_center().justify_between())
                                .children(|ui| {
                                    icon_chip(
                                        ui,
                                        IconName::Link,
                                        if sub_sel { p.accent } else { p.s4 },
                                        if sub_sel { p.on_accent } else { p.t2 },
                                    );
                                    if sub_sel {
                                        status_dot(ui, 6.5, p.accent);
                                    }
                                });
                            ui.column()
                                .style(Style::column().gap(2.0))
                                .children(|ui| {
                                    ui.text("订阅 / YAML")
                                        .text_size(14.0)
                                        .font_semibold()
                                        .text_color(p.t1);
                                    let sub_meta = state
                                        .imported_single_name
                                        .as_deref()
                                        .unwrap_or("链接或本地文件");
                                    ui.text(sub_meta)
                                        .text_size(11.5)
                                        .truncate()
                                        .text_color(if state.imported_single_name.is_some() {
                                            p.ok
                                        } else {
                                            p.t3
                                        });
                                });
                        });
                    if sub_resp.clicked() {
                        state.choice = SourceChoice::SubscriptionOrFile;
                    }

                    let attach_sel = state.choice == SourceChoice::AttachOnly;
                    let (_, attach_resp) = ui
                        .column()
                        .style(
                            bento_tile_style(p, attach_sel)
                                .w(244.0)
                                .p(16.0)
                                .justify_between()
                                .gap(16.0),
                        )
                        .children_with_response(|ui| {
                            ui.row()
                                .style(Style::row().w_fill().items_center().justify_between())
                                .children(|ui| {
                                    icon_chip(
                                        ui,
                                        IconName::Plug,
                                        if attach_sel { p.accent } else { p.s4 },
                                        if attach_sel { p.on_accent } else { p.t2 },
                                    );
                                    if attach_sel {
                                        status_dot(ui, 6.5, p.accent);
                                    }
                                });
                            ui.column()
                                .style(Style::column().gap(2.0))
                                .children(|ui| {
                                    ui.text("伴随内核")
                                        .text_size(14.0)
                                        .font_semibold()
                                        .text_color(p.t1);
                                    ui.row()
                                        .style(Style::row().items_center().gap(5.0))
                                        .children(|ui| {
                                            status_dot(
                                                ui,
                                                5.5,
                                                if kernel_state.is_external() {
                                                    p.ok
                                                } else {
                                                    p.t3.alpha(0.45)
                                                },
                                            );
                                            ui.text(kernel_state.short_label())
                                                .text_size(11.5)
                                                .truncate()
                                                .text_color(p.t3);
                                        });
                                });
                        });
                    if attach_resp.clicked() {
                        state.choice = SourceChoice::AttachOnly;
                    }
                });

            // Sleek inline URL / YAML drawer when Subscription option is selected
            if state.choice == SourceChoice::SubscriptionOrFile {
                ui.row()
                    .style(
                        Style::row()
                            .w_fill()
                            .p(10.0)
                            .rounded(RADIUS_PANEL)
                            .bg(p.s3)
                            .items_center()
                            .gap(8.0),
                    )
                    .children(|ui| {
                        ui.text_input(&mut state.sub_url)
                            .placeholder("https://...")
                            .w_fill();
                        let can_fetch = !state.busy && !state.sub_url.trim().is_empty();
                        if ui.button("拉取").small().disabled(!can_fetch).clicked() {
                            *action = OnboardingAction::ImportSubscription {
                                url: state.sub_url.trim().to_string(),
                            };
                        }
                        if ui
                            .button("")
                            .ghost()
                            .small()
                            .icon(IconName::File)
                            .tooltip("选择本地 YAML 文件")
                            .disabled(state.busy)
                            .clicked()
                        {
                            ui.show_file_dialog(
                                LOCAL_YAML_DIALOG_KEY,
                                FileDialog::open_file()
                                    .title("选择 YAML 配置文件")
                                    .filter("YAML", &["yaml", "yml"]),
                            );
                        }
                    });
            }

            // Quiet status / validation feedback pill
            if state.busy {
                ui.row()
                    .style(
                        Style::row()
                            .w_fill()
                            .px(14.0)
                            .py(10.0)
                            .rounded(RADIUS_PANEL)
                            .bg(p.s3)
                            .items_center()
                            .gap(8.0),
                    )
                    .children(|ui| {
                        ui.spinner().size(13.0);
                        ui.text(&state.busy_label).text_sm().text_color(p.t2);
                    });
            } else if let Some(ref err) = state.error {
                ui.row()
                    .style(
                        Style::row()
                            .w_fill()
                            .px(14.0)
                            .py(10.0)
                            .rounded(RADIUS_PANEL)
                            .bg(p.danger_wash)
                            .items_center()
                            .gap(8.0),
                    )
                    .children(|ui| {
                        status_dot(ui, 6.5, p.danger);
                        ui.text(err).text_sm().text_color(p.danger);
                    });
            } else if let Some(ref rep) = state.import_report {
                let ok = rep.validated_ok != Some(false);
                let bg = if ok { p.ok_wash } else { p.danger_wash };
                let fg = if ok { p.ok } else { p.danger };
                ui.row()
                    .style(
                        Style::row()
                            .w_fill()
                            .px(14.0)
                            .py(10.0)
                            .rounded(RADIUS_PANEL)
                            .bg(bg)
                            .items_center()
                            .gap(8.0),
                    )
                    .children(|ui| {
                        paint_icon(ui, IconName::Check, 13.0, fg);
                        let mut summary = format!("已导入 {} 份配置", rep.imported_profiles);
                        if rep.copied_geo_dbs > 0 {
                            summary.push_str(&format!(" · {} Geo", rep.copied_geo_dbs));
                        }
                        if rep.validated_ok == Some(true) {
                            summary.push_str(" · 校验通过");
                        } else if let Some(ref ve) = rep.validation_error {
                            summary.push_str(&format!(" · {ve}"));
                        }
                        ui.text(summary).text_sm().text_color(fg);
                    });
            }
        });
}

fn render_takeover_step(
    ui: &mut Ui<'_>,
    settings: &AppSettings,
    kernel_state: &KernelState,
    sys_proxy: &mut bool,
    tun_installed: bool,
    p: Palette,
    action: &mut OnboardingAction,
) {
    let is_external = kernel_state.is_external();

    ui.row()
        .style(Style::row().w_fill().items_center().justify_between())
        .children(|ui| {
            ui.text("网络接管")
                .text_size(22.0)
                .font_semibold()
                .text_color(p.t1);

            ui.row()
                .style(Style::row().items_center().gap(6.0))
                .children(|ui| {
                    let chip_bg = if is_external { p.ok_wash } else { p.s3 };
                    let chip_fg = if is_external { p.ok } else { p.t2 };
                    let chip_text = if is_external {
                        "外连只读 · 不断网".to_string()
                    } else {
                        kernel_state.short_label()
                    };
                    ui.row()
                        .style(
                            Style::row()
                                .px(10.0)
                                .h(24.0)
                                .rounded(RADIUS_CONTROL)
                                .bg(chip_bg)
                                .items_center()
                                .gap(6.0),
                        )
                        .children(|ui| {
                            status_dot(ui, 6.0, chip_fg);
                            ui.text(chip_text).text_size(11.5).text_color(chip_fg);
                        });

                    if ui
                        .button("")
                        .ghost()
                        .small()
                        .icon(IconName::Refresh)
                        .tooltip("重新探测内核")
                        .clicked()
                    {
                        *action = OnboardingAction::ReconnectKernel;
                    }
                });
        });

    // Two clean side-by-side Bento tiles: System Proxy | TUN
    ui.row()
        .style(Style::row().w_fill().gap(12.0))
        .children(|ui| {
            // Tile 1: System Proxy
            let proxy_lit = !is_external && *sys_proxy;
            ui.column()
                .style(
                    bento_tile_style(p, proxy_lit)
                        .w(244.0)
                        .p(18.0)
                        .justify_between()
                        .gap(22.0),
                )
                .children(|ui| {
                    ui.row()
                        .style(Style::row().w_fill().items_center().justify_between())
                        .children(|ui| {
                            icon_chip(
                                ui,
                                IconName::Globe,
                                if proxy_lit { p.accent } else { p.s4 },
                                if proxy_lit { p.on_accent } else { p.t2 },
                            );
                            if is_external {
                                ui.text("待接管").text_size(11.5).text_color(p.t3);
                            } else if ui.switch(sys_proxy, "").changed() {
                                *action = OnboardingAction::ToggleSystemProxy(*sys_proxy);
                            }
                        });

                    ui.column()
                        .style(Style::column().gap(3.0))
                        .children(|ui| {
                            ui.text("系统代理")
                                .text_size(14.5)
                                .font_semibold()
                                .text_color(p.t1);
                            ui.text(format!("127.0.0.1:{}", settings.mixed_port))
                                .text_size(12.0)
                                .text_color(p.t3);
                        });
                });

            // Tile 2: TUN Service
            let tun_lit = !is_external && tun_installed;
            ui.column()
                .style(
                    bento_tile_style(p, tun_lit)
                        .w(244.0)
                        .p(18.0)
                        .justify_between()
                        .gap(22.0),
                )
                .children(|ui| {
                    ui.row()
                        .style(Style::row().w_fill().items_center().justify_between())
                        .children(|ui| {
                            icon_chip(
                                ui,
                                IconName::Shield,
                                if tun_installed { p.ok_wash } else { p.s4 },
                                if tun_installed { p.ok } else { p.t2 },
                            );
                            if tun_installed {
                                ui.row()
                                    .style(Style::row().items_center().gap(4.0))
                                    .children(|ui| {
                                        paint_icon(ui, IconName::Check, 12.0, p.ok);
                                        ui.text("已就绪").text_size(11.5).text_color(p.ok);
                                    });
                            } else if is_external {
                                ui.text("待接管").text_size(11.5).text_color(p.t3);
                            } else if ui.button("安装").small().clicked() {
                                *action = OnboardingAction::InstallTunService;
                            }
                        });

                    ui.column()
                        .style(Style::column().gap(3.0))
                        .children(|ui| {
                            ui.text("TUN 增强")
                                .text_size(14.5)
                                .font_semibold()
                                .text_color(p.t1);
                            ui.text("全局虚拟网卡")
                                .text_size(12.0)
                                .text_color(p.t3);
                        });
                });
        });
}

fn render_appearance_step(
    ui: &mut Ui<'_>,
    settings: &mut AppSettings,
    is_dark: bool,
    p: Palette,
    action: &mut OnboardingAction,
) {
    ui.text("选择外观")
        .text_size(22.0)
        .font_semibold()
        .text_color(p.t1);

    let is_glass = settings.panel_style == PanelStyle::LiquidGlass;
    let (light_accent, _, _) = accent_swatch(settings.accent_preset, false);
    let (dark_accent, _, _) = accent_swatch(settings.accent_preset, true);

    // 3 Apple-style interactive miniature window thumbnails (System / Light / Dark)
    ui.row()
        .style(Style::row().w_fill().gap(14.0))
        .children(|ui| {
            for mode in [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark] {
                let selected = settings.theme_mode == mode;
                let (_, resp) = ui
                    .column()
                    .style(Style::column().w(157.0).items_center().gap(8.0))
                    .children_with_response(|ui| {
                        ui.row()
                            .style(
                                Style::row()
                                    .p(3.0)
                                    .rounded(12.0)
                                    .border(
                                        if selected { 2.0 } else { 1.0 },
                                        if selected { p.accent } else { p.hairline },
                                    ),
                            )
                            .children(|ui| {
                                ui.canvas(150.0, 94.0)
                                    .pointer_events_none()
                                    .paint(|pt| {
                                        paint_theme_thumbnail(
                                            pt,
                                            150.0,
                                            94.0,
                                            mode,
                                            is_glass,
                                            light_accent,
                                            dark_accent,
                                        );
                                    });
                            });
                        if selected {
                            ui.text(mode.label())
                                .text_size(12.5)
                                .font_semibold()
                                .text_color(p.t1);
                        } else {
                            ui.text(mode.label()).text_size(12.5).text_color(p.t3);
                        }
                    });
                if resp.clicked() && !selected {
                    settings.theme_mode = mode;
                    *action = OnboardingAction::SaveAppearance;
                }
            }
        });

    // Clean compact flat bar for Material + Accent Swatches + Opacity
    ui.column()
        .style(
            Style::column()
                .w_fill()
                .rounded(RADIUS_PANEL)
                .bg(p.s3)
                .px(16.0)
                .py(14.0)
                .gap(14.0),
        )
        .children(|ui| {
            // Row 1: Material segmented + 6 calm accent swatches
            ui.row()
                .style(Style::row().w_fill().items_center().justify_between())
                .children(|ui| {
                    let changed = ui
                        .segmented(&mut settings.panel_style)
                        .small()
                        .children(|g| {
                            g.item(PanelStyle::Standard, PanelStyle::Standard.label());
                            g.item(PanelStyle::LiquidGlass, PanelStyle::LiquidGlass.label());
                        });
                    if changed {
                        *action = OnboardingAction::TogglePanelStyle;
                    }

                    ui.row()
                        .style(Style::row().items_center().gap(7.0))
                        .children(|ui| {
                            for preset in AccentPreset::ALL {
                                let selected = settings.accent_preset == preset;
                                let (swatch, _, _) = accent_swatch(preset, is_dark);
                                let (_, resp) = ui
                                    .row()
                                    .style(
                                        Style::row()
                                            .size(22.0, 22.0)
                                            .items_center()
                                            .justify_center()
                                            .rounded(11.0)
                                            .border(
                                                if selected { 1.8 } else { 0.0 },
                                                p.t1.alpha(0.75),
                                            ),
                                    )
                                    .children_with_response(|ui| {
                                        let dot = if selected { 14.0 } else { 16.0 };
                                        ui.canvas(dot, dot).pointer_events_none().paint(|pt| {
                                            pt.rounded(
                                                Rect::new(0.0, 0.0, dot, dot),
                                                dot * 0.5,
                                                swatch,
                                            );
                                        });
                                    });
                                ui.tooltip(&resp, preset.label());
                                if resp.clicked() && !selected {
                                    settings.accent_preset = preset;
                                    *action = OnboardingAction::SaveAppearance;
                                }
                            }
                        });
                });

            // Row 2: Opacity slider
            ui.row()
                .style(Style::row().w_fill().items_center().justify_between().gap(12.0))
                .children(|ui| {
                    ui.text("不透明度").text_size(12.5).text_color(p.t2);
                    ui.row()
                        .style(Style::row().items_center().gap(10.0))
                        .children(|ui| {
                            let opacity = settings.active_opacity_pct_mut();
                            let changed = ui
                                .slider(opacity, WINDOW_OPACITY_MIN_PCT..=WINDOW_OPACITY_MAX_PCT)
                                .step(WINDOW_OPACITY_STEP_PCT)
                                .w(220.0)
                                .changed();
                            let pct = *opacity;
                            ui.row()
                                .style(Style::row().w(36.0).justify_end())
                                .children(|ui| {
                                    ui.text(format!("{pct}%")).text_size(12.5).text_color(p.t2);
                                });
                            if changed {
                                *action = OnboardingAction::OpacityChanged;
                            }
                        });
                });
        });
}

fn render_footer(
    ui: &mut Ui<'_>,
    state: &mut OnboardingState,
    _p: Palette,
    action: &mut OnboardingAction,
) {
    ui.row()
        .style(Style::row().w_fill().pt(6.0).items_center().justify_between())
        .children(|ui| {
            if state.step != OnboardingStep::Source {
                if ui
                    .button("上一步")
                    .ghost()
                    .icon(IconName::ChevronLeft)
                    .disabled(state.busy)
                    .clicked()
                {
                    state.step = match state.step {
                        OnboardingStep::Source => OnboardingStep::Source,
                        OnboardingStep::Takeover => OnboardingStep::Source,
                        OnboardingStep::Appearance => OnboardingStep::Takeover,
                    };
                }
            } else {
                ui.row().children(|_| {});
            }

            match state.step {
                OnboardingStep::Source => match state.choice {
                    SourceChoice::ClashMigrate => {
                        if state.has_imported() {
                            if ui
                                .button("下一步")
                                .primary()
                                .icon(IconName::ChevronRight)
                                .clicked()
                            {
                                state.step = OnboardingStep::Takeover;
                            }
                        } else if let Some(src) = state.selected_source().cloned() {
                            if ui
                                .button("一键迁移")
                                .primary()
                                .icon(IconName::Download)
                                .disabled(state.busy)
                                .clicked()
                            {
                                *action = OnboardingAction::ImportClash {
                                    dir: src.dir,
                                    kind: src.kind,
                                };
                            }
                        } else if ui
                            .button("选择目录")
                            .primary()
                            .icon(IconName::FolderOpen)
                            .disabled(state.busy)
                            .clicked()
                        {
                            ui.show_file_dialog(
                                CUSTOM_DIR_DIALOG_KEY,
                                FileDialog::open_folder().title("选择 Clash 配置目录"),
                            );
                        }
                    }
                    SourceChoice::SubscriptionOrFile => {
                        if ui
                            .button("下一步")
                            .primary()
                            .icon(IconName::ChevronRight)
                            .disabled(state.busy)
                            .clicked()
                        {
                            state.step = OnboardingStep::Takeover;
                        }
                    }
                    SourceChoice::AttachOnly => {
                        if ui
                            .button("下一步")
                            .primary()
                            .icon(IconName::ChevronRight)
                            .disabled(state.busy)
                            .clicked()
                        {
                            state.step = OnboardingStep::Appearance;
                        }
                    }
                },
                OnboardingStep::Takeover => {
                    if ui
                        .button("下一步")
                        .primary()
                        .icon(IconName::ChevronRight)
                        .clicked()
                    {
                        state.step = OnboardingStep::Appearance;
                    }
                }
                OnboardingStep::Appearance => {
                    if ui
                        .button("开始使用")
                        .primary()
                        .icon(IconName::Check)
                        .clicked()
                    {
                        *action = OnboardingAction::Finish;
                    }
                }
            }
        });
}

fn bento_tile_style(p: Palette, active: bool) -> Style {
    if active {
        Style::column()
            .rounded(12.0)
            .bg(p.accent_wash)
            .border(1.0, p.accent.alpha(0.42))
    } else {
        Style::column().rounded(12.0).bg(p.s3)
    }
}

fn icon_chip(ui: &mut Ui<'_>, icon: IconName, bg: Color, fg: Color) {
    ui.row()
        .style(
            Style::row()
                .size(34.0, 34.0)
                .rounded(9.0)
                .bg(bg)
                .items_center()
                .justify_center(),
        )
        .children(|ui| {
            paint_icon(ui, icon, 16.0, fg);
        });
}

fn paint_icon(ui: &mut Ui<'_>, name: IconName, size: f32, color: Color) {
    ui.canvas(size, size).pointer_events_none().paint(|pt| {
        pt.icon(name, Rect::new(0.0, 0.0, size, size), color);
    });
}

/// Paints a crisp miniature macOS Cicada window preview reflecting theme mode, material,
/// and live accent color (zero red elements).
fn paint_theme_thumbnail(
    pt: &mut cpui::Painter<'_>,
    w: f32,
    h: f32,
    mode: ThemeMode,
    is_glass: bool,
    light_accent: Color,
    dark_accent: Color,
) {
    let paint_half = |pt: &mut cpui::Painter<'_>, dark: bool, accent: Color, clip_x: f32, clip_w: f32| {
        let bg = if dark {
            if is_glass {
                Color::hex(0x20222a)
            } else {
                Color::hex(0x18181b)
            }
        } else if is_glass {
            Color::hex(0xeceef4)
        } else {
            Color::hex(0xf6f5f2)
        };
        let side = if dark {
            Color::hex(0x121215)
        } else {
            Color::hex(0xebeae6)
        };
        let card = if dark {
            Color::hex(0x26262c)
        } else {
            Color::hex(0xffffff)
        };
        let dot = if dark {
            Color::hex(0xffffff).alpha(0.24)
        } else {
            Color::hex(0x1b1b19).alpha(0.18)
        };
        let line = if dark {
            Color::hex(0xffffff).alpha(0.18)
        } else {
            Color::hex(0x1b1b19).alpha(0.14)
        };

        // Base window surface with crisp outer corners and clean straight inner edges
        pt.rounded(Rect::new(clip_x, 0.0, clip_w, h), 8.0, bg);
        if clip_x > 0.0 {
            pt.rounded(Rect::new(clip_x, 0.0, 10.0, h), 0.0, bg);
        }
        if clip_x + clip_w < w {
            pt.rounded(Rect::new(clip_x + clip_w - 10.0, 0.0, 10.0, h), 0.0, bg);
        }
        // If glass mode, add subtle soft luminous top sheen
        if is_glass {
            let sheen = if dark {
                Color::hex(0xffffff).alpha(0.06)
            } else {
                Color::hex(0xffffff).alpha(0.45)
            };
            pt.rounded(
                Rect::new(clip_x + 4.0, 4.0, (clip_w - 8.0).max(0.0), h * 0.40),
                6.0,
                sheen,
            );
        }

        // Mini sidebar on the left half with crisp straight right edge
        if clip_x < 40.0 {
            let sw = (40.0 - clip_x).min(clip_w);
            pt.rounded(Rect::new(clip_x, 0.0, sw, h), 8.0, side);
            if sw > 10.0 {
                pt.rounded(Rect::new(clip_x + sw - 10.0, 0.0, 10.0, h), 0.0, side);
            }
            // 3 calm monochrome window dots (zero red)
            for i in 0..3 {
                let dx = 7.0 + i as f32 * 7.0;
                if dx + 4.0 <= clip_x + clip_w {
                    pt.rounded(Rect::new(dx, 8.0, 4.0, 4.0), 2.0, dot);
                }
            }
            // Active nav pill + 2 inactive nav pills
            pt.rounded(Rect::new(6.0, 22.0, 28.0, 9.0), 3.0, accent.alpha(0.26));
            pt.rounded(Rect::new(6.0, 36.0, 24.0, 6.0), 3.0, line);
            pt.rounded(Rect::new(6.0, 47.0, 20.0, 6.0), 3.0, line);
        }

        // Mini content proxy grid cards on the right
        let cards: [(f32, f32, f32, f32, bool); 4] = [
            (48.0, 22.0, 44.0, 28.0, true),
            (98.0, 22.0, 44.0, 28.0, false),
            (48.0, 56.0, 44.0, 28.0, false),
            (98.0, 56.0, 44.0, 28.0, false),
        ];
        for (cx, cy, cw, ch, is_active) in cards {
            let left = cx.max(clip_x);
            let right = (cx + cw).min(clip_x + clip_w);
            if right - left > 4.0 {
                let fill = if is_active { accent.alpha(0.24) } else { card };
                pt.rounded(Rect::new(left, cy, right - left, ch), 4.0, fill);
                if is_active && cx + 8.0 >= clip_x && cx + 28.0 <= clip_x + clip_w {
                    pt.rounded(Rect::new(cx + 6.0, cy + 7.0, 18.0, 4.0), 2.0, accent);
                } else if cx + 8.0 >= clip_x && cx + 24.0 <= clip_x + clip_w {
                    pt.rounded(Rect::new(cx + 6.0, cy + 7.0, 16.0, 3.5), 1.8, line);
                }
            }
        }
    };

    match mode {
        ThemeMode::Light => paint_half(pt, false, light_accent, 0.0, w),
        ThemeMode::Dark => paint_half(pt, true, dark_accent, 0.0, w),
        ThemeMode::System => {
            let mid = w * 0.5;
            paint_half(pt, false, light_accent, 0.0, mid + 4.0);
            paint_half(pt, true, dark_accent, mid, w - mid);
            // Crisp center split hairline
            pt.line((mid, 0.0), (mid, h), 1.0, Color::hex(0x888894).alpha(0.35));
        }
    }
}
