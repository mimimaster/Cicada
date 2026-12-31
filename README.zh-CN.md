<div align="center">

<img src="./assets/app-icon-144.png" alt="Cicada" width="112" height="112" />

# Cicada

**极简、超低内存的原生跨平台 Mihomo 代理客户端与分应用流量账本（macOS / Windows / Linux）**

<p align="center"><a href="https://github.com/mimimaster/Cicada/releases"><img src="https://img.shields.io/github/v/release/mimimaster/Cicada?color=4b5563&label=Release" alt="Release" height="20" /></a> <img src="https://img.shields.io/badge/Platforms-macOS%20%7C%20Windows%20%7C%20Linux-0ea5e9" alt="Platforms" height="20" /> <img src="https://img.shields.io/badge/Stack-Rust%20%7C%20CPUI%20%7C%20Mihomo-f59e0b" alt="Stack" height="20" /> <a href="./LICENSE"><img src="https://img.shields.io/badge/License-GPL--3.0-blue.svg" alt="License" height="20" /></a></p>

<p align="center"><a href="https://github.com/mimimaster/Cicada/releases"><b>下载</b></a> · <a href="#界面预览"><b>预览</b></a> · <a href="#核心特性"><b>特性</b></a> · <a href="#快速使用"><b>使用</b></a> · <a href="#本地构建"><b>构建</b></a></p>

<p align="center"><a href="./README.md">English</a> · <b>简体中文</b></p>

</div>

---

## 界面预览

> 以下界面使用脱敏演示数据截取（macOS 原生渲染）。

![Cicada 流量记录（浅色 · 曲线与域名明细）](./assets/screenshots/traffic-overview.png)

<p align="center"><sub>流量记录 · 24h 曲线趋势、分应用占比与域名 / 规则明细（浅色）</sub></p>

![Cicada 流量记录（深色 · 柱图时段下钻与节点规则）](./assets/screenshots/traffic-routes-dark.png)

<p align="center"><sub>流量记录 · 柱图峰值时段下钻（所选时段）与节点规则分布（深色）</sub></p>

<table>
  <tr>
    <td width="50%" align="center">
      <a href="./assets/screenshots/proxies.png"><img src="./assets/screenshots/proxies.png" alt="Cicada 代理节点与并发测速" /></a><br />
      <sub>代理节点 · 自动识别国旗、协议徽章与延迟/超时状态</sub>
    </td>
    <td width="50%" align="center">
      <a href="./assets/screenshots/connections.png"><img src="./assets/screenshots/connections.png" alt="Cicada 实时连接" /></a><br />
      <sub>实时连接 · 按应用归因、出口节点与命中规则</sub>
    </td>
  </tr>
</table>

---

## 核心特性

- **原生低内存**：基于 **Rust + CPUI** 纯 CPU 渲染，无 Electron / WebView；macOS 开窗实测约 `42 MB`，关窗隐藏 Dock 并保留托盘后台常驻。
- **分应用流量账本**：SQLite WAL 存储 `1m / 1h / 1d` 历史数据，支持曲线 / 柱图切换、时间桶下钻及「域名 / 节点与规则 / 子进程」三视图与一键复制分流规则。
- **节点与状态感知**：自动识别节点地区国旗、并发测速与超时状态标识；5 态托盘图标直观区分未连接 / 待机 / 系统代理 / TUN / 双开。
- **系统代理与 TUN**：原生系统代理切换与提权 TUN 服务（macOS `LaunchDaemon`、Windows `CicadaTunService` + `wintun`、Linux `pkexec + systemd/setcap`）；支持一键导入 Clash Verge 配置。
- **外观定制**：标准与透明材质（macOS 液体玻璃 / Win11 云母）、浅深色主题、6 套强调色、透明度调节与自定义字体。

---

## 快速使用

前往 **[GitHub Releases](https://github.com/mimimaster/Cicada/releases)** 下载对应安装包：

- **macOS (arm64)**：`Cicada-*-arm64.dmg`
- **Windows (x64)**：`Cicada-*-windows-x64.zip`（解压运行 `cicada.exe`）
- **Linux (amd64 / arm64)**：`cicada_*_<arch>.deb` 或 `Cicada-*-linux-<arch>.tar.gz`

| 操作 | macOS | Windows / Linux |
| :--- | :--- | :--- |
| 流量 / 连接 / 代理 / 配置 / 设置 | `⌘1–5` | `Ctrl+1–5` |
| 收起 / 展开侧栏 | `⌘\` | `Ctrl+\` |
| 刷新节点与流量 | `⌘R` | `Ctrl+R` |
| 关闭窗口（保留托盘常驻） | `⌘W` | `Ctrl+W` |

---

## 本地构建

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

## 开源致谢

- **核心依赖**：[CPUI](https://github.com/DEEIX-AI/cpui) · [Mihomo](https://github.com/MetaCubeX/mihomo) · [rusqlite](https://github.com/rusqlite/rusqlite) · [objc2](https://github.com/madsmtm/objc2) · [windows-sys](https://github.com/microsoft/windows-rs) · [ksni](https://github.com/iovxw/ksni)
- **License**：[GPL-3.0-only](./LICENSE)
