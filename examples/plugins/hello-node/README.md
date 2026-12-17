# Hello Node —— flowGo Node.js 插件示例

演示 flowGo 外部进程插件的 stdio JSON-RPC 协议（协议说明见
[`crates/flowgo-plugin-rpc/PROTOCOL.md`](../../../crates/flowgo-plugin-rpc/PROTOCOL.md)）。
只使用 Node 内置模块，无需 `npm install`。

## 功能

| 功能 | 触发方式 | 结果 |
| --- | --- | --- |
| `hello` | 输入 `hello 世界` | 「你好，世界！」和输入文本的反转「界世」，回车复制 |
| `ip4` | 输入一个 IPv4 地址，如 `192.168.1.1` | 「这是一个 IPv4 地址：192.168.1.1」，回车回调插件，判断私网 / 公网 / 回环等 |

输入 `hello slow…` 时插件会延迟 1 秒返回，用来演示：继续输入时 flowGo 会发送
`$/cancelRequest` 取消旧查询，插件随即清除定时器并写一条日志（可在设置页的插件日志中看到）。

## 安装

需要本机已安装 [Node.js](https://nodejs.org/)（`node.exe` 在 PATH 中，或在 flowGo 设置里指定路径）。

任选一种方式：

1. 把整个 `hello-node` 文件夹复制为
   `%APPDATA%\flowGo\plugins\com.flowgo.hello-node\`（目录中直接包含 `plugin.json` 和 `main.js`），
   然后重启 flowGo 或在设置里刷新插件列表；
2. 打开 flowGo 设置 →「插件」→「从文件夹安装」，选择本目录。

## 手动调试

插件就是一个读写 stdin/stdout 的普通 Node 程序，可以直接在终端里试：

```text
> node main.js
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"api":1,"hostVersion":"0.3.2","locale":"zh-CN","dataDir":"."}}
{"jsonrpc":"2.0","id":2,"method":"query","params":{"feature":"hello","keyword":"hello","text":"abc","mode":"keyword"}}
{"jsonrpc":"2.0","id":3,"method":"action","params":{"feature":"ip4","id":"classify","value":"8.8.8.8"}}
```

每输入一行回车，插件输出对应的响应（以及 `log` 通知）。按 `Ctrl+Z` 回车关闭 stdin 即退出。
