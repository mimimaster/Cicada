use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::contracts::{
    default_data_dir, AccentPreset, AiSettings, PanelStyle, ThemeMode, DEFAULT_DELAY_TEST_URL,
    DEFAULT_MIXED_PORT, DEFAULT_SAMPLE_INTERVAL_MS,
};

const SETTINGS_FILE: &str = "settings.json";

pub const WINDOW_OPACITY_MIN_PCT: u8 = 20;
pub const WINDOW_OPACITY_MAX_PCT: u8 = 100;
pub const WINDOW_OPACITY_STEP_PCT: u8 = 5;
pub const DEFAULT_STANDARD_OPACITY_PCT: u8 = 100;
pub const DEFAULT_GLASS_OPACITY_PCT: u8 = 85;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub sample_interval_ms: u64,
    pub show_tray_speed: bool,
    pub find_process_always: bool,
    pub prefer_tun_service: bool,
    pub system_proxy_enabled: bool,
    /// User preference retained while system proxy is off.
    pub tun_enabled: bool,
    pub mixed_port: u16,
    pub bypass_domains: Vec<String>,
    pub active_profile_id: Option<String>,
    pub delay_test_url: String,
    pub theme_mode: ThemeMode,
    pub panel_style: PanelStyle,
    pub window_opacity_pct: u8,
    pub glass_opacity_pct: u8,
    pub accent_preset: AccentPreset,
    pub ui_scale_pct: u16,
    pub ui_font: Option<String>,
    pub mono_font: Option<String>,
    pub onboarding_completed: bool,
    pub auto_check_updates: bool,
    pub skipped_update_version: Option<String>,
    pub external_controller_override: Option<String>,
    pub external_secret_override: Option<String>,
    #[serde(default)]
    pub ai: AiSettings,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            sample_interval_ms: DEFAULT_SAMPLE_INTERVAL_MS,
            show_tray_speed: false,
            find_process_always: true,
            prefer_tun_service: false,
            system_proxy_enabled: false,
            tun_enabled: false,
            mixed_port: DEFAULT_MIXED_PORT,
            bypass_domains: default_bypass_domains(),
            active_profile_id: None,
            delay_test_url: DEFAULT_DELAY_TEST_URL.to_string(),
            theme_mode: ThemeMode::Light,
            panel_style: PanelStyle::Standard,
            window_opacity_pct: DEFAULT_STANDARD_OPACITY_PCT,
            glass_opacity_pct: DEFAULT_GLASS_OPACITY_PCT,
            accent_preset: AccentPreset::Slate,
            ui_scale_pct: 100,
            ui_font: None,
            mono_font: None,
            onboarding_completed: false,
            auto_check_updates: true,
            skipped_update_version: None,
            external_controller_override: None,
            external_secret_override: None,
            ai: AiSettings::default(),
        }
    }
}

pub fn default_bypass_domains() -> Vec<String> {
    vec![
        "localhost".to_string(),
        "127.*".to_string(),
        "10.*".to_string(),
        "172.16.*".to_string(),
        "192.168.*".to_string(),
        "*.local".to_string(),
    ]
}

impl AppSettings {
    pub fn effective_tun(&self) -> bool {
        self.system_proxy_enabled && self.tun_enabled
    }

    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(SETTINGS_FILE);
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        serde_json::from_str::<Self>(&raw).unwrap_or_default()
    }

    pub fn save(&self, data_dir: &Path) -> Result<(), String> {
        ensure_private_dir(data_dir)?;
        let path = data_dir.join(SETTINGS_FILE);
        let tmp = data_dir.join(format!("{SETTINGS_FILE}.tmp"));
        let json =
            serde_json::to_string_pretty(self).map_err(|e| format!("序列化设置失败: {e}"))?;
        fs::write(&tmp, json.as_bytes()).map_err(|e| format!("写入设置失败: {e}"))?;
        set_private_file(&tmp);
        fs::rename(&tmp, &path).map_err(|e| format!("保存设置失败: {e}"))?;
        set_private_file(&path);
        Ok(())
    }

    pub fn default_dir() -> std::path::PathBuf {
        default_data_dir()
    }

    pub fn active_opacity_pct(&self) -> u8 {
        let raw = match self.panel_style {
            PanelStyle::Standard => self.window_opacity_pct,
            PanelStyle::LiquidGlass => self.glass_opacity_pct,
        };
        raw.clamp(WINDOW_OPACITY_MIN_PCT, WINDOW_OPACITY_MAX_PCT)
    }

    pub fn active_opacity_pct_mut(&mut self) -> &mut u8 {
        let slot = match self.panel_style {
            PanelStyle::Standard => &mut self.window_opacity_pct,
            PanelStyle::LiquidGlass => &mut self.glass_opacity_pct,
        };
        *slot = (*slot).clamp(WINDOW_OPACITY_MIN_PCT, WINDOW_OPACITY_MAX_PCT);
        slot
    }

    pub fn active_opacity_alpha(&self) -> f64 {
        f64::from(self.active_opacity_pct()) / 100.0
    }
}

pub fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("创建目录 {} 失败: {e}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

pub fn set_private_file(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn master_switch_suspends_tun_without_forgetting_it() {
        let mut settings = AppSettings::default();
        settings.system_proxy_enabled = true;
        assert!(!settings.effective_tun());
        settings.tun_enabled = true;
        assert!(settings.effective_tun());
        settings.system_proxy_enabled = false;
        assert!(!settings.effective_tun());
        assert!(settings.tun_enabled);
        settings.system_proxy_enabled = true;
        assert!(settings.effective_tun());
    }

    #[test]
    fn opacity_defaults_and_clamping_follow_panel_style() {
        let mut s: AppSettings =
            serde_json::from_str(r#"{"panel_style":"liquid_glass"}"#).expect("deserialize");
        assert_eq!(s.active_opacity_pct(), DEFAULT_GLASS_OPACITY_PCT);
        assert!((s.active_opacity_alpha() - 0.85).abs() < 1e-6);

        s.panel_style = PanelStyle::Standard;
        assert_eq!(s.active_opacity_pct(), DEFAULT_STANDARD_OPACITY_PCT);

        s.window_opacity_pct = 0;
        assert_eq!(s.active_opacity_pct(), WINDOW_OPACITY_MIN_PCT);
        s.window_opacity_pct = 150;
        assert_eq!(s.active_opacity_pct(), WINDOW_OPACITY_MAX_PCT);

        let fresh = AppSettings::default();
        assert_eq!(fresh.panel_style, PanelStyle::Standard);
        assert_eq!(fresh.active_opacity_pct(), 100);
        assert_eq!(fresh.theme_mode, ThemeMode::Light);
        assert_eq!(fresh.accent_preset, AccentPreset::Slate);
        assert_eq!(fresh.ui_scale_pct, 100);
        assert!(fresh.ui_font.is_none());
        assert!(fresh.mono_font.is_none());
        assert!(fresh.ai.enabled);
        assert!(!fresh.ai.experimental_reconcile);
        assert_eq!(fresh.ai.scan_interval_secs, 300);
        assert_eq!(fresh.ai.hidden_scan_interval_secs, 1800);
    }

    #[test]
    fn legacy_settings_preserve_existing_fields_and_default_ai() {
        let s: AppSettings = serde_json::from_str(
            r#"{"sample_interval_ms":2000,"mixed_port":17897,"theme_mode":"dark","custom_unknown":1}"#,
        )
        .expect("deserialize legacy settings");
        assert_eq!(s.sample_interval_ms, 2000);
        assert_eq!(s.mixed_port, 17897);
        assert_eq!(s.theme_mode, ThemeMode::Dark);
        assert!(s.ai.enabled);
        assert!(s.ai.custom_domains.is_empty());
        assert!(!s.ai.paused_after_clear);
    }
}
