# Cicada · 极简原生代理客户端与流量明细账本 PRD

> **文档状态**：**定版 v1.0**（全部需求与参数已确认，可进入 PoC 与工程实现）  
> **项目名称**：**Cicada**  
> **开源协议**：**GPL-3.0**（随包附带官方 Mihomo 二进制并附 GPL-3.0 声明与源码链接；参考 Clash Verge Rev 架构时规范保留版权归属）  
> **首发平台**：**macOS 优先**（核心与存储层保持跨平台隔离，后续扩展 Windows / Linux）  
> **技术路线**：Rust + CPUI（纯 CPU 软渲染，参考 [Cliply](https://github.com/mimimaster/Cliply)）+ Mihomo 内核 + SQLite（WAL）

---

## 1. 产品定位与核心原则

### 1.1 一句话定位
一款面向开源社区的 **Rust + CPUI 极简原生代理客户端**：彻底去掉 WebView 与 GPU 上下文负担，只保留高频日常代理控制，并将 **「时间段 × APP 上下行流量明细账本」** 原生融为一体。

### 1.2 四条克制原则
1. **极致轻量优先**：后台常驻不承载 WebView、不占 GPU 显存；关闭主窗口后 UI 渲染彻底休眠，仅留极低开销的后台采集与菜单栏托盘。
2. **只做高频 20%**：宁缺毋滥，不做大而全的工具箱；复杂定制能力留给 Mihomo 配置文件本身，不把界面做重。
3. **流量账本是一等公民**：不依赖关闭即归零的瞬时面板，本机全天常驻记录，随时按任意时间段回看“谁在什么时间用了多少上行/下行、走代理还是直连、连了哪些域名”。
4. **无框极简视觉**：遵循无框扁平层级、同色系微色差与留白分区、零多余解释性小字、统一极简线性图标。

---

## 2. 严格的不做清单（Non-Goals）

为防止演化成另一个臃肿客户端，以下能力明确**不做**：

- **不做** WebView / React / CSS 注入 / 复杂多皮肤主题编辑器
- **不做** 内置 JavaScript 运行时 Script 覆写引擎（仅保留轻量的纯 YAML 合并覆写）
- **不做** 可视化规则编排器、自动写回规则器（仅留一键复制规则片段）、代理链图形编辑器、内嵌 Sub-Store、WebDAV 云同步、流媒体解锁/杂项工具箱
- **不做** 多内核抽象大杂烩（专注对接单一 Mihomo 内核，避免无谓复杂层）
- **不做** 独立系统防火墙弹窗拦截，也不做未经过 Mihomo 时的全网卡底层抓包（坚持口径 A：聚焦经过 Mihomo / TUN 的流量）
- **不做** 过度设计的隐私花活（无痕暂停模式、隐私遮罩、排除名单等；纯个人本地展示前台，仅保留标准本机文件权限 `0600` 与基础的“清空统计数据”入口）
- **不做** 重型日志分析平台（仅提供轻量实时日志查看或直接打开本地日志文件）

---

## 3. 完整交付范围（V1.0 一步到位，直接独立替代 Clash Verge）

不拆分阉割版阶段，V1.0 一次性交付完整可用的独立客户端，同时在过渡期无冲突兼容旧客户端：

| 模块 | 核心能力 | 设计边界 |
| :--- | :--- | :--- |
| **A. 内核与提权 TUN** | ① **内置托管模式（默认）**：随包附带官方 Mihomo 二进制，支持普通 Sidecar 与 **macOS 轻量提权 TUN Service**（接管全机含终端/UDP 流量）<br>② **自动外连防冲突**：启动若检测到本机已有活跃 Mihomo 实例（如过渡期未关的 Clash Verge），自动温和切换为外连模式（经 UDS / Named Pipe / HTTP+Secret 接管控制与采集，不抢端口报错）<br>③ **进程归属保障**：运行时默认启用 `find-process-mode: always`（设置中可手动关闭） | 专注单一 Mihomo 内核；macOS 提权 Service 保持极简，仅负责高权限拉起与守护内核 |
| **B. 代理控制与迁移** | ① 模式切换：`Rule` / `Global` / `Direct`<br>② 代理组与节点切换 + 一键测延迟<br>③ 系统代理开关 & TUN 模式一键开关<br>④ 轻量配置管理：URL 导入订阅、手动/定时更新、多配置切换、单份自定义 YAML Merge 文件<br>⑤ **一次性迁移导入**：只读扫描 Clash Verge Rev 配置目录（`profiles.yaml` + `profiles/*.yaml` + Merge YAML）或标准 Clash YAML，一键导入订阅链接、本地配置与代理绕过列表 | 节点列表强制虚拟化；覆写配置直接调用外部编辑器或极简文本视图；仅支持 YAML 覆写，检测到 `.js` Script 覆写时给出提示而不引入 JS 引擎 |
| **C. 流量明细账本** | ① **L1 时间段上下行趋势图**（`1h` / `今日` / `7d` / `30d` 切换 + 全部/代理/直连筛选）<br>② **L2 APP 流量排行**（`.app` 归并 + 原生图标 + 上行/下行/代理占比/连接数 + 短连接兜底行）<br>③ **L3 单 APP 深度明细**（独立时间波形 + 近期按小时、满一天滚存为天的 Top 域名/IP + 出口节点/规则 + 子进程拆解）<br>④ **极简规则复制**：APP/域名行悬浮提供「复制规则片段」线性图标（如 `PROCESS-NAME,xxx,DIRECT` / `DOMAIN-SUFFIX,xxx,DIRECT`），不改写用户 YAML | 本地 SQLite（WAL）持久化，重启内核或关闭窗口不丢数据；设置中仅保留“清空统计数据” |
| **D. 实时连接** | 查看当前活跃连接（进程、目标域名、规则、出口节点、实时上下行），支持关键字筛选与一键断开单条/全部连接 | 虚拟列表渲染，排查卡死或异常连接用 |
| **E. 菜单栏常驻形态** | 与 Clash 体验一致：**纯顶部菜单栏常驻（macOS `LSUIElement = true`，不占 Dock 栏）**；支持托盘实时网速显示开关、快捷切换模式 / 系统代理 / TUN / 唤起窗口 / 退出 | 关闭主窗口即销毁或隐藏渲染视图、释放 framebuffer，后台采集线程零 UI 开销保活 |

---

## 4. 信息架构与极简 UI 设计

### 4.1 顶层导航（极简 3 页 + 2 图标）
拒绝 8~10 个杂乱侧栏菜单，主窗口左侧仅保留极简线性图标导航：

1. **流量（核心主屏）**
   - **顶部**：时间范围分段切换（`1h` / `今日` / `7d` / `30d`）+ 流量口径切换（`全部` / `代理` / `直连`）+ 总上行 / 总下行核心指标。
   - **中部**：时间段上下行变化图表（双色区分上行/下行，支持悬浮查看单个时间桶精确字节与点击/框选联动下方排行）。
   - **下部（双栏无框分栏，同色系微色差区分）**：
     - **左栏（L2 APP 排行）**：原生小图标 + 归并后应用名 + 占比条 + 上行 / 下行 / 代理占比 / 连接数；支持按总量、上行、下行、代理流量排序；底部常驻 `短连接 / 未归因` 兜底行。
     - **右栏（L3 单 APP 明细）**：点选左侧任意 APP 即时切换，展示该 APP 的独立时段微型波形、Top 域名列表（含各自上下行与连接数）、出口代理组/节点与命中规则分布、以及可展开的子进程拆解。
2. **代理**
   - **顶部**：`Rule / Global / Direct` 分段开关 + 系统代理开关 + 测速图标按钮。
   - **主体**：左侧代理组列表，右侧虚拟化节点卡片/行（节点名、协议标签、延迟色标，点击即切换）。
3. **连接**
   - 顶部搜索框 + 全部断开图标按钮；主体为虚拟列表展示活跃连接，每行悬浮显示关闭图标按钮。
4. **左下角低频图标**：`配置`（订阅切换/更新/打开覆写 YAML）与 `设置`（内核连接方式、采集与保留策略、开机自启、托盘网速开关）。

### 4.2 视觉约束
- 禁止嵌套卡片、重阴影和多余分割线；用背景微色差与留白区分区域，仅在输入框聚焦态与表格表头使用极淡细线。
- 通用操作（刷新、测速、删除、断开、关闭）统一用 `cpui-icons` 极简线性图标，不加可见文字标签（仅保留 tooltip）。
- 界面零解释性副标题或引导小字。

---

## 5. 系统架构与核心数据链路

```mermaid
flowchart LR
    subgraph Kernel["Mihomo 内核 (独立进程)"]
        API["External Controller API\n(UDS / Named Pipe / HTTP)"]
        WS_T["WS /traffic\n全局实时速率"]
        WS_C["WS /connections\n活跃连接快照"]
    end

    subgraph Core["Core 守护线程 (纯 Rust 同步轻量线程)"]
        CTRL["控制指令通道\n(ureq / UDS HTTP)"]
        COLLECT["双流差分采集器\n内存聚合 + 归并"]
        ROLLUP["批写与降采样引擎\n单事务 UPSERT"]
        DB[("SQLite WAL\n五表流量账本")]
    end

    subgraph UI["CPUI 表现层 (按需唤醒)"]
        TRAY["系统托盘\n快捷菜单 + 可选网速"]
        WIN["CPUI 主窗口\n关闭即释放渲染缓冲"]
    end

    WS_T --> COLLECT
    WS_C --> COLLECT
    COLLECT --> ROLLUP --> DB
    CTRL <--> API
    TRAY --> CTRL
    WIN --> CTRL
    DB --> WIN
    COLLECT -. "仅窗口可见/托盘开启时推送" .-> TRAY
    COLLECT -. "仅窗口可见时推送" .-> WIN
```

### 5.1 为什么采用“无重型 Async Runtime”轻量线程模型
参考 [Cliply](https://github.com/mimimaster/Cliply/blob/main/Cargo.toml) 的低内存实践（`cpui = "=0.4.3"` + `rusqlite` + `ureq`）：
- **【此为推理结果】** **【论据】** 本工具的并发模型本质是“1 个 UI 事件循环 + 1~2 条固定长连接读流 + 低频用户控制请求 + 单写者 SQLite”，并不存在成百上千的并发服务连接；使用原生 OS 线程 + 阻塞/轻量 WebSocket（如 `tungstenite`）+ `ureq` + 单通道消息队列，可省去完整多线程 async runtime 的调度与二进制体积开销，并将 SQLite 写入天然收拢为单写者无锁竞争。

---

## 6. 流量精准采集算法与防误差机制

### 6.1 双流增量差分 + 短连接兜底算法
已知 Mihomo 的 `/connections` 只返回当前活跃连接快照且关闭即移除（`manager.Leave()`），而 `/traffic` 与 `/connections` 根字段提供全局字节计数（已核实自 Mihomo 文档）：

1. **连接级增量计算**：
   - 采集器在内存中维护 `active_map: HashMap<ConnId, LastConnState>`（记录上次观测到的 `upload`、`download` 以及解析好的 `app_id`、`host`、`route_type`、`proxy_group`、`proxy_node`、`rule`）。
   - 每次收到 `/connections` 快照，对每条连接计算：
     - 新连接：`delta_up = conn.upload`，`delta_down = conn.download`
     - 存续连接：`delta_up = conn.upload.saturating_sub(prev.upload)`，`delta_down = conn.download.saturating_sub(prev.download)`
   - 本次快照中已消失的 `ConnId` 立即从 `active_map` 淘汰，防止内存泄漏。
2. **全局总量对账（短连接兜底）**：
   - 同步计算全局增量 `global_delta_up` / `global_delta_down`（取自快照根部 `uploadTotal` / `downloadTotal` 差值或 `/traffic` 积分）。
   - `unattributed_up = global_delta_up.saturating_sub(sum(conn_delta_up))`（下行同理）。
   - 若差值大于 0，记入内置特殊应用 `app_id = 0`（`短连接 / 未归因`），确保 **所有 APP 流量之和 + 兜底行 = 全局真实总流量**。
3. **内核重启 / 计数归零保护**：
   - 若发现 `current_uploadTotal < last_uploadTotal` 或 WebSocket 断线重连，立即将 `last_total` 重置为当前值并清空 `active_map`，防止负数溢出或脏尖峰污染历史曲线。

### 6.2 APP 归并与图标缓存
- **route_type 判定**：检查 Mihomo `chains` 字段，若最终出口为 `DIRECT`（或 `REJECT` 单独标记），归为 `direct`，否则归为 `proxy` 并记录代理组与落地节点。
- **macOS 归并**：从 `metadata.processPath` 向上查找 `.app/` 目录作为 `app_key`（将各类 `Helper` / XPC 子进程自动合并到主应用）；通过 `NSWorkspace` 异步提取并缩放为固定小尺寸 PNG 缓存至本地目录，UI 渲染不反复读系统图标。
- **CLI / 系统进程**：不属于 `.app` 的路径（如 `curl`、`git`、`node`）按规范化二进制路径独立建档，标记 `category = cli/system`。
- **Windows / Linux 归并**：按规范化可执行文件路径作为 `app_key`，提取进程名与图标。

### 6.3 写放大抑制（保护 SSD 与笔记本续航）
- **严禁逐消息写盘**：采样得到的增量先在内存 `HashMap` 缓冲桶中合并。
- **定时批量落盘**：每隔固定刷盘周期（建议值见第 9 节），在**单个 SQLite 事务**内批量 `INSERT ... ON CONFLICT DO UPDATE` 写入。
- **自动降采样与裁剪**：每小时触发一次轻量清理任务，按保留周期淘汰过期分钟桶，并将超过小时窗口的 L3 域名明细（`app_host_1h`）自动滚存聚合进天级明细表（`app_host_1d`）后再删除已滚存的小时记录，同时定期执行 `PRAGMA incremental_vacuum` 控制文件大小。

---

## 7. SQLite（WAL）核心 Schema

仅保留服务于 L1 / L2 / L3 视图的最简 6 张表（含 L3 小时级→天级自动滚存），启用 `PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;`：

```sql
-- 1. 应用维度表（避免时序表冗余存储长路径）
CREATE TABLE apps (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    app_key      TEXT NOT NULL UNIQUE,   -- 归并后的 .app 路径或可执行路径；"__unattributed__" 固定映射 id=0
    display_name TEXT NOT NULL,          -- 显示名称，如 "Google Chrome"
    category     TEXT NOT NULL,          -- 'app' | 'cli' | 'system' | 'unattributed'
    icon_hash    TEXT,                   -- 本地小图缓存索引
    updated_at   INTEGER NOT NULL
);

-- 2. 分钟级时序表（支撑 L1/L2 近 1h/今日精细波形）
CREATE TABLE traffic_1m (
    bucket_ts   INTEGER NOT NULL,        -- 整分钟 Unix 时间戳（秒）
    app_id      INTEGER NOT NULL,
    route_type  INTEGER NOT NULL,        -- 0=direct, 1=proxy
    up_bytes    INTEGER NOT NULL DEFAULT 0,
    down_bytes  INTEGER NOT NULL DEFAULT 0,
    conn_count  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (bucket_ts, app_id, route_type)
) WITHOUT ROWID;

-- 3. 小时级时序表（支撑日/周趋势与节点维度分析）
CREATE TABLE traffic_1h (
    bucket_ts   INTEGER NOT NULL,        -- 整点 Unix 时间戳（秒）
    app_id      INTEGER NOT NULL,
    route_type  INTEGER NOT NULL,
    proxy_node  TEXT NOT NULL DEFAULT '', -- 落地节点名，直连为空
    up_bytes    INTEGER NOT NULL DEFAULT 0,
    down_bytes  INTEGER NOT NULL DEFAULT 0,
    conn_count  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (bucket_ts, app_id, route_type, proxy_node)
) WITHOUT ROWID;

-- 4. 天级永久归档表（支撑月度/年度报表与套餐周期核算）
CREATE TABLE traffic_1d (
    day         INTEGER NOT NULL,        -- YYYYMMDD（本地时区）
    app_id      INTEGER NOT NULL,
    route_type  INTEGER NOT NULL,
    proxy_group TEXT NOT NULL DEFAULT '', -- 代理组名
    up_bytes    INTEGER NOT NULL DEFAULT 0,
    down_bytes  INTEGER NOT NULL DEFAULT 0,
    conn_count  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (day, app_id, route_type, proxy_group)
) WITHOUT ROWID;

-- 5a. 单 APP 近期小时级明细表（支撑 L3 最近 1h / 今日按小时定位突发域名）
CREATE TABLE app_host_1h (
    bucket_ts    INTEGER NOT NULL,       -- 整点 Unix 时间戳（秒）
    app_id       INTEGER NOT NULL,
    host         TEXT NOT NULL,          -- 域名或目标 IP
    route_type   INTEGER NOT NULL,
    proxy_node   TEXT NOT NULL DEFAULT '',
    rule         TEXT NOT NULL DEFAULT '',
    sub_process  TEXT NOT NULL DEFAULT '', -- 归并前的原始进程名（用于展开子进程）
    up_bytes     INTEGER NOT NULL DEFAULT 0,
    down_bytes   INTEGER NOT NULL DEFAULT 0,
    conn_count   INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (bucket_ts, app_id, host, route_type, proxy_node, sub_process)
) WITHOUT ROWID;

-- 5b. 单 APP 历史天级明细表（由 app_host_1h 满 1 天后自动滚存聚合写入）
CREATE TABLE app_host_1d (
    day          INTEGER NOT NULL,       -- YYYYMMDD（本地时区）
    app_id       INTEGER NOT NULL,
    host         TEXT NOT NULL,
    route_type   INTEGER NOT NULL,
    proxy_node   TEXT NOT NULL DEFAULT '',
    rule         TEXT NOT NULL DEFAULT '',
    sub_process  TEXT NOT NULL DEFAULT '',
    up_bytes     INTEGER NOT NULL DEFAULT 0,
    down_bytes   INTEGER NOT NULL DEFAULT 0,
    conn_count   INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (day, app_id, host, route_type, proxy_node, sub_process)
) WITHOUT ROWID;

-- 关键查询索引
CREATE INDEX idx_traffic_1m_app ON traffic_1m (app_id, bucket_ts);
CREATE INDEX idx_traffic_1h_app ON traffic_1h (app_id, bucket_ts);
CREATE INDEX idx_traffic_1d_app ON traffic_1d (app_id, day);
CREATE INDEX idx_app_host_1h_lookup ON app_host_1h (app_id, bucket_ts);
CREATE INDEX idx_app_host_1d_lookup ON app_host_1d (app_id, day);
```

> [!NOTE]
> `WITHOUT ROWID` 配合紧凑联合主键可明显减小 SQLite B-Tree 体积并提升时间范围扫描与 `UPSERT` 局部性；L3 域名明细采用“近期按小时（`app_host_1h`）+ 满一天后滚存聚合为天（`app_host_1d`）”两级设计，既能精准排查刚发生的某小时异常域名，又避免长期高并发浏览导致数据库膨胀。

---

## 8. 极致性能优化与技术核验项

### 8.1 性能工程硬约束
1. **窗口关闭即零渲染**：隐藏/关闭主窗口后释放软渲染 framebuffer，不再构建 UI 树、不再向 UI 线程推送高频状态。
2. **数据推送背压与节流**：后台采集线程独立按采集频率汇总；UI 可见时仅在数据有变化时触发脏重绘；托盘网速显示为可选项且低频更新。
3. **长列表一律虚拟化**：节点列表、APP 排行、L3 域名明细、实时连接全部走 `cpui` 的虚拟列表（`Ui::list`），保证数百节点、数千连接时零卡顿。
4. **图标与字符串零冗余**：进程路径与节点名在内存层做驻留/ID 映射；APP 图标解码后固定缩放为小尺寸缓存，不反复读取磁盘或系统 API。
5. **极限编译瘦身**：Release 沿用 [Cliply](https://github.com/mimimaster/Cliply/blob/main/Cargo.toml) 的 `codegen-units = 1`、`lto = true`、`strip = "symbols"`。

### 8.2 开工前需优先做的技术 PoC（风险前置）
- **CPUI 图表绘制能力核验** **`【未核实】`**：当前尚未核实 `cpui 0.4.3` / `cpui-render` 提供的自定义矢量折线/面积图绘制原语。开工前需先验证：优先用 `cpui-render` 原生原语画双色柱状图/折线图；若原语仅覆盖基础矩形/圆角，则用极简双色柱状条或小尺寸 CPU 抗锯齿位图画布实现趋势图（需测试 60/120Hz 悬浮交互的 CPU 占用）。
- **UDS / Named Pipe 客户端兼容性**：验证 `ureq` + 自定义 Unix Socket / Named Pipe 传输层与 Mihomo External Controller（包括 Clash Verge Rev 默认无 TCP 端口的 IPC 通道）的连通性。

---

## 9. 已定版决策与锁定默认参数

### 9.1 已定版产品与工程决策
1. **开源协议**：**GPL-3.0**（随包附带官方 Mihomo 二进制，附完整 GPL-3.0 声明与源码链接；参考 Clash Verge Rev 架构时规范保留版权归属）。
2. **首发平台**：**macOS 优先**，一次性完整交付（含提权 TUN），并保持核心与平台适配层隔离以便后续扩展 Windows / Linux。
3. **项目命名**：**Cicada**（简短克制，不含 `mihomo`）。
4. **窗口与托盘形态**：纯顶部菜单栏常驻（`LSUIElement = true`，不占 Dock），交互与 Clash 保持一致；主窗口关闭释放渲染缓冲。
5. **过渡期内核防冲突**：启动检测到本机已有 Mihomo 实例在跑时，自动温和切换为外连模式（直接对接控制与采集，不抢端口）；旧客户端关闭后由 Cicada 独立托管。
6. **流量明细与克制边界**：L3 域名明细近期按小时记录（`app_host_1h`），满 1 天后自动滚存聚合为天（`app_host_1d`）；仅提供极简「复制规则片段」图标，不做自动写规则器和过度隐私花活（仅保本地 `0600` 文件权限与清空统计入口）。

### 9.2 已确认锁定的默认参数

| 参数项 | 锁定默认值 | 说明 |
| :--- | :--- | :--- |
| `/connections` 采样间隔 | `1000 ms`（设置中可调） | 平衡短连接统计精度与 Mihomo 查表开销 |
| 内存缓冲批量刷入 SQLite 周期 | `10 s`（退出时强制 flush） | 降低磁盘写放大与唤醒频率 |
| `traffic_1m`（分钟明细）保留时长 | `72 小时` | 支撑近 3 天每分钟精细波形 |
| `traffic_1h`（小时聚合）保留时长 | `90 天` | 覆盖季度级别小时趋势分析 |
| `traffic_1d`（天级归档）保留时长 | `永久` | 体积可忽略，长期留存 |
| `app_host_1h`（小时域名明细）保留时长 | `24 小时`（满 1 天自动滚存聚合进 `app_host_1d`） | 近期精准排查按小时突发域名 |
| `app_host_1d`（天级域名明细）保留时长 | `30 天`（超出自动清理） | 控制长尾域名表体积 |
| 性能验收目标（参考标杆） | 后台常驻内存 `< 30 MB`、空闲 CPU `< 0.5%`、主窗口打开 `< 50 MB` | 作为压测优化红线，以实测调优为准 |
