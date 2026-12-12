# 只读接口契约样本

参照 [everything-mcp v1.6.0](https://github.com/Jotaro2025/everything-mcp/tree/11243b97bed22be35920d927f1d4f9cf6b7ebff0/src/mcp) 的 protocol.rs、tools.rs 与 validate.rs 静态核对。尚未运行对照插件或声明客户端兼容。此模块不启动服务。

`tools()` 定义输入和默认值。`contract.json` 为初始化后的合成请求和最小响应断言，HTTP 和 stdio 复用每对报文。HTTP 占位凭据不可实际使用。stdio 每条报文一行，标准输出不得出现日志。样本只授予项目甲的名称和普通文本读取，不授历史或全局搜索。默认不开服务、无授权。

| 工具 | 对照字段和差异 |
|---|---|
| search_in_folder | folder 和 pattern 必填，空串可用。返回 results 和绝对路径。排除项也可为单串。 |
| list_folder | 只列直接子项，默认 500，items 不重复给出完整路径。 |
| count | 默认空模式，正文谓词另验权限。不能用汇总泄露不可见数。 |
| search_everywhere | 仅查授权根，最短两个字符，禁止正文。拒绝时返回 GLOBAL_SEARCH_DISABLED，不附宿主设置。 |
| index_changes | 自有历史，关闭时 HISTORY_DISABLED。隐去日志目录和无权查看的两侧路径。 |
| read_file | start_line 与 tail_lines 互斥，支持 line_numbers。元数据和正文分开。越权 PATH_DENIED，二进制 BINARY_CONTENT。 |
| grep | context_lines 为 0 至 5，按候选、读取和输出分别限额。三种 output_mode 共享授权检查。 |
| server_diagnostics | 仅本服务脱敏状态，不复制对照插件所在进程、配置路径或其他客户端数据。 |

路径页最大 2000 项和 512 KiB，offset 按实际返回数推进。读取单文件 8 MiB，正文输出 128 KiB，单行 16384 字符，grep 至多 2000 个候选和 64 MiB。搜索超时默认 10 秒，最多 300 秒。参数错误 -32602，未授权请求拒绝，未就绪、取消和超预算须区别于空结果。真实授权、截断、握手、版本协商、取消及客户端互通留待传输集成测试。
