# flowGo 本机只读 MCP 服务

桌面实例持有服务、授权和索引快照。服务默认关闭。接口参照 [everything-mcp v1.6.0](https://github.com/Jotaro2025/everything-mcp/tree/11243b97bed22be35920d927f1d4f9cf6b7ebff0/src/mcp) 的 protocol.rs、tools.rs 与 validate.rs 静态核对。运行期间使用 flowGo 自有索引。

## 如何连接

1. 在「文件索引」添加目录。按需要开启索引及变更历史。名称查询、grep 和历史查询都需要可用的索引。单独授权正文后，关闭索引时仍可对指定路径调用 read_file。
2. 打开「只读 MCP 服务」，选择传输方式并创建授权。客户端名称不可重复，必须主动勾选目录。首次创建默认只开局部名称工具和诊断。开启正文、历史或全局名称权限后，还要勾选相应的工具。
3. 保存生成的会话凭据。页面只显示一次，复制、离开或 60 秒后隐藏。使用客户端的凭据管理方式传入。不要把凭据写入 URL、命令行或版本库。
4. 启动服务，打开「运行配置诊断」。可复制通用、Codex、Claude Code 和 Cursor 模板。使用 stdio 时把程序名改为当前桌面程序的绝对路径。模板不会修改外部配置，具体客户端仍需单独联测。
5. 收到逐次审核请求时核对客户端、表达式和目录，再选择允许本次或拒绝。超时自动拒绝。客户端轮换、撤权、授权根移除都会使原凭据失效。停服、切换到只读保护模式或彻底退出会撤销全部授权。

## 传输约定

当前仅支持 [MCP 2025-11-25](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) 的单条 JSON-RPC 报文，提供 initialize、ping、tools/list、tools/call 和 notifications/cancelled。客户端需要使用已实现的协议版本。工具结果同时提供文本和 structuredContent，读取到的正文另放入独立文本块。

| 方式 | 接入要求 |
|---|---|
| 本地 HTTP | 默认地址为 `http://127.0.0.1:8286/mcp`，端口可改。向实际端点 POST application/json，携带 Authorization Bearer 凭据及 MCP-Protocol-Version。Host 要与端点一致。存在 Origin 时要求同源。仅支持 Content-Length 请求体，最大 64 KiB，不提供 SSE 或批量调用。 |
| stdio | 客户端运行 `flowgo.exe --mcp-stdio` 并设置子进程环境变量 `FLOWGO_MCP_TOKEN`。普通权限下通过同一用户、登录会话和程序路径的本地管道转发，一行一条 JSON。主实例缺席、传输未启用或没有有效授权时退出。 |

## 工具与限制

`tools()` 定义输入和默认值。`contract.json` 为初始化后的合成请求和最小响应断言，HTTP 和 stdio 复用每对报文。HTTP 占位凭据不可实际使用。stdio 每条报文一行，标准输出不得出现日志。样本只授予项目甲的名称和普通文本读取，不授历史或全局搜索。默认不开服务、无授权。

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

在仓库根目录运行 `cargo test --locked -p flowgo-mcp`，可在临时目录、随机回环端口和命名管道上验证十组契约样本、超时与取消路径、路径边界和撤权。按[桌面回归说明](../../README.md#验证)运行 `-Mcp` 场景，可检查实际转发子进程、一次性审批、文件变化、权限拒绝诊断、凭据清理及端口释放。未运行第三方对照服务，未验证其他协议版本、客户端插件或大规模索引性能。
