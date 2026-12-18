"use strict";
const api = globalThis.browser ?? chrome;
const element = id => document.getElementById(id);
const pair = element("pair"), stop = element("stop"), status = element("status");
const input = element("code"), allow = element("allow");
const tabs = {permissions:["tabs"]};
let revision = 0, attempt = null, pending = false;

async function update() {
  const requested = ++revision;
  try {
    const state = await api.runtime.sendMessage({op:"status"});
    if (requested !== revision) return;
    const canStop = state.connected || state.waiting || pending || state.prompting || state.releasing || await api.permissions.contains(tabs);
    if (requested !== revision) return;
    attempt = state.attempt;
    pair.hidden = state.connected || state.waiting || state.releasing;
    allow.disabled = pending || !!state.prompting || !attempt;
    stop.hidden = !canStop;
    stop.disabled = state.releasing;
    status.textContent = state.message;
    if (pair.hidden) input.value = "";
  } catch {
    if (requested !== revision) return;
    attempt = null;
    allow.disabled = true;
    stop.hidden = stop.disabled = false;
    status.textContent = "扩展未就绪。可尝试撤销标签权限后重新载入。";
  }
}

// When the background cannot be reached, still offer a local way to revoke.
async function revokeLocally() {
  ++revision;
  attempt = null;
  allow.disabled = true;
  input.value = "";
  let removed = false;
  try {
    await Promise.all([api.storage.local.remove("flowgoKey"), api.permissions.remove(tabs)]);
    removed = !await api.permissions.contains(tabs);
  } catch { /* let the user retry below */ }
  stop.hidden = removed;
  stop.disabled = false;
  status.textContent = removed ? "标签权限已撤销，请重新载入扩展。" :
    "无法确认标签权限已撤销。请重试，或在扩展设置中撤销。";
}

pair.addEventListener("submit", async event => {
  event.preventDefault();
  if (!attempt || pending || allow.disabled) return;
  const requested = attempt, code = input.value.toLowerCase();
  ++revision;
  pending = true;
  allow.disabled = true;
  stop.hidden = false;
  input.value = "";
  let granted = false;
  try {
    // Notify other popups without yielding the user gesture needed for the prompt.
    api.runtime.sendMessage({op:"prompt", attempt:requested}).catch(() => {});
    granted = await api.permissions.request(tabs);
  }
  catch { /* failed or denied requests never start pairing */ }
  if (!granted) {
    pending = false;
    try { await api.runtime.sendMessage({op:"denied", attempt:requested}); }
    catch { /* update also handles an unreachable background */ }
    await update();
    if (attempt === requested) status.textContent = "未授权，未读取标签。";
    return;
  }
  try {
    // A stop from this or another popup invalidates the original attempt.
    await api.runtime.sendMessage(attempt === requested
      ? {op:"connect", code, attempt:requested} : {op:"cancel"});
  } catch {
    pending = false;
    await revokeLocally();
    return;
  }
  pending = false;
  await update();
});
stop.addEventListener("click", async () => {
  if (stop.disabled) return;
  ++revision;
  attempt = null;
  input.value = "";
  allow.disabled = stop.disabled = true;
  try {
    await api.runtime.sendMessage({op:"stop"});
    await update();
  } catch {
    await revokeLocally();
  }
});
api.runtime.onMessage.addListener(message => {
  if (message.op === "changed") update();
});
allow.disabled = true;
update();
