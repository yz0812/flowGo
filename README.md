# flowGo

flowGo 是用 Rust 和 CPUI 构建的 Windows 原生启动器。它能搜索和启动应用、按授权目录检索文件，还能为本机客户端提供八个只读 MCP 工具。文件索引和 MCP 服务默认关闭。运行时无需安装 Everything。

## 运行

在 Windows x64 上准备 Rust MSVC 工具链与 Windows SDK。在仓库根目录执行下列命令。

```powershell
cargo build --release --locked --bin flowgo
.\target\release\flowgo.exe --show
```

首次运行可选择应用来源和首页布局。默认以 `Alt+Space` 唤醒，热键冲突时可从托盘进入设置更改。关闭启动器后桌面实例继续运行，从托盘或设置选择「彻底退出 flowGo」可停止索引和本地服务。

| 入口 | 用法 |
|---|---|
| 搜索应用 | 输入应用名称、拼音或别名。回车启动，`Ctrl+K` 打开操作菜单，`Ctrl+D` 切换收藏 |
| 查询 PATH 命令 | 启用该来源后输入 `> demo`，仅筛选已收录的程序，按回车确认启动 |
| 打开设置 | 按 `Ctrl+,` 或执行 `flowgo.exe --settings` |
| 预填查询 | `flowgo.exe --query "wx"` 填入搜索框，等待用户确认 |
| 文件搜索 | 在启动器按 `Ctrl+F` 或执行 `flowgo.exe --files` |
| 后台运行 | `flowgo.exe --background`，首次引导和异常提示仍可能显示 |

## 应用来源与识别

在「设置 → 搜索与启动」查看来源状态、入口数量和最近刷新时间。跳过引导或升级旧配置时保留基础范围。新安装完成引导后，支持独立开关开始菜单与桌面、App Paths 安装记录、系统工具、Program Files、用户安装目录、PATH 命令、任务栏固定项和控制面板。只接受登记名称与文件名一致的本机可执行文件路径，不读取卸载命令。扫描只读取本机信息，每个根目录最多检查 30,000 项，PATH 最多使用 128 个固定盘目录的顶层。

- 在「目录规则」添加本机文件夹。深度 0 表示只查本层，新目录默认 2 层，旧配置沿用 4 层。可选择 `.exe` 或 `.lnk`，包含和排除支持 `*` 和 `?`，多个模式用分号分开。带路径分隔符的模式匹配相对路径，例如 `build\*;temp\*`。保存后生效。
- 「从已授权索引发现便携应用」默认关闭。在智能发现、手动确认或自定义模式下可单独启用。只检查已授权且核验通过的索引快照中每个目录根的前 4,096 个可执行文件候选，不解析索引内的快捷方式。暂停、停用或撤销索引后，相应来源移出启动列表，其他来源保留。
- 同一启动配置可有多个入口，关闭一个来源不影响其他入口。规则不授予文件索引或 MCP 权限。关闭变化跟踪后可手动刷新。
- 从「应用管理 → 来源与版本详情」查看识别依据、版本、参数和全部来源。产品和公司名来自本机文件，数字签名未验证。白名单只影响收录，隐藏和失效状态仍优先，启动前会再次核对目标。

## 用一个目录试用文件搜索

1. 在「设置 → 文件索引」添加本机固定盘中的子目录，指定别名，例如 `demo`。可排除生成目录，确认后启用索引。
2. 等待目录就绪，在启动器输入 `f @demo ext:rs;toml` 查文件。使用 `d @demo` 查文件夹，`es @demo` 显示两类结果。
3. 在专业窗口输入 `@demo ext:rs content:"fn main"`，检查范围后手动开始读取。清除结果可移除本次命中内容。预填正文条件不会自动开始读取。
4. 需要变更记录时单独打开「保留文件变更历史」。同一根内的改名和移动以文件编号和创建时间核对。暂停、退出和监听中断可能造成历史缺口。

当前版本采用普通权限的目录通知与重新枚举。大目录初建和频繁变更时可能较慢。文本读取支持 UTF-8 和带 BOM 的 UTF-16。敏感路径、硬链接和重解析路径受限。

## 授权本机客户端

在「设置 → 只读 MCP 服务」选择 HTTP 回环、stdio 管道或两者，创建客户端，勾选目录、权限与具体工具，生成会话凭据并保管好。手动启动服务，进入「运行配置诊断」选择所需模板。复制模板不会写入客户端配置。

授权仅在当前桌面会话生效。轮换会让旧凭据失效，撤权会取消正在执行的请求。停止服务或彻底退出会清除全部授权。请参阅 [MCP 接入和兼容范围](crates/flowgo-mcp/README.md)。

## 验证

```powershell
cargo fmt --all -- --check
cargo test --locked --workspace --all-targets
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo run --locked -p flowgo-ui --example screens
```

在交互式 Windows 桌面上使用 PowerShell 7.4 及以上版本，构建发布版后可依次运行以下脚本。脚本在 `target` 下创建独立测试配置和样本，借助 UI Automation 操作测试窗口。MCP 场景使用短期回环端口。省略 `-Release` 可测试已构建的调试版。

```powershell
./scripts/test-desktop.ps1 -Release
./scripts/test-desktop.ps1 -Release -Apps
./scripts/test-desktop.ps1 -Release -Portable
./scripts/test-desktop.ps1 -Release -Files
./scripts/test-desktop.ps1 -Release -Mcp
```

使用 `./scripts/test-desktop.ps1 -Release -MeasureMcp` 可在同一授权和索引下测量两种传输的往返耗时。脚本向四条目录项的本地样本发出 `count` 查询，条件为 `ext:rs`。每种传输测三轮，每轮预热 20 次、采样 200 次，校验每次结果，输出 P50、P95、P99。计时包含 PowerShell 客户端的序列化、传输和响应解析。样本只用于观察小目录的端到端耗时。

本项目仍在开发。真实多显示器、输入法组合输入、增强卷索引、大规模性能和各第三方 MCP 客户端的兼容性仍需分别验证。
