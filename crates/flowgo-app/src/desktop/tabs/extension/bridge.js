"use strict";
// Only extension pages can initiate pairing. There are no content scripts,
// host permissions, persisted tab records, remote endpoints or URL actions.
const api = globalThis.browser ?? chrome;
const browserName = navigator.userAgent.includes("Firefox/") ? "Firefox" :
  navigator.userAgent.includes("Edg/") ? "Edge" : "Chrome";
let session = null;
// A popup can outlive a permission prompt, or another popup can disconnect
// this profile. Keep the pairing attempt local to the current worker.
let attempt = crypto.randomUUID();
let prompting = false;
let releasing = false;
let waiting = false;
let cleanup;
let message = "未连接。在「设置 → 插件与模块 → 配对浏览器」生成一次性配对码。";
const encoder = new TextEncoder();

function setStatus(text) {
  message = text;
  api.runtime.sendMessage({op:"changed"}).catch(() => {});
}

const retryAlarm = "flowgo-reconnect";
const trustedKey = key => typeof key === "string" && /^[a-f0-9]{64}$/.test(key);

async function restore() {
  if (session || releasing || prompting) return;
  const requested = attempt;
  try {
    const {flowgoKey:key} = await api.storage.local.get("flowgoKey");
    if (!trustedKey(key)) return;
    const allowed = await api.permissions.contains({permissions:["tabs"]});
    if (session || releasing || prompting || requested !== attempt) return;
    if (!allowed) return disconnect(null, "已撤销标签权限。");
    connect(key, requested, true);
  } catch {
    if (!session && requested === attempt) setStatus("无法读取配对信息。");
  }
}

function retry() {
  waiting = true;
  api.alarms.create(retryAlarm, {delayInMinutes:1});
  setStatus("已配对，等待本机重连。若已在本机撤销，请断开后重新配对。");
}

function disconnect(s, reason, transient = false) {
  if (session !== s) return;
  session = null;
  prompting = false;
  const release = attempt = crypto.randomUUID();
  const keep = transient && s?.trusted;
  releasing = !keep;
  if (s) {
    if (s.ready) watch(false);
    clearTimeout(s.timer);
    clearTimeout(s.timeout);
    s.items.clear();
    try { s.port.disconnect(); } catch { /* already closed */ }
  }
  if (keep) return retry();
  waiting = false;
  api.alarms.clear(retryAlarm);
  setStatus("连接已关闭，正在撤销标签权限…");
  cleanup = cleanup ? cleanup.then(() => releasePermission(release, reason))
                    : releasePermission(release, reason);
}

async function releasePermission(release, reason) {
  const forget = api.storage.local.remove("flowgoKey").then(() => true, () => false);
  let removed = false;
  try {
    await api.permissions.remove({permissions:["tabs"]});
    removed = !await api.permissions.contains({permissions:["tabs"]});
  } catch { /* keep the retry action available */ }
  const forgotten = await forget;
  if (release !== attempt) return;
  cleanup = null;
  releasing = false;
  setStatus(!forgotten ? "无法清除配对信息，请重试断开。" : removed ? reason : "连接已关闭，未能确认标签权限已撤销，请重试或在扩展设置中撤销。");
}

function send(s, payload) {
  if (session !== s) return;
  try {
    s.port.postMessage(payload);
  } catch {
    disconnect(s, "本机连接已断开。", true);
  }
}

function eligible(tab) {
  if (!tab || tab.incognito !== false || tab.hidden || tab.pendingUrl ||
      tab.status === "loading" || !tab.url || !(tab.id >= 0 && tab.windowId >= 0)) return;
  try {
    const url = new URL(tab.url);
    if (!["https:", "http:"].includes(url.protocol) || url.username || url.password ||
        !url.hostname || url.hostname.length > 255) return;
    return url.hostname;
  } catch { return; }
}

async function identify(tab) {
  // The full URL never leaves the browser. A navigation invalidates the token
  // even if both the visible title and host stay identical.
  const data = encoder.encode(JSON.stringify([tab.windowId, tab.index, tab.url, tab.title]));
  const bytes = await crypto.subtle.digest("SHA-256", data);
  return Array.from(new Uint8Array(bytes), b => b.toString(16).padStart(2, "0")).join("");
}

function caption(tab, host) {
  const clean = (tab.title || "").replace(/[\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069]/g, " ")
    .replace(/https?:\/\/\S+/gi, host).trim();
  return Array.from(clean || host).slice(0, 180).join("");
}

async function snapshot(s) {
  if (session !== s || !s.ready) return;
  if (s.loading) { s.again = true; return; }
  s.loading = true;
  // Never publish a query that raced a tab event, even if its digest
  // finishes after the old token was removed.
  const revision = s.revision;
  const stale = () => session !== s || revision !== s.revision;
  try {
    if (!await api.permissions.contains({permissions:["tabs"]})) {
      disconnect(s, "已撤销标签权限。");
      return;
    }
    if (stale()) return;
    const windows = await api.windows.getAll({windowTypes:["normal"]});
    const tabs = [], next = new Map();
    let partial = false, bytes = 128;
    outer: for (const win of windows) {
      if (win.incognito !== false || win.type !== "normal") continue;
      if (stale()) return;
      let group;
      try { group = await api.tabs.query({windowId:win.id}); }
      catch { partial = true; continue; }
      for (const tab of group) {
        const host = eligible(tab);
        if (!host || tab.windowId !== win.id) continue;
        if (stale()) return;
        if (tabs.length >= 512) { partial = true; break outer; }
        const digest = await identify(tab);
        const old = s.items.get(tab.id);
        const token = old?.digest === digest ? old.token : crypto.randomUUID().replaceAll("-", "");
        const row = {token, title:caption(tab,host), host, window:win.id, position:tab.index+1};
        bytes += encoder.encode(JSON.stringify(row)).length + 1;
        if (bytes > 248 * 1024) { partial = true; break outer; }
        next.set(tab.id, {token, digest});
        tabs.push(row);
      }
    }
    if (stale()) return;
    s.items = next;
    send(s, {op:"snapshot", tabs, partial});
    if (session !== s) return;
    setStatus("已连接 · " + tabs.length + " 个标签页" + (partial ? " · 部分覆盖" : ""));
  } catch {
    disconnect(s, "无法读取标签页，连接已关闭。");
  } finally {
    s.loading = false;
    if (s.again && session === s) { s.again = false; changed(); }
  }
}

function changed() {
  const s = session;
  if (!s?.ready || s.timer) return;
  s.timer = setTimeout(() => { s.timer = null; snapshot(s); }, 350);
}

async function select(s, token) {
  let ok = false;
  try {
    const pair = Array.from(s.items).find(([,row]) => row.token === token);
    if (!pair) return;
    const [id, row] = pair;
    const valid = async tab => eligible(tab) && await identify(tab) === row.digest &&
      s.items.get(id)?.token === token && session === s;
    if (!await api.permissions.contains({permissions:["tabs"]})) {
      disconnect(s, "已撤销标签权限。");
      return;
    }
    if (session !== s) return;
    const tab = await api.tabs.get(id);
    if (!await valid(tab)) return;
    const win = await api.windows.get(tab.windowId);
    if (win.incognito !== false || win.type !== "normal" || session !== s) return;
    if (!await valid(await api.tabs.get(id))) return;
    await api.tabs.update(id, {active:true});
    if (session !== s || !await valid(await api.tabs.get(id))) return;
    if (win.state === "minimized") {
      await api.windows.update(win.id, {state:"normal"});
      if (session !== s || !await valid(await api.tabs.get(id))) return;
    }
    if (session !== s) return;
    await api.windows.update(win.id, {focused:true});
    if (session !== s) return;
    const active = await api.tabs.get(id);
    if (!active.active || !await valid(active)) return;
    const focused = await api.windows.get(win.id);
    ok = focused.focused === true && focused.incognito === false && focused.type === "normal" &&
      session === s && s.items.get(id)?.token === token;
  } catch {
    ok = false;
  } finally {
    send(s, {op:"activated", token, ok});
    if (session === s) changed();
  }
}

function connect(code, requested, trusted = false) {
  if (session || (waiting && !trusted)) return;
  if (releasing || requested !== attempt || typeof code !== "string" || !(trusted ? trustedKey(code) : /^[0-9a-f]{16}$/.test(code))) {
    disconnect(null, "配对已取消，请重新输入配对码。");
    return;
  }
  let port;
  try { port = api.runtime.connectNative("local.flowgo.tabs"); }
  catch { if (trusted) retry(); else disconnect(null, "本机连接失败，请核对注册。"); return; }
  waiting = false;
  const s = session = {port, trusted, items:new Map(), ready:false, revision:0};
  prompting = false;
  setStatus("正在核对本机配对码…");
  s.timeout = setTimeout(() => disconnect(s, "配对超时，请重新申请。", true), 8000);
  port.onDisconnect.addListener(() => {
    void api.runtime.lastError;
    disconnect(s, "已断开。请核对本机注册、浏览器配置和配对码。", true);
  });
  port.onMessage.addListener(async msg => {
    if (session !== s) return;
    if (msg.op === "revoke") return disconnect(s, "本机已撤销配对。");
    if (!s.ready && msg.op === "ready") {
      if (!trusted) {
        if (!trustedKey(msg.key)) return disconnect(s, "请升级本机连接后重新配对。");
        s.trusted = true;
        try { await api.storage.local.set({flowgoKey:msg.key}); }
        catch {
          if (session === s) {
            send(s, {op:"revoke"});
            disconnect(s, "无法保存配对信息。");
          }
          return;
        }
        if (session !== s) return;
      }
      api.alarms.clear(retryAlarm);
      clearTimeout(s.timeout);
      s.ready = true;
      watch(true);
      snapshot(s);
    } else if (s.ready && msg.op === "refresh") snapshot(s);
    else if (s.ready && msg.op === "select") select(s, msg.token);
    else if (s.ready && msg.op === "ping") send(s, {op:"alive"});
    else disconnect(s, "不支持的连接请求。");
  });
  send(s, {code, browser:browserName, protocol:3});
}

api.runtime.onMessage.addListener((msg, sender, reply) => {
  if (sender.id !== api.runtime.id || sender.url !== api.runtime.getURL("popup.html")) return;
  if (!session && !waiting && !releasing && msg.attempt === attempt) {
    if (msg.op === "prompt") {
      prompting = true;
      setStatus("正在等待标签权限，可取消配对。");
    } else if (msg.op === "denied" && prompting) {
      prompting = false;
      setStatus("未授权，未读取标签。");
    }
  }
  if (msg.op === "connect") connect(msg.code, msg.attempt);
  if (msg.op === "cancel" && !session && !waiting) disconnect(null, "配对已取消。");
  if (msg.op === "stop") {
    if (session?.ready) send(session, {op:"revoke"});
    disconnect(session, "已断开。");
  }
  reply({connected:!!session, waiting, message, releasing, prompting, attempt:session || waiting || releasing ? null : attempt});
});

api.runtime.onStartup.addListener(restore);
api.runtime.onInstalled.addListener(restore);
api.alarms.onAlarm.addListener(alarm => { if (alarm.name === retryAlarm) restore(); });
restore();

api.permissions.onRemoved.addListener(p => {
  if (!releasing && p.permissions?.includes("tabs")) {
    if (session?.ready) send(session, {op:"revoke"});
    disconnect(session, "已撤销标签权限。");
  }
});
function invalidate(id) {
  if (!session?.ready) return;
  session.revision++;
  session.items.delete(id);
  changed();
}
function updated(id, info) {
  if (info.url !== undefined || info.status === "loading" ||
      info.title !== undefined || info.hidden !== undefined) invalidate(id);
  else if (info.status) changed();
}
function created(tab) { invalidate(tab.id); }
function replaced(added, removed) { invalidate(removed); invalidate(added); }
function watch(on) {
  const method = on ? "addListener" : "removeListener";
  api.tabs.onUpdated[method](updated);
  api.tabs.onCreated[method](created);
  api.tabs.onReplaced?.[method](replaced);
  for (const event of [api.tabs.onAttached, api.tabs.onDetached, api.tabs.onMoved,
                       api.tabs.onRemoved]) {
    event[method](invalidate);
  }
}
