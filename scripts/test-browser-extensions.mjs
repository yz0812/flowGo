// Exercise the bundled bridge in separate, synthetic profiles. No browser,
// registration, real page, network, or system input is involved.
import assert from "node:assert/strict";
import {createHash, randomUUID} from "node:crypto";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import test from "node:test";
import {fileURLToPath} from "node:url";
import {runInNewContext} from "node:vm";

const directory = process.env.FLOWGO_TEST_EXTENSION_DIR ||
  fileURLToPath(new URL("../crates/flowgo-app/src/desktop/tabs/extension/", import.meta.url));
const bridge = readFileSync(join(directory, "bridge.js"), "utf8");
const popupSource = readFileSync(join(directory, "popup.js"), "utf8");
const settle = () => new Promise(resolve => setImmediate(resolve));
const code = "0123456789abcdef";

function event() {
  const listeners = new Set();
  return {
    addListener: fn => listeners.add(fn),
    removeListener: fn => listeners.delete(fn),
    emit(...args) { for (const fn of listeners) fn(...args); },
    get size() { return listeners.size; }
  };
}

const key = "f".repeat(64);
function profile(userAgent = "Chrome/120", data = {}) {
  const sent = [], actions = [], timers = new Set();
  const tab = {id:1, windowId:7, index:0, title:"Example", incognito:false,
    url:"https://example.org/private?q=test", status:"complete"};
  const win = {id:7, type:"normal", incognito:false, focused:false};
  const port = {
    onMessage:event(), onDisconnect:event(), closed:false,
    postMessage(payload) { sent.push(structuredClone(payload)); },
    disconnect() { this.closed = true; }
  };
  const runtime = {
    onStartup:event(), onInstalled:event(), id:"extension", getURL:path => "local://" + path, onMessage:event(),
    sendMessage:async () => {}, connectNative:() => port
  };
  const permissions = {
    allowed:true, onRemoved:event(), contains:async () => permissions.allowed,
    remove:async () => { permissions.allowed = false; }
  };
  const tabs = {
    onUpdated:event(), onCreated:event(), onRemoved:event(), onAttached:event(),
    onDetached:event(), onMoved:event(), onReplaced:event(),
    query:async () => [{...tab}], get:async () => ({...tab}),
    update:async (id, patch) => { actions.push(["tab",id]); Object.assign(tab,patch); }
  };
  const windows = {
    getAll:async () => [{...win}], get:async () => ({...win}),
    update:async (id, patch) => { actions.push(["window",id]); Object.assign(win,patch); }
  };
  const alarms = {onAlarm:event(), create(name) { this.name = name; }, clear() { this.name = null; }};
  const storage = {local:{
    get:async () => ({...data}), set:async value => Object.assign(data,value),
    remove:async name => { delete data[name]; }
  }};
  const api = {runtime, permissions, tabs, windows, storage, alarms};
  const crypto = {randomUUID, subtle:{
    digest:async (_, data) => createHash("sha256").update(data).digest()
  }};
  runInNewContext(bridge, {
    [userAgent.includes("Firefox/") ? "browser" : "chrome"]:api,
    navigator:{userAgent}, TextEncoder, URL, crypto,
    setTimeout(fn) { timers.add(fn); return fn; }, clearTimeout:fn => timers.delete(fn)
  }, {filename:"bridge.js"});
  function request(payload) {
    let result;
    runtime.onMessage.emit(payload, {id:runtime.id, url:runtime.getURL("popup.html")}, r => { result = r; });
    return result;
  }
  const popup = op => request({op, code, attempt:request({op:"status"}).attempt});
  const native = async (op, token) => { port.onMessage.emit({op, token, key}); await settle(); };
  return {data, storage, alarms, tab, win, port, actions, sent, tabs, windows, permissions, runtime, crypto, popup, native, request,
    async pair() { popup("connect"); await native("ready"); },
    async tick() { for (const fn of [...timers]) { timers.delete(fn); fn(); } await settle(); },
    token:() => sent.findLast(x => x.op === "snapshot").tabs[0].token
  };
}

function mountPopup(p) {
  const elements = {};
  for (const id of ["code", "pair", "allow", "status", "stop"]) {
    elements[id] = {
      hidden:id === "stop", disabled:false, value:"",
      addEventListener(type, fn) { this[type] = fn; }
    };
  }
  const runtime = {onMessage:event(), sendMessage:async msg => p.request(msg)};
  const notify = p.runtime.sendMessage;
  p.runtime.sendMessage = async msg => { runtime.onMessage.emit(msg); await notify(msg); };
  runInNewContext(popupSource, {
    chrome:{runtime,permissions:p.permissions,storage:p.storage}, document:{getElementById:id => elements[id]}
  }, {filename:"popup.js"});
  return {elements, runtime, submit() {
    elements.code.value = code;
    return elements.pair.submit({preventDefault() {}});
  }};
}

test("pairing precedes enumeration and filters private or non-web pages", async () => {
  for (const [ua, browser] of [["Chrome/", "Chrome"], ["Chrome/ Edg/", "Edge"], ["Firefox/", "Firefox"]]) {
    const p = profile(ua);
    let reads = 0;
    p.windows.getAll = async () => [p.win, {...p.win, id:8, incognito:true}];
    p.tabs.query = async ({windowId}) => {
      reads++;
      assert.equal(windowId, 7);
      return [p.tab, ...[{hidden:true}, {incognito:true}, {status:"loading"},
        {url:"about:config"}, {url:"https://name:passwd@example.org/"}]
        .map((v, i) => ({...p.tab, id:i+2, ...v}))];
    };
    p.runtime.onMessage.emit({op:"connect",code}, {id:"other"});
    assert.equal(p.sent.length, 0);
    p.popup("connect");
    await settle();
    assert.deepEqual(p.sent, [{browser,code,protocol:3}]);
    assert.equal(reads, 0);
    await p.native("ready");
    assert.equal(reads, 1);
    assert.deepEqual(p.sent[1].tabs, [{token:p.token(), title:"Example", host:"example.org", window:7, position:1}]);
  }
});

test("identical browser profiles do not share tokens or revocations", async () => {
  const a = profile(), b = profile();
  await Promise.all([a.pair(), b.pair()]);
  assert.notEqual(a.token(), b.token());
  await b.native("select", a.token());
  assert.equal(b.sent.at(-1).ok, false);
  assert.deepEqual(b.actions, []);
  a.popup("stop");
  await a.native("select", a.token());
  assert.deepEqual(a.actions, []);
  assert.equal(a.tabs.onMoved.size, 0);
  assert.equal(a.permissions.allowed, false);
  await b.native("select", b.token());
  assert.equal(b.sent.at(-1).ok, true);
  assert.deepEqual(b.actions, [["tab",1], ["window",7]]);
});

test("position changes invalidate a token with or without a move notification", async () => {
  const p = profile();
  await p.pair();
  const old = p.token();
  p.tab.index++;
  await p.native("select", old);
  assert.equal(p.sent.at(-1).ok, false);
  await p.tick();
  assert.notEqual(p.token(), old);
  const moved = p.token();
  p.tabs.onMoved.emit(1);
  await p.native("select", moved);
  assert.equal(p.sent.at(-1).ok, false);
  assert.deepEqual(p.actions, []);
});

test("navigation during digest cannot publish stale data or revive old tokens", async () => {
  const p = profile();
  await p.pair();
  const old = p.token(), digest = p.crypto.subtle.digest;
  let resume;
  p.crypto.subtle.digest = (...args) => new Promise(resolve => { resume = () => resolve(digest(...args)); });
  await p.native("refresh");
  p.tabs.onUpdated.emit(1, {status:"loading"}, p.tab);
  resume();
  await settle();
  assert.equal(p.sent.length, 2);
  p.crypto.subtle.digest = digest;
  await p.tick();
  assert.notEqual(p.token(), old);
  await p.native("select", old);
  assert.equal(p.sent.at(-1).ok, false);
});

test("missing permission and revocation during enumeration stop all publication", async () => {
  const a = profile(), b = profile();
  let reads = 0, resume;
  a.permissions.allowed = false;
  a.windows.getAll = async () => { reads++; return []; };
  await a.pair();
  assert.equal(reads, 0);
  assert.ok(a.port.closed);
  b.tabs.query = () => new Promise(resolve => { resume = resolve; });
  await b.pair();
  b.permissions.onRemoved.emit({permissions:["tabs"]});
  resume([b.tab]);
  await settle();
  assert.ok(b.port.closed);
  assert.deepEqual(b.sent.slice(1), [{op:"revoke"}]);
});

test("a changed page during window restore must not take focus", async () => {
  const p = profile();
  p.win.state = "minimized";
  await p.pair();
  const update = p.windows.update;
  p.windows.update = async (...args) => { await update(...args); p.tab.url += "2"; };
  await p.native("select", p.token());
  assert.equal(p.sent.at(-1).ok, false);
  assert.equal(p.win.focused, false);
});

test("timeout and native host failure revoke the optional permission without querying tabs", async () => {
  for (const failure of ["timeout", "unavailable", "disconnect"]) {
    const p = profile();
    let reads = 0;
    p.tabs.query = async () => { reads++; return []; };
    if (failure === "unavailable") p.runtime.connectNative = () => { throw Error("unavailable"); };
    p.popup("connect");
    if (failure === "disconnect") p.port.onDisconnect.emit();
    await p.tick();
    await p.native("ready");
    assert.equal(reads, 0);
    assert.equal(p.permissions.allowed, false);
    assert.equal(p.tabs.onUpdated.size, 0);
  }
});

test("revocation during activation cannot trigger any follow-up reads or focus", async () => {
  const p = profile();
  await p.pair();
  let resume, reads = 0;
  p.tabs.update = () => new Promise(resolve => { resume = resolve; });
  await p.native("select", p.token());
  p.permissions.onRemoved.emit({permissions:["tabs"]});
  p.tabs.get = async () => { reads++; return p.tab; };
  resume();
  await settle();
  assert.equal(reads, 0);
  assert.equal(p.win.focused, false);
  assert.deepEqual(p.sent.slice(2), [{op:"revoke"}]);
});

test("an incomplete list is marked partial and never keeps omitted tokens", async () => {
  const p = profile();
  await p.pair();
  const old = p.token();
  p.tabs.query = async () => Array.from({length:513}, (_, index) => ({
    ...p.tab, id:index + 2, index
  }));
  await p.native("refresh");
  const snapshot = p.sent.at(-1);
  assert.equal(snapshot.partial, true);
  assert.equal(snapshot.tabs.length, 512);
  assert.equal(new Set(snapshot.tabs.map(t => t.token)).size, 512);
  await p.native("select", old);
  assert.equal(p.sent.at(-1).ok, false);
  assert.deepEqual(p.actions, []);
});

test("late permission approval cannot restart pairing after the popup stops", async () => {
  const p = profile(), form = mountPopup(p);
  let grant;
  p.permissions.request = () => new Promise(resolve => { grant = () => {
    p.permissions.allowed = true; resolve(true);
  }; });
  await settle();
  const submitting = form.submit();
  await form.elements.stop.click();
  grant();
  await submitting;
  await settle();
  assert.equal(p.sent.length, 0);
  assert.equal(p.permissions.allowed, false);
  assert.equal(form.elements.code.value, "");
});

test("a second popup can cancel a pending permission prompt for the current profile", async () => {
  const p = profile(), form = mountPopup(p);
  p.permissions.allowed = false;
  await settle();
  let grant;
  p.permissions.request = () => new Promise(resolve => { grant = resolve; });
  const pending = form.submit();
  const other = mountPopup(p);
  await settle();
  assert.equal(other.elements.stop.hidden, false);
  assert.equal(other.elements.stop.disabled, false);
  assert.equal(other.elements.allow.disabled, true);
  await other.elements.stop.click();
  await settle();
  p.permissions.allowed = true;
  grant(true);
  await pending;
  await settle();
  assert.equal(p.sent.length, 0);
  assert.equal(p.permissions.allowed, false);
  assert.equal(other.elements.stop.hidden, true);
  assert.equal(form.elements.allow.disabled, false);
});

test("a denied first grant re-enables the other popup without showing a stale stop button", async () => {
  const p = profile();
  p.permissions.allowed = false;
  const form = mountPopup(p), other = mountPopup(p);
  let deny;
  p.permissions.request = () => new Promise(resolve => { deny = () => resolve(false); });
  await settle();
  const pending = form.submit();
  await settle();
  assert.equal(other.elements.stop.hidden, false);
  assert.equal(other.elements.allow.disabled, true);
  deny();
  await pending;
  await settle();
  assert.equal(other.elements.stop.hidden, true);
  assert.equal(other.elements.allow.disabled, false);
  assert.equal(p.sent.length, 0);
});

test("popup can release optional permission even if the background script is unavailable", async () => {
  const p = profile(), form = mountPopup(p);
  await settle();
  form.runtime.sendMessage = async () => { throw Error("unavailable"); };
  await form.elements.stop.click();
  assert.equal(p.permissions.allowed, false);
  assert.equal(p.sent.length, 0);
});

test("disconnecting cannot let a late status reply resurrect the connected view", async () => {
  const p = profile();
  await p.pair();
  const form = mountPopup(p);
  await settle();
  const send = form.runtime.sendMessage;
  let finish;
  form.runtime.sendMessage = msg => {
    const result = send(msg);
    if (!finish && msg.op === "status") return new Promise(resolve => { finish = () => resolve(result); });
    return result;
  };
  form.runtime.onMessage.emit({op:"changed"});
  await form.elements.stop.click();
  finish();
  await settle();
  assert.equal(form.elements.pair.hidden, false);
  assert.equal(form.elements.stop.hidden, true);
  assert.equal(p.permissions.allowed, false);
});

test("a stale window focus reply cannot confirm a page that has already navigated", async () => {
  const p = profile();
  await p.pair();
  const get = p.windows.get;
  let finish;
  p.windows.get = id => !p.win.focused ? get(id) : new Promise(resolve => {
    finish = () => resolve({...p.win});
  });
  await p.native("select", p.token());
  p.tabs.onUpdated.emit(1, {status:"loading"}, p.tab);
  finish();
  await settle();
  assert.equal(p.sent.at(-1).op, "activated");
  assert.equal(p.sent.at(-1).ok, false);
});

test("a delayed old activation cannot schedule work on the replacement session", async () => {
  const p = profile();
  await p.pair();
  let finish;
  p.tabs.get = () => new Promise(resolve => { finish = () => resolve({...p.tab}); });
  await p.native("select", p.token());
  p.popup("stop");
  await settle();
  p.permissions.allowed = true;
  const next = {...p.port,onMessage:event(),onDisconnect:event(),closed:false};
  p.runtime.connectNative = () => next;
  p.popup("connect");
  next.onMessage.emit({op:"ready",key});
  await settle();
  const count = p.sent.length;
  assert.equal(p.sent.at(-1).op,"snapshot");
  finish();
  await settle();
  await p.tick();
  assert.equal(p.sent.length, count);
  assert.deepEqual(p.actions, []);
});

test("denied permission clears the code and preserves the refusal without pairing", async () => {
  const p = profile(), form = mountPopup(p);
  p.permissions.allowed = false;
  p.permissions.request = async () => false;
  await settle();
  await form.submit();
  await settle();
  assert.equal(p.sent.length, 0);
  assert.equal(form.elements.code.value, "");
  assert.match(form.elements.status.textContent, /未授权/);
  assert.equal(form.elements.stop.hidden, true);
  assert.equal(form.elements.allow.disabled, false);
});

test("the popup pairs once and retries a failed permission release without reconnecting", async () => {
  const p = profile(), form = mountPopup(p);
  p.permissions.request = async () => true;
  await settle();
  await Promise.all([form.submit(), form.submit()]);
  assert.equal(p.sent.length, 1);
  assert.equal(p.sent[0].protocol, 3);
  await p.native("ready");
  assert.equal(form.elements.pair.hidden, true);
  assert.equal(form.elements.stop.hidden, false);
  const remove = p.permissions.remove;
  p.permissions.remove = async () => { throw Error("denied"); };
  await form.elements.stop.click();
  await settle();
  assert.equal(p.port.closed, true);
  assert.equal(form.elements.stop.hidden, false);
  assert.equal(form.elements.stop.disabled, false);
  assert.match(form.elements.status.textContent, /重试/);
  p.permissions.remove = remove;
  await form.elements.stop.click();
  await settle();
  assert.equal(p.permissions.allowed, false);
  assert.equal(form.elements.stop.hidden, true);
  assert.deepEqual(p.sent.at(-1), {op:"revoke"});
});

test("a delayed approval from a stale popup cannot revoke a replacement connection", async () => {
  const p = profile(), form = mountPopup(p);
  let grant;
  p.permissions.request = () => new Promise(resolve => { grant = resolve; });
  await settle();
  const pending = form.submit();
  p.popup("stop");
  await settle();
  p.permissions.allowed = true;
  await p.pair();
  const current = p.token();
  grant(true);
  await pending;
  await settle();
  assert.equal(p.permissions.allowed, true);
  assert.equal(p.port.closed, false);
  await p.native("select", current);
  assert.equal(p.sent.at(-1).ok, true);
});

test("late connect messages never bypass a pending or completed disconnect", async () => {
  const p = profile();
  const attempt = p.popup("status").attempt;
  let finish;
  const remove = p.permissions.remove;
  p.permissions.remove = () => new Promise(resolve => { finish = resolve; });
  p.popup("stop");
  p.request({op:"connect", attempt, code});
  assert.equal(p.sent.length, 0);
  p.permissions.remove = remove;
  finish();
  await settle();
  p.permissions.allowed = true;
  p.request({op:"connect", attempt, code});
  await settle();
  assert.equal(p.sent.length, 0);
  assert.equal(p.permissions.allowed, false);
});

test("identical titles and URLs across windows keep separate targets through detach and replacement", async () => {
  for (const ua of ["Chrome/", "Chrome/ Edg/", "Firefox/"]) {
    const p = profile(ua);
    const wins = [p.win, {...p.win, id:8}, {...p.win, id:9, type:"popup"}];
    const rows = [p.tab, {...p.tab, id:2, windowId:8}, {...p.tab, id:3, windowId:9}];
    p.windows.getAll = async () => wins;
    p.windows.get = async id => ({...wins.find(w => w.id === id)});
    p.windows.update = async (id, patch) => {
      p.actions.push(["window",id]);
      Object.assign(wins.find(w => w.id === id), patch);
    };
    p.tabs.query = async ({windowId}) => rows.filter(t => t.windowId === windowId).map(t => ({...t}));
    p.tabs.get = async id => ({...rows.find(t => t.id === id)});
    p.tabs.update = async (id, patch) => {
      p.actions.push(["tab",id]);
      Object.assign(rows.find(t => t.id === id), patch);
    };
    await p.pair();
    const list = () => p.sent.findLast(m => m.op === "snapshot").tabs;
    assert.deepEqual(list().map(t => t.window), [7,8]);
    const [first, second] = list();
    assert.notEqual(first.token, second.token);
    await p.native("select", second.token);
    assert.equal(p.sent.at(-1).ok, true);
    assert.deepEqual(p.actions, [["tab",2],["window",8]]);
    p.tabs.onDetached.emit(2);
    Object.assign(rows[1], {windowId:7,index:1});
    p.tabs.onAttached.emit(2);
    await p.native("select", second.token);
    assert.equal(p.sent.at(-1).ok, false);
    await p.tick();
    assert.equal(list()[0].token, first.token);
    const moved = list()[1];
    assert.notEqual(moved.token, second.token);
    assert.equal(moved.position, 2);
    rows[1].id = 4;
    p.tabs.onReplaced.emit(4,2);
    await p.native("select", moved.token);
    assert.equal(p.sent.at(-1).ok, false);
    await p.tick();
    assert.deepEqual(p.actions, [["tab",2],["window",8]]);
    await p.native("select", list()[1].token);
    assert.equal(p.sent.at(-1).ok, true);
    assert.deepEqual(p.actions.slice(-2), [["tab",4],["window",7]]);
    assert.equal(rows.length, 3);
  }
});

test("multibyte captions respect the native byte limit and omit full URLs", async () => {
  const p = profile();
  const title = "https://example.org/private?q=text " + "🌐".repeat(220);
  p.tabs.query = async () => Array.from({length:512}, (_, index) =>
    ({...p.tab,id:index+1,index,title}));
  await p.pair();
  const message = p.sent.at(-1);
  assert.equal(message.partial,true);
  assert.ok(message.tabs.length > 0 && message.tabs.length < 512);
  assert.ok(new TextEncoder().encode(JSON.stringify(message)).length <= 248 * 1024);
  assert.equal(JSON.stringify(message).includes("/private"),false);
  assert.ok(message.tabs.every(t => Array.from(t.title).length === 180));
});

test("only the trusted key survives a restart and transient host failures", async () => {
  for (const ua of ["Chrome/", "Chrome/ Edg/", "Firefox/"]) {
    const p = profile(ua);
    await p.pair();
    assert.deepEqual(p.data, {flowgoKey:key});
    const next = profile(ua, p.data);
    await settle();
    assert.deepEqual(next.sent, [{code:key, browser:p.sent[0].browser, protocol:3}]);
    assert.equal(next.tabs.onUpdated.size, 0);
    await next.native("ready");
    assert.notEqual(next.token(), p.token());
    next.port.onDisconnect.emit();
    assert.equal(next.tabs.onUpdated.size, 0);
    assert.equal(next.permissions.allowed, true);
    assert.equal(next.data.flowgoKey, key);
    assert.equal(next.popup("status").attempt, null);
    next.popup("connect");
    assert.equal(next.data.flowgoKey, key);
    next.alarms.onAlarm.emit({name:next.alarms.name});
    await settle();
    assert.equal(next.sent.at(-1).code, key);
    await next.native("ready");
    await next.native("revoke");
    assert.deepEqual(next.data, {});
    assert.equal(next.permissions.allowed, false);
    next.runtime.onStartup.emit();
    await settle();
    assert.equal(next.popup("status").connected, false);
  }
});

test("stop and missing permission prevent stale startup or alarm callbacks reconnecting", async () => {
  for (const stop of [true, false]) {
    const p = profile("Chrome/", {flowgoKey:key});
    if (stop) p.popup("stop");
    else p.permissions.allowed = false;
    await settle();
    p.alarms.onAlarm.emit({name:"flowgo-reconnect"});
    await settle();
    assert.deepEqual(p.sent, []);
    assert.deepEqual(p.data, {});
  }
});

test("a short code never becomes a persistent credential", async () => {
  const p = profile();
  p.popup("connect");
  p.port.onMessage.emit({op:"ready",key:code});
  await settle();
  assert.deepEqual(p.data, {});
  assert.equal(p.permissions.allowed, false);
  assert.equal(p.sent.length, 1);
});
