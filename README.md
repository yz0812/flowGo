<div align="center">

<img src="crates/flowgo-app/assets/flowgo.png" width="76" alt="flowGo logo" />

# flowGo

**用 Rust 与 CPUI 构建的 Windows 原生启动器、零依赖本地文件索引引擎与本机 MCP 工作台**

[![Version](https://img.shields.io/badge/version-v0.3.10-07C160?style=flat-square)](Cargo.toml)
[![Platform](https://img.shields.io/badge/platform-Windows%20x64-0078D6?style=flat-square)](packaging/windows/READINESS.md)
[![Rust](https://img.shields.io/badge/rust-2024%20edition-DEA584?style=flat-square)](Cargo.toml)
[![UI](https://img.shields.io/badge/UI-CPUI%200.3.0-42B883?style=flat-square)](Cargo.toml)
[![MCP](https://img.shields.io/badge/MCP-2025--11--25-6E56CF?style=flat-square)](crates/flowgo-mcp/README.md)

[界面预览](#-界面预览) · [核心特性](#-核心特性) · [性能数据](#-性能数据) · [快速开始](#-快速开始) · [用法速查](#-用法速查) · [MCP 接入](#-mcp-接入-ai-agent) · [开发与验证](#验证)

</div>

---

**flowGo** 是一款专注于速度、隐私和可扩展性的 Windows 桌面效率工具：

- **无需 Everything**：内置 Windows 原生文件名与 NTFS 卷日志增量索引引擎，按盘符（如 `@f`）即搜即得。
- **开箱即用**：应用检索、拼音/首字母匹配、计算器、时区换算、编解码、工作空间与外部插件（WASM / 常驻进程）一站集成。
- **为本地 AI Agent 而生**：内置遵循 MCP 2025-11-25 规范的本机 HTTP 回环 / stdio 服务，提供 **18 个只读查询工具** 和 **7 个受控管理/设置工具**，支持一键写入 Codex、Claude Code、Cursor、Antigravity、Pi、OpenCode 配置，并同步安装引导 Agent 优先调用索引的 flowgo Skill。

> [!NOTE]
> 新安装配置默认索引本机可读固定磁盘，**MCP 服务默认关闭且不启用任何工具**。项目当前处于活跃开发阶段（`v0.3.10`），尚未签发正式 1.0 放行，发行说明与验证矩阵见 [Windows x64 放行表](packaging/windows/READINESS.md)。

---

## 📸 界面预览

<div align="center">
  <img src="docs/screenshots/launcher-home.png" width="760" alt="flowGo 启动器首页（收藏宫格）" />
  <br />
  <sub><b>启动器首页</b> · 收藏宫格、内置系统工具与默认绿色强调色</sub>
</div>

<br />

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/launcher-search.png" alt="即时搜索与分类筛选" />
      <br />
      <sub><b>即时搜索与分类筛选</b> · 中文 / 拼音 / 首字母匹配与标签过滤</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/launcher-plugin.png" alt="内置效率插件" />
      <br />
      <sub><b>内置插件直出</b> · 表达式计算、时间/时区/时间戳、哈希与本机网络</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/settings-appearance.png" alt="外观与主题色设置" />
      <br />
      <sub><b>外观与主题色</b> · 跟随系统 / 浅色 / 深色、预设配色与自定义 HEX 预览</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/settings-mcp.png" alt="MCP 服务与 AI Agent 一键接入" />
      <br />
      <sub><b>MCP 工作台</b> · HTTP / stdio 双传输、目录级授权与 Agent 一键安装</sub>
    </td>
  </tr>
</table>

---

## ✨ 核心特性

- **⚡ 极速应用启动与智能调度**
  - 支持应用名、全拼、首字母、容错拼写（严格/宽松匹配模式）与近 30 天本地智能排序。
  - **启动配置与窗口选择器**：同一程序支持多套参数、工作目录、环境变量组及 Windows 凭据管理器引用；`Ctrl+K` 可切换、新建或确认关闭已有窗口。
  - **别名生态**：支持空格直接传参（如 `vm --project "Demo"`）、多目标冲突首项优先，以及经明确授权的别名延迟/极速执行。
- **🗂️ 零依赖本地 NTFS 文件索引**
  - 普通用户权限下自动读取已授权固定盘，支持目录通知增量更新、`FSCTL_READ_UNPRIVILEGED_USN_JOURNAL` 非特权日志追踪，以及可选管理员模式下的 `$MFT` + 完整 USN 快路径。
  - 采用分块压缩磁盘段（`file-index-v2/vol-*.seg`）与块级 trigram 倒排，按需读取元数据，大幅降低常驻内存占用。
  - 支持 `f` / `d` / `es`、`@盘符`、路径片段（`src\config`）及专业文件窗口正文搜索。
- **🧩 内置工具链与双通道插件架构**
  - 主搜索框直接完成数学计算、时区/时间戳换算、Base64/URL/JSON 格式化、MD5/SHA 哈希、UUID、本机 IP/MAC、网页快捷搜索、进程结束、文本片段（`sn`）与工作空间（`ws`）。
  - 外部插件支持进程内 **WASM 组件**（微秒级响应、无网络/文件权限隔离）与 **常驻进程**（Node / Python / exe，基于 stdin/stdout JSON-RPC 2.0）。详见 [插件开发说明](docs/plugins.md)。
- **🤖 本机 MCP 服务与细粒度授权**
  - 默认关闭；开启后可按目录和工具粒度授权，支持 DPAPI 加密持久化配置与高危变更桌面逐次确认。
  - 提供 `search_in_folder`、`grep`、`read_file`、`search_documents`（含 PDF 文本层及本地 OCR 补识）、`find_duplicates`、`update_settings` 等 25 个工具。详见 [MCP 接入说明](crates/flowgo-mcp/README.md)。
- **🎨 原生桌面体验与隐私优先**
  - 支持简体中文 / English 实时无缝切换、浅色/深色/跟随系统、自定义主题色及 Windows 高对比度模式适配。
  - 所有索引、剪贴板历史、书签、日志脱敏报告与配置恢复点均仅保存在本机，支持安全模式与隐私模式。

---

## 📊 性能数据

### 1. 查询与渲染离线基准（v0.3.5 本机 Release 实测）

> **测试环境**：Windows 11 专业版 `10.0.22631` (x64) · AMD Ryzen 9 9900X (24 逻辑线程) · 32 GiB RAM · NVMe NTFS · `rustc 1.99.0` · CPUI `0.3.0`。
> **采样口径**：使用 `query_probe`（固定种子 `42`，25% 中文数据），每组预热 20 次后采样 200 次，连续跑 3 轮，区间为 3 轮观测最小～最大值。

| 基准项目 | 数据规模 / 负载 | 初始化 / 建库耗时 | 热响应 P50 | 热响应 P95 | 热响应 P99 | 完成时内存（工作集 / 私有提交） |
|---|---|---:|---:|---:|---:|---|
| **应用搜索** (`apps`) | 10,000 条合成应用（含拼音/首字母/别名） | 15 ms | 1.10～1.23 ms | **2.89～3.28 ms** | 3.23～5.25 ms | 23.82 MiB / 17.75 MiB |
| **离屏输入重绘** (`render`) | 10,000 条应用 · 720×618 @ 1.25× | — | 0.72～0.74 ms | **0.81～1.11 ms** | 0.99～1.68 ms | CPU 绘制 **1,310～1,345 fps**（零超帧） |
| **离屏列表滚动** (`render`) | 10,000 条应用 · 720×618 @ 1.25× | — | 0.59～0.60 ms | **0.66～0.69 ms** | 0.74～0.82 ms | CPU 绘制 **1,629～1,655 fps**（零超帧） |
| **百万文件检索** (`files 1M`) | 1,000,000 条路径（20% 重名，有序 Top-8 + 总数） | 594 ms | 10.12～11.27 ms | **40.20～41.85 ms** | 46.06～47.91 ms | 93.02 MiB / 85.68 MiB |

### 2. 桌面常驻、目录同步与 MCP 专项观测

> 以下数据引自 [Windows x64 放行表](packaging/windows/READINESS.md) 与 [工作区复核记录](docs/validation/implementation-14.md) 的同机环境专项测试，不同负载与隔离配置不可直接相加。

| 专项场景 | 样本与测试口径 | 实测观测结果 |
|---|---|---|
| **托盘常驻资源** | 关闭索引与可选模块，隐藏常驻 300 秒（31 采样点） | 私有工作集峰值 **7.94～8.32 MB**，CPU 增量可忽略，无子进程 |
| **前台启动器显示** | 8 条内置结果，720×618 逻辑尺寸（96 / 120 DPI） | 私有工作集峰值 **7.88～8.85 MB**，私有提交峰值 9.25～10.69 MB |
| **冷启动与托盘唤醒** | 20 次独立进程冷启动 / 1,000 次托盘回调（3 轮×200） | 冷启动可见 P95 **179.74 ms**（输入框可用 212.26 ms）；托盘唤醒可见 P95 **15.76～16.04 ms** |
| **千万级路径查询** | 10,000,000 条合成路径，单根有序 Top-8 + 总数 | 3 轮热查询 P95 **39.44～41.74 ms**（私有提交约 3.06 GB） |
| **目录变更到可见延迟** | 1,000 文件临时目录，新建/改名/移动/删除（1,200 样本） | 普通模式 P95 **274.20～322.52 ms**；历史模式 P95 **304.90～349.89 ms**（峰值 637.43 ms） |
| **MCP 端到端往返** | 10,005 索引项，本机 `count ext:rs`（含 PowerShell 编解码） | HTTP 回环 P95 **13.13～13.52 ms**；stdio 管道 P95 **37.00～39.47 ms** |
| **构建与安装包体积** | Windows x64 Release 主程序 / 本地 NSIS 安装包 / 便携 ZIP | 主程序 **24.58 MiB** (`25,778,688 B`)；安装包 **~10.40 MiB**；便携 ZIP **~9.00 MiB** |

<details>
<summary>复现离线基准与 MCP 性能测试命令</summary>

```powershell
# 应用检索、离屏绘制与百万/千万路径基准
cargo run --locked --release -p flowgo-app --example query_probe -- apps
cargo run --locked --release -p flowgo-app --example query_probe -- render
cargo run --locked --release -p flowgo-app --example query_probe -- files 1000000

# 目录事件同步延迟与历史核验
cargo run --locked --release -p flowgo-files --example events
cargo run --locked --release -p flowgo-files --example events -- history

# 桌面交互资源、唤醒与 MCP 往返（需在交互式桌面运行，已构建 Release 后执行）
./scripts/test-desktop.ps1 -Release -Measure Display
./scripts/test-desktop.ps1 -Release -Measure Resident
./scripts/test-desktop.ps1 -Release -Measure Wake
./scripts/test-desktop.ps1 -Release -MeasureMcp
```

</details>

---

## 🚀 快速开始

### 方式一：下载预编译包
前往本仓库 [GitHub Releases](https://github.com/yz0812/flowGo/releases) 获取当前用户安装包或便携版 ZIP（便携版解压缩后运行 `flowgo-portable.exe`，配置与索引保存在本机独立目录，不修改开机启动）。

### 方式二：从源码构建运行
**环境要求**：Windows x64、Rust MSVC 工具链、Windows SDK。

```powershell
git clone https://github.com/yz0812/flowGo.git
cd flowGo

# 构建 Release 主程序并立即唤起
cargo build --release --locked --bin flowgo
.\target\release\flowgo.exe --show
```

如需构建本地安装包或便携包：

```powershell
# 构建并测试当前用户安装包（需要 NSIS）
./scripts/build-installer.ps1
./scripts/test-installer.ps1

# 构建并验证便携版 ZIP
./scripts/build-portable.ps1
./scripts/test-portable.ps1
```

---

## ⌨️ 用法速查

默认使用 **`Alt + Space`** 唤起主窗口（冲突时可在托盘图标或「设置 → 快捷键」更换）。关闭窗口后实例常驻托盘，需彻底停止索引与本地服务时请选择「彻底退出 flowGo」。

### 常用快捷键与 CLI 入口

| 入口 / 快捷键 | 用途 |
|---|---|
| `Enter` / `Ctrl+K` / `Ctrl+D` | 启动选中项 / 打开操作菜单（选择窗口、新建窗口、启动配置）/ 切换收藏 |
| `Ctrl+Shift+Enter` | 对支持的普通应用请求管理员权限启动 |
| `Ctrl+,` 或 `flowgo.exe --settings` | 打开设置中心 |
| `Ctrl+F` 或 `flowgo.exe --files [查询]` | 打开专业文件搜索窗口 |
| `flowgo.exe --query "wx"` | 预填搜索框内容并等待确认（不自动执行） |
| `flowgo.exe --background` / `--safe-mode` | 开机静默启动至托盘 / 只读安全模式启动 |

### 搜索前缀与路径直达

| 前缀 / 语法 | 说明 | 示例 |
|---|---|---|
| **应用 / 系统工具** | 支持名称、全拼、首字母、容错匹配与别名 | `wx`、`jsb`、`chorme`、`调时间`、`set 网络` |
| **常用系统位置 / 操作** | 直达目录或执行系统控制（敏感操作需二次确认） | `此电脑`、`回收站`、`桌面`、`静音`、`显示桌面`、`本机IP` |
| **本机路径直达** | 仅查当前层，`Tab` 补全，`Ctrl+Enter` 打开所在目录 | `C:\`、`%appdata%`、`~/Desktop`、`shell:startup` |
| **PATH 命令 / 书签 / 剪贴板 / 标签** | 启用对应来源后按前缀检索 | `> git`、`bm 文档`、`clip 密码`、`tab github`、`w 终端` |

<a id="用一个目录试用文件搜索"></a>

### 文件索引搜索语法

开启「文件索引」后，flowGo 自动为可读固定盘分配盘符别名（如 `@c`、`@f`），并支持以下组合语法：

- **按盘符与类型过滤**：`f @f ext:rs;toml`（仅文件）、`d @f`（仅文件夹）、`es @f`（同时列出文件与文件夹）
- **路径片段匹配**：直接输入 `src\config\settings` 匹配任意片段，或以 `\src\config` 从目录边界匹配（支持 `/`）
- 在文件搜索窗口输入 `"D:\项目\会议记录.docx"` 可精确查找文件。输入 `D:\项目\ ext:docx` 可搜索该目录及子目录。
- **专业窗口正文搜索**：按 `Ctrl+F` 或在主搜索框选中条件进入后，使用 `@f ext:rs content:"fn main"` 扫描已授权文件内容（仅在手动确认开始读取后执行）

### 内置插件指令

| 插件 | 触发示例 | 说明 |
|---|---|---|
| **计算器** | `1+2*3`、`sqrt(16)+0x10`、`=42` | 支持隐式乘法、科学计数法、进制与三角函数，回车复制 |
| **时间与时区** | `now`、`10:00 utc to 上海`、`1700000000` | 本地/UTC/ISO/时间戳互转 |
| **编解码与哈希** | `b64 hello`、`url 文本`、`json {...}`、`md5 abc`、`sha256 abc` | 即时编解码、单位/色值换算（`#3857c8`、`12 km to m`）与哈希 |
| **网络与标识** | `ip`、`mac`、`uuid` | 列出网卡 IPv4/IPv6、MAC 地址或生成 UUID v4 |
| **网页搜索 / 进程 / 效率** | `g rust`、`gh cpui`、`kill notepad`、`sn 签名`、`ws 早晨` | 自定义搜索引擎、确认结束进程、文本片段粘贴与工作空间启动 |

---

## 🤖 MCP 接入 AI Agent

flowGo 实现了 [MCP 2025-11-25](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) 的本机回环 HTTP（默认 `http://127.0.0.1:8286/mcp`）与 `stdio` 管道（`flowgo.exe --mcp-stdio`），新配置默认关闭所有权限：

1. 打开「**设置 → MCP**」，选择传输协议并点击「**启动服务**」。
2. 点击「**编辑权限**」，选择预设（「文件搜索」或「软件管理」）或按目录与工具细粒度勾选。
3. 点击「**安装到 AI Agent**」，支持一键写入 **Codex、Claude Code、Cursor、Antigravity、Pi、OpenCode** 配置；或通过「运行配置诊断」复制模板。

- **18 个只读查询工具**：涵盖目录检索（`search_in_folder`、`list_folder`、`count`、`search_everywhere`、`index_changes`）、文件内容与文档检索（`read_file`、`grep`、`search_documents`、`find_duplicates`）以及目录树/体积/卷状态查询。
- **7 个管理与设置工具**：`get_settings`、`update_settings`、`list_managed_apps`、`set_app_display`、`set_app_alias`、`list_favorites`、`set_favorite`（支持 `dry_run` 差异预览，敏感修改需桌面逐次确认）。

完整协议约定、工具参数与安全边界请阅读 [MCP 接入说明](crates/flowgo-mcp/README.md)。

---

## 📚 延伸文档

| 文档 | 内容说明 |
|---|---|
| [插件开发说明](docs/plugins.md) | 内置插件完整语法、WASM 组件（WIT 接口）与常驻进程 JSON-RPC 2.0 扩展指南 |
| [MCP 接入说明](crates/flowgo-mcp/README.md) | HTTP / stdio 传输规范、25 个工具详解、DPAPI 权限持久化与诊断排错 |
| [原生 NTFS 索引](docs/native-ntfs-index.md) | MFT / USN 增量更新机制、`file-index-v2` 分段磁盘结构与索引探针 |
| [安装与构建说明](packaging/windows/README.md) | NSIS 安装包构建条件、静默安装参数、升级与版本迁移机制 |
| [便携版说明](packaging/windows/PORTABLE.md) | 便携版目录结构、数据隔离与本机/便携显示配置同步 |
| [Windows x64 放行表](packaging/windows/READINESS.md) | 1.0 放行核查表、构建体积对照、已知限制与待验项 |
| [工作区复核记录](docs/validation/implementation-14.md) | 14 项实施证据、多卷断点恢复、高对比度/UI 几何对照与复测记录 |
| [M4～M5 验收清单](docs/validation/m4-m5/README.md) | 浏览器标签页扩展配对、人工验收步骤与测试样例 |

---

## 验证

在仓库根目录执行核心代码检查与单元测试：

```powershell
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --all-targets
```

<details>
<summary>展开 UI 离屏截图矩阵、桌面自动化回归与体积对比命令</summary>

### UI 离屏截图矩阵与复核页

```powershell
cargo run --locked -p flowgo-ui --example screens
cargo run --locked -p flowgo-ui --example screens -- --appearance
cargo run --locked -p flowgo-ui --example screens -- --appearance-details
cargo run --locked -p flowgo-ui --example screens -- --appearance-overlays
cargo run --locked -p flowgo-ui --example screens -- --language
./scripts/test-language-catalog.ps1
python scripts/review-screens.py   # 在 target/screen-review 生成本地对照页 index.html
```

### 桌面端到端 UI Automation 回归（PowerShell 7.4+，隔离配置）

```powershell
cargo build --release --locked --bin flowgo

./scripts/test-desktop.ps1 -Release
./scripts/test-desktop.ps1 -Release -Appearance
./scripts/test-desktop.ps1 -Release -Language
./scripts/test-desktop.ps1 -Release -Maintenance
./scripts/test-desktop.ps1 -Release -Apps
./scripts/test-desktop.ps1 -Release -Files
./scripts/test-desktop.ps1 -Release -Mcp
./scripts/test-desktop.ps1 -Release -Portable
./scripts/test-desktop.ps1 -Release -LaunchProfiles
./scripts/test-desktop.ps1 -Release -QuickAlias
./scripts/test-desktop.ps1 -Release -WindowPicker

# 多轮桌面压力测试与体积/优化对照
python scripts/test-desktop-stress.py --rounds 25
python scripts/measure-build-size.py size-z --build --queries 1000000
```

</details>
