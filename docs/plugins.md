# flowGo 插件

flowGo 的内置功能（计算器、时间、本机 IP 等）和外部插件共用一套模型：每个插件有 id、若干 feature，每个 feature 由关键字、正则或任意文本触发，返回统一格式的结果行。在「设置 → 插件与模块」中可以开关插件、改关键字、安装和卸载外部插件。

## 内置插件

| 插件 | 用法 |
|---|---|
| 计算器 | 直接输入表达式，例如 `1+2*3`、`2(3+4)`、`2^10`、`sqrt(16)+0x10`、`sin(pi/2)`。支持 `+ - * / % ^`、括号、隐式乘法、科学计数法、千分位、`0x/0b/0o`，以及函数 sqrt、cbrt、abs、round、floor、ceil、trunc、exp、ln、log、log2、log10、sin、cos、tan、asin、acos、atan、pow、min、max，常量 pi、e、tau。纯数字不会触发；以 `=` 开头可强制计算。回车复制结果，整数结果的副标题会显示十六进制和二进制 |
| 时间 | `now` 显示本地、UTC、ISO 和时间戳；`time in tokyo`、`10:00 utc to 上海`、`9pm tokyo to utc` 做时区换算；直接输入 10 位或 13 位时间戳、ISO 日期也能识别 |
| 编解码与换算 | `b64 文本`、`url 文本`、`json {...}`；直接输入 `255 to hex`、`12 km to m`、`#3857c8` 等也会给出换算 |
| 本机网络 | `ip` 或 `本机ip` 按网卡列出 IPv4、IPv6；`mac` 列出网卡地址 |
| UUID 与哈希 | `uuid`、`md5 文本`、`sha1 文本`、`sha256 文本` |
| 网页搜索 | `g 关键词`（Google）、`bd`（百度）、`bing`、`gh`（GitHub）、`wiki`。快捷词表可在设置里增删，网址必须是 https 并包含 `{q}` |
| 结束进程 | `kill 名称` 列出当前会话中匹配的进程，回车后先确认，再结束所有同名进程。flowGo 自身和系统关键进程不会出现在列表中 |
| 文本片段 | `sn 名称`，或直接输入片段名称，回车粘贴到唤起 flowGo 之前的窗口；该窗口不支持粘贴时会复制到剪贴板 |
| 工作空间 | `ws 名称`，或直接输入工作空间名称，回车按顺序启动其中的应用 |

关键字后面加空格进入独占模式，只显示这个插件的结果，例如 `md5 abc`。只输入关键字本身（如 `uuid`）时，插件结果显示在应用结果之上。`app`、`d`、`f`、`set`、`w`、`bm`、`clip`、`tab`、`es`、`wf`、`p`、`s` 是启动器保留前缀，用户别名优先于插件关键字。

片段和工作空间保存在 `settings.json` 中（明文）。旧版效率中心的 `studio-v1.dat` 会在首次启动时迁移：工作空间和片段并入设置，原文件重命名为 `studio-v1.dat.bak`。

## 外部插件

外部插件是一个文件夹，根目录放 `plugin.json`。在「设置 → 插件与模块 → 从文件夹安装」中选择该文件夹。安装前会显示插件声明的关键字和权限，确认后插件被复制到 `%APPDATA%\flowGo\plugins\<id>\`（便携版在数据目录下）。文件夹名必须与 id 相同。

有两种运行方式：

| 通道 | runtime | 特点 |
|---|---|---|
| WASM 组件 | `wasm` | 在 flowGo 进程内运行，每次调用约微秒级，适合按键级插件。没有文件、网络和进程权限，只能使用宿主提供的日志、时间、语言和私有键值存储。单次调用超过时限会被中断，内存上限 64 MB，连续失败后自动停用 |
| 常驻进程 | `node`、`python`、`executable` | 任意语言，按 stdin/stdout 上的 JSON-RPC 2.0 通信，可以访问网络、文件和系统 API。首次使用时启动，空闲 10 分钟后结束，崩溃后退避重启。进程以当前用户权限运行，只安装可信来源的插件 |

### plugin.json

```json
{
  "id": "com.example.hello",
  "name": "Hello",
  "version": "1.0.0",
  "api": 1,
  "description": "示例插件",
  "author": "you",
  "logo": "logo.png",
  "runtime": "wasm",
  "main": "plugin.wasm",
  "features": [{
    "code": "hello",
    "explain": "打招呼",
    "cmds": [
      "hi", "你好",
      {"type": "regex", "label": "识别 IPv4", "match": "^\\d{1,3}(\\.\\d{1,3}){3}$", "minLength": 7},
      {"type": "over", "label": "处理任意文本", "minLength": 1, "maxLength": 200}
    ]
  }],
  "permissions": ["network"]
}
```

- `id` 只能包含小写字母、数字、`.`、`-`、`_`，不能以 `builtin.` 开头。
- `main` 必须是插件目录内的相对路径，扩展名与 runtime 对应（`.wasm`、`.js/.mjs/.cjs`、`.py`、`.exe`）。
- `cmds` 中的字符串是关键字（最长 16 个字符，不含空白）；`regex` 使用 Rust `regex` 语法，安装时编译；`over` 匹配任意文本，结果排在最后。
- `permissions` 目前只用于在安装确认时展示，不做强制。

### 结果格式

两个通道返回同一种结果：

```json
{"title": "标题", "subtitle": "说明", "icon": "plugin", "score": 80,
 "actions": [{"kind": "copy", "id": "", "value": "要复制的文本"}]}
```

- `kind`：`copy` 复制 `value`；`paste` 粘贴到之前的窗口；`open` 打开 http/https 链接；`plugin` 回调插件的 `action(feature, id, value)`。回车执行第一个动作。
- `score` 为 0～255，越大越靠前；每次查询最多取 64 条。
- `icon` 可选：calculator、clock、network、globe、terminal、file、folder、plugin 等。
- `action` 回调返回 `{"items": [...], "hide": false, "copy": "可选"}`：`items` 非空时替换当前结果，`hide` 为真时关闭启动器，`copy` 由宿主复制到剪贴板。

### WASM 组件

接口定义见 [`crates/flowgo-plugin-wasm/wit/plugin.wit`](../crates/flowgo-plugin-wasm/wit/plugin.wit)。用 `wit-bindgen` 生成 guest 绑定，编译到 `wasm32-unknown-unknown`，再用 `wasm-tools component new` 生成组件。完整示例见 [`examples/plugins/hello-wasm`](../examples/plugins/hello-wasm)，运行其中的 `build.ps1` 即可构建（需要 `rustup target add wasm32-unknown-unknown` 和 `cargo install wasm-tools --locked`）。

flowGo 不内置编译器。安装或首次调用时，宿主调用 `flowgo-wasmc.exe` 把组件预编译为 `.cwasm`，缓存在 `plugin-cache\<id>\`，flowGo 升级后自动重新编译。`flowgo-wasmc.exe` 需放在 `flowgo.exe` 同目录，或放在数据目录的 `tools\` 下。用 `cargo build --release -p flowgo-wasmc` 构建。

### 常驻进程

协议见 [`crates/flowgo-plugin-rpc/PROTOCOL.md`](../crates/flowgo-plugin-rpc/PROTOCOL.md)，示例见 [`examples/plugins/hello-node`](../examples/plugins/hello-node)。要点：每行一条 JSON，宿主依次发送 `initialize`、`query`、`action`、`shutdown`；不要往 stdout 输出协议以外的内容。node 和 python 默认从 PATH 查找，也可在设置里指定路径。

查询有时限：WASM 50 ms，进程 300 ms，超时的结果直接丢弃，不会阻塞输入。插件的最近错误显示在设置的插件详情中。

## 调试

```powershell
cargo test -p flowgo-plugin              # 内置插件、manifest 校验、分发规则
cargo test -p flowgo-plugin-rpc          # 进程通道：超时、崩溃退避、取消
cargo test -p flowgo-plugin-wasm -p flowgo-wasmc   # WASM 通道：预编译、epoch 中断、内存上限
cargo test -p flowgo-app --bin flowgo installed_examples   # 安装两个示例并实际查询
```
