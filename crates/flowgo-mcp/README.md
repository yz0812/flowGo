# flowGo MCP

桌面实例持有服务、授权和索引快照。服务默认关闭。接口参照 [everything-mcp v1.6.0](https://github.com/Jotaro2025/everything-mcp/tree/11243b97bed22be35920d927f1d4f9cf6b7ebff0/src/mcp) 的 protocol.rs、tools.rs 与 validate.rs 静态核对。运行期间使用 flowGo 自有索引。

## 如何连接

1. 新配置默认不启动服务。打开「设置 → MCP」，选择 HTTP 回环、stdio 管道或两者，按需设置端口。点击「启动服务」，再点击「创建授权」。
2. 输入唯一的客户端名称。新建授权默认选中「自定义」，勾选当前所有已索引目录、18 个查询工具和 7 个管理工具，包括正文读取、全局名称搜索和设置写入。生成凭据前请核对授权范围。「全选」和「取消全选」只影响当前权限允许的查询工具。选择「文件搜索」可关闭管理权限，选择「软件管理」可仅授权管理工具，无需指定目录。
   在服务管理或安装页点击「详情」，可在同一弹框中修改客户端名称、目录和工具权限。「保存授权」会取消该客户端执行中的请求并立即应用新权限，原凭据保持有效。取消或关闭弹框会丢弃修改。
3. 启动服务后，打开「安装到 AI Agent」，选择授权，核对目录和工具，点击目标客户端的「安装」。若已有不同的 flowGo 配置，需确认替换。重新加载客户端即可连接。同一凭证可安装到多个可信客户端，共享权限和调用统计。可单独为某个客户端更换授权，取消替换或写入失败不会改变原安装记录。轮换或撤销共享凭证会影响所有使用它的客户端。
4. 自动安装将当前凭据明文写入客户端配置。HTTP 使用 Authorization 请求头，stdio 使用子进程环境变量。请勿共享配置文件。手动配置时可在「运行配置诊断」复制模板，根据提示设置环境变量或替换占位符。
5. 收到逐次审核请求时核对客户端、查询范围或设置差异，再选择允许本次或拒绝。超时自动拒绝。

自动安装支持 Codex、Claude Code、Cursor、Antigravity、Pi 和 OpenCode 的 HTTP 与 stdio 配置。Antigravity 默认使用 `~/.gemini/config/mcp_config.json`，仅存在旧配置时沿用 `~/.gemini/antigravity/mcp_config.json`。Pi 使用 `~/.pi/agent/mcp.json`。OpenCode 使用 `~/.config/opencode/opencode.json` 的 `mcp.servers`，也会识别已有的 `opencode.jsonc`。自动合并仅支持标准 JSON，带注释或尾逗号的文件请使用模板手动合并。

### 重启、停服与撤权

启动服务后，flowGo 保存传输方式、端口和服务开关，并用当前 Windows 用户的 DPAPI 加密保存本机授权。加密范围不包括客户端自己的配置文件。

- **正常退出或升级**时，沿用同一 Windows 用户和数据目录，下次启动 flowGo 会按保存的开关恢复服务。原端点和程序路径未变时，客户端可用仍有效的凭据重新连接，无需重新安装配置。旧版本仅存在于内存中的授权无法随升级恢复。
- **停止服务**会保存关闭状态，重启后仍需手动启动。停服期间或处于只读保护模式时，磁盘授权保留，但客户端无法使用。恢复正常运行并开启服务后，仍有效的凭据可继续使用。
- **轮换凭据、显式撤权或移除已授权的索引目录**会使相关旧凭据失效，重启不会恢复旧凭据。所有共用该凭据的客户端都需更新配置。

## Agent 管理 flowGo

客户端先调用 `tools/list` 获取已授权工具和参数说明。读操作返回当前会话的配置版本 `version`。写操作必须携带读取到的版本，并可传 `dry_run: true` 检查差异。一次请求中的所有字段一起提交。成功后以返回的新版本继续，收到冲突时先读取最新值，再决定是否重试。

| 工具 | 参数示例 | 执行方式 |
|---|---|---|
| `get_settings` | `{}` | 读取允许的设置、选项和版本 |
| `update_settings` | `{"version":1,"appearance":"Dark","home":"Minimal","accent":"#42B883"}` | 仅修改传入字段。敏感变更需审核 |
| `list_managed_apps` | `{"query":"Code","offset":0,"max_results":20}` | 查找已收录或手动隐藏的应用，返回标题、普通别名和会话内标识 |
| `set_app_display` | `{"version":2,"app_id":"<id>","display_name":"编辑器","hidden":false}` | 可只传显示名或隐藏状态，空显示名恢复原名。恢复显示时复核原收录规则 |
| `set_app_alias` | `{"version":3,"app_id":"<id>","action":"set","alias":"code"}` | 逐次确认。加 `previous_alias` 可改名，`remove` 可删除指定别名。多目标、极速执行、空格传参绑定受保护 |
| `list_favorites` | `{"offset":0,"max_results":50}` | 按当前顺序列出收藏、可用状态和位置 |
| `set_favorite` | `{"version":4,"app_id":"<id>","action":"add","position":1}` | `add` 可指定位置，`move` 必须指定从 1 开始的位置，`remove` 移除收藏及其显示标签 |

应用标识来自本客户端查询结果，凭据轮换后须重新查询。同名应用应先核对目标。列表默认每页 50 项，上限 100 项。若 `partial` 为真，将 `next_offset` 传入下一次的 `offset`。每个应用最多列出 100 个普通别名，`aliases_partial` 表示有省略。隐私模式下禁用应用和收藏管理。

可修改字段如下，枚举和范围以 `get_settings.options` 为准。

- 常规与外观支持 `appearance`、`accent`、`language`、`hide_on_blur`、`shortcut`、`autostart`。
- 首页支持 `home`、`columns`、`recent`、`frequent`、`hide_favorites`、`no_history`。
- 搜索支持 `files`、`grouped`、`match_mode`、`smart_ranking`、`windows`、`window_scope`。`match_mode` 可选 `Strict`（默认）或 `Relaxed`。`files` 只影响普通搜索结果中的文件显示。

`shortcut`、`autostart`、`no_history`、`windows`、`window_scope` 和普通别名变更均需在桌面确认，30 秒未确认会拒绝整次请求。客户端应预留至少 35 秒。预览不会注册热键或改动系统，实际保存仍可能因热键占用等原因失败。

例如先用以下请求读取当前版本，再把第二条中的 `1` 换成返回的版本。核对 `changes` 后将 `dry_run` 改为 `false` 再次调用。每次调用使用不同请求 ID。

```jsonl
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_settings","arguments":{}}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"update_settings","arguments":{"version":1,"appearance":"Dark","columns":5,"dry_run":true}}}
```

| 错误 | 建议 |
|---|---|
| `VERSION_CONFLICT`、`SETTINGS_BUSY` | 等待本地编辑完成，重新获取最新配置 |
| `ALIAS_CONFLICT`、`APP_UNAVAILABLE` | 核对名称是否已绑定、应用是否仍可用，重新选择目标 |
| `TOOL_DISABLED`、`PRIVATE_MODE`、`PORTABLE_MODE` | 查看客户端授权、隐私模式或便携版限制 |
| `REVIEW_DENIED` | 用户拒绝或审核超时，停止自动重试 |
| `SAVE_FAILED` | 核对热键、开机启动和配置保存状态，读取实际值后再操作 |
| `-32602` | 按 `tools/list` 的参数定义检查字段、枚举和必填项 |
| `-32800`、连接中断 | 重新读取状态，核对操作是否已经提交 |

## 可选的扩展查询

基础八工具的名称和顺序保持不变。新客户端默认关闭下表工具，每个工具都要在授权页单独勾选。两种传输共用同一份授权和取消逻辑。

| 工具 | 必填参数 | 返回范围 |
|---|---|---|
| `get_file_info` | path | 已授权的索引条目属性 |
| `get_folder_tree`、`get_folder_size` | folder | 目录条目与相对深度或文件逻辑大小合计。可传 `max_depth`（默认 16，上限 64）和 `exclude` |
| `search_recent` | folder | 按修改时间倒序列出最近文件。可传 `max_results`（默认 50，上限 2000）和 `exclude` |
| `get_index_status`、`list_volumes` | 无 | 当前客户端可见的已验证根或卷 |
| `find_duplicates` | folder | 另需正文权限，按大小和 SHA-256 分组，最多读取 128 MiB。可传 `exclude` |
| `search_documents` | folder、query | 另需正文权限，按文字查找文档，返回各文件首个匹配行。可传 `max_results`（默认 50，上限 2000）和 `exclude`。PDF 提取前 512 页文本层，按页序对前 8 个缺文字页尝试本机 OCR。PDF 命中额外返回原页码 `page` 和来源 `source`（`text` 或 `ocr`），`line` 从抽取正文第一行连续计数。未覆盖页面或命中行超过 400 字时标记 `partial`。单份文档上限 8 MiB，不读取桌面端的持久化正文索引 |
| `search_apps`、`search_bookmarks` | query | 独立标题授权，返回最多 100 个本机已收录标题，不提供路径、网址、凭据或启动动作 |

query 至少两个字符。目录查询最多处理 2000 个匹配项。遇到上限、无法完成的统计或不完整覆盖时请检查 `partial`。普通索引授权不会启用外部共享或语义库。文件工具保持只读。管理工具不会写入任意文件、启动应用、执行命令、修改 MCP 授权或向模型提交数据。

基础查询的完整请求和响应示例见 [contract.json](contract.json)。下面给出扩展查询的 `tools/call` 参数示例，请将样本目录替换为实际获授权目录。

```jsonl
{"name":"get_file_info","arguments":{"path":"C:\\Project\\readme.txt"}}
{"name":"get_folder_tree","arguments":{"folder":"C:\\Project","max_depth":2}}
{"name":"get_folder_size","arguments":{"folder":"C:\\Project"}}
{"name":"search_recent","arguments":{"folder":"C:\\Project"}}
{"name":"get_index_status","arguments":{}}
{"name":"list_volumes","arguments":{}}
{"name":"find_duplicates","arguments":{"folder":"C:\\Project"}}
{"name":"search_documents","arguments":{"folder":"C:\\Project","query":"交付日期"}}
{"name":"search_apps","arguments":{"query":"Code"}}
{"name":"search_bookmarks","arguments":{"query":"文档"}}
```

## 传输约定

当前仅支持 [MCP 2025-11-25](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) 的单条 JSON-RPC 报文，提供 initialize、ping、tools/list、tools/call 和 notifications/cancelled。客户端需要使用已实现的协议版本。工具结果同时提供文本和 structuredContent，读取到的正文另放入独立文本块。

| 方式 | 接入要求 |
|---|---|
| 本地 HTTP | 默认地址为 `http://127.0.0.1:8286/mcp`，端口可改。向实际端点 POST application/json，携带 Authorization Bearer 凭据及 MCP-Protocol-Version。Host 要与端点一致。存在 Origin 时要求同源。仅支持 Content-Length 请求体，最大 64 KiB，不提供 SSE 或批量调用。 |
| stdio | 客户端运行 `flowgo.exe --mcp-stdio` 并设置子进程环境变量 `FLOWGO_MCP_TOKEN`。本地管道要求两端使用同一用户、登录会话、程序路径和权限级别，一行一条 JSON。主实例缺席、传输未启用或没有有效授权时退出。 |

## 工具与限制

`tools()` 定义输入和默认值。`contract.json` 为初始化后的合成请求和最小响应断言，HTTP 和 stdio 复用每对报文。HTTP 占位凭据不可实际使用。stdio 每条报文一行，标准输出不得出现日志。样本只授予项目甲的名称和普通文本读取，不授历史或全局搜索。默认不开服务、无授权。名称查询、grep 和历史查询需要可用索引。单独授权正文后，关闭索引时仍可对指定路径调用 read_file。

| 工具 | 对照字段和差异 |
|---|---|
| search_in_folder | folder 和 pattern 必填，空串可用。返回 results 和绝对路径。排除项也可为单串。 |
| list_folder | 只列直接子项，默认 500，items 不重复给出完整路径。 |
| count | 默认空模式，正文谓词另验权限。不能用汇总泄露不可见数。 |
| search_everywhere | 仅查授权根，最短两个字符，禁止正文。拒绝时返回 GLOBAL_SEARCH_DISABLED，不附宿主设置。 |
| index_changes | 关闭时 HISTORY_DISABLED。支持当前路径仍能核验的创建、修改、同根改名和移动，只返回现名并标记部分覆盖。删除查询返回 HISTORY_UNAVAILABLE。 |
| read_file | start_line 与 tail_lines 互斥，支持 line_numbers。元数据和正文分开。越权 PATH_DENIED，二进制 BINARY_CONTENT。 |
| grep | context_lines 为 0 至 5，按候选、读取和输出分别限额。三种 output_mode 共享授权检查。 |
| server_diagnostics | 仅本服务脱敏状态，不复制对照插件所在进程、配置路径或其他客户端数据。 |

路径页最大 2000 项和 512 KiB，offset 按实际返回数推进。读取单文件 8 MiB，正文输出 128 KiB，单行 16384 字符。grep 至多扫描 2000 个候选和 64 MiB，建议提供 filter。搜索超时默认 10 秒，最多 300 秒。工具未启用返回 TOOL_DISABLED。授权范围不足返回 PATH_DENIED。参数错误使用 -32602。名称匹配开关会将整个模式作为文件名文本或正则处理。显式正文条件仅支持限定目录中的末尾正向 content: 条件。

## 验证范围

在仓库根目录运行 `cargo test --locked -p flowgo-mcp`，可在临时目录、随机回环端口和命名管道上验证十组契约样本、超时与取消路径、路径边界和撤权。按[桌面回归说明](../../README.md#验证)运行 `-Mcp` 场景，可检查停服与正常重启后的开关状态、原凭据通过 HTTP 和 stdio 重新连接、一次性审批、无目录授权、设置预览与持久化、版本冲突、文件变化、权限拒绝诊断、撤权及端口释放。脚本检查 flowGo 数据目录中是否出现测试凭据明文，无法据此验证 DPAPI 实现。未运行第三方对照服务，未验证其他协议版本、客户端插件或大规模索引性能。

以下场景需另用隔离配置核验，记录结果时请隐去凭据和实际路径。

1. 在支持持久化的版本启用服务，确认两种传输均可用。正常退出后原地升级，沿用同一用户和数据目录，核对原端口、传输方式和客户端凭据。
2. 保持服务开关开启，正常退出后用 `--safe-mode` 启动。确认 HTTP 和 stdio 均不能使用授权。退出只读模式并正常重启，确认原凭据可用。
3. 分别使用独立测试授权进行轮换、显式撤权和从索引范围移除已授权目录。每次操作后立即测试旧凭据，正常重启后再测一次，均应失败。轮换后的新凭据应可用。
