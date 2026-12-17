# flowGo 外部插件 stdio JSON-RPC 协议（API 1）

`runtime` 为 `node`、`python` 或 `executable` 的插件由 flowGo 以常驻子进程方式运行，
双方通过子进程的 **stdin / stdout** 交换 JSON-RPC 2.0 消息。

## 进程

| runtime | 启动命令 |
| --- | --- |
| `node` | `node <main>`（优先使用设置中指定的 node.exe，否则在 PATH 中查找 `node.exe`） |
| `python` | `python -u <main>`（优先使用设置中指定的解释器，否则 `python.exe`，再试 `py.exe -3 -u <main>`） |
| `executable` | 直接执行 `<插件目录>/<main>` |

- 工作目录为插件目录；环境变量继承系统默认值，宿主不额外注入。
- 进程没有控制台窗口（`CREATE_NO_WINDOW`），stderr 只用于崩溃诊断（保留最后 4 KiB），
  **不要往 stdout 打印任何非协议内容**，调试输出请写 stderr 或使用 `log` 通知。
- 每个插件只有一个常驻进程，首次调用时惰性启动并先发送 `initialize`；
  超过 10 分钟（宿主可配置）未使用会被结束，下次调用时重新启动。
- 进程被放入 Job Object：宿主退出（包括崩溃）时插件及其子进程一并结束。
- Python 插件请自行把 stdin/stdout 设为 UTF-8，例如
  `sys.stdin.reconfigure(encoding="utf-8"); sys.stdout.reconfigure(encoding="utf-8")`。

## 分帧

- UTF-8 编码，每行一条 JSON 消息，以 `\n` 结尾（行尾的 `\r` 会被忽略）。
- 单行上限 **1 MiB**。超出上限、或输出了无法解析为 JSON 的行，宿主视为插件协议错误，
  结束进程（计入崩溃退避）。
- 空行被忽略；能解析但不认识的消息被忽略。

## 宿主 → 插件

所有请求都带 `"jsonrpc":"2.0"` 和整数 `id`；`id` 在宿主内全局递增，不会重复。

### `initialize`（请求）

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"api":1,"hostVersion":"0.3.2","locale":"zh-CN","dataDir":"C:\\Users\\me\\AppData\\Roaming\\flowGo\\plugin-data\\com.example.hello"}}
```

- `dataDir`：插件私有数据目录，宿主已确保存在。
- `result` 可以是任意值（宿主忽略）。插件必须在 5 秒内响应，否则视为启动失败。

### `query`（请求）

`params` 即 `flowgo_plugin::Query`：

```json
{"jsonrpc":"2.0","id":2,"method":"query","params":{"feature":"hello","keyword":"hello","text":"world","mode":"keyword"}}
```

- `mode`：`keyword`（以关键字开头）、`regex`（整句匹配正则）、`over`（任意文本）、`direct`。
- 响应 `result` 为 `{"items":[Item, ...]}`，超过 64 条的部分被丢弃：

```json
{"jsonrpc":"2.0","id":2,"result":{"items":[
  {"title":"你好，world！","subtitle":"回车复制","icon":"plugin","score":80,
   "actions":[{"kind":"copy","id":"","value":"你好，world！"}]}
]}}
```

`Item` 字段：`title`（必填）、`subtitle`、`icon`（图标名，可省略）、`score`（0～255）、
`actions`（第一项为回车动作）。`ItemAction.kind` 取值：`copy`、`paste`、`open`（仅 http/https）、
`plugin`（回调插件的 `action`，携带 `id` 与 `value`）。

### `action`（请求）

用户执行 `kind:"plugin"` 的动作时发送：

```json
{"jsonrpc":"2.0","id":3,"method":"action","params":{"feature":"ip4","id":"classify","value":"192.168.1.1"}}
```

响应 `result` 为 `flowgo_plugin::Reply`：

```json
{"jsonrpc":"2.0","id":3,"result":{"items":[...],"hide":false,"copy":null}}
```

- `items`：替换当前结果列表；`hide`：执行后隐藏启动器；`copy`：宿主替用户复制的文本。

### `$/cancelRequest`（通知）

```json
{"jsonrpc":"2.0","method":"$/cancelRequest","params":{"id":2}}
```

同一插件收到新的 `query` 时，宿主对仍未返回的旧 `query` 发送此通知，并立即放弃等待。
插件应尽快停止对应计算；之后对该 `id` 的任何响应都会被忽略。

### `shutdown`（通知）

```json
{"jsonrpc":"2.0","method":"shutdown"}
```

之后宿主关闭 stdin，最多等待 500 ms，进程仍未退出则强制结束。
插件在 stdin 读到 EOF 时也应退出。

## 插件 → 宿主

### 响应

- 成功：`{"jsonrpc":"2.0","id":<请求 id>,"result":...}`
- 失败：`{"jsonrpc":"2.0","id":<请求 id>,"error":{"code":-32000,"message":"原因"}}`，
  宿主把 `message` 作为插件错误显示。

### `log`（通知）

```json
{"jsonrpc":"2.0","method":"log","params":{"level":"info","message":"已加载 12 条规则"}}
```

`level` 为 `info`、`warn` 或 `error`。宿主为每个插件保留最近 50 条，在设置页显示。
插件发送的其他请求或通知会被忽略。

## 超时、崩溃与重启

- 每次调用都有宿主指定的超时，到期后宿主放弃等待，但不结束进程。
- 同一请求 2 秒（硬上限）后仍未响应，宿主结束进程，下次调用时重新启动。
- 进程意外退出（stdout EOF）或发生协议错误后，下次调用自动重启；
  连续崩溃按 1 秒 / 5 秒 / 30 秒退避，退避期内调用直接失败。
  任意一次 `query` / `action` 成功后崩溃计数清零。
