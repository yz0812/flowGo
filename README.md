<div align="center">

<a href="https://flowgo.accsunny.com">
  <img src="docs/assets/hero-banner.png" width="100%" alt="flowGo — Windows 极速搜索 × 本地 AI Agent 工作台" />
</a>

<br />

[![Website](https://img.shields.io/badge/官方网站-flowgo.accsunny.com-07C160?style=for-the-badge&logo=googlechrome&logoColor=white)](https://flowgo.accsunny.com)
[![Release](https://img.shields.io/badge/Release-v0.4.1-15803D?style=for-the-badge&logo=github&logoColor=white)](https://github.com/yz0812/flowGo/releases/tag/v0.4.1)
[![Platform](https://img.shields.io/badge/Windows-x64-0078D6?style=for-the-badge&logo=windows&logoColor=white)](packaging/windows/READINESS.md)
[![Rust](https://img.shields.io/badge/Rust-2024%20Edition-DEA584?style=for-the-badge&logo=rust&logoColor=white)](Cargo.toml)
[![UI](https://img.shields.io/badge/UI-CPUI%200.3.0-42B883?style=for-the-badge)](Cargo.toml)
[![MCP](https://img.shields.io/badge/MCP-2025--11--25-6E56CF?style=for-the-badge)](crates/flowgo-mcp/README.md)
[![License: MIT](https://img.shields.io/badge/License-MIT-087A50?style=for-the-badge)](LICENSE)

<p>
  <a href="https://flowgo.accsunny.com">🌐 官方网站</a> ·
  <a href="#-极速搜索能力">⚡ 极速搜索</a> ·
  <a href="#-本地-ai-agent-与-mcp-工作台">🤖 AI Agent / MCP</a> ·
  <a href="#-桌面效率与界面预览">🧩 桌面生态与截图</a> ·
  <a href="#-快速开始">🚀 快速开始</a> ·
  <a href="#-用法速查">⌨️ 用法速查</a> ·
  <a href="#-延伸文档与验证">📚 文档与验证</a>
</p>

</div>

---

**flowGo** 是一款用 Rust 与原生桌面界面库 CPUI 构建的 Windows 效率工具，把 **零依赖毫秒级本地搜索引擎**、**面向 AI Agent 的受控 MCP 工作台** 与 **轻量极速启动器** 合而为一：

| 核心维度 | 解决什么问题 | 实测能力指标 |
|---|---|---|
| **⚡ 极速本地搜索** | 无需安装 Everything，内置 Windows 原生 NTFS 增量索引，普通用户权限下开箱即搜 | 727 万条目下 **33 项查询首次与重复执行均快于 Everything 1.5**（首次中位 **2.67 ms**，重复中位 **0.14 ms**），工作集 **209.2 MiB**（约为 Everything 的 **1/3**） |
| **🤖 本地 AI Agent 工作台** | 让大模型直接调用毫秒级本机索引与文档 OCR，告别低效 `find` / 递归扫盘 | 遵循 **MCP 2025-11-25**，提供 **18 只读 + 7 管理** 共 25 个工具，一键配置 **6 大 AI Agent** 并自动安装 `flowgo` Skill |
| **🚀 轻量原生桌面体验** | 告别高内存 Electron，启动应用、切换窗口、计算换算与插件扩展一站直达 | 托盘常驻峰值仅 **~8 MB**，托盘唤醒 **15.8 ms**，安装包仅 **~10.4 MiB**，支持 WASM + JSON-RPC 2.0 双通道插件 |

> [!NOTE]
> **隐私与安全默认边界**：新安装配置默认索引本机可读固定磁盘，**MCP 服务默认关闭且不启用任何工具**；所有索引、记录与加密授权均仅保存于本机。项目当前处于活跃开发阶段（最新发行版 `v0.4.1`），1.0 放行核查矩阵见 [Windows x64 放行表](packaging/windows/READINESS.md)。

---

## ⚡ 极速搜索能力

<div align="center">
  <img src="docs/assets/search-benchmark.png" width="100%" alt="flowGo 极速搜索能力与 Everything 1.5 同机对比" />
</div>

### 零依赖原生 NTFS 索引架构

flowGo 不依赖 Everything 或 Windows Search，直接在进程内构建并维护本机文件索引：

- **双轨增量追踪**：普通用户权限下通过目录通知与 `FSCTL_READ_UNPRIVILEGED_USN_JOURNAL` 实时同步；可选管理员模式下启用 `$MFT` + 完整 USN 快路径，文件变更约 **0.3 秒内**可见。
- **紧凑列式磁盘引擎（`file-index-v2`）**：采用分块压缩段（`vol-*.seg`）与块级 Trigram 倒排，打开时在内存中建立去重名称表，每个不同的文件名只比较一次，大小/时间等元数据按需读取。
- **全语法即时组合**：支持空格（AND）、`|`（OR）、`<…>`（分组）、`!`（NOT）及精细过滤谓词，兼顾主搜索框秒搜与 `Ctrl+F` 专业文件搜索窗口。

### 常用搜索语法速查

| 场景 | 语法示例 | 说明 |
|---|---|---|
| **盘符与类型** | `f @f ext:rs;toml` · `d @c` · `es @d` | `f` 仅文件、`d` 仅文件夹、`es` 全部；自动为固定盘生成 `@盘符` 别名 |
| **路径与精准定位** | `src\config` · `D:\项目\ ext:docx` · `"D:\项目\会议记录.docx"` | 匹配任意路径片段、限定目录树或精确直达目标文件 |
| **中文拼音检索** | `py:xiangmu` · `pysx:xm` | 支持全拼与拼音首字母定位中文文件名 |
| **通配符与正则** | `*.dll` · `regex:^lib.*\.dll$` · `case:README` · `wfn:Cargo.toml` | 通配符、正则、大小写敏感、整词（`ww:`）与整文件名匹配 |
| **分类 / 大小 / 日期** | `pic:banner` · `doc:2026` · `size:>100mb` · `dm:last7days` | 内置 `pic/audio/video/doc/zip/exe` 分类、体积区间与修改/创建日期（`dm:`/`dc:`） |
| **按需正文扫描** | `@f ext:rs content:"fn main"` | 专业文件窗口内按需扫描已授权文件内容（手动确认后读取） |

### 实测性能亮点（与 Everything 1.5 同机对比）

在 **Windows 11 23H2 · Ryzen 9 9900X · 32 GB DDR5 · NVMe SSD** 同机环境下，针对 **727 万+ 条真实索引** 的 33 项涵盖文件名、单双字母、组合布尔、正则、路径、大小日期与显式排序查询进行对比（Everything `1.5.0.1423b x64` vs flowGo 开发分支最新索引优化）：

- **首次查询 33 / 33 项更快**：每条查询单独启动进程，第一次执行的耗时中位数为 **2.67 ms**，Everything 为 9.58 ms（各项 **1.2× ～ 34×**）。
- **重复查询 33 / 33 项更快**：查过的条件会保留结果，换页、改排序或再次输入时中位数为 **0.14 ms**（各项 **4.5×** 起）。
- **搜索后内存约为 Everything 的 1/3**：flowGo 工作集 **209.2 MiB**（私有提交 `201.7 MiB`），Everything **611.8 MiB**（私有提交 `629.2 MiB`）。
- 同一份索引经 0 / 1,000 / 5,000 条模拟增量修改验证，每组 143 条查询的命中总数、完整性标记与有序首页结果与优化前全部一致。

> [!IMPORTANT]
> `v0.4.0` 安装包已包含本次列式索引优化；两边数据均测于 2026-12-23，完整口径与 33 项明细见下方折叠区。

<details>
<summary>📊 展开完整性能实测明细（Everything 1.5 同机 33 项对照表 + 离线基准 + 托盘/唤醒/MCP 观测 + 复现命令）</summary>

#### 1. 与 Everything 1.5 同机环境与 33 项查询明细

| 项目 | Everything | flowGo |
|---|---|---|
| **版本** | 1.5.0.1423b (x64) | v0.4.0（最新索引优化） |
| **索引条目** | 7,384,580 | 7,269,181（4 个索引范围） |
| **搜索后内存**（工作集 / 私有提交） | 611.8 / 629.2 MiB | **209.2 / 201.7 MiB**（查询测试程序） |
| **硬件与系统** | AMD Ryzen 9 9900X (12C/24T) · 32 GB DDR5-6400 · NVMe SSD 1 TB + 512 GB · Windows 11 Pro 23H2 (`22631.6199`) | 同左 |

「flowGo」一列是重复执行的中位耗时，「flowGo 首次」是每条查询单独启动进程后的第一次耗时，更接近输入新条件时的体验。差距最小的是 `folder:src`，首次只快约 0.2 ms，扣除 Everything 的 IPC 往返后基本持平。速度的代价是内存：上一版索引的测试程序工作集约 110 MiB，现在约 209 MiB。打开索引约需 210 ms，期间堆内存会短暂升到约 340 MiB。

| 类型 | 查询 | Everything (ms) | flowGo (ms) | flowGo 首次 (ms) | flowGo 速度倍数 | 命中数（Everything / flowGo） |
|---|---|---:|---:|---:|---:|---:|
| 文件名 | `kernel32` | 8.12 | **0.16** | 2.46 | 49× | 86 / 84 |
|  | `项目` | 13.38 | **0.19** | 2.46 | 72× | 190 / 178 |
|  | `windows` | 8.46 | **0.12** | 2.54 | 68× | 58,975 / 58,688 |
|  | `config` | 9.91 | **0.13** | 2.50 | 78× | 60,743 / 59,904 |
|  | `index.js` | 8.53 | **0.21** | 2.67 | 40× | 66,646 / 66,281 |
|  | `.rs` | 9.34 | **0.16** | 2.65 | 58× | 77,169 / 77,143 |
|  | `case:README` | 9.58 | **0.18** | 2.59 | 53× | 27,001 / 26,761 |
|  | `zzqqxx` | 8.42 | **0.01** | 2.24 | 1052× | 0 / 0 |
| 一两个字母 | `e` | 15.59 | **0.06** | 3.03 | 278× | 5,200,634 / 5,124,712 |
|  | `a` | 13.06 | **0.05** | 2.99 | 280× | 4,231,936 / 4,167,412 |
|  | `ab` | 10.54 | **0.13** | 2.75 | 80× | 306,040 / 301,571 |
|  | `go` | 9.06 | **0.24** | 3.51 | 37× | 108,302 / 105,516 |
| 组合条件 | `config json` | 10.35 | **0.17** | 2.58 | 59× | 5,740 / 5,619 |
|  | `report\|invoice` | 15.81 | **0.16** | 2.57 | 97× | 6,298 / 6,084 |
|  | `!config rs` | 18.04 | **0.14** | 2.97 | 127× | 300,019 / 296,988 |
|  | `e s t` | 15.03 | **0.06** | 5.89 | 271× | 2,372,832 / 2,344,170 |
| 通配符与正则 | `*.dll` | 7.39 | **0.15** | 2.68 | 48× | 84,504 / 83,682 |
|  | `*.tmp` | 7.07 | **0.10** | 2.44 | 70× | 1,565 / 1,419 |
|  | `regex:\.dll$` | 7.20 | **0.17** | 2.75 | 42× | 84,504 / 82,238 |
|  | `regex:^lib.*\.dll$` | 106.24 | **0.25** | 3.08 | 426× | 1,040 / 968 |
| 类型与路径 | `ext:jpg;png;gif` | 6.46 | **0.18** | 3.03 | 35× | 83,810 / 76,368 |
|  | `path:windows\system32 dll` | 10.88 | **0.12** | 3.74 | 92× | 8,315 / 8,315 |
|  | `folder:src` | 1.11 | **0.24** | 0.94 | 4.5× | 11,861 / 11,790 |
| 大小与日期 | `size:>1gb` | 7.08 | **0.03** | 0.60 | 261× | 484 / 14 |
|  | `size:>1mb` | 7.36 | **0.18** | 0.88 | 40× | 121,261 / 60,724 |
|  | `size:<1kb js` | 8.10 | **0.16** | 3.05 | 50× | 546,167 / 540,842 |
|  | `dm:today` | 7.06 | **0.01** | 0.26 | 699× | 0 / 0 |
|  | `dm:last7days` | 7.88 | **0.12** | 2.30 | 64× | 493,934 / 357,013 |
| 排序 | `windows`，按大小 | 21.84 | **0.10** | 2.89 | 212× | 58,975 / 58,688 |
|  | `windows`，按修改时间 | 22.99 | **3.62** | 6.01 | 6.3× | 58,975 / 58,688 |
|  | `dll`，按路径 | 24.62 | **0.11** | 2.55 | 223× | 101,446 / 100,621 |
|  | `e`，按大小 | 25.89 | **0.04** | 3.08 | 630× | 5,200,634 / 5,124,712 |
|  | `e`，按修改时间 | 27.65 | **0.04** | 3.05 | 755× | 5,200,634 / 5,124,712 |

- 两边均取前 50 条结果和总命中数，显式排序均为降序；各测 3 组、每组 5 次，取各组中位数的中位数；首次耗时每组测 1 次，取中位数，此时索引文件已在系统文件缓存中。
- 两边都是前一日的索引副本，所以 `dm:today` 命中数为 0。
- Everything 耗时含约 0.2 ms IPC 往返；flowGo 由 `memory_probe` 直接调用索引引擎，不含界面绘制与输入等待，内存不含约 540 MB 磁盘索引在 Windows 文件缓存中的占用。
- 两边索引范围与匹配细节存在差异（Everything `size:` 可命中文件夹，flowGo 不收录回收站，且 `regex:` 默认区分大小写），对比耗时请同时关注命中数。

#### 2. 查询与渲染离线基准（v0.3.5 本机 Release 实测）

> 采样口径：`query_probe`（固定种子 `42`，25% 中文数据），每组预热 20 次后采样 200 次，连续 3 轮取最小～最大值。

| 基准项目 | 数据规模 / 负载 | 初始化 / 建库耗时 | 热响应 P50 | 热响应 P95 | 热响应 P99 | 完成时内存（工作集 / 私有提交） |
|---|---|---:|---:|---:|---:|---|
| **应用搜索** (`apps`) | 10,000 条合成应用（含拼音/首字母/别名） | 15 ms | 1.10～1.23 ms | **2.89～3.28 ms** | 3.23～5.25 ms | 23.82 MiB / 17.75 MiB |
| **离屏输入重绘** (`render`) | 10,000 条应用 · 720×618 @ 1.25× | — | 0.72～0.74 ms | **0.81～1.11 ms** | 0.99～1.68 ms | CPU 绘制 **1,310～1,345 fps**（零超帧） |
| **离屏列表滚动** (`render`) | 10,000 条应用 · 720×618 @ 1.25× | — | 0.59～0.60 ms | **0.66～0.69 ms** | 0.74～0.82 ms | CPU 绘制 **1,629～1,655 fps**（零超帧） |
| **百万文件检索** (`files 1M`) | 1,000,000 条路径（20% 重名，有序 Top-8 + 总数） | 594 ms | 10.12～11.27 ms | **40.20～41.85 ms** | 46.06～47.91 ms | 93.02 MiB / 85.68 MiB |

#### 3. 桌面常驻、目录同步与 MCP 专项观测

| 专项场景 | 样本与测试口径 | 实测观测结果 |
|---|---|---|
| **托盘常驻资源** | 关闭索引与可选模块，隐藏常驻 300 秒（31 采样点） | 私有工作集峰值 **7.94～8.32 MB**，CPU 增量可忽略，无子进程 |
| **前台启动器显示** | 8 条内置结果，720×618 逻辑尺寸（96 / 120 DPI） | 私有工作集峰值 **7.88～8.85 MB**，私有提交峰值 9.25～10.69 MB |
| **冷启动与托盘唤醒** | 20 次独立进程冷启动 / 1,000 次托盘回调 | 冷启动可见 P95 **179.74 ms**；托盘唤醒可见 P95 **15.76～16.04 ms** |
| **千万级路径查询** | 10,000,000 条合成路径，单根有序 Top-8 + 总数 | 3 轮热查询 P95 **39.44～41.74 ms**（私有提交约 3.06 GB） |
| **目录变更到可见延迟** | 1,000 文件临时目录，新建/改名/移动/删除（1,200 样本） | 普通模式 P95 **274.20～322.52 ms**；历史模式 P95 **304.90～349.89 ms** |
| **MCP 端到端往返** | 10,005 索引项，本机 `count ext:rs`（含 PowerShell 编解码） | HTTP 回环 P95 **13.13～13.52 ms**；stdio 管道 P95 **37.00～39.47 ms** |
| **构建与安装包体积** | Windows x64 Release 主程序 / NSIS 安装包 / 便携 ZIP | 主程序 **24.58 MiB**；安装包 **~10.40 MiB**；便携 ZIP **~9.00 MiB** |

#### 4. 一键复现基准命令

```powershell
# 应用检索、离屏绘制与百万路径基准
cargo run --locked --release -p flowgo-app --example query_probe -- apps
cargo run --locked --release -p flowgo-app --example query_probe -- render
cargo run --locked --release -p flowgo-app --example query_probe -- files 1000000

# 目录事件同步延迟与历史核验
cargo run --locked --release -p flowgo-files --example events
cargo run --locked --release -p flowgo-files --example events -- history

# 桌面资源、唤醒与 MCP 往返（需在交互式桌面运行，已构建 Release 后执行）
./scripts/test-desktop.ps1 -Release -Measure Display
./scripts/test-desktop.ps1 -Release -Measure Resident
./scripts/test-desktop.ps1 -Release -Measure Wake
./scripts/test-desktop.ps1 -Release -MeasureMcp

# 与 Everything 同机对比（Python 3.11+，先启动 Everything 并等两边索引就绪）
python scripts/compare-everything.py
```

</details>

---

## 🤖 本地 AI Agent 与 MCP 工作台

<div align="center">
  <img src="docs/assets/agent-mcp-hub.png" width="100%" alt="flowGo 本地 AI Agent × MCP 工作台架构与工具矩阵" />
</div>

当你的 AI 编程助手或本地 Agent 需要找文件、查 PDF 合同、分析磁盘占用或管理启动器时，传统方式往往退化成缓慢的 `find` / `Get-ChildItem -Recurse`。**flowGo 内置完整的 MCP 2025-11-25 服务端**（本地 HTTP 回环 `http://127.0.0.1:8286/mcp` + `stdio` 管道 `flowgo.exe --mcp-stdio`），把毫秒级全盘索引能力安全地赋能给 AI Agent。

### 三步一键接入 6 大 AI Agent

1. **启动本机服务**：打开「**设置 → MCP**」，选择 HTTP 回环或 stdio 传输并点击「**启动服务**」。
2. **精细勾选授权**：点击「**编辑权限**」，选用「文件搜索」/「软件管理」预设，或按目录与单个工具精确勾选。
3. **一键写入配置 + Skill**：点击「**安装到 AI Agent**」，自动写入 **Claude Code、Codex、Cursor、Antigravity、Pi、OpenCode** 的 MCP 配置，并同步安装 [`flowgo` Skill](crates/flowgo-mcp/skill/SKILL.md)，引导 Agent 优先使用 flowGo 索引而非低效扫盘。

### AI Agent 能用 flowGo 做什么？

| 真实使用场景 | Agent 自动调用的 MCP 工具 | 相比传统 Shell 扫盘的优势 |
|---|---|---|
| **跨盘找大文件 / 定位文件** | `search_everywhere` · `search_in_folder` · `count` | 毫秒级返回排序分页结果，无需遍历数百万文件 |
| **扫描版 PDF / Office 内容搜索** | `search_documents` | 抽取 PDF 前 512 页文本层并对缺字页自动执行**本机 OCR**，同时支持 `.docx`/`.xlsx`/`.pptx`/`.odt` |
| **多文件正则代码检索** | `grep` · `read_file` | 先用 `filter`（如 `ext:rs;toml dm:last7days`）收敛候选，再安全读取带行号片段 |
| **磁盘重复文件与体积审计** | `find_duplicates` · `get_folder_size` · `get_folder_tree` | 大小 + SHA-256 精确去重，秒级汇总目录占用树 |
| **近期文件变动追踪** | `index_changes` · `search_recent` | 追踪新建/修改/改名/移动历史（严守隐私，绝不泄露已删除路径） |
| **自然语言操控 flowGo 本身** | `update_settings` · `set_app_alias` · `set_favorite` | 一句话切深色主题、改别名、调收藏顺序，先 `dry_run` 预览，敏感项桌面确认 |

### 25 个细粒度 MCP 工具与三层纵深安全

- **18 个只读查询工具**：`search_everywhere`、`search_in_folder`、`count`、`list_folder`、`get_folder_tree`、`get_folder_size`、`search_recent`、`index_changes`、`get_file_info`、`grep`、`search_documents`、`read_file`、`find_duplicates`、`search_apps`、`search_bookmarks`、`list_volumes`、`get_index_status`、`server_diagnostics`。
- **7 个受控管理工具**：`get_settings`、`update_settings`、`list_managed_apps`、`set_app_display`、`set_app_alias`、`list_favorites`、`set_favorite`。
- **三层纵深安全边界**：
  1. **默认关闭 & 只读隔离**：文件工具绝不创建、修改、删除或运行任何文件，不泄露书签 URL 与应用凭据。
  2. **Windows DPAPI 持久化加密**：本机权限策略受当前 Windows 用户 DPAPI 加密保护，移除授权目录时立即取消在途请求。
  3. **`dry_run` 预览 & 30 秒桌面逐次审核**：快捷键、开机自启、隐私模式、窗口范围与全部别名修改必须由用户在桌面弹窗确认，超时自动拒绝。

> 完整协议约定、JSON-RPC 请求模板与错误码排错请参阅 [MCP 接入说明](crates/flowgo-mcp/README.md)。

---

## 🧩 桌面效率与界面预览

<div align="center">
  <img src="docs/assets/feature-bento.png" width="100%" alt="flowGo 全能桌面效率与双通道插件生态" />
</div>

### 真实 Windows 界面截图

<div align="center">
  <img src="docs/screenshots/launcher-home.png" width="760" alt="flowGo 启动器首页（收藏宫格）" />
  <br />
  <sub><b>启动器首页</b> · 收藏宫格、内置系统工具与默认翠绿强调色</sub>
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

## 🚀 快速开始

### 方式一：下载预编译包（推荐）

前往 **[flowGo 官网](https://flowgo.accsunny.com/#download)** 或 **[GitHub Releases](https://github.com/yz0812/flowGo/releases)** 获取 Windows x64 构建产物：

- **当前用户安装包**：`flowGo-0.4.0-windows-x64-setup.exe`（`~13.4 MiB`）
- **便携版压缩包**：`flowGo-0.4.0-windows-x64-portable.zip`（`~10.7 MiB`，解压运行 `flowgo-portable.exe`，数据完全独立隔离、不修改开机启动）
- **单文件程序**：`flowgo-0.4.0-windows-x64.exe`（`~25.8 MiB`，同步提供 `SHA256SUMS.txt` 校验和）

> [!TIP]
> 开源发行版暂未配置商业 Authenticode 签名，首次运行时 Windows SmartScreen 可能提示，可核对 `SHA256SUMS.txt` 或直接从源码构建。

### 方式二：Scoop 安装（v0.4.2 起）

```powershell
scoop install https://raw.githubusercontent.com/yz0812/flowGo/main/bucket/flowgo.json
```

更新前先从托盘彻底退出 flowGo，再运行 `scoop update flowgo`。配置与索引保存在 `%LOCALAPPDATA%\flowGo`，和安装包版共用，更新或卸载都不会删除。

### 方式三：从源码构建运行

**环境要求**：Windows x64、Rust MSVC 工具链（Edition 2024）、Windows SDK。

```powershell
git clone https://github.com/yz0812/flowGo.git
cd flowGo

# 构建 Release 主程序并立即唤起
cargo build --release --locked --bin flowgo
.\target\release\flowgo.exe --show
```

<details>
<summary>构建本地安装包（NSIS）或便携版 ZIP</summary>

```powershell
# 构建并测试当前用户安装包（需要 NSIS）
./scripts/build-installer.ps1
./scripts/test-installer.ps1

# 构建并验证便携版 ZIP
./scripts/build-portable.ps1
./scripts/test-portable.ps1
```

</details>

---

## ⌨️ 用法速查

默认使用 **`Alt + Space`** 唤起主窗口（可在托盘菜单或「设置 → 快捷键」更换）。关闭窗口后实例常驻托盘，需彻底停止索引与本地服务时请选择「彻底退出 flowGo」。

### 快捷键与 CLI 入口

| 入口 / 快捷键 | 用途 |
|---|---|
| `Enter` / `Ctrl+K` / `Ctrl+D` | 启动选中项 / 打开操作菜单（切换窗口、新建窗口、启动配置）/ 切换收藏 |
| `Ctrl+Shift+Enter` | 对支持的普通应用请求管理员权限启动 |
| `Ctrl+,` 或 `flowgo.exe --settings` | 打开设置中心 |
| `Ctrl+F` 或 `flowgo.exe --files [查询]` | 打开专业文件搜索窗口 |
| `flowgo.exe --query "wx"` | 预填搜索框内容并等待确认（不自动执行） |
| `flowgo.exe --background` / `--safe-mode` | 开机静默启动至托盘 / 只读安全模式启动 |

### 搜索前缀与内置插件指令

| 类别 | 触发示例 | 说明 |
|---|---|---|
| **应用 / 系统工具** | `wx` · `jsb` · `chorme` · `调时间` · `set 网络` | 支持名称、全拼、首字母、容错匹配、多目标别名与空格传参 |
| **系统位置 / 控制** | `此电脑` · `回收站` · `静音` · `显示桌面` · `本机IP` | 直达常用系统路径或执行系统动作（敏感操作二次确认） |
| **本机路径直达** | `C:\` · `%appdata%` · `~/Desktop` · `shell:startup` | 仅查当前层，`Tab` 补全，`Ctrl+Enter` 打开所在目录 |
| **多源聚合前缀** | `> git` · `bm 文档` · `clip 密码` · `tab github` · `w 终端` | 按前缀检索 PATH 命令、浏览器书签、剪贴板、标签页与已开窗口 |
| **计算器 & 单位色值** | `1+2*3` · `sqrt(16)+0x10` · `#3857c8` · `12 km to m` | 表达式计算、进制转换、颜色与单位换算，回车复制 |
| **时间与时区** | `now` · `10:00 utc to 上海` · `1700000000` | 本地 / UTC / ISO / Unix 时间戳互转 |
| **编解码 / 哈希 / 网络** | `b64 hello` · `url 文本` · `json {...}` · `sha256 abc` · `ip` · `uuid` | 零外部依赖即时编码、格式化、哈希与网卡/UUID 查询 |
| **网页 / 进程 / 效率** | `g rust` · `gh cpui` · `kill notepad` · `sn 签名` · `ws 早晨` | 自定义搜索引擎、确认结束进程、文本片段粘贴与工作空间一键启动 |

<a id="用一个目录试用文件搜索"></a>

---

## 📚 延伸文档与验证

| 文档 | 内容说明 |
|---|---|
| [🌐 flowGo 官方网站](https://flowgo.accsunny.com) | 在线交互式启动器演示、性能实测对比面板、25 个 MCP 工具浏览器与下载入口（源码位于 [`website/`](website/)） |
| [🤖 MCP 接入说明](crates/flowgo-mcp/README.md) | HTTP / stdio 传输规范、25 个工具参数详解、DPAPI 权限持久化与诊断排错 |
| [🗂️ 原生 NTFS 索引](docs/native-ntfs-index.md) | `$MFT` / USN 增量更新机制、`file-index-v2` 分段磁盘结构与索引探针 |
| [🧩 插件开发说明](docs/plugins.md) | 内置插件完整语法、WASM 组件（WIT 接口）与常驻进程 JSON-RPC 2.0 扩展指南 |
| [📦 安装与便携版说明](packaging/windows/README.md) | NSIS 安装包构建、静默安装参数与 [便携版隔离机制](packaging/windows/PORTABLE.md) |
| [✅ Windows x64 放行表](packaging/windows/READINESS.md) | 1.0 放行核查表、构建体积对照、已知限制与待验项 |
| [📋 复核与验收记录](docs/validation/implementation-14.md) | [14 项实施复核](docs/validation/implementation-14.md) 与 [M4～M5 验收清单](docs/validation/m4-m5/README.md) |

<a id="验证"></a>

### 开发检查与测试

```powershell
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --all-targets
```

<details>
<summary>展开 UI 离屏截图矩阵、桌面端到端自动化回归与体积对比命令</summary>

```powershell
# UI 离屏截图矩阵与本地对照页
cargo run --locked -p flowgo-ui --example screens
cargo run --locked -p flowgo-ui --example screens -- --appearance
cargo run --locked -p flowgo-ui --example screens -- --appearance-details
cargo run --locked -p flowgo-ui --example screens -- --appearance-overlays
cargo run --locked -p flowgo-ui --example screens -- --language
./scripts/test-language-catalog.ps1
python scripts/review-screens.py

# 桌面端到端 UI Automation 回归（PowerShell 7.4+，隔离配置）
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

# 多轮桌面压力测试与体积对照
python scripts/test-desktop-stress.py --rounds 25
python scripts/measure-build-size.py size-z --build --queries 1000000
```

</details>

---

## 📄 开源协议与代码签名政策

### 开源协议（License）

本项目基于 [MIT License](LICENSE) 开源发布。第三方依赖、字体与安装组件声明详见 `packaging/third-party/` 及发行版附带的 `THIRD-PARTY.txt`。

### 代码签名政策（Code Signing Policy）

Free code signing provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

- **团队角色（Roles）**：
  - 提交者与代码审查者（Committers and Reviewers）：[@yz0812](https://github.com/yz0812)
  - 签名审批者（Approvers）：[@yz0812](https://github.com/yz0812)
- **构建来源（Build Provenance）**：所有正式发行版二进制文件与安装包均由本公开仓库通过 GitHub Actions 托管构建环境自动编译生成。
- **隐私政策（Privacy Policy）**：flowGo 是一款纯本地桌面程序，**不收集、不统计、不向任何第三方服务器上传**用户的本机文件索引、剪贴板历史、配置或使用遥测数据；联网行为仅发生在用户主动检查/下载 GitHub Releases 更新或显式配置外部网络服务时。
