(() => {
"use strict";
const $ = (s, el = document) => el.querySelector(s);
const $$ = (s, el = document) => [...el.querySelectorAll(s)];

/* ---------- 示例文件 ---------- */
const KB = 1024, MB = KB * KB, GB = MB * KB, DAY = 864e5;
const SIZES = [
  [/^(iso|wim)$/, 4 * GB, 7 * GB], [/^vhdx$/, 18 * GB, 60 * GB], [/^(mkv|mov)$/, 300 * MB, 4 * GB],
  [/^mp4$/, 90 * MB, 3 * GB], [/^(bak|safetensors)$/, 200 * MB, 9 * GB], [/^(zip|7z|rar|psd|prproj)$/, 8 * MB, 900 * MB],
  [/^(exe|msi|cab|jar)$/, 2 * MB, 140 * MB], [/^(pdf|pptx|ai|nef|tif|wav|flac|dat|dmp|mp3|m4a|heic|epub)$/, 700 * KB, 48 * MB],
  [/^(dll|ttf|ttc|jpg|png|docx|xlsx|dwg|vsdx|fig)$/, 40 * KB, 6 * MB]
];
const hash = s => { let h = 2166136261; for (const c of s) h = Math.imul(h ^ c.codePointAt(0), 16777619); return (h ^ h >>> 13) >>> 0; };
const midnight = new Date().setHours(0, 0, 0, 0);
const files = [], folders = [];
const seen = new Set();
for (const [dir, names] of window.FLOWGO_FILES) {
  const parts = dir.split("\\");
  for (let i = 1; i < parts.length; i++) {
    const path = parts.slice(0, i + 1).join("\\");
    if (seen.has(path)) continue;
    seen.add(path);
    folders.push({ name: parts[i], dir: parts.slice(0, i).join("\\") + (i === 1 ? "\\" : ""), folder: true, ext: "", size: 0, time: midnight - hash(path) % 300 * DAY });
  }
  for (const name of names.split("/")) {
    const h = hash(dir + name), dot = name.lastIndexOf("."), ext = dot > 0 ? name.slice(dot + 1).toLowerCase() : "";
    const [, lo, hi] = SIZES.find(([re]) => re.test(ext)) || [0, 200, 90 * KB];
    const stamp = name.match(/(20\d\d)-?([01]\d)-?([0-3]\d)/);
    files.push({
      name, dir, ext, size: Math.round(lo * Math.pow(hi / lo, h % 997 / 997)),
      time: stamp ? new Date(+stamp[1], stamp[2] - 1, +stamp[3], 9 + h % 9, h % 60).getTime()
        : midnight - (h % 6 ? h % 640 : h % 9) * DAY + h % 40000 * 1000
    });
  }
}
const showSize = n => n >= GB ? (n / GB).toFixed(1) + " GB" : n >= MB ? (n / MB).toFixed(1) + " MB" : Math.max(1, Math.round(n / KB)) + " KB";
const showDate = t => { const d = new Date(t); return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`; };

/* ---------- 拼音 ---------- */
const PY = {};
for (const m of (window.FLOWGO_PINYIN || "").matchAll(/([a-z]+)([^a-z]+)/g)) for (const c of m[2]) PY[c] = m[1];
function spell(name, initials) {
  let text = ""; const map = [];
  [...name].forEach((c, i) => { for (const l of PY[c] ? (initials ? PY[c][0] : PY[c]) : c.toLowerCase()) { text += l; map.push(i); } });
  return { text, map };
}
function pinyinHit(name, word, initials) {
  const { text, map } = spell(name, initials), at = text.indexOf(word);
  return at >= 0 && /[\u4e00-\u9fff]/.test(name.slice(map[at], map[at + word.length - 1] + 1));
}

/* ---------- 查询语法 ---------- */
const UNIT = { "": 1, b: 1, kb: KB, k: KB, mb: MB, m: MB, gb: GB, g: GB, tb: GB * KB };
const bytes = s => { const m = s.toLowerCase().match(/^([\d.]+)\s*([kmgt]?b?)$/); return m && m[2] in UNIT ? m[1] * UNIT[m[2]] : NaN; };
const escape = s => s.replace(/[.+^${}()|[\]\\]/g, "\\$&");
class Hint extends Error {}

function matcher(raw) {
  const word = raw.replace(/"/g, ""), low = word.toLowerCase();
  const key = low.match(/^([a-z]+):/)?.[1], rest = key ? word.slice(key.length + 1) : word, arg = rest.toLowerCase();
  if (/^@[a-z]$/.test(low)) return f => f.dir.toLowerCase().startsWith(low[1]);
  switch (key) {
    case "ext": { const set = arg.split(/[;,]/).filter(Boolean); return f => !f.folder && set.includes(f.ext); }
    case "size": {
      const m = arg.match(/^(>=|<=|>|<|=)?(.+)$/); if (!m) return () => false;
      const range = m[2].split(".."), a = bytes(range[0]), b = bytes(range[1] || "");
      if (Number.isNaN(a)) throw new Hint("大小写成 size:>1gb 或 size:<500kb 这样");
      const ok = range[1] ? n => n >= a && n <= b : { ">": n => n > a, ">=": n => n >= a, "<": n => n < a, "<=": n => n <= a }[m[1]] || (n => Math.abs(n - a) < a * .02);
      return f => !f.folder && ok(f.size);
    }
    case "dm": {
      const days = { today: 0, yesterday: 1, week: 6, thisweek: 6, last7days: 6, month: 29, last30days: 29, year: 364 }[arg];
      if (days === undefined) throw new Hint("日期可以写 today、yesterday、last7days、last30days");
      const from = midnight - days * DAY, to = arg === "yesterday" ? midnight : Infinity;
      return f => f.time >= from && f.time < to;
    }
    case "regex": { let re; try { re = new RegExp(rest); } catch { throw new Hint("正则还没写完整"); } return f => !!rest && re.test(f.name); }
    case "py": return f => !!arg && pinyinHit(f.name, arg, false);
    case "pysx": return f => !!arg && pinyinHit(f.name, arg, true);
    case "case": return f => !!rest && f.name.includes(rest);
    case "path": return f => (f.dir + "\\" + f.name).toLowerCase().includes(arg);
    case "folder": { const m = arg ? matcher(rest) : () => true; return f => f.folder && m(f); }
    case "file": { const m = arg ? matcher(rest) : () => true; return f => !f.folder && m(f); }
  }
  if (/[*?]/.test(low)) {
    const re = new RegExp("^" + escape(low).replace(/\*/g, ".*").replace(/\?/g, ".") + "$");
    return f => re.test(f.name.toLowerCase());
  }
  if (low.includes("\\")) return f => (f.dir + "\\" + f.name).toLowerCase().includes(low);
  return f => f.name.toLowerCase().includes(low);
}
function compile(q) {
  const terms = (q.replace(/\s*\|\s*/g, "|").match(/(?:"[^"]*"?|\S)+/g) || []).map(t => {
    const not = t.length > 1 && t[0] === "!";
    return { not, any: (/^regex:/i.test(t) ? [t] : (not ? t.slice(1) : t).split("|")).filter(Boolean).map(matcher) };
  }).filter(t => t.any.length);
  return f => terms.length > 0 && terms.every(t => t.any.some(m => m(f)) !== t.not);
}

/* ---------- 直接得出结果的输入 ---------- */
const FN = { sqrt: Math.sqrt, abs: Math.abs, round: Math.round, floor: Math.floor, ceil: Math.ceil, sin: Math.sin, cos: Math.cos, tan: Math.tan, log: Math.log10, ln: Math.log, exp: Math.exp };
function calculate(src) {
  let i = 0, ops = 0;
  const s = src.replace(/\s+/g, "").replace(/×/g, "*").replace(/÷/g, "/").toLowerCase();
  const eat = c => s[i] === c && ++i;
  const sum = () => { let v = product(); for (;;) { if (eat("+")) { ops++; v += product(); } else if (eat("-")) { ops++; v -= product(); } else return v; } };
  const product = () => { let v = unary(); for (;;) { if (eat("*")) { ops++; v *= unary(); } else if (eat("/")) { ops++; v /= unary(); } else if (eat("%")) { ops++; v %= unary(); } else return v; } };
  const unary = () => eat("-") ? -unary() : eat("+") ? unary() : power();
  const power = () => { const b = atom(); if (eat("^")) { ops++; return Math.pow(b, unary()); } return b; };
  const atom = () => {
    if (eat("(")) { const v = sum(); if (!eat(")")) throw 0; return v; }
    let m = s.slice(i).match(/^(0x[\da-f]+|0b[01]+|0o[0-7]+|\d+\.?\d*|\.\d+)/);
    if (m) { i += m[0].length; return Number(m[0]); }
    m = s.slice(i).match(/^[a-z]+/);
    if (!m) throw 0;
    i += m[0].length;
    if (m[0] === "pi") return Math.PI;
    if (!FN[m[0]] || !eat("(")) throw 0;
    const v = sum(); if (!eat(")")) throw 0;
    ops++; return FN[m[0]](v);
  };
  try { const v = sum(); return i === s.length && ops && Number.isFinite(v) ? +v.toPrecision(12) : null; } catch { return null; }
}
const ZONES = {
  "Asia/Shanghai": "beijing 北京 shanghai 上海 china 中国 shenzhen 深圳 guangzhou 广州", "Asia/Hong_Kong": "hongkong hk 香港", "Asia/Taipei": "taipei 台北",
  "Asia/Tokyo": "tokyo 东京 japan 日本 jst", "Asia/Seoul": "seoul 首尔 korea 韩国", "Asia/Singapore": "singapore 新加坡 sg", "Asia/Kolkata": "delhi 新德里 india 印度",
  "Asia/Dubai": "dubai 迪拜", "Europe/London": "london 伦敦 uk 英国", "Europe/Paris": "paris 巴黎 france 法国", "Europe/Berlin": "berlin 柏林 germany 德国",
  "Europe/Moscow": "moscow 莫斯科", "America/New_York": "newyork ny nyc 纽约 est", "America/Chicago": "chicago 芝加哥", "America/Los_Angeles": "losangeles la 洛杉矶 sf 旧金山 seattle 西雅图 pst",
  "Australia/Sydney": "sydney 悉尼", "UTC": "utc gmt z 世界时"
};
const LOCAL = Intl.DateTimeFormat().resolvedOptions().timeZone;
const findZone = t => { const k = t.toLowerCase().replace(/时间$/, "").replace(/\s+/g, ""); return !k || k === "本地" || k === "local" ? LOCAL : Object.keys(ZONES).find(z => ZONES[z].split(" ").includes(k)); };
function wall(ms, zone) {
  const p = {};
  for (const { type, value } of new Intl.DateTimeFormat("en-US", { timeZone: zone, hourCycle: "h23", year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", second: "2-digit" }).formatToParts(ms)) p[type] = value;
  const asUtc = Date.UTC(p.year, p.month - 1, p.day, p.hour, p.minute, p.second);
  return { text: `${p.year}-${p.month}-${p.day} ${p.hour}:${p.minute}:${p.second}`, off: Math.round((asUtc - Math.floor(ms / 1000) * 1000) / 6e4), day: new Date(asUtc).getUTCDay() };
}
function clockItem(ms, zone, label) {
  const w = wall(ms, zone), diff = (w.off - wall(ms, LOCAL).off) / 60, a = Math.abs(w.off);
  const utc = `UTC${w.off < 0 ? "-" : "+"}${String(a / 60 | 0).padStart(2, "0")}:${String(a % 60).padStart(2, "0")}`;
  return { title: w.text, sub: `${label}，星期${"日一二三四五六"[w.day]}，${utc}，${diff ? `比本地${diff > 0 ? "快" : "慢"} ${Math.abs(diff)} 小时` : "与本地相同"}`, icon: "clock", copy: w.text };
}
const LENGTH = { km: 1000, m: 1, cm: .01, mm: .001, mi: 1609.344, ft: .3048, in: .0254 };
const MASS = { kg: 1000, g: 1, mg: .001, lb: 453.59237, oz: 28.349523125 };
const DATA = { tb: GB * KB, gb: GB, mb: MB, kb: KB, b: 1 };
const WEB = { g: "Google", bd: "百度", bing: "必应", gh: "GitHub", wiki: "维基百科" };
const b64 = s => btoa(String.fromCharCode(...new TextEncoder().encode(s)));

function direct(q) {
  const t = q.trim(); let m;
  if (!t) return [];
  const calc = (title, sub, icon = "calc") => ({ title, sub, icon, copy: title, kind: "计算结果" });
  if (/^(now|time|时间)$/i.test(t)) {
    const n = Date.now(), iso = new Date(n).toISOString();
    return [clockItem(n, LOCAL, "本地时间"), { title: iso.slice(0, 19).replace("T", " ") + " UTC", sub: "UTC", icon: "clock" }, { title: String(n / 1000 | 0), sub: "秒级时间戳", icon: "clock" }, { title: String(n), sub: "毫秒时间戳", icon: "clock" }, { title: iso, sub: "ISO 8601", icon: "clock" }]
      .map(r => ({ copy: r.title, kind: "时间", ...r }));
  }
  if ((m = t.match(/^(?:now|time|时间)\s+(?:in\s+)?(.+)$/i)) && findZone(m[1])) return [{ ...clockItem(Date.now(), findZone(m[1]), m[1]), kind: "时间" }];
  if ((m = t.match(/^(\d{1,2})(?::(\d{2}))?\s*(am|pm)?\s*(.*?)\s*(?:\bto\b|\bin\b|转换?到?|到)\s*(.+)$/i)) && +m[1] < 24 && (m[2] || m[3]) && findZone(m[4]) && findZone(m[5])) {
    const h = m[3] ? m[1] % 12 + (m[3].toLowerCase() === "pm" ? 12 : 0) : +m[1], from = findZone(m[4]);
    const today = wall(Date.now(), from).text.split(" ")[0].split("-");
    const guess = Date.UTC(today[0], today[1] - 1, today[2], h, +(m[2] || 0));
    return [{ ...clockItem(guess - wall(guess, from).off * 6e4, findZone(m[5]), m[5]), kind: "时间" }];
  }
  if ((m = t.match(/^(0x[\da-f]+|0b[01]+|0o[0-7]+|\d+)\s*(?:to|in|转|->)\s*(hex|bin|oct|dec|十六进制|二进制|八进制|十进制)$/i))) {
    const n = Number(m[1]), k = { hex: 0, 十六进制: 0, bin: 1, 二进制: 1, oct: 2, 八进制: 2, dec: 3, 十进制: 3 }[m[2].toLowerCase()];
    return [calc(["0x" + n.toString(16).toUpperCase(), "0b" + n.toString(2), "0o" + n.toString(8), String(n)][k], ["十六进制", "二进制", "八进制", "十进制"][k])];
  }
  if ((m = t.match(/^([\d.]+)\s*([a-z]+)\s*(?:to|in|转|->)\s*([a-z]+)$/i))) {
    const a = m[2].toLowerCase(), b = m[3].toLowerCase(), g = [LENGTH, MASS, DATA].find(u => a in u && b in u);
    if (g) return [calc(`${+(m[1] * g[a] / g[b]).toPrecision(10)} ${b}`, `${m[1]} ${a} 换成 ${b}`)];
    if ((a === "c" && b === "f") || (a === "f" && b === "c")) return [calc(`${+(a === "c" ? m[1] * 1.8 + 32 : (m[1] - 32) / 1.8).toPrecision(6)} ${b.toUpperCase()}`, "温度换算")];
  }
  if ((m = t.match(/^#([\da-f]{6}|[\da-f]{3})$/i))) {
    const [r, g, b] = (m[1].length === 3 ? [...m[1]].map(c => c + c) : m[1].match(/../g)).map(x => parseInt(x, 16));
    const hi = Math.max(r, g, b) / 255, lo = Math.min(r, g, b) / 255, d = hi - lo, l = (hi + lo) / 2;
    const h = !d ? 0 : hi === r / 255 ? ((g - b) / 255 / d + 6) % 6 : hi === g / 255 ? (b - r) / 255 / d + 2 : (r - g) / 255 / d + 4;
    return [{ ...calc(`rgb(${r}, ${g}, ${b})`, "RGB"), tint: t }, { ...calc(`hsl(${Math.round(h * 60)}, ${Math.round(d ? d / (1 - Math.abs(2 * l - 1)) * 100 : 0)}%, ${Math.round(l * 100)}%)`, "HSL"), tint: t }];
  }
  if ((m = t.match(/^(?:b64|base64)\s+(.+)$/i))) {
    const out = [{ ...calc(b64(m[1]), "Base64 编码", "pen"), kind: "编码" }];
    try { const d = new TextDecoder("utf-8", { fatal: true }).decode(Uint8Array.from(atob(m[1]), c => c.charCodeAt(0))); if (d) out.push({ ...calc(d, "Base64 解码", "pen"), kind: "编码" }); } catch { /* 不是 Base64 */ }
    return out;
  }
  if ((m = t.match(/^url\s+(.+)$/i))) return [{ ...calc(encodeURIComponent(m[1]), "URL 编码", "pen"), kind: "编码" }];
  if ((m = t.match(/^json\s+(.+)$/i))) { try { return [{ ...calc(JSON.stringify(JSON.parse(m[1])), "压缩后的 JSON", "pen"), kind: "编码" }]; } catch { return []; } }
  if (/^(uuid|guid)$/i.test(t)) {
    const id = "10000000-1000-4000-8000-100000000000".replace(/[018]/g, c => (+c ^ crypto.getRandomValues(new Uint8Array(1))[0] & 15 >> +c / 4).toString(16));
    return [[id, "UUID v4，每次输入都会重新生成"], [id.toUpperCase(), "大写"], [id.replace(/-/g, ""), "无连字符"]].map(([a, b]) => ({ ...calc(a, b, "pen"), kind: "生成" }));
  }
  if ((m = t.match(/^(sha1|sha256)\s+(.+)$/i)) && crypto.subtle) return [{ kind: "摘要", icon: "pen", sub: m[1].toUpperCase().replace("SHA", "SHA-"), later: crypto.subtle.digest(m[1].toLowerCase() === "sha1" ? "SHA-1" : "SHA-256", new TextEncoder().encode(m[2])).then(b => [...new Uint8Array(b)].map(x => x.toString(16).padStart(2, "0")).join("")) }];
  if ((m = t.match(/^(g|bd|bing|gh|wiki)\s+(.+)$/i))) return [{ title: m[2], sub: `用${WEB[m[1].toLowerCase()].replace(/^(?=[A-Z])/, " ").replace(/([a-z])$/, "$1 ")}搜索`, icon: "globe", kind: "网页搜索", act: "打开浏览器搜索" }];
  const v = /^=?[\d(.\-a-z]/i.test(t) && !/^\d{4}-\d|^\d+(-\d+){2,}$/.test(t) ? calculate(t.replace(/^=/, "")) : null;
  if (v !== null) {
    const extra = Number.isInteger(v) && v >= 0 && v < 2 ** 32 ? `，0x${v.toString(16).toUpperCase()}，0b${v.toString(2)}` : "";
    return [calc(String(v), `= ${v.toLocaleString("en-US", { maximumFractionDigits: 10 })}${extra}，回车复制`)];
  }
  return [];
}

function search(q, tab) {
  const t = q.trim(), out = { rows: [], files: 0, folders: 0, hint: "" };
  if (!t) return out;
  const low = t.toLowerCase(), quick = direct(t), plain = !/[:*?|!"\\@]/.test(t);
  const named = list => plain ? list.filter(([name, alias]) => name.toLowerCase().includes(low) || alias.split(" ").some(a => a.startsWith(low))) : [];
  const apps = named(window.FLOWGO_APPS).sort((a, b) => b[1].split(" ").includes(low) - a[1].split(" ").includes(low)).map(([title, , color]) => ({ title, letter: title[0], color, kind: "应用", act: "打开它" }));
  const settings = named(window.FLOWGO_SETTINGS).map(([title]) => ({ title, icon: "gear", kind: "设置", act: "打开这一页" }));
  let found = [];
  if (!quick.length || plain) try {
    const test = compile(t), bySize = /(^|\s)size:/i.test(t), byDate = /(^|\s)dm:/i.test(t);
    found = [...folders, ...files].filter(test);
    if (bySize) found.sort((a, b) => b.size - a.size);
    else if (byDate) found.sort((a, b) => b.time - a.time);
    else found.sort((a, b) => !!b.folder - !!a.folder || b.name.toLowerCase().startsWith(low) - a.name.toLowerCase().startsWith(low));
    found = found.map(f => ({ title: f.name, sub: f.dir, icon: f.folder ? "folder" : "file", kind: f.folder ? "文件夹" : bySize ? showSize(f.size) : byDate ? showDate(f.time) : "文件", isFolder: f.folder, act: "打开它" }));
  } catch (e) { if (!(e instanceof Hint)) throw e; out.hint = e.message; }
  const dirs = found.filter(r => r.isFolder), docs = found.filter(r => !r.isFolder);
  out.files = docs.length; out.folders = dirs.length;
  out.rows = { app: apps, folder: dirs, file: docs, setting: settings }[tab] || [...quick, ...apps, ...settings.slice(0, 3), ...dirs.slice(0, 2), ...docs, ...dirs.slice(2)];
  return out;
}

/* ---------- 启动器 ---------- */
let serial = 0;
const TABS = [["all", "全部"], ["app", "应用"], ["folder", "文件夹"], ["file", "文件"], ["setting", "设置"]];
const TRY = ["dll", "合同 ext:pdf", "size:>1gb", "pysx:xm", "1+2*3", "10:00 utc to 上海"];
const make = (tag, cls, text) => { const e = document.createElement(tag); if (cls) e.className = cls; if (text !== undefined) e.textContent = text; return e; };
const icon = id => { const s = document.createElementNS("http://www.w3.org/2000/svg", "svg"), u = document.createElementNS("http://www.w3.org/2000/svg", "use"); s.setAttribute("class", "ic"); s.setAttribute("aria-hidden", "true"); u.setAttribute("href", "#i-" + id); s.append(u); return s; };

class Launcher {
  constructor(root, { chips } = {}) {
    const id = "lx" + ++serial;
    Object.assign(this, { root, id, rows: +root.dataset.rows, tab: "all", at: 0, top: 0, result: { rows: [] } });
    root.textContent = "";
    const bar = make("div", "lx-bar");
    this.input = make("input");
    Object.assign(this.input, { type: "text", placeholder: "搜索应用、文件或命令", autocomplete: "off", spellcheck: false, id: id + "-in", enterKeyHint: "go" });
    for (const [k, v] of Object.entries({ role: "combobox", "aria-label": "试用 flowGo 搜索", "aria-expanded": "false", "aria-controls": id + "-list", "aria-autocomplete": "list", autocapitalize: "off" })) this.input.setAttribute(k, v);
    this.wipe = make("button", "lx-x"); this.wipe.type = "button"; this.wipe.setAttribute("aria-label", "清空"); this.wipe.append(icon("close")); this.wipe.hidden = true;
    bar.append(icon("search"), this.input, this.wipe);
    const tabs = make("div", "lx-tabs"); tabs.setAttribute("role", "group"); tabs.setAttribute("aria-label", "只看一类结果");
    this.tabs = TABS.map(([key, label]) => { const b = make("button", "", label); b.type = "button"; b.setAttribute("aria-pressed", key === "all"); b.onclick = () => { this.tab = key; this.tabs.forEach(x => x.setAttribute("aria-pressed", x === b)); this.run(); this.input.focus({ preventScroll: true }); }; tabs.append(b); return b; });
    this.list = make("ul", "lx-list"); this.list.id = id + "-list"; this.list.setAttribute("role", "listbox"); this.list.setAttribute("aria-label", "搜索结果");
    this.status = make("p", "lx-status"); this.status.setAttribute("aria-live", "polite");
    root.append(bar, tabs, this.list, this.status);
    if (chips) {
      const row = make("div", "lx-try"); row.append(make("span", "", "试试"));
      for (const q of TRY) { const b = make("button", "", q); b.type = "button"; b.onclick = () => { this.set(q); if (matchMedia("(hover: hover)").matches) this.input.focus({ preventScroll: true }); }; row.append(b); }
      root.append(row);
    }
    this.input.addEventListener("input", () => { this.run(); });
    this.input.addEventListener("keydown", e => this.key(e));
    this.wipe.onclick = () => { this.set(""); this.input.focus({ preventScroll: true }); };
    this.run();
  }
  set(q) { this.input.value = q; this.run(); }
  run() {
    const q = this.input.value;
    this.result = search(q, this.tab); this.at = this.top = 0;
    this.wipe.hidden = !q;
    this.draw();
    const { files: n, folders: d, hint, rows } = this.result;
    this.status.textContent = hint || (!q.trim() ? `这里有 ${files.length} 个虚构文件，随便输点什么` : n + d ? `命中 ${n + d} 个文件和文件夹` : rows.length ? "这一条直接给结果，不用搜文件" : "没有找到。换个词，或者去掉一个条件");
  }
  draw() {
    const { rows } = this.result;
    this.list.textContent = "";
    rows.slice(this.top, this.top + this.rows).forEach((r, k) => {
      const i = this.top + k, li = make("li", "row" + (i === this.at ? " on" : "")); li.id = `${this.id}-o${i}`; li.setAttribute("role", "option"); li.setAttribute("aria-selected", i === this.at);
      const tile = make("span", "tile t-" + (r.letter ? "app" : r.icon), r.letter);
      if (r.letter || r.tint) tile.style.background = r.color || r.tint; if (!r.letter && !r.tint) tile.append(icon(r.icon));
      const text = make("span", "row-t"), title = make("b", "", r.title || "正在计算"); text.append(title);
      r.later?.then(v => { r.title = r.copy = v; title.textContent = v; });
      if (r.sub) text.append(make("small", "", r.sub));
      li.append(tile, text);
      if (i === 0) li.append(make("span", "row-best", "最佳匹配")); else li.append(make("span", "row-k", r.kind));
      if (i === this.at) li.append(make("kbd", "row-enter", "Enter"));
      li.onclick = () => { this.at = i; this.draw(); this.go(); };
      this.list.append(li);
    });
    this.input.setAttribute("aria-expanded", rows.length > 0);
    if (rows.length) this.input.setAttribute("aria-activedescendant", `${this.id}-o${this.at}`); else this.input.removeAttribute("aria-activedescendant");
  }
  key(e) {
    const n = this.result.rows.length;
    if (e.isComposing) return;
    if ((e.key === "ArrowDown" || e.key === "ArrowUp") && n) {
      e.preventDefault();
      this.at = (this.at + (e.key === "ArrowDown" ? 1 : n - 1)) % n;
      if (this.at < this.top) this.top = this.at; else if (this.at >= this.top + this.rows) this.top = this.at - this.rows + 1;
      this.draw();
    } else if (e.key === "Enter" && n) { e.preventDefault(); this.go(); }
    else if (e.key === "Escape" && this.input.value && !this.root.closest("dialog")) { this.set(""); }
  }
  async go() {
    const r = this.result.rows[this.at];
    if (!r) return;
    if (r.copy) {
      try { await navigator.clipboard.writeText(r.copy); this.status.textContent = `已复制 ${r.copy}`; } catch { this.status.textContent = "浏览器不让复制，可以手动选中"; }
    } else if (r.act) this.status.textContent = `这里只是演示。装好后按 Enter 会${r.act}`;
  }
}

const hero = new Launcher($("#hero-lx"), { chips: true });
/* 进来先看到「合同」的结果，稍后补上 ext:pdf，结果跟着收窄 */
const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
hero.set(still ? "合同 ext:pdf" : "合同");
if (!still) setTimeout(() => { if (hero.input.value === "合同" && document.activeElement !== hero.input) hero.set("合同 ext:pdf"); }, 1100);

const clock = $("#clock");
function tick() {
  const d = new Date();
  clock.textContent = "";
  clock.append(d.toLocaleTimeString("zh-CN", { hour: "2-digit", minute: "2-digit" }), make("br"), d.toLocaleDateString("zh-CN"));
  setTimeout(tick, 60100 - d % 60000);
}
tick();

/* ---------- 用法 ---------- */
const bench = new Launcher($("#try-lx")), uses = $$("#menu button");
function use(b) { uses.forEach(x => x.parentNode.classList.toggle("on", x === b)); bench.set(b.textContent); }
use(uses[2]);
$("#menu").addEventListener("click", e => {
  const b = e.target.closest("button");
  if (b) if (bench.root.offsetParent) use(b); else open(b.textContent);
});

/* ---------- 浮层 ---------- */
const float = $("#float"), pop = new Launcher($("#float-lx"));
function open(q) { pop.set(q); if (!float.open) float.showModal(); pop.input.focus(); pop.input.setSelectionRange(q.length, q.length); }
float.addEventListener("click", e => { if (e.target === float) float.close(); });
addEventListener("keydown", e => {
  if (e.defaultPrevented || e.isComposing || float.open) return;
  const typing = /^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement?.tagName || "");
  if ((e.key === "/" && !typing && !e.ctrlKey && !e.metaKey && !e.altKey) || (e.key.toLowerCase() === "k" && (e.ctrlKey || e.metaKey))) { e.preventDefault(); open(""); }
});

/* ---------- 对 Agent 说的话 ---------- */
const asks = $$("#talk [role=tab]"), verdict = $("#verdict"), box = $("#side-5"), waiting = verdict.textContent;
let timer = 0;
function decide(text) { clearInterval(timer); timer = 0; box.hidden = true; verdict.textContent = text; }
function ask(b, focus) {
  asks.forEach(x => { const on = x === b; x.setAttribute("aria-selected", on); x.tabIndex = on ? 0 : -1; for (const id of ["ans", "side"]) $(`#${id}-${x.id.slice(4)}`).hidden = !on; });
  if (focus) b.focus();
  clearInterval(timer);
  if (b.id === "ask-5") {
    let left = 30; box.hidden = false; verdict.textContent = waiting; $("#left").textContent = left;
    timer = setInterval(() => { $("#left").textContent = --left; if (left <= 0) decide("30 秒没有确认，flowGo 已经拒绝，什么都没改。想再看一次，就点别的标签再点回来。"); }, 1000);
  }
}
asks.forEach((b, i) => {
  b.onclick = () => ask(b);
  b.onkeydown = e => { const d = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 }[e.key]; if (d) { e.preventDefault(); ask(asks[(i + d + asks.length) % asks.length], true); } };
});
box.onclick = e => { const a = e.target.dataset.answer; if (a) decide(a === "yes" ? "好了，输 wx 就能打开微信。" : "你拒绝了这次修改，别名没有变。"); };

/* ---------- 主题与复制 ---------- */
$("#theme").onclick = () => { const t = document.documentElement.dataset.theme === "dark" ? "light" : "dark"; document.documentElement.dataset.theme = t; try { localStorage.setItem("flowgo-theme", t); } catch { /* 隐私模式 */ } };
$$("[data-copy]").forEach(b => b.onclick = async () => {
  const label = $("span", b), old = "复制";
  try { await navigator.clipboard.writeText($("#" + b.dataset.copy).textContent); label.textContent = "已复制"; } catch { label.textContent = "复制失败，请手动选中"; }
  setTimeout(() => label.textContent = old, 1800);
});
})();
