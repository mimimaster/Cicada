use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const APP_ID: &str = "app.cicada.desktop";
pub const APP_NAME: &str = "Cicada";
pub const UNATTRIBUTED_APP_ID: i64 = 0;
pub const UNATTRIBUTED_APP_KEY: &str = "__unattributed__";
pub const UNATTRIBUTED_DISPLAY_NAME: &str = "短连接 / 未归因";

// PRD 9.2 locked defaults
pub const DEFAULT_SAMPLE_INTERVAL_MS: u64 = 1000;
pub const FLUSH_INTERVAL_SECS: u64 = 10;
pub const MAINTENANCE_INTERVAL_SECS: u64 = 3600;
pub const RETENTION_1M_HOURS: i64 = 72;
pub const RETENTION_1H_DAYS: i64 = 90;
pub const RETENTION_HOST_1H_HOURS: i64 = 24;
pub const RETENTION_HOST_1D_DAYS: i64 = 30;

// AI usage ledger approved defaults (§5 of implementation plan v2.1)
pub const DEFAULT_AI_ENABLED: bool = true;
pub const DEFAULT_AI_SCAN_INTERVAL_SECS: u64 = 300;
pub const DEFAULT_AI_HIDDEN_SCAN_INTERVAL_SECS: u64 = 1800;
pub const DEFAULT_AI_PRICING_TTL_SECS: u64 = 21_600;
pub const AI_HTTP_CONNECT_TIMEOUT_SECS: u64 = 10;
pub const AI_HTTP_TOTAL_TIMEOUT_SECS: u64 = 30;
pub const AI_HTTP_MAX_RETRIES: u32 = 3;
pub const AI_HTTP_RETRY_BASE_MS: u64 = 200;
pub const NEWAPI_DEFAULT_PAGE_SIZE: usize = 100;
pub const NEWAPI_MAX_PAGES_PER_SYNC: usize = 20;
pub const NEWAPI_OVERLAP_SECS: i64 = 60;
pub const DEFAULT_AI_EXPERIMENTAL_RECONCILE: bool = false;
pub const DEFAULT_AI_RECONCILE_END_ALIGN_SECS: i64 = 20;
pub const DEFAULT_AI_RECONCILE_BEFORE_SECS: i64 = 15;
pub const DEFAULT_AI_RECONCILE_AFTER_SECS: i64 = 120;
pub const AI_RECONCILE_MIN_OUTPUT_TOKENS: i64 = 10;
pub const AI_EVENT_RETENTION_DAYS: i64 = 90;

pub const AI_SOURCE_LOCAL_TOOL: &str = "local_tool";
pub const AI_SOURCE_CUSTOM_DOMAIN_API: &str = "custom_domain_api";
pub const AI_TIER_CUSTOM: &str = "L0_custom";
pub const AI_TIER_LIVE: &str = "L1_live";
pub const AI_TIER_CACHE: &str = "L2_cache";
pub const AI_TIER_SEED: &str = "L3_seed";
pub const AI_TIER_REPORTED: &str = "L4_reported";
pub const AI_TIER_NONE: &str = "none";

pub const DEFAULT_DELAY_TEST_URL: &str = "https://www.gstatic.com/generate_204";
pub const DEFAULT_DELAY_TIMEOUT_MS: u64 = 5000;
pub const DEFAULT_MIXED_PORT: u16 = 7897;
pub const CICADA_SOCKET_PATH: &str = "/tmp/cicada-mihomo.sock";
pub const CICADA_WIN_CONTROLLER_HOST: &str = "127.0.0.1";
pub const CICADA_WIN_CONTROLLER_PORT: u16 = 9097;

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn floor_minute(ts: i64) -> i64 {
    ts.div_euclid(60) * 60
}

pub fn floor_hour(ts: i64) -> i64 {
    ts.div_euclid(3600) * 3600
}

/// Converts a Unix timestamp (seconds) to local calendar `YYYYMMDD`.
pub fn local_day_int(ts: i64) -> i32 {
    let (y, m, d, _, _) = local_ymdhmin(ts);
    y * 10_000 + m * 100 + d
}

/// Returns `(year, month 1..=12, day 1..=31, hour 0..=23, minute 0..=59)` in local timezone.
#[cfg(unix)]
pub fn local_ymdhmin(ts: i64) -> (i32, i32, i32, i32, i32) {
    let raw = ts as libc::time_t;
    let mut tm = std::mem::MaybeUninit::<libc::tm>::zeroed();
    let ptr = unsafe { libc::localtime_r(&raw, tm.as_mut_ptr()) };
    if ptr.is_null() {
        return utc_ymdhmin(ts);
    }
    let tm = unsafe { tm.assume_init() };
    (
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
    )
}

#[cfg(not(unix))]
pub fn local_ymdhmin(ts: i64) -> (i32, i32, i32, i32, i32) {
    utc_ymdhmin(ts)
}

/// Civil calendar conversion from Unix timestamp in UTC (Howard Hinnant algorithm).
pub fn utc_ymdhmin(ts: i64) -> (i32, i32, i32, i32, i32) {
    let days = ts.div_euclid(86_400);
    let secs_of_day = ts.rem_euclid(86_400);
    let hour = (secs_of_day / 3600) as i32;
    let minute = ((secs_of_day % 3600) / 60) as i32;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    (y as i32, m as i32, d as i32, hour, minute)
}

/// Converts a local `YYYYMMDD` integer to a Unix timestamp at local 12:00 (safe from DST edge)
/// or subtracts `days_back` days via calendar arithmetic.
pub fn day_int_days_ago(now_ts: i64, days_back: i64) -> i32 {
    local_day_int(now_ts.saturating_sub(days_back.saturating_mul(86_400)))
}

/// Converts a Unix timestamp (seconds) to local calendar `00:00:00` Unix timestamp.
pub fn local_day_start_ts(ts: i64) -> i64 {
    let (y, m, d, _, _) = local_ymdhmin(ts);
    local_midnight_ts(y, m, d).unwrap_or_else(|| ts.div_euclid(86_400) * 86_400)
}

/// Converts a local `YYYYMMDD` integer to its local `00:00:00` Unix timestamp.
pub fn day_int_to_local_start_ts(day: i32) -> i64 {
    let y = day / 10_000;
    let m = (day / 100) % 100;
    let d = day % 100;
    local_midnight_ts(y, m, d).unwrap_or_else(|| civil_days_from_ymd(y, m, d) * 86_400)
}

#[cfg(unix)]
fn local_midnight_ts(year: i32, month: i32, day: i32) -> Option<i64> {
    let mut tm = std::mem::MaybeUninit::<libc::tm>::zeroed();
    unsafe {
        let ptr = tm.as_mut_ptr();
        (*ptr).tm_year = year - 1900;
        (*ptr).tm_mon = month - 1;
        (*ptr).tm_mday = day;
        (*ptr).tm_hour = 0;
        (*ptr).tm_min = 0;
        (*ptr).tm_sec = 0;
        (*ptr).tm_isdst = -1;
        let t = libc::mktime(ptr);
        if t == -1 {
            None
        } else {
            Some(t as i64)
        }
    }
}

#[cfg(not(unix))]
fn local_midnight_ts(year: i32, month: i32, day: i32) -> Option<i64> {
    Some(civil_days_from_ymd(year, month, day) * 86_400)
}

/// Days since 1970-01-01 (Howard Hinnant civil algorithm).
pub fn civil_days_from_ymd(year: i32, month: i32, day: i32) -> i64 {
    let y = year as i64 - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = month as i64;
    let d = day as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Converts a `YYYYMMDD` integer to `(year, month, day)`.
pub fn ymd_from_day_int(day: i32) -> (i32, i32, i32) {
    (day / 10_000, (day / 100) % 100, day % 100)
}

/// Converts a `YYYYMMDD` integer to a Monday-first weekday index (`0=Mon ..= 6=Sun`).
pub fn weekday_mon0(day: i32) -> i32 {
    let (y, m, d) = ymd_from_day_int(day);
    let days = civil_days_from_ymd(y, m, d);
    // 1970-01-01 was Thursday (index 3 when Mon=0).
    (days + 3).rem_euclid(7) as i32
}

/// Shifts a `YYYYMMDD` calendar day by `delta_days` using civil calendar arithmetic.
pub fn shift_day_int(day: i32, delta_days: i32) -> i32 {
    let (y, m, d) = ymd_from_day_int(day);
    let target = civil_days_from_ymd(y, m, d) + delta_days as i64;
    let (ny, nm, nd, _, _) = utc_ymdhmin(target * 86_400);
    ny * 10_000 + nm * 100 + nd
}

pub fn format_bucket_label(ts_or_day: i64, granularity: BucketGranularity) -> String {
    match granularity {
        BucketGranularity::Minute => {
            let (_, _, _, h, m) = local_ymdhmin(ts_or_day);
            format!("{h:02}:{m:02}")
        }
        BucketGranularity::Hour => {
            let (_, mo, d, h, _) = local_ymdhmin(ts_or_day);
            format!("{mo:02}/{d:02} {h:02}:00")
        }
        BucketGranularity::Day => {
            let day = ts_or_day;
            let mo = (day / 100) % 100;
            let d = day % 100;
            format!("{mo:02}/{d:02}")
        }
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    const TB: f64 = GB * 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else if b < TB {
        format!("{:.2} GB", b / GB)
    } else {
        format!("{:.2} TB", b / TB)
    }
}

pub fn format_bytes_compact(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes}B")
    } else if b < MB {
        format!("{:.0}K", b / KB)
    } else if b < GB {
        let v = b / MB;
        if v >= 10.0 {
            format!("{v:.0}M")
        } else {
            format!("{v:.1}M")
        }
    } else {
        format!("{:.1}G", b / GB)
    }
}

pub fn format_rate(bytes_per_sec: u64) -> String {
    format!("{}/s", format_bytes_compact(bytes_per_sec))
}

/// Zero-allocation ASCII case-insensitive substring check (safe for arbitrary UTF-8).
/// `needle_lower` must already have ASCII letters lowercased (non-ASCII UTF-8 bytes unchanged).
#[inline]
pub fn contains_ignore_ascii_case(haystack: &str, needle_lower: &str) -> bool {
    let nb = needle_lower.as_bytes();
    if nb.is_empty() {
        return true;
    }
    let hb = haystack.as_bytes();
    if nb.len() > hb.len() {
        return false;
    }
    let first_lo = nb[0];
    let first_hi = first_lo.to_ascii_uppercase();
    let tail = &nb[1..];
    let limit = hb.len() - nb.len();
    let mut i = 0;
    while i <= limit {
        let b = hb[i];
        if (b == first_lo || b == first_hi)
            && hb[i + 1..i + nb.len()]
                .iter()
                .zip(tail)
                .all(|(&h, &n)| h.to_ascii_lowercase() == n)
        {
            return true;
        }
        i += 1;
    }
    false
}

/// Compact uppercase protocol badge label for proxy node cards/lists (zero allocations).
pub fn protocol_badge_text(raw: &str) -> &'static str {
    if raw.eq_ignore_ascii_case("hysteria2") {
        "HY2"
    } else if raw.eq_ignore_ascii_case("hysteria") {
        "HY"
    } else if raw.eq_ignore_ascii_case("shadowsocks") {
        "SS"
    } else if raw.eq_ignore_ascii_case("shadowsocksr") {
        "SSR"
    } else if raw.eq_ignore_ascii_case("wireguard") {
        "WG"
    } else if raw.eq_ignore_ascii_case("vless") {
        "VLESS"
    } else if raw.eq_ignore_ascii_case("vmess") {
        "VMESS"
    } else if raw.eq_ignore_ascii_case("trojan") {
        "TROJAN"
    } else if raw.eq_ignore_ascii_case("tuic") {
        "TUIC"
    } else if raw.eq_ignore_ascii_case("socks5") {
        "SOCKS5"
    } else if raw.eq_ignore_ascii_case("http") {
        "HTTP"
    } else if raw.eq_ignore_ascii_case("urltest") {
        "AUTO"
    } else if raw.eq_ignore_ascii_case("fallback") {
        "FALLBACK"
    } else if raw.eq_ignore_ascii_case("loadbalance") {
        "BALANCE"
    } else if raw.eq_ignore_ascii_case("selector") {
        "SELECT"
    } else if raw.eq_ignore_ascii_case("direct") {
        "DIRECT"
    } else if raw.eq_ignore_ascii_case("reject") {
        "REJECT"
    } else if raw.eq_ignore_ascii_case("pass") {
        "PASS"
    } else if raw.eq_ignore_ascii_case("compatible") {
        "COMPAT"
    } else if raw.eq_ignore_ascii_case("relay") {
        "RELAY"
    } else {
        "NODE"
    }
}

/// Detects common airport informational pseudo-nodes so users can toggle-hide them cleanly.
pub fn is_info_node_name(name: &str) -> bool {
    name.contains("剩余流量")
        || name.contains("套餐到期")
        || name.contains("到期时间")
        || name.contains("最新官网")
        || name.contains("官方网站")
        || name.contains("官网")
        || name.contains("建议下载")
        || name.contains("重置剩余")
        || name.contains("过滤掉")
        || contains_ignore_ascii_case(name, "traffic:")
        || contains_ignore_ascii_case(name, "expire:")
}

/// Returns true if `s` already contains a Unicode flag emoji (regional indicator pair or flag symbol).
pub fn has_flag_emoji(s: &str) -> bool {
    let mut prev_regional = false;
    for c in s.chars() {
        let is_reg = matches!(c, '\u{1f1e6}'..='\u{1f1ff}');
        if is_reg && prev_regional {
            return true;
        }
        if matches!(c, '🏁' | '🚩' | '🎌' | '🏴' | '🏳') {
            return true;
        }
        prev_regional = is_reg;
    }
    false
}

/// Infers a crisp country/region flag emoji from a proxy node name when the name does not
/// already contain a flag emoji (e.g. self-hosted nodes like `OCI-Chuncheon-HY2`,
/// `OCI-Osaka-HY2`, `US01-650ms`, `DMIT-US14-Pocket`, `NL-185`, `WARP`).
/// Computed once on `/proxies` load; zero per-frame cost.
pub fn infer_node_region_flag(name: &str, node_type: &str, is_info_node: bool) -> Option<&'static str> {
    if is_info_node || name.is_empty() || has_flag_emoji(name) {
        return None;
    }
    // Skip policy groups and built-in pseudo-nodes.
    if node_type.eq_ignore_ascii_case("selector")
        || node_type.eq_ignore_ascii_case("urltest")
        || node_type.eq_ignore_ascii_case("fallback")
        || node_type.eq_ignore_ascii_case("loadbalance")
        || node_type.eq_ignore_ascii_case("direct")
        || node_type.eq_ignore_ascii_case("reject")
        || node_type.eq_ignore_ascii_case("pass")
        || node_type.eq_ignore_ascii_case("compatible")
        || node_type.eq_ignore_ascii_case("relay")
    {
        return None;
    }

    // 1. Chinese region / city keywords (unambiguous).
    const ZH_PATTERNS: &[(&str, &str)] = &[
        ("香港", "🇭🇰"),
        ("台湾", "🇹🇼"),
        ("台北", "🇹🇼"),
        ("台中", "🇹🇼"),
        ("高雄", "🇹🇼"),
        ("澳门", "🇲🇴"),
        ("日本", "🇯🇵"),
        ("东京", "🇯🇵"),
        ("大阪", "🇯🇵"),
        ("埼玉", "🇯🇵"),
        ("名古屋", "🇯🇵"),
        ("福冈", "🇯🇵"),
        ("新加坡", "🇸🇬"),
        ("狮城", "🇸🇬"),
        ("韩国", "🇰🇷"),
        ("首尔", "🇰🇷"),
        ("春川", "🇰🇷"),
        ("釜山", "🇰🇷"),
        ("美国", "🇺🇸"),
        ("洛杉矶", "🇺🇸"),
        ("圣何塞", "🇺🇸"),
        ("西雅图", "🇺🇸"),
        ("纽约", "🇺🇸"),
        ("芝加哥", "🇺🇸"),
        ("达拉斯", "🇺🇸"),
        ("硅谷", "🇺🇸"),
        ("凤凰城", "🇺🇸"),
        ("迈阿密", "🇺🇸"),
        ("弗吉尼亚", "🇺🇸"),
        ("俄勒冈", "🇺🇸"),
        ("荷兰", "🇳🇱"),
        ("阿姆斯特丹", "🇳🇱"),
        ("英国", "🇬🇧"),
        ("伦敦", "🇬🇧"),
        ("德国", "🇩🇪"),
        ("法兰克福", "🇩🇪"),
        ("柏林", "🇩🇪"),
        ("法国", "🇫🇷"),
        ("巴黎", "🇫🇷"),
        ("加拿大", "🇨🇦"),
        ("多伦多", "🇨🇦"),
        ("温哥华", "🇨🇦"),
        ("蒙特利尔", "🇨🇦"),
        ("澳大利亚", "🇦🇺"),
        ("澳洲", "🇦🇺"),
        ("悉尼", "🇦🇺"),
        ("墨尔本", "🇦🇺"),
        ("印度尼西亚", "🇮🇩"),
        ("印尼", "🇮🇩"),
        ("雅加达", "🇮🇩"),
        ("印度", "🇮🇳"),
        ("孟买", "🇮🇳"),
        ("俄罗斯", "🇷🇺"),
        ("莫斯科", "🇷🇺"),
        ("土耳其", "🇹🇷"),
        ("伊斯坦布尔", "🇹🇷"),
        ("瑞士", "🇨🇭"),
        ("苏黎世", "🇨🇭"),
        ("瑞典", "🇸🇪"),
        ("芬兰", "🇫🇮"),
        ("挪威", "🇳🇴"),
        ("爱尔兰", "🇮🇪"),
        ("意大利", "🇮🇹"),
        ("米兰", "🇮🇹"),
        ("西班牙", "🇪🇸"),
        ("波兰", "🇵🇱"),
        ("奥地利", "🇦🇹"),
        ("比利时", "🇧🇪"),
        ("马来西亚", "🇲🇾"),
        ("吉隆坡", "🇲🇾"),
        ("泰国", "🇹🇭"),
        ("曼谷", "🇹🇭"),
        ("越南", "🇻🇳"),
        ("菲律宾", "🇵🇭"),
        ("马尼拉", "🇵🇭"),
        ("巴西", "🇧🇷"),
        ("阿根廷", "🇦🇷"),
        ("墨西哥", "🇲🇽"),
        ("阿联酋", "🇦🇪"),
        ("迪拜", "🇦🇪"),
        ("以色列", "🇮🇱"),
        ("南非", "🇿🇦"),
        ("新西兰", "🇳🇿"),
        ("中国", "🇨🇳"),
        ("回国", "🇨🇳"),
    ];
    for &(kw, flag) in ZH_PATTERNS {
        if name.contains(kw) {
            return Some(flag);
        }
    }

    // 2. Specific English city / full country keywords (case-insensitive).
    const EN_PATTERNS: &[(&str, &str)] = &[
        ("hongkong", "🇭🇰"),
        ("hong kong", "🇭🇰"),
        ("taiwan", "🇹🇼"),
        ("taipei", "🇹🇼"),
        ("macau", "🇲🇴"),
        ("macao", "🇲🇴"),
        ("japan", "🇯🇵"),
        ("tokyo", "🇯🇵"),
        ("osaka", "🇯🇵"),
        ("narita", "🇯🇵"),
        ("haneda", "🇯🇵"),
        ("saitama", "🇯🇵"),
        ("singapore", "🇸🇬"),
        ("korea", "🇰🇷"),
        ("seoul", "🇰🇷"),
        ("chuncheon", "🇰🇷"),
        ("busan", "🇰🇷"),
        ("america", "🇺🇸"),
        ("united states", "🇺🇸"),
        ("losangeles", "🇺🇸"),
        ("los angeles", "🇺🇸"),
        ("sanjose", "🇺🇸"),
        ("san jose", "🇺🇸"),
        ("seattle", "🇺🇸"),
        ("dallas", "🇺🇸"),
        ("miami", "🇺🇸"),
        ("newyork", "🇺🇸"),
        ("new york", "🇺🇸"),
        ("chicago", "🇺🇸"),
        ("phoenix", "🇺🇸"),
        ("ashburn", "🇺🇸"),
        ("oregon", "🇺🇸"),
        ("virginia", "🇺🇸"),
        ("california", "🇺🇸"),
        ("silicon", "🇺🇸"),
        ("fremont", "🇺🇸"),
        ("netherlands", "🇳🇱"),
        ("amsterdam", "🇳🇱"),
        ("britain", "🇬🇧"),
        ("london", "🇬🇧"),
        ("germany", "🇩🇪"),
        ("frankfurt", "🇩🇪"),
        ("berlin", "🇩🇪"),
        ("france", "🇫🇷"),
        ("paris", "🇫🇷"),
        ("canada", "🇨🇦"),
        ("toronto", "🇨🇦"),
        ("vancouver", "🇨🇦"),
        ("montreal", "🇨🇦"),
        ("australia", "🇦🇺"),
        ("sydney", "🇦🇺"),
        ("melbourne", "🇦🇺"),
        ("indonesia", "🇮🇩"),
        ("jakarta", "🇮🇩"),
        ("india", "🇮🇳"),
        ("mumbai", "🇮🇳"),
        ("bangalore", "🇮🇳"),
        ("russia", "🇷🇺"),
        ("moscow", "🇷🇺"),
        ("turkey", "🇹🇷"),
        ("istanbul", "🇹🇷"),
        ("switzerland", "🇨🇭"),
        ("zurich", "🇨🇭"),
        ("sweden", "🇸🇪"),
        ("stockholm", "🇸🇪"),
        ("finland", "🇫🇮"),
        ("helsinki", "🇫🇮"),
        ("norway", "🇳🇴"),
        ("oslo", "🇳🇴"),
        ("ireland", "🇮🇪"),
        ("dublin", "🇮🇪"),
        ("italy", "🇮🇹"),
        ("milan", "🇮🇹"),
        ("spain", "🇪🇸"),
        ("madrid", "🇪🇸"),
        ("poland", "🇵🇱"),
        ("warsaw", "🇵🇱"),
        ("austria", "🇦🇹"),
        ("vienna", "🇦🇹"),
        ("belgium", "🇧🇪"),
        ("brussels", "🇧🇪"),
        ("malaysia", "🇲🇾"),
        ("kuala", "🇲🇾"),
        ("thailand", "🇹🇭"),
        ("bangkok", "🇹🇭"),
        ("vietnam", "🇻🇳"),
        ("hanoi", "🇻🇳"),
        ("philippines", "🇵🇭"),
        ("manila", "🇵🇭"),
        ("brazil", "🇧🇷"),
        ("saopaulo", "🇧🇷"),
        ("argentina", "🇦🇷"),
        ("mexico", "🇲🇽"),
        ("dubai", "🇦🇪"),
        ("israel", "🇮🇱"),
        ("newzealand", "🇳🇿"),
        ("auckland", "🇳🇿"),
        ("china", "🇨🇳"),
    ];
    for &(kw, flag) in EN_PATTERNS {
        if contains_ignore_ascii_case(name, kw) {
            return Some(flag);
        }
    }

    // 3. Scan ASCII-letter tokens separated by non-letters (handles `US01`, `DMIT-US14`, `NL-185`,
    //    `NL-DMIT-US`, `HK-01`, `NRT-1`, etc.) left-to-right.
    let bytes = name.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        let token = &name[start..i];
        let preceded_by_digit = start > 0 && bytes[start - 1].is_ascii_digit();
        let followed_by_digit = i < bytes.len() && bytes[i].is_ascii_digit();
        let all_upper = token.bytes().all(|b| b.is_ascii_uppercase());

        if let Some(flag) =
            match_region_token(token, all_upper, preceded_by_digit, followed_by_digit)
        {
            return Some(flag);
        }
    }

    // 4. Special overlay providers (e.g. Cloudflare WARP).
    if contains_ignore_ascii_case(name, "warp") || contains_ignore_ascii_case(name, "cloudflare") {
        return Some("☁️");
    }

    None
}

fn match_region_token(
    token: &str,
    all_upper: bool,
    preceded_by_digit: bool,
    followed_by_digit: bool,
) -> Option<&'static str> {
    if token.len() == 2 {
        // Common English prepositions/words: require uppercase (`US`, `IN`, ...) or digit suffix (`us01`).
        let strict = all_upper || followed_by_digit;
        if token.eq_ignore_ascii_case("hk") {
            return Some("🇭🇰");
        } else if token.eq_ignore_ascii_case("tw") {
            return Some("🇹🇼");
        } else if token.eq_ignore_ascii_case("mo") {
            return Some("🇲🇴");
        } else if token.eq_ignore_ascii_case("jp") {
            return Some("🇯🇵");
        } else if token.eq_ignore_ascii_case("kr") {
            return Some("🇰🇷");
        } else if token.eq_ignore_ascii_case("sg") {
            return Some("🇸🇬");
        } else if token.eq_ignore_ascii_case("nl") {
            return Some("🇳🇱");
        } else if token.eq_ignore_ascii_case("uk")
            || (!preceded_by_digit && token.eq_ignore_ascii_case("gb"))
        {
            return Some("🇬🇧");
        } else if token.eq_ignore_ascii_case("de") {
            return Some("🇩🇪");
        } else if token.eq_ignore_ascii_case("fr") {
            return Some("🇫🇷");
        } else if token.eq_ignore_ascii_case("ca") {
            return Some("🇨🇦");
        } else if token.eq_ignore_ascii_case("au") {
            return Some("🇦🇺");
        } else if token.eq_ignore_ascii_case("ru") {
            return Some("🇷🇺");
        } else if token.eq_ignore_ascii_case("tr") {
            return Some("🇹🇷");
        } else if token.eq_ignore_ascii_case("ch") {
            return Some("🇨🇭");
        } else if token.eq_ignore_ascii_case("se") {
            return Some("🇸🇪");
        } else if token.eq_ignore_ascii_case("fi") {
            return Some("🇫🇮");
        } else if token.eq_ignore_ascii_case("ie") {
            return Some("🇮🇪");
        } else if token.eq_ignore_ascii_case("es") {
            return Some("🇪🇸");
        } else if token.eq_ignore_ascii_case("pl") {
            return Some("🇵🇱");
        } else if strict && token.eq_ignore_ascii_case("my") {
            return Some("🇲🇾");
        } else if strict && !preceded_by_digit && token.eq_ignore_ascii_case("th") {
            return Some("🇹🇭");
        } else if token.eq_ignore_ascii_case("vn") {
            return Some("🇻🇳");
        } else if token.eq_ignore_ascii_case("ph") {
            return Some("🇵🇭");
        } else if token.eq_ignore_ascii_case("br") {
            return Some("🇧🇷");
        } else if token.eq_ignore_ascii_case("mx") {
            return Some("🇲🇽");
        } else if token.eq_ignore_ascii_case("ae") {
            return Some("🇦🇪");
        } else if token.eq_ignore_ascii_case("il") {
            return Some("🇮🇱");
        } else if token.eq_ignore_ascii_case("za") {
            return Some("🇿🇦");
        } else if token.eq_ignore_ascii_case("nz") {
            return Some("🇳🇿");
        } else if token.eq_ignore_ascii_case("cn") {
            return Some("🇨🇳");
        } else if strict && token.eq_ignore_ascii_case("us") {
            return Some("🇺🇸");
        } else if strict && token.eq_ignore_ascii_case("in") {
            return Some("🇮🇳");
        } else if strict && token.eq_ignore_ascii_case("it") {
            return Some("🇮🇹");
        } else if strict && token.eq_ignore_ascii_case("no") {
            return Some("🇳🇴");
        } else if strict && token.eq_ignore_ascii_case("at") {
            return Some("🇦🇹");
        } else if strict && token.eq_ignore_ascii_case("be") {
            return Some("🇧🇪");
        } else if strict && token.eq_ignore_ascii_case("id") {
            return Some("🇮🇩");
        } else if strict && token.eq_ignore_ascii_case("ar") {
            return Some("🇦🇷");
        }
    } else if token.len() == 3 {
        if token.eq_ignore_ascii_case("hkg") {
            return Some("🇭🇰");
        } else if token.eq_ignore_ascii_case("tpe") || token.eq_ignore_ascii_case("twn") {
            return Some("🇹🇼");
        } else if token.eq_ignore_ascii_case("jpn")
            || token.eq_ignore_ascii_case("nrt")
            || token.eq_ignore_ascii_case("kix")
            || token.eq_ignore_ascii_case("hnd")
        {
            return Some("🇯🇵");
        } else if token.eq_ignore_ascii_case("kor") || token.eq_ignore_ascii_case("icn") {
            return Some("🇰🇷");
        } else if token.eq_ignore_ascii_case("sgp") || token.eq_ignore_ascii_case("sin") {
            return Some("🇸🇬");
        } else if token.eq_ignore_ascii_case("usa")
            || token.eq_ignore_ascii_case("sjc")
            || token.eq_ignore_ascii_case("lax")
            || token.eq_ignore_ascii_case("sea")
            || token.eq_ignore_ascii_case("nyc")
            || token.eq_ignore_ascii_case("ord")
            || token.eq_ignore_ascii_case("dfw")
            || token.eq_ignore_ascii_case("iad")
        {
            return Some("🇺🇸");
        } else if token.eq_ignore_ascii_case("nld") || token.eq_ignore_ascii_case("ams") {
            return Some("🇳🇱");
        } else if token.eq_ignore_ascii_case("gbr") || token.eq_ignore_ascii_case("lhr") {
            return Some("🇬🇧");
        } else if token.eq_ignore_ascii_case("deu") || token.eq_ignore_ascii_case("fra") {
            return Some("🇩🇪");
        } else if token.eq_ignore_ascii_case("cdg") {
            return Some("🇫🇷");
        } else if token.eq_ignore_ascii_case("syd") {
            return Some("🇦🇺");
        } else if token.eq_ignore_ascii_case("uae") || token.eq_ignore_ascii_case("dxb") {
            return Some("🇦🇪");
        }
    }
    None
}

pub fn default_data_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join(APP_ID);
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join(APP_ID);
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
            return PathBuf::from(xdg).join(APP_ID);
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join(APP_ID);
        }
    }
    std::env::temp_dir().join(APP_ID)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TimeRange {
    Hour1,
    #[default]
    Today,
    Days7,
    Days30,
}

impl TimeRange {
    pub fn label(self) -> &'static str {
        match self {
            Self::Hour1 => "1h",
            Self::Today => "今日",
            Self::Days7 => "7d",
            Self::Days30 => "30d",
        }
    }

    pub fn granularity(self) -> BucketGranularity {
        match self {
            Self::Hour1 => BucketGranularity::Minute,
            Self::Today | Self::Days7 => BucketGranularity::Hour,
            Self::Days30 => BucketGranularity::Day,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BucketGranularity {
    Minute,
    Hour,
    Day,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RouteFilter {
    #[default]
    All,
    Proxy,
    Direct,
}

impl RouteFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Proxy => "代理",
            Self::Direct => "直连",
        }
    }

    pub fn to_route_type(self) -> Option<i32> {
        match self {
            Self::All => None,
            Self::Direct => Some(0),
            Self::Proxy => Some(1),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyMode {
    #[default]
    Rule,
    Global,
    Direct,
}

impl ProxyMode {
    pub fn as_api_str(self) -> &'static str {
        match self {
            Self::Rule => "rule",
            Self::Global => "global",
            Self::Direct => "direct",
        }
    }

    pub fn parse_api(s: &str) -> Self {
        if s.eq_ignore_ascii_case("global") {
            Self::Global
        } else if s.eq_ignore_ascii_case("direct") {
            Self::Direct
        } else {
            Self::Rule
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Rule => "规则",
            Self::Global => "全局",
            Self::Direct => "直连",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    System,
    #[default]
    Light,
    Dark,
}

impl ThemeMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "跟随系统",
            Self::Light => "浅色",
            Self::Dark => "深色",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccentPreset {
    Indigo,
    Azure,
    Teal,
    Pine,
    Amber,
    #[default]
    Slate,
}

impl AccentPreset {
    pub const ALL: [Self; 6] = [
        Self::Indigo,
        Self::Azure,
        Self::Teal,
        Self::Pine,
        Self::Amber,
        Self::Slate,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Indigo => "靛蓝",
            Self::Azure => "蔚蓝",
            Self::Teal => "青碧",
            Self::Pine => "松石",
            Self::Amber => "琥珀",
            Self::Slate => "石墨",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelStyle {
    #[default]
    Standard,
    LiquidGlass,
}

impl PanelStyle {
    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "标准",
            #[cfg(target_os = "macos")]
            Self::LiquidGlass => "液体玻璃",
            #[cfg(target_os = "windows")]
            Self::LiquidGlass => "云母透明",
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            Self::LiquidGlass => "半透明",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomFontEntry {
    pub file_name: String,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KernelState {
    Disconnected,
    External { label: String, version: String },
    ManagedSidecar { version: String },
    ManagedTunService { version: String },
}

impl KernelState {
    pub fn is_connected(&self) -> bool {
        !matches!(self, Self::Disconnected)
    }

    pub fn is_external(&self) -> bool {
        matches!(self, Self::External { .. })
    }

    pub fn is_tun_service(&self) -> bool {
        matches!(self, Self::ManagedTunService { .. })
    }

    pub fn short_label(&self) -> String {
        match self {
            Self::Disconnected => "未连接".to_string(),
            Self::External { label, .. } => format!("外连 · {label}"),
            Self::ManagedSidecar { version } => format!("内置 · {version}"),
            Self::ManagedTunService { version } => format!("TUN 服务 · {version}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PricingUpdateMode {
    #[default]
    AutoRealtime,
    ManualOnly,
    OfflineTableOnly,
}

impl PricingUpdateMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::AutoRealtime => "实时优先",
            Self::ManualOnly => "仅手动",
            Self::OfflineTableOnly => "仅内置表",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustomDomainAdapter {
    #[default]
    TrafficOnly,
    NewApiLog,
    /// Reserved for future phases; disabled in v1.
    WhitelistTlsInspect,
}

impl CustomDomainAdapter {
    pub fn label(self) -> &'static str {
        match self {
            Self::TrafficOnly => "仅流量",
            Self::NewApiLog => "NewAPI 日志",
            Self::WhitelistTlsInspect => "TLS（预留）",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomAiDomainConfig {
    pub id: String,
    pub domain: String,
    pub label: String,
    pub enabled: bool,
    pub include_in_total: bool,
    pub adapter: CustomDomainAdapter,
    pub base_url: Option<String>,
    pub api_user_id: Option<String>,
    /// Verified units per 1 USD (e.g. `500_000.0` when confirmed via `/api/status`).
    /// When `None`, actual deductions keep raw `quota` without inventing USD values.
    pub quota_per_usd: Option<f64>,
    /// Multiplier applied only to estimated costs (never double-applied to actual deductions).
    pub price_multiplier: f64,
}

impl Default for CustomAiDomainConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            domain: String::new(),
            label: String::new(),
            enabled: true,
            include_in_total: true,
            adapter: CustomDomainAdapter::TrafficOnly,
            base_url: None,
            api_user_id: None,
            quota_per_usd: None,
            price_multiplier: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSettings {
    pub enabled: bool,
    pub scan_interval_secs: u64,
    pub hidden_scan_interval_secs: u64,
    pub pricing_mode: PricingUpdateMode,
    pub pricing_ttl_secs: u64,
    pub custom_pricing_url: Option<String>,
    pub use_cicada_proxy_for_ai: bool,
    pub experimental_reconcile: bool,
    pub reconcile_before_secs: i64,
    pub reconcile_after_secs: i64,
    pub disabled_local_tools: Vec<String>,
    pub custom_domains: Vec<CustomAiDomainConfig>,
    /// Set to `true` after user explicitly clears AI data so background polling
    /// waits for a manual re-import instead of silently re-ingesting history.
    pub paused_after_clear: bool,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            enabled: DEFAULT_AI_ENABLED,
            scan_interval_secs: DEFAULT_AI_SCAN_INTERVAL_SECS,
            hidden_scan_interval_secs: DEFAULT_AI_HIDDEN_SCAN_INTERVAL_SECS,
            pricing_mode: PricingUpdateMode::AutoRealtime,
            pricing_ttl_secs: DEFAULT_AI_PRICING_TTL_SECS,
            custom_pricing_url: None,
            use_cicada_proxy_for_ai: true,
            experimental_reconcile: DEFAULT_AI_EXPERIMENTAL_RECONCILE,
            reconcile_before_secs: DEFAULT_AI_RECONCILE_BEFORE_SECS,
            reconcile_after_secs: DEFAULT_AI_RECONCILE_AFTER_SECS,
            disabled_local_tools: Vec::new(),
            custom_domains: Vec::new(),
            paused_after_clear: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AiTimeRange {
    #[default]
    Today,
    Days7,
    Days30,
    Days90,
}

impl AiTimeRange {
    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "今日",
            Self::Days7 => "7d",
            Self::Days30 => "30d",
            Self::Days90 => "90d",
        }
    }

    pub fn lookback_days(self) -> i64 {
        match self {
            Self::Today => 0,
            Self::Days7 => 6,
            Self::Days30 => 29,
            Self::Days90 => 89,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AiTimestampKind {
    Start,
    End,
    #[default]
    Unknown,
}

impl AiTimestampKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::End => "end",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "start" => Self::Start,
            "end" => Self::End,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AiUsageGranularity {
    Request,
    Aggregate,
    #[default]
    Unknown,
}

impl AiUsageGranularity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Aggregate => "aggregate",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "request" => Self::Request,
            "aggregate" => Self::Aggregate,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct AiTotals {
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub cache_write_1h_tokens: i64,
    pub reasoning_tokens: i64,
    /// `None` if any contributing row had an unknown request count.
    pub request_count: Option<i64>,
    pub row_count: i64,
    /// Subtotal of priced rows; `None` if every row is unpriced.
    pub cost_usd: Option<f64>,
    pub unpriced_count: i64,
    pub raw_quota: Option<i64>,
}

impl AiTotals {
    pub fn total_tokens(&self) -> i64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens)
            .saturating_add(self.reasoning_tokens)
    }

    /// Share of prompt tokens satisfied by cache reads (`cache_read / (input + cache_read + cache_write)`).
    pub fn cache_hit_pct(&self) -> Option<f64> {
        let prompt = self
            .input_tokens
            .max(0)
            .saturating_add(self.cache_read_tokens.max(0))
            .saturating_add(self.cache_write_tokens.max(0));
        if prompt <= 0 {
            return None;
        }
        Some((self.cache_read_tokens.max(0) as f64 * 100.0 / prompt as f64).clamp(0.0, 100.0))
    }
}

#[derive(Debug, Clone, Default)]
pub struct AiGroupRow {
    pub key: String,
    pub label: String,
    pub provider: String,
    pub totals: AiTotals,
}

#[derive(Debug, Clone, Default)]
pub struct AiTimePoint {
    pub key: i64,
    pub is_day: bool,
    pub total_tokens: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
    pub request_count: Option<i64>,
    pub cost_usd: Option<f64>,
    pub unpriced_count: i64,
}

impl AiTimePoint {
    pub fn cache_hit_pct(&self) -> Option<f64> {
        let prompt = self
            .input_tokens
            .max(0)
            .saturating_add(self.cache_read_tokens.max(0))
            .saturating_add(self.cache_write_tokens.max(0));
        if prompt <= 0 {
            return None;
        }
        Some((self.cache_read_tokens.max(0) as f64 * 100.0 / prompt as f64).clamp(0.0, 100.0))
    }
}

#[derive(Debug, Clone, Default)]
pub struct AiSourceStatusRow {
    pub source_id: String,
    pub source_kind: String,
    pub cursor_text: String,
    pub last_sync_ts: i64,
    pub last_ok_ts: i64,
    pub last_error: Option<String>,
    pub event_count: i64,
}

#[derive(Debug, Clone, Default)]
pub struct AiPricingMetaRow {
    pub source_name: String,
    pub tier: String,
    pub model_count: i64,
    pub updated_at: i64,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct AiDomainTrafficSummary {
    pub domain_id: String,
    pub domain_pattern: String,
    pub label: String,
    pub up_bytes: u64,
    pub down_bytes: u64,
    pub conn_count: u64,
    pub apps: Vec<AiDomainAppTraffic>,
}

#[derive(Debug, Clone, Default)]
pub struct AiDomainAppTraffic {
    pub app_id: i64,
    pub display_name: String,
    pub up_bytes: u64,
    pub down_bytes: u64,
    pub conn_count: u64,
}

#[derive(Debug, Clone, Default)]
pub struct AiHeatmapDay {
    pub day: i32,
    pub total_tokens: i64,
    pub request_count: Option<i64>,
    pub cost_usd: Option<f64>,
    pub unpriced_count: i64,
}

#[derive(Debug, Clone, Default)]
pub struct AiLedgerSnapshot {
    pub totals: AiTotals,
    pub undated: AiTotals,
    pub by_source: Vec<AiGroupRow>,
    pub by_model: Vec<AiGroupRow>,
    pub timeline: Vec<AiTimePoint>,
    pub heatmap: Vec<AiHeatmapDay>,
    pub active_days: i64,
    pub streak_days: i64,
}

#[derive(Debug, Clone, Default)]
pub struct AiEventRecord {
    pub event_key: String,
    pub shared_request_key: Option<String>,
    pub token_fields_known: String,
    pub ts: i64,
    pub day: i32,
    pub hour_ts: i64,
    pub duration_ms: Option<i64>,
    pub timestamp_kind: AiTimestampKind,
    pub usage_granularity: AiUsageGranularity,
    pub source_kind: String,
    pub source_id: String,
    pub source_label: String,
    pub provider: String,
    pub model_raw: String,
    pub model_norm: String,
    pub service_tier: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub cache_write_1h_tokens: i64,
    pub reasoning_tokens: i64,
    pub request_count: Option<i64>,
    pub raw_quota: Option<i64>,
    pub cost_usd: Option<f64>,
    pub pricing_version: Option<String>,
    pub pricing_tier: String,
    pub total_input_tokens: i64,
    pub total_output_tokens: i64,
}

impl AiEventRecord {
    pub fn total_tokens(&self) -> i64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens)
            .saturating_add(self.reasoning_tokens)
    }
}

#[derive(Debug, Clone)]
pub struct AiReconcilePair {
    pub local: AiEventRecord,
    pub domain: AiEventRecord,
    pub ts_diff_secs: i64,
    pub reason: String,
    pub alias_matched: bool,
}

#[derive(Debug, Clone, Default)]
pub struct AiReconcileReport {
    pub raw_total_tokens: i64,
    pub net_min_tokens: i64,
    pub net_max_tokens: i64,
    pub confirmed_count: usize,
    pub confirmed_deduct_tokens: i64,
    pub possible_deduct_max_tokens: i64,
    pub possible_pairs: Vec<AiReconcilePair>,
    pub incomplete_scope: bool,
}

pub fn format_tokens(tokens: i64) -> String {
    let abs = tokens.unsigned_abs();
    let sign = if tokens < 0 { "-" } else { "" };
    if abs >= 1_000_000_000 {
        format!("{sign}{:.2}B", abs as f64 / 1_000_000_000.0)
    } else if abs >= 1_000_000 {
        format!("{sign}{:.2}M", abs as f64 / 1_000_000.0)
    } else if abs >= 1_000 {
        format!("{sign}{:.1}K", abs as f64 / 1_000.0)
    } else {
        format!("{tokens}")
    }
}

pub fn format_usd(usd: Option<f64>, unpriced_count: i64) -> String {
    match usd {
        Some(v) if v >= 100.0 => {
            if unpriced_count > 0 {
                format!("${v:.2}+")
            } else {
                format!("${v:.2}")
            }
        }
        Some(v) if v >= 1.0 => {
            if unpriced_count > 0 {
                format!("${v:.3}+")
            } else {
                format!("${v:.3}")
            }
        }
        Some(v) => {
            if unpriced_count > 0 {
                format!("${v:.4}+")
            } else {
                format!("${v:.4}")
            }
        }
        None => "—".to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppRecord {
    pub id: i64,
    pub app_key: String,
    pub display_name: String,
    pub category: String,
    pub icon_hash: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TimelinePoint {
    /// Unix timestamp (seconds) for Minute/Hour buckets, or YYYYMMDD for Day buckets.
    pub key: i64,
    pub up_bytes: u64,
    pub down_bytes: u64,
}

#[derive(Debug, Clone, Default)]
pub struct TimelineData {
    pub granularity: Option<BucketGranularity>,
    pub points: Vec<TimelinePoint>,
    pub total_up: u64,
    pub total_down: u64,
}

#[derive(Debug, Clone, Default)]
pub struct AppRankingRow {
    pub app_id: i64,
    pub app_key: String,
    pub display_name: String,
    pub category: String,
    pub icon_hash: Option<String>,
    pub up_bytes: u64,
    pub down_bytes: u64,
    pub proxy_bytes: u64,
    pub direct_bytes: u64,
    pub conn_count: u64,
}

impl AppRankingRow {
    pub fn total_bytes(&self) -> u64 {
        self.up_bytes.saturating_add(self.down_bytes)
    }

    pub fn proxy_ratio(&self) -> f32 {
        let sum = self.proxy_bytes.saturating_add(self.direct_bytes);
        if sum == 0 {
            0.0
        } else {
            (self.proxy_bytes as f64 / sum as f64) as f32
        }
    }

    pub fn is_unattributed(&self) -> bool {
        self.app_id == UNATTRIBUTED_APP_ID
    }
}

#[derive(Debug, Clone, Default)]
pub struct HostDetailRow {
    pub host: String,
    pub route_type: i32,
    pub proxy_node: String,
    pub rule: String,
    pub sub_process: String,
    pub up_bytes: u64,
    pub down_bytes: u64,
    pub conn_count: u64,
}

impl HostDetailRow {
    pub fn total_bytes(&self) -> u64 {
        self.up_bytes.saturating_add(self.down_bytes)
    }
}

#[derive(Debug, Clone, Default)]
pub struct SubProcessRow {
    pub sub_process: String,
    pub up_bytes: u64,
    pub down_bytes: u64,
    pub conn_count: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouteBreakdownRow {
    pub route_type: i32,
    pub proxy_node: String,
    pub rule: String,
    pub up_bytes: u64,
    pub down_bytes: u64,
    pub conn_count: u64,
}

impl RouteBreakdownRow {
    pub fn total_bytes(&self) -> u64 {
        self.up_bytes.saturating_add(self.down_bytes)
    }
}

#[derive(Debug, Clone, Default)]
pub struct AppDetailData {
    pub app_id: i64,
    pub hosts: Vec<HostDetailRow>,
    pub sub_processes: Vec<SubProcessRow>,
    pub route_breakdown: Vec<RouteBreakdownRow>,
}

#[derive(Debug, Clone, Default)]
pub struct ProxyGroup {
    pub name: String,
    pub group_type: String,
    pub now: String,
    pub all: Vec<Arc<str>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DelayStatus {
    #[default]
    Untested,
    Ok(u32),
    Timeout,
}

impl DelayStatus {
    #[inline]
    pub fn ms(self) -> Option<u32> {
        match self {
            Self::Ok(ms) => Some(ms),
            Self::Untested | Self::Timeout => None,
        }
    }

    #[inline]
    pub fn is_timeout(self) -> bool {
        matches!(self, Self::Timeout)
    }

    /// Sort key placing healthy nodes fastest-first, then untested, then timed-out nodes last.
    #[inline]
    pub fn sort_key(self) -> (u8, u32) {
        match self {
            Self::Ok(ms) => (0, ms),
            Self::Untested => (1, u32::MAX),
            Self::Timeout => (2, u32::MAX),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ProxyNode {
    pub name: Arc<str>,
    pub node_type: String,
    pub protocol_badge: &'static str,
    pub region_flag: Option<&'static str>,
    pub is_info_node: bool,
    pub delay: DelayStatus,
    pub testing: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ProxiesSnapshot {
    pub groups: Vec<ProxyGroup>,
    pub nodes: std::collections::HashMap<Arc<str>, ProxyNode>,
    pub revision: u64,
}

#[derive(Debug, Clone, Default)]
pub struct ActiveConnection {
    pub id: String,
    pub host: String,
    pub destination_ip: String,
    pub destination_port: String,
    pub network: String,
    pub process: String,
    pub process_path: String,
    pub app_display_name: String,
    pub rule: String,
    pub chains: Vec<String>,
    pub is_proxy: bool,
    pub upload: u64,
    pub download: u64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct LiveRates {
    pub up_bps: u64,
    pub down_bps: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileEntry {
    pub id: String,
    pub name: String,
    pub url: Option<String>,
    pub file_name: String,
    pub updated_at: i64,
    pub update_interval_hours: Option<u64>,
    pub upload_used: Option<u64>,
    pub download_used: Option<u64>,
    pub total_quota: Option<u64>,
    pub expire_ts: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClashClientKind {
    ClashVergeRev,
    MihomoParty,
    ClashX,
    Custom,
}

impl ClashClientKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::ClashVergeRev => "Clash Verge Rev",
            Self::MihomoParty => "Mihomo Party",
            Self::ClashX => "ClashX",
            Self::Custom => "自定义目录",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DetectedClashSource {
    pub kind: ClashClientKind,
    pub dir: PathBuf,
    pub profile_count: usize,
    pub has_merged_snapshot: bool,
    pub geo_db_count: usize,
    pub script_count: usize,
}

#[derive(Debug, Clone, Default)]
pub struct VergeImportReport {
    pub imported_profiles: usize,
    pub imported_merge: bool,
    pub imported_snapshot: bool,
    pub copied_geo_dbs: usize,
    pub active_profile_id: Option<String>,
    pub synced_bypass: Option<Vec<String>>,
    pub validated_ok: Option<bool>,
    pub validation_error: Option<String>,
    pub skipped_scripts: Vec<String>,
    pub source_dir: PathBuf,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contains_ignore_ascii_case_handles_utf8_and_ascii() {
        assert!(contains_ignore_ascii_case("🇯🇵 日本 Tokyo-HY2", "tokyo-hy2"));
        assert!(contains_ignore_ascii_case("Expire: 2027-01-12", "expire:"));
        assert!(contains_ignore_ascii_case("剩余流量：47 GB", "剩余流量"));
        assert!(!contains_ignore_ascii_case("HK-01", "hk-012"));
        assert!(contains_ignore_ascii_case("anything", ""));
    }

    #[test]
    fn infers_region_flags_for_self_hosted_nodes_without_duplicating_existing_flags() {
        assert_eq!(infer_node_region_flag("OCI-Chuncheon-HY2", "Hysteria2", false), Some("🇰🇷"));
        assert_eq!(infer_node_region_flag("OCI-Osaka-IPv6-HY2", "Hysteria2", false), Some("🇯🇵"));
        assert_eq!(infer_node_region_flag("OCI-Osaka-HY2", "Hysteria2", false), Some("🇯🇵"));
        assert_eq!(infer_node_region_flag("US01-650ms #temp", "VLESS", false), Some("🇺🇸"));
        assert_eq!(infer_node_region_flag("DMIT-US14-Pocket #dmit", "VLESS", false), Some("🇺🇸"));
        assert_eq!(infer_node_region_flag("NL-185", "Shadowsocks", false), Some("🇳🇱"));
        assert_eq!(infer_node_region_flag("NL-DMIT-US", "Shadowsocks", false), Some("🇳🇱"));
        assert_eq!(infer_node_region_flag("WARP", "WireGuard", false), Some("☁️"));
        // Already has flag emoji -> returns None so it isn't duplicated.
        assert_eq!(infer_node_region_flag("🇭🇰 香港直连01", "Trojan", false), None);
        assert_eq!(infer_node_region_flag("🇯🇵 日本直连Pro 1", "Trojan", false), None);
        // Policy groups / info nodes -> returns None.
        assert_eq!(infer_node_region_flag("自动选择", "URLTest", false), None);
        assert_eq!(infer_node_region_flag("剩余流量：44.28 GB", "VMess", true), None);
        // Avoid false positives on lowercase English words, ordinals, and data sizes.
        assert_eq!(infer_node_region_flag("in-house-node", "VLESS", false), None);
        assert_eq!(infer_node_region_flag("my-vps-01", "VLESS", false), None);
        assert_eq!(infer_node_region_flag("4th-Node", "VLESS", false), None);
        assert_eq!(infer_node_region_flag("100GB-Direct", "VLESS", false), None);
        assert_eq!(infer_node_region_flag("MY-01", "VLESS", false), Some("🇲🇾"));
        assert_eq!(infer_node_region_flag("TH-01", "VLESS", false), Some("🇹🇭"));
        assert_eq!(infer_node_region_flag("GB-01", "VLESS", false), Some("🇬🇧"));
    }
}
