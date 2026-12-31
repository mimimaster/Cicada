<div align="center">

<img src="./assets/app-icon-144.png" alt="Cicada" width="112" height="112" />

# Cicada

**Minimalist, ultra-low-memory native cross-platform Mihomo proxy client & per-app traffic ledger (macOS / Windows / Linux)**

<p align="center"><a href="https://github.com/mimimaster/Cicada/releases"><img src="https://img.shields.io/github/v/release/mimimaster/Cicada?color=4b5563&label=Release" alt="Release" height="20" /></a> <img src="https://img.shields.io/badge/Platforms-macOS%20%7C%20Windows%20%7C%20Linux-0ea5e9" alt="Platforms" height="20" /> <img src="https://img.shields.io/badge/Stack-Rust%20%7C%20CPUI%20%7C%20Mihomo-f59e0b" alt="Stack" height="20" /> <a href="./LICENSE"><img src="https://img.shields.io/badge/License-GPL--3.0-blue.svg" alt="License" height="20" /></a></p>

<p align="center"><a href="https://github.com/mimimaster/Cicada/releases"><b>Download</b></a> · <a href="#screenshots"><b>Screenshots</b></a> · <a href="#key-features"><b>Features</b></a> · <a href="#getting-started"><b>Usage</b></a> · <a href="#build-from-source"><b>Build</b></a></p>

<p align="center"><b>English</b> · <a href="./README.zh-CN.md">简体中文</a></p>

</div>

---

## Screenshots

> Captured on macOS using native rendering with anonymized demo data (UI shown in Chinese).

![Cicada Traffic Ledger (Light · Area Chart & Domain Breakdown)](./assets/screenshots/traffic-overview.png)

<p align="center"><sub>Traffic Ledger · 24h area trend, per-app breakdown, and domain / rule details (Light)</sub></p>

![Cicada Traffic Ledger (Dark · Bar Chart Drill-Down & Node/Rule Breakdown)](./assets/screenshots/traffic-routes-dark.png)

<p align="center"><sub>Traffic Ledger · Peak-bucket bar chart drill-down and node / rule breakdown (Dark)</sub></p>

<table>
  <tr>
    <td width="50%" align="center">
      <a href="./assets/screenshots/proxies.png"><img src="./assets/screenshots/proxies.png" alt="Cicada Proxies & Concurrent Latency Testing" /></a><br />
      <sub>Proxies · Auto-detected region flags, protocol badges, and latency / timeout status</sub>
    </td>
    <td width="50%" align="center">
      <a href="./assets/screenshots/connections.png"><img src="./assets/screenshots/connections.png" alt="Cicada Live Connections" /></a><br />
      <sub>Connections · Per-app attribution, exit node, and matched rules</sub>
    </td>
  </tr>
</table>

---

## Key Features

- **Native & Low Memory**: Pure CPU rendering with **Rust + CPUI**—no Electron or WebView. Measured at ~`42 MB` on macOS with an open window; closing the window hides the Dock icon while staying resident in the tray.
- **Per-App Traffic Ledger**: Stores `1m / 1h / 1d` history in SQLite WAL, with area/bar chart switching, time-bucket drill-down, three detail views (Domains / Nodes & Rules / Sub-processes), and one-click rule copying.
- **Node & Status Awareness**: Automatic region flag detection, concurrent latency testing, and timeout badges; 5-state tray icon clearly distinguishes Disconnected / Idle / System Proxy / TUN / Both Active.
- **System Proxy & TUN**: Native system proxy toggling and privileged TUN services (macOS `LaunchDaemon`, Windows `CicadaTunService` + `wintun`, Linux `pkexec + systemd/setcap`); one-click import from Clash Verge configs.
- **Appearance Customization**: Standard and translucent materials (macOS Liquid Glass / Windows 11 Mica), light/dark themes, 6 accent presets, opacity control, and custom fonts.

---

## Getting Started

Download the latest release package from **[GitHub Releases](https://github.com/mimimaster/Cicada/releases)**:

- **macOS (arm64)**: `Cicada-*-arm64.dmg`
- **Windows (x64)**: `Cicada-*-windows-x64.zip` (extract and run `cicada.exe`)
- **Linux (amd64 / arm64)**: `cicada_*_<arch>.deb` or `Cicada-*-linux-<arch>.tar.gz`

| Action | macOS | Windows / Linux |
| :--- | :--- | :--- |
| Traffic / Connections / Proxies / Profiles / Settings | `⌘1–5` | `Ctrl+1–5` |
| Toggle sidebar | `⌘\` | `Ctrl+\` |
| Refresh proxies & traffic | `⌘R` | `Ctrl+R` |
| Close window (keep running in tray) | `⌘W` | `Ctrl+W` |

---

## Build from Source

```bash
# macOS (arm64)
cargo test --all-targets && ./scripts/bundle-macos.sh

# Windows (x64, PowerShell)
cargo test --all-targets; .\scripts\bundle-windows.ps1

# Linux (arm64 / amd64)
cargo test --all-targets && ./scripts/bundle-linux.sh arm64
./scripts/bundle-linux.sh amd64
```

---

## Credits

- **Core Dependencies**: [CPUI](https://github.com/DEEIX-AI/cpui) · [Mihomo](https://github.com/MetaCubeX/mihomo) · [rusqlite](https://github.com/rusqlite/rusqlite) · [objc2](https://github.com/madsmtm/objc2) · [windows-sys](https://github.com/microsoft/windows-rs) · [ksni](https://github.com/iovxw/ksni)
- **License**: [GPL-3.0-only](./LICENSE)
