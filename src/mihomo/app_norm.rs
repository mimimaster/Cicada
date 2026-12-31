use crate::contracts::{UNATTRIBUTED_APP_KEY, UNATTRIBUTED_DISPLAY_NAME};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedApp {
    pub app_key: String,
    pub display_name: String,
    pub category: String,
    pub sub_process: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteInfo {
    /// 0 = direct, 1 = proxy
    pub route_type: i32,
    pub proxy_node: String,
    pub proxy_group: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BorrowedNormalizedApp<'a> {
    pub app_key: &'a str,
    pub display_name: &'a str,
    pub category: &'static str,
    pub sub_process: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BorrowedRoute<'a> {
    /// 0 = direct, 1 = proxy
    pub route_type: i32,
    pub proxy_node: &'a str,
    pub proxy_group: &'a str,
}

/// Zero-allocation variant of `normalize_app` borrowing directly from `process` / `process_path`.
pub fn normalize_app_borrowed<'a>(
    process: &'a str,
    process_path: &'a str,
) -> BorrowedNormalizedApp<'a> {
    let raw_proc = process.trim();
    let raw_path = process_path.trim();

    if raw_proc.is_empty() && raw_path.is_empty() {
        return BorrowedNormalizedApp {
            app_key: UNATTRIBUTED_APP_KEY,
            display_name: UNATTRIBUTED_DISPLAY_NAME,
            category: "unattributed",
            sub_process: "",
        };
    }

    // Look for outermost `.app` bundle directory on macOS paths.
    if let Some(bundle_path) = extract_macos_app_bundle(raw_path) {
        let name = bundle_path
            .rsplit('/')
            .next()
            .and_then(|s| s.strip_suffix(".app"))
            .unwrap_or(raw_proc);
        let sub = if raw_proc.is_empty() {
            raw_path.rsplit('/').next().unwrap_or(name)
        } else {
            raw_proc
        };
        return BorrowedNormalizedApp {
            app_key: bundle_path,
            display_name: if name.is_empty() { sub } else { name },
            category: "app",
            sub_process: sub,
        };
    }

    let key = if !raw_path.is_empty() {
        raw_path
    } else {
        raw_proc
    };
    let display = if !raw_proc.is_empty() {
        raw_proc
    } else {
        raw_path.rsplit(['/', '\\']).next().unwrap_or(raw_path)
    };

    let category = classify_process_category(raw_path);

    BorrowedNormalizedApp {
        app_key: key,
        display_name: display,
        category,
        sub_process: display,
    }
}

fn classify_process_category(raw_path: &str) -> &'static str {
    if raw_path.starts_with("/System/")
        || raw_path.starts_with("/usr/libexec/")
        || raw_path.starts_with("/usr/sbin/")
        || raw_path.starts_with("/sbin/")
        || raw_path.starts_with("/usr/lib/systemd/")
        || raw_path.starts_with("/lib/systemd/")
        || starts_with_ignore_ascii_case(raw_path, "c:\\windows\\")
    {
        "system"
    } else if raw_path.starts_with("/app/")
        || raw_path.starts_with("/snap/")
        || raw_path.starts_with("/opt/")
        || starts_with_ignore_ascii_case(raw_path, "c:\\program files")
        || crate::contracts::contains_ignore_ascii_case(raw_path, "\\appdata\\local\\programs\\")
    {
        "app"
    } else {
        "cli"
    }
}

fn starts_with_ignore_ascii_case(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len()
        && s.is_char_boundary(prefix.len())
        && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

/// Normalizes Mihomo `metadata.process` + `metadata.processPath`:
/// - On macOS, collapses helper/XPC/renderer binaries inside `.app/` bundles back to the owning `.app`.
/// - Preserves original process name in `sub_process` for L3 drill-down.
pub fn normalize_app(process: &str, process_path: &str) -> NormalizedApp {
    let b = normalize_app_borrowed(process, process_path);
    NormalizedApp {
        app_key: b.app_key.to_string(),
        display_name: b.display_name.to_string(),
        category: b.category.to_string(),
        sub_process: b.sub_process.to_string(),
    }
}

fn extract_macos_app_bundle(path: &str) -> Option<&str> {
    if !path.starts_with('/') {
        return None;
    }
    if let Some(idx) = path.find(".app/") {
        return Some(&path[..idx + 4]);
    }
    if path.ends_with(".app") {
        return Some(path);
    }
    None
}

/// Zero-allocation variant of `classify_route` accepting slices of `String`, `Cow<str>`, or `&str`.
pub fn classify_route_borrowed<'a, S: AsRef<str>>(chains: &'a [S]) -> BorrowedRoute<'a> {
    if chains.is_empty() {
        return BorrowedRoute {
            route_type: 0,
            proxy_node: "",
            proxy_group: "",
        };
    }

    let first = chains.first().map(AsRef::as_ref).unwrap_or("");
    let last = chains.last().map(AsRef::as_ref).unwrap_or("");

    let direct_canonical = if first.eq_ignore_ascii_case("DIRECT") {
        Some("DIRECT")
    } else if first.eq_ignore_ascii_case("REJECT") {
        Some("REJECT")
    } else if first.eq_ignore_ascii_case("PASS") {
        Some("PASS")
    } else {
        None
    };

    if let Some(canon) = direct_canonical {
        return BorrowedRoute {
            route_type: 0,
            proxy_node: "",
            proxy_group: if chains.len() > 1 { last } else { canon },
        };
    }

    BorrowedRoute {
        route_type: 1,
        proxy_node: first,
        proxy_group: last,
    }
}

/// Determines whether a connection traversed a proxy or went direct based on Mihomo `chains`.
/// Mihomo orders `chains` from exit node (index 0) back up to the top-level policy group (last).
pub fn classify_route(chains: &[String]) -> RouteInfo {
    let b = classify_route_borrowed(chains);
    RouteInfo {
        route_type: b.route_type,
        proxy_node: b.proxy_node.to_string(),
        proxy_group: b.proxy_group.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_macos_helper_into_outermost_app_bundle() {
        let helper = "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Versions/130/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)";
        let norm = normalize_app("Google Chrome Helper (Renderer)", helper);
        assert_eq!(norm.app_key, "/Applications/Google Chrome.app");
        assert_eq!(norm.display_name, "Google Chrome");
        assert_eq!(norm.category, "app");
        assert_eq!(norm.sub_process, "Google Chrome Helper (Renderer)");
    }

    #[test]
    fn classifies_cli_and_system_paths() {
        let cli = normalize_app("curl", "/usr/bin/curl");
        assert_eq!(cli.category, "cli");
        assert_eq!(cli.display_name, "curl");

        let sys = normalize_app("mDNSResponder", "/usr/sbin/mDNSResponder");
        assert_eq!(sys.category, "system");

        let win_app = normalize_app(
            "chrome.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        );
        assert_eq!(win_app.category, "app");
        assert_eq!(win_app.display_name, "chrome.exe");

        let win_no_proc = normalize_app("", r"C:\Windows\System32\svchost.exe");
        assert_eq!(win_no_proc.category, "system");
        assert_eq!(win_no_proc.display_name, "svchost.exe");

        let linux_sys = normalize_app("systemd-resolved", "/usr/lib/systemd/systemd-resolved");
        assert_eq!(linux_sys.category, "system");

        let linux_app = normalize_app("firefox", "/snap/firefox/current/usr/lib/firefox/firefox");
        assert_eq!(linux_app.category, "app");
    }

    #[test]
    fn classifies_proxy_vs_direct_chains() {
        let proxy = classify_route(&["JP-Tokyo-01".to_string(), "Proxy".to_string()]);
        assert_eq!(proxy.route_type, 1);
        assert_eq!(proxy.proxy_node, "JP-Tokyo-01");
        assert_eq!(proxy.proxy_group, "Proxy");

        let direct = classify_route(&["DIRECT".to_string()]);
        assert_eq!(direct.route_type, 0);
        assert!(direct.proxy_node.is_empty());
    }
}
