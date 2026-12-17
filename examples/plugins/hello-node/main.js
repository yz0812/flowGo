#!/usr/bin/env node
// flowGo 示例插件：Hello Node。
// 只使用 Node 内置模块，实现 flowGo 的 stdio JSON-RPC 协议（见 crates/flowgo-plugin-rpc/PROTOCOL.md）：
// 每行一条 JSON-RPC 2.0 消息；stdout 只能输出协议消息，调试信息请用 log 通知或写 stderr。
'use strict';

const readline = require('readline');

let dataDir = '';
// 正在延迟处理的请求：id -> 定时器，用于响应 $/cancelRequest。
const delayed = new Map();

function send(message) {
  process.stdout.write(JSON.stringify({ jsonrpc: '2.0', ...message }) + '\n');
}
function log(level, message) {
  send({ method: 'log', params: { level, message } });
}
function reply(id, result) {
  send({ id, result });
}
function fail(id, code, message) {
  send({ id, error: { code, message } });
}

function reverse(text) {
  return Array.from(text).reverse().join('');
}

function parseIPv4(text) {
  const parts = text.split('.').map(Number);
  if (parts.length !== 4 || parts.some((n) => !Number.isInteger(n) || n < 0 || n > 255)) return null;
  return parts;
}

function classify(ip) {
  const p = parseIPv4(ip);
  if (!p) return `${ip} 不是有效的 IPv4 地址`;
  const [a, b] = p;
  if (a === 10 || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168)) {
    return `${ip} 是私网地址（RFC 1918）`;
  }
  if (a === 127) return `${ip} 是回环地址`;
  if (a === 169 && b === 254) return `${ip} 是链路本地地址`;
  if (a === 100 && b >= 64 && b <= 127) return `${ip} 是运营商级 NAT 共享地址（RFC 6598）`;
  if (a === 0 || a >= 224) return `${ip} 是保留或组播地址`;
  return `${ip} 是公网地址`;
}

function copyItem(title, subtitle, value, score) {
  return { title, subtitle, icon: 'plugin', score, actions: [{ kind: 'copy', id: '', value }] };
}

function queryHello(text) {
  const name = text.trim() || 'flowGo';
  const greeting = `你好，${name}！`;
  const items = [copyItem(greeting, '来自 hello-node 示例插件，回车复制', greeting, 80)];
  if (text.trim()) {
    const reversed = reverse(text.trim());
    items.push(copyItem(reversed, '输入文本的反转，回车复制', reversed, 70));
  }
  return { items };
}

function queryIp4(text) {
  const ip = text.trim();
  if (!parseIPv4(ip)) return { items: [] };
  return {
    items: [
      {
        title: `这是一个 IPv4 地址：${ip}`,
        subtitle: '回车判断它是私网还是公网地址',
        icon: 'network',
        score: 60,
        actions: [{ kind: 'plugin', id: 'classify', value: ip }],
      },
    ],
  };
}

const handlers = {
  initialize(params) {
    dataDir = params.dataDir || '';
    log('info', `hello-node 已初始化（API ${params.api}，宿主 ${params.hostVersion}，${params.locale}）`);
    return { name: 'hello-node' };
  },
  query(params, id) {
    if (params.feature === 'hello') {
      const text = params.text || '';
      // 以 slow 开头的文本延迟 1 秒返回，用于演示 $/cancelRequest。
      if (text.trim().startsWith('slow')) {
        delayed.set(id, setTimeout(() => {
          delayed.delete(id);
          reply(id, queryHello(text));
        }, 1000));
        return undefined;
      }
      return queryHello(text);
    }
    if (params.feature === 'ip4') return queryIp4(params.text || '');
    throw Object.assign(new Error(`未知功能：${params.feature}`), { code: -32602 });
  },
  action(params) {
    if (params.feature === 'ip4' && params.id === 'classify') {
      const text = classify(params.value || '');
      return { items: [copyItem(text, '回车复制结论', text, 60)], hide: false, copy: null };
    }
    throw Object.assign(new Error(`未知动作：${params.feature}/${params.id}`), { code: -32602 });
  },
};

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });

rl.on('line', (line) => {
  if (!line.trim()) return;
  let msg;
  try {
    msg = JSON.parse(line);
  } catch {
    log('warn', '收到无法解析的消息');
    return;
  }
  const { id, method, params } = msg;
  if (method === '$/cancelRequest') {
    const timer = delayed.get(params && params.id);
    if (timer) {
      clearTimeout(timer);
      delayed.delete(params.id);
      log('info', `请求 ${params.id} 已取消`);
      fail(params.id, -32800, '请求已取消');
    }
    return;
  }
  if (method === 'shutdown') {
    rl.close();
    return;
  }
  if (id === undefined || id === null) return; // 其他通知忽略
  const handler = handlers[method];
  if (!handler) {
    fail(id, -32601, `不支持的方法：${method}`);
    return;
  }
  try {
    const result = handler(params || {}, id);
    if (result !== undefined) reply(id, result);
  } catch (err) {
    fail(id, err.code || -32000, err.message || String(err));
  }
});

// stdin 关闭（宿主发送 shutdown 后或宿主退出）即退出。
rl.on('close', () => process.exit(0));
