/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/* Lobster AI sidebar: setup wizard and chat. Talks to DSH over native
 * messaging. API keys pass through here exactly once, on their way from the
 * key field to the keychain, and are never stored or shown by the browser. */

/* globals renderMarkdown, renderCompareSlots, compareAsk, stopCompare, renderActivity, showLock, updateAgentBadge, agent, stopAgent, runAgent */

"use strict";

const HOST = "io.github.quietbytehq.dsh";
const IDLE_MS = 5 * 60 * 1000;
const PAGE_CHARS = 60000;

const $ = id => document.getElementById(id);

// ---------------------------------------------------------------------------
// DSH connection
// ---------------------------------------------------------------------------

let port = null;
let idleTimer = null;
let rpcChain = Promise.resolve();
let rpcWaiter = null; // { types, resolve, reject }
const asks = new Map(); // id -> { onDelta, resolve, reject }

function touch() {
  clearTimeout(idleTimer);
  idleTimer = setTimeout(() => {
    if (port && asks.size === 0) {
      port.disconnect();
      port = null;
    }
  }, IDLE_MS);
}

function onMessage(msg) {
  touch();
  if (["delta", "done", "error", "tool_calls", "privacy", "tool_result"].includes(msg.type) && msg.id) {
    const a = asks.get(msg.id);
    if (!a) return;
    if (msg.type === "delta") {
      a.onDelta(msg.text);
    } else if (msg.type === "privacy") {
      if (a.onPrivacy) a.onPrivacy(msg.removed);
    } else if (msg.type === "tool_calls") {
      if (a.onToolCalls) a.onToolCalls(msg.calls);
    } else {
      asks.delete(msg.id);
      if (msg.type === "done" || msg.type === "tool_result") a.resolve(msg);
      else a.reject(new Error(msg.message));
    }
    return;
  }
  if (rpcWaiter) {
    const w = rpcWaiter;
    if (msg.type === "error") {
      rpcWaiter = null;
      w.reject(new Error(msg.message));
    } else if (w.types.includes(msg.type)) {
      rpcWaiter = null;
      w.resolve(msg);
    }
  }
}

function onDisconnect(p) {
  const err = new Error(p.error ? p.error.message : "DSH stopped");
  if (port === p) port = null;
  if (rpcWaiter) { rpcWaiter.reject(err); rpcWaiter = null; }
  const wasAsking = asks.size > 0;
  for (const a of asks.values()) a.reject(err);
  asks.clear();
  if (!wasAsking) setAgentState("idle");
}

async function ensurePort() {
  if (port) return port;
  await browser.runtime.sendMessage({ type: "ensure-host" });
  const p = browser.runtime.connectNative(HOST);
  p.onMessage.addListener(onMessage);
  p.onDisconnect.addListener(onDisconnect);
  port = p;
  touch();
  return p;
}

// One request at a time, each waiting for its own reply type.
function rpc(message, types, timeoutMs = 30000) {
  const run = async () => {
    const p = await ensurePort();
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        if (rpcWaiter && rpcWaiter.resolve === done) rpcWaiter = null;
        reject(new Error("DSH did not answer in time"));
      }, timeoutMs);
      const done = v => { clearTimeout(timer); resolve(v); };
      rpcWaiter = { types, resolve: done, reject: e => { clearTimeout(timer); reject(e); } };
      p.postMessage(message);
    });
  };
  const result = rpcChain.then(run, run);
  rpcChain = result.catch(() => {});
  return result;
}

function setAgentState(state) {
  browser.lobster.setAgentState(state).catch(() => {});
}

// ---------------------------------------------------------------------------
// State and views
// ---------------------------------------------------------------------------

let status = null; // last Status from DSH
let settings = null;
const wiz = { mode: null, provider: null, model: "" };

function show(view) {
  for (const id of ["no-dsh", "wizard", "chat", "privacy", "activity", "locked"]) $(id).hidden = id !== view;
  $("lock-btn").hidden = !(status && status.pin_set) || view === "locked";
  $("model-chip").hidden = view !== "chat";
}

function providerInfo(id) {
  return status && status.providers.find(p => p.id === id);
}

function updateChip() {
  const p = providerInfo(settings.provider);
  const model = settings.model || (p && p.default_model) || "default model";
  $("model-chip").textContent = `${p ? p.name.replace(/ \(.*\)$/, "") : settings.provider} · ${model}`;
}

async function refreshStatus() {
  status = await rpc({ type: "status" }, ["status"]);
  settings = status.settings;
  return status;
}

async function start() {
  try {
    const hostStatus = await browser.runtime.sendMessage({ type: "ensure-host" });
    if (hostStatus === "missing") {
      $("no-dsh-text").textContent = "This copy of Lobster was built without DSH, its AI service. Install a release from GitHub to use Lobster AI.";
      show("no-dsh");
      return;
    }
    await refreshStatus();
  } catch (e) {
    $("no-dsh-text").textContent = `Lobster could not start DSH, its AI service. (${e.message})`;
    show("no-dsh");
    return;
  }
  if (status.locked) {
    showLock();
    return;
  }
  if (!settings.setup_done) {
    openWizard();
  } else {
    updateChip();
    show("chat");
    takePending();
  }
}

// ---------------------------------------------------------------------------
// Wizard
// ---------------------------------------------------------------------------

function wizardStep(step) {
  for (const li of document.querySelectorAll(".steps li")) {
    li.classList.toggle("current", Number(li.dataset.step) === step);
    li.classList.toggle("past", Number(li.dataset.step) < step);
  }
  for (const s of document.querySelectorAll("#wizard .step")) {
    const sameStep = Number(s.dataset.step) === step;
    const modeOk = !s.dataset.mode || s.dataset.mode === wiz.mode;
    s.hidden = !(sameStep && modeOk);
  }
  wiz.step = step;
}

function setStatus(el, text, kind) {
  el.hidden = false;
  el.textContent = text;
  el.className = "status" + (kind ? " " + kind : "");
}

function fillSelect(select, values, selected) {
  select.replaceChildren(...values.map(v => {
    const o = document.createElement("option");
    o.value = v;
    o.textContent = v;
    o.selected = v === selected;
    return o;
  }));
}

function openWizard() {
  wiz.mode = null;
  $("wizard-cancel").hidden = !(settings && settings.setup_done);
  show("wizard");
  wizardStep(1);
}

async function checkLocal() {
  const st = $("local-status");
  setStatus(st, "Checking…");
  $("local-next").disabled = true;
  try {
    const t = await rpc({ type: "test_provider", provider: "ollama" }, ["test_result"]);
    if (!t.ok) {
      setStatus(st, t.message, "bad");
      return;
    }
    const m = await rpc({ type: "list_models", provider: "ollama" }, ["models"]);
    fillSelect($("local-model"), m.models, settings.provider === "ollama" ? settings.model : "");
    setStatus(st, t.message, "good");
    $("local-next").disabled = m.models.length === 0;
  } catch (e) {
    setStatus(st, e.message, "bad");
  }
}

function prepareCloud() {
  const cloud = status.providers.filter(p => p.location === "cloud");
  const sel = $("cloud-provider");
  sel.replaceChildren(...cloud.map(p => {
    const o = document.createElement("option");
    o.value = p.id;
    o.textContent = p.name;
    return o;
  }));
  if (cloud.some(p => p.id === settings.provider)) sel.value = settings.provider;
  onCloudProviderChange();
}

function onCloudProviderChange() {
  const p = providerInfo($("cloud-provider").value);
  $("key-link").href = p.key_url;
  $("key-link").textContent = `Get a ${p.name} key`;
  $("key-input").value = "";
  $("key-input").placeholder = p.has_key ? `Saved key ${p.key_hint} (paste to replace)` : "Paste your key";
  $("cloud-status").hidden = true;
  $("cloud-model-label").hidden = true;
  $("cloud-next").hidden = true;
  $("key-save").textContent = p.has_key ? "Test saved key" : "Save and test";
  $("cloud-model").value = settings.provider === p.id && settings.model ? settings.model : p.default_model;
}

async function saveAndTestKey() {
  const provider = $("cloud-provider").value;
  const input = $("key-input");
  const st = $("cloud-status");
  const button = $("key-save");
  button.disabled = true;
  try {
    if (input.value.trim()) {
      setStatus(st, "Saving to the keychain…");
      const key = input.value;
      input.value = "";
      await rpc({ type: "set_key", provider, key }, ["key_saved"], 60000);
      await refreshStatus();
    } else if (!providerInfo(provider).has_key) {
      setStatus(st, "Paste a key first.", "bad");
      return;
    }
    setStatus(st, "Testing…");
    const t = await rpc({ type: "test_provider", provider }, ["test_result"], 45000);
    setStatus(st, t.message, t.ok ? "good" : "bad");
    if (t.ok) {
      const m = await rpc({ type: "list_models", provider }, ["models"], 45000).catch(() => ({ models: [] }));
      $("cloud-models").replaceChildren(...m.models.map(v => {
        const o = document.createElement("option");
        o.value = v;
        return o;
      }));
      // Preselect a model this account really has, unless one was already chosen.
      const p = providerInfo(provider);
      const input = $("cloud-model");
      if (m.suggested && (!input.value || input.value === p.default_model)) input.value = m.suggested;
      $("cloud-model-label").hidden = false;
      $("cloud-next").hidden = false;
    }
    onCloudProviderChangeLabels();
  } catch (e) {
    setStatus(st, e.message, "bad");
  } finally {
    button.disabled = false;
  }
}

function onCloudProviderChangeLabels() {
  const p = providerInfo($("cloud-provider").value);
  $("key-input").placeholder = p.has_key ? `Saved key ${p.key_hint} (paste to replace)` : "Paste your key";
  $("key-save").textContent = p.has_key ? "Test saved key" : "Save and test";
}

function showSummary() {
  const p = providerInfo(wiz.provider);
  const rows = [
    ["Runs", p.location === "local" ? "On this computer" : "In the cloud"],
    ["Provider", p.name],
    ["Model", wiz.model || p.default_model],
  ];
  if (p.needs_key) rows.push(["Key", `${p.key_hint} (in your system keychain)`]);
  $("summary").replaceChildren(...rows.flatMap(([k, v]) => {
    const dt = document.createElement("dt");
    dt.textContent = k;
    const dd = document.createElement("dd");
    dd.textContent = v;
    return [dt, dd];
  }));
  wizardStep(3);
}

async function finishWizard() {
  const next = { setup_done: true, provider: wiz.provider, model: wiz.model };
  try {
    const r = await rpc({ type: "save_settings", settings: next }, ["settings"]);
    settings = r.settings;
    updateChip();
    show("chat");
    takePending();
  } catch (e) {
    alertInLog(e.message);
  }
}

// ---------------------------------------------------------------------------
// Chat
// ---------------------------------------------------------------------------

const history = [];
let currentAsk = null;

// `into` is the chat log by default; the agent writes to its own log.
function addBubble(role, text, into = $("log")) {
  const div = document.createElement("div");
  div.className = "msg " + role;
  if (role === "assistant") div.append(renderMarkdown(text));
  else div.textContent = text;
  const hello = into.querySelector(".hello");
  if (hello) hello.remove();
  into.append(div);
  div.scrollIntoView({ block: "end" });
  return div;
}

function alertInLog(text, into) {
  if (/Lobster AI is locked/.test(text)) {
    showLock();
    return null;
  }
  return addBubble("error", text, into);
}

// ---------------------------------------------------------------------------
// Privacy notes and limit warnings in the chat
// ---------------------------------------------------------------------------

const KIND_NAMES = {
  email: ["email", "emails"],
  phone: ["phone number", "phone numbers"],
  id_number: ["ID number", "ID numbers"],
  card: ["card number", "card numbers"],
  iban: ["IBAN", "IBANs"],
  ip: ["IP address", "IP addresses"],
  secret: ["key or password", "keys or passwords"],
  name: ["name", "names"],
  private: ["private word", "private words"],
};

// Earlier turns are sent again with every question, so only mention data that
// has not been reported in this conversation yet.
const reportedRemovals = new Set();

function showPrivacyNote(bubble, removed) {
  const fresh = removed.filter(r => !reportedRemovals.has(r.kind + "\u0000" + r.preview));
  for (const r of fresh) reportedRemovals.add(r.kind + "\u0000" + r.preview);
  if (fresh.length) bubble.before(privacyNote(fresh));
}

// "🛡 Removed before sending: 2 emails, 1 phone number", with the details folded away.
function privacyNote(removed) {
  const counts = new Map();
  for (const r of removed) counts.set(r.kind, (counts.get(r.kind) || 0) + 1);
  const parts = [...counts].map(([k, n]) => {
    const [one, many] = KIND_NAMES[k] || [k, k];
    return `${n} ${n === 1 ? one : many}`;
  });
  const box = document.createElement("details");
  box.className = "privacy-note";
  const sum = document.createElement("summary");
  sum.textContent = "🛡 Removed before sending: " + parts.join(", ");
  sum.title = "The provider saw placeholders instead. Click for details.";
  const list = document.createElement("ul");
  for (const r of removed) {
    const li = document.createElement("li");
    li.textContent = `${r.placeholder} ← ${r.preview}`;
    list.append(li);
  }
  box.append(sum, list);
  return box;
}

const warnedToday = new Set();
function noteUsage(usage) {
  if (!usage || !usage.limit) return;
  const share = usage.today / usage.limit;
  const key = usage.provider + ":" + new Date().toDateString();
  if (share < 0.8 || warnedToday.has(key)) return;
  warnedToday.add(key);
  const p = providerInfo(usage.provider);
  const div = document.createElement("div");
  div.className = "msg notice";
  div.textContent = `You have used ${Math.min(100, Math.round(share * 100))}% of today's ${p ? p.name : usage.provider} limit (${usage.today.toLocaleString()} of ${usage.limit.toLocaleString()} tokens). Lobster stops at the limit; change it under 🛡.`;
  $("log").append(div);
  div.scrollIntoView({ block: "end" });
}

async function readPage(tabId) {
  const [tab] = tabId
    ? [await browser.tabs.get(tabId)]
    : await browser.tabs.query({ active: true, currentWindow: true });
  if (!tab || !/^https?:/.test(tab.url || "")) {
    return { page: null, title: tab ? tab.title : "" };
  }
  const code = `(() => {
    const pick = document.querySelector("article, main, [role=main]");
    const body = document.body ? document.body.innerText : "";
    const main = pick ? pick.innerText : "";
    const text = main.length > 500 ? main : body;
    return {
      title: document.title,
      url: location.href,
      text: text.replace(/\\n{3,}/g, "\\n\\n").slice(0, ${PAGE_CHARS}),
      selection: String(window.getSelection() || "").slice(0, 8000),
    };
  })()`;
  try {
    const [page] = await browser.tabs.executeScript(tab.id, { code });
    return { page, title: tab.title };
  } catch (e) {
    return { page: null, title: tab.title };
  }
}

async function ask({ task = "ask", prompt = "", usePage = true, selection = null, tabId = null }) {
  if (currentAsk) return;
  const needsPage = task === "summarize" || usePage || task === "explain";
  let page = null;
  if (needsPage) {
    const r = await readPage(tabId);
    page = r.page;
    if (!page && task !== "ask") {
      alertInLog("Lobster AI can't read this page. It works on ordinary web pages.");
      return;
    }
  }
  if (page && task === "explain") {
    if (selection) page.selection = selection;
    if (!page.selection.trim()) {
      alertInLog("Select some text on the page first.");
      return;
    }
    page.text = "";
  }
  if (page && task === "ask" && !usePage) page = null;

  const label = task === "summarize" ? `Summarise “${page.title || page.url}”`
    : task === "explain" ? `Explain: “${page.selection.slice(0, 160)}${page.selection.length > 160 ? "…" : ""}”`
    : prompt;
  addBubble("user", label);

  const bubble = addBubble("assistant", "");
  bubble.classList.add("thinking");
  let text = "";
  const id = String(Date.now()) + Math.random().toString(16).slice(2, 6);
  currentAsk = id;
  setBusy(true);
  setAgentState("thinking");

  try {
    await ensurePort();
    const finished = new Promise((resolve, reject) => {
      asks.set(id, {
        onDelta: t => {
          text += t;
          bubble.classList.remove("thinking");
          bubble.replaceChildren(renderMarkdown(text));
          bubble.scrollIntoView({ block: "end" });
        },
        onPrivacy: removed => showPrivacyNote(bubble, removed),
        resolve,
        reject,
      });
    });
    port.postMessage({
      type: "ask", id, task, prompt,
      provider: settings.provider, model: settings.model,
      page, history: history.slice(-10),
    });
    const done = await finished;
    noteUsage(done.usage);
    bubble.classList.remove("thinking");
    if (done.cancelled) {
      text += text ? "\n\n*(stopped)*" : "*(stopped)*";
      bubble.replaceChildren(renderMarkdown(text));
    }
    history.push({ role: "user", text: label }, { role: "assistant", text });
    setAgentState("done");
  } catch (e) {
    bubble.remove();
    alertInLog(e.message);
    setAgentState("error");
  } finally {
    currentAsk = null;
    setBusy(false);
    touch();
  }
}

function setBusy(busy) {
  $("summarize-btn").disabled = busy;
  $("explain-btn").disabled = busy;
  refreshButtons();
}

// Send or Stop, for the mode on screen: the agent can keep working in the
// background while Chat and Compare are used.
function refreshButtons() {
  const busy = mode === "agent"
    ? typeof agent !== "undefined" && !!agent.running
    : !!currentAsk;
  $("send-btn").hidden = busy;
  $("stop-btn").hidden = !busy;
  if (typeof updateAgentBadge === "function") updateAgentBadge();
}

async function takePending() {
  if (!settings || !settings.setup_done || currentAsk) return;
  const p = await browser.runtime.sendMessage({ type: "take-pending" }).catch(() => null);
  if (!p) return;
  if (p.task === "explain") ask({ task: "explain", selection: p.selection, tabId: p.tabId });
  else ask({ task: "summarize", tabId: p.tabId });
}

// ---------------------------------------------------------------------------
// Privacy and limits panel
// ---------------------------------------------------------------------------

let returnView = "chat";

async function openPrivacy() {
  if (!status) return;
  returnView = !$("wizard").hidden ? "wizard" : "chat";
  try {
    await refreshStatus();
  } catch (e) { /* show what we have */ }
  for (const r of document.querySelectorAll("input[name=privacy-level]")) r.checked = r.value === (settings.privacy || "lite");
  $("private-terms").value = (settings.private_terms || []).join("\n");
  $("privacy-status").hidden = true;
  $("preview-out").hidden = true;
  show("privacy");
  if (typeof renderSecurity === "function") renderSecurity();
  await renderUsage();
}

async function renderUsage() {
  let usage = { today: "", days: {}, caps: {} };
  try {
    usage = await rpc({ type: "get_usage" }, ["usage"]);
  } catch (e) {
    setStatus($("privacy-status"), e.message, "bad");
  }
  const cloud = status.providers.filter(p => p.location === "cloud");
  const todayUse = usage.days[usage.today] || {};
  $("caps").replaceChildren(...cloud.map(p => {
    const used = todayUse[p.id] ? todayUse[p.id].prompt_tokens + todayUse[p.id].completion_tokens : 0;
    const cap = usage.caps[p.id] || 0;
    const row = document.createElement("div");
    row.className = "cap-row";
    const name = document.createElement("label");
    name.textContent = p.name;
    name.htmlFor = "cap-" + p.id;
    const input = document.createElement("input");
    input.type = "number";
    input.min = "0";
    input.step = "10000";
    input.id = "cap-" + p.id;
    input.dataset.provider = p.id;
    input.placeholder = "No limit";
    input.value = cap ? String(cap) : "";
    const bar = document.createElement("div");
    bar.className = "bar";
    const fill = document.createElement("i");
    const share = cap ? Math.min(1, used / cap) : 0;
    fill.style.width = (share * 100).toFixed(1) + "%";
    if (share >= 1) fill.className = "full";
    else if (share >= 0.8) fill.className = "warn";
    bar.append(fill);
    const note = document.createElement("small");
    note.textContent = cap
      ? `Today: ${used.toLocaleString()} of ${cap.toLocaleString()} tokens`
      : `Today: ${used.toLocaleString()} tokens`;
    row.append(name, input);
    if (cap) row.append(bar);
    row.append(note);
    return row;
  }));

  // Last 7 days, newest first, one column per cloud provider.
  const days = Object.keys(usage.days).sort().reverse().slice(0, 7);
  const head = document.createElement("tr");
  for (const [t, num] of [["Day", false], ...cloud.map(p => [p.name.replace(/ \(.*\)$/, ""), true])]) {
    const th = document.createElement("th");
    th.textContent = t;
    if (num) th.className = "num";
    head.append(th);
  }
  const rows = days.map(d => {
    const tr = document.createElement("tr");
    const td = document.createElement("td");
    td.textContent = d === usage.today ? "Today" : d;
    tr.append(td);
    for (const p of cloud) {
      const s = usage.days[d][p.id];
      const c = document.createElement("td");
      c.className = "num";
      c.textContent = s ? (s.prompt_tokens + s.completion_tokens).toLocaleString() : "–";
      c.title = s ? `${s.requests} requests` : "";
      tr.append(c);
    }
    return tr;
  });
  if (!rows.length) {
    const tr = document.createElement("tr");
    const td = document.createElement("td");
    td.colSpan = cloud.length + 1;
    td.textContent = "Nothing sent to a cloud provider yet.";
    tr.append(td);
    rows.push(tr);
  }
  $("usage-table").replaceChildren(head, ...rows);
}

async function savePrivacy() {
  const st = $("privacy-status");
  const level = (document.querySelector("input[name=privacy-level]:checked") || {}).value || "lite";
  const terms = $("private-terms").value.split("\n").map(t => t.trim()).filter(Boolean);
  try {
    let r = await rpc({ type: "set_privacy", level, terms }, ["settings"]);
    for (const input of document.querySelectorAll("#caps input[data-provider]")) {
      const n = Math.max(0, Math.floor(Number(input.value) || 0));
      if (n !== ((r.settings.daily_caps || {})[input.dataset.provider] || 0)) {
        r = await rpc({ type: "set_cap", provider: input.dataset.provider, daily_tokens: n }, ["settings"]);
      }
    }
    settings = r.settings;
    const dropped = terms.length - (settings.private_terms || []).length;
    setStatus(st, dropped > 0
      ? `Saved. ${dropped} word(s) were left out: each needs 3 to 100 characters, at most 50 words.`
      : "Saved.", "good");
    $("private-terms").value = (settings.private_terms || []).join("\n");
    await renderUsage();
  } catch (e) {
    setStatus(st, e.message, "bad");
  }
}

async function previewPrivacy() {
  const text = $("preview-input").value;
  if (!text.trim()) return;
  // Save the words first so the preview uses what is in the box now.
  const terms = $("private-terms").value.split("\n").map(t => t.trim()).filter(Boolean);
  const level = (document.querySelector("input[name=privacy-level]:checked") || {}).value || "lite";
  try {
    await rpc({ type: "set_privacy", level, terms }, ["settings"]);
    const r = await rpc({ type: "privacy_preview", text }, ["privacy_preview"]);
    const out = $("preview-out");
    out.hidden = false;
    out.textContent = level === "off"
      ? "Removal is off: this text would be sent as it is."
      : r.removed.length ? r.text : "Nothing found to remove. This text would be sent as it is.";
  } catch (e) {
    setStatus($("privacy-status"), e.message, "bad");
  }
}

// Chat (answers questions) or Agent (does things in shared tabs).
let mode = "chat";
function setMode(m) {
  mode = m;
  for (const b of document.querySelectorAll(".mode button")) b.setAttribute("aria-pressed", String(b.dataset.mode === m));
  $("agent-panel").hidden = m !== "agent";
  $("log").hidden = m === "agent";
  $("agent-log").hidden = m !== "agent";
  $("compare-panel").hidden = m !== "compare";
  $("use-page-row").hidden = m === "agent";
  $("summarize-btn").hidden = m !== "chat";
  $("explain-btn").hidden = m !== "chat";
  $("prompt").placeholder = m === "agent"
    ? "Tell Lobster AI what to do, e.g. “Compare the laptops in my shared tabs”"
    : m === "compare" ? "Ask all the chosen models…" : "Ask Lobster AI…";
  if (m === "compare" && status) renderCompareSlots().catch(e => alertInLog(e.message));
  refreshButtons();
}

// ---------------------------------------------------------------------------
// Wiring
// ---------------------------------------------------------------------------

// Follow the browser's Lobster theme (Neon Night, Pastel Pop, Holo Chrome).
function syncTheme() {
  browser.lobster.getTheme().then(t => { document.documentElement.dataset.theme = t; }, () => {});
}
syncTheme();
window.addEventListener("focus", syncTheme);
document.addEventListener("visibilitychange", syncTheme);
setInterval(syncTheme, 3000);

document.addEventListener("DOMContentLoaded", () => {
  for (const b of document.querySelectorAll(".choice")) {
    b.addEventListener("click", () => {
      wiz.mode = b.dataset.mode;
      wizardStep(2);
      if (wiz.mode === "local") checkLocal();
      else prepareCloud();
    });
  }
  for (const b of document.querySelectorAll("[data-back]")) {
    b.addEventListener("click", () => wizardStep(Math.max(1, wiz.step - 1)));
  }
  $("local-test").addEventListener("click", checkLocal);
  $("local-next").addEventListener("click", () => {
    wiz.provider = "ollama";
    wiz.model = $("local-model").value;
    showSummary();
  });
  $("cloud-provider").addEventListener("change", onCloudProviderChange);
  $("key-save").addEventListener("click", saveAndTestKey);
  $("key-input").addEventListener("keydown", e => { if (e.key === "Enter") saveAndTestKey(); });
  $("cloud-next").addEventListener("click", () => {
    wiz.provider = $("cloud-provider").value;
    const p = providerInfo(wiz.provider);
    const m = $("cloud-model").value.trim();
    wiz.model = m === p.default_model ? "" : m;
    showSummary();
  });
  $("finish").addEventListener("click", finishWizard);
  $("wizard-cancel").addEventListener("click", () => { updateChip(); show("chat"); });

  $("settings-btn").addEventListener("click", () => { if (status) openWizard(); });
  $("privacy-btn").addEventListener("click", openPrivacy);
  $("privacy-close").addEventListener("click", () => {
    if (returnView === "wizard") show("wizard");
    else if (settings && settings.setup_done) { updateChip(); show("chat"); }
    else openWizard();
  });
  $("privacy-save").addEventListener("click", savePrivacy);
  $("preview-btn").addEventListener("click", previewPrivacy);
  $("model-chip").addEventListener("click", () => { if (status) openWizard(); });
  $("retry-btn").addEventListener("click", start);

  $("summarize-btn").addEventListener("click", () => ask({ task: "summarize" }));
  $("explain-btn").addEventListener("click", () => ask({ task: "explain" }));
  $("clear-btn").addEventListener("click", () => {
    if (mode === "agent") {
      if (agent.running) return;  // finish or stop the task first
      agent.messages.length = 0;
      const p = document.createElement("p");
      p.className = "hello";
      p.textContent = "Tell Lobster AI what to do. It keeps working if you switch to Chat.";
      $("agent-log").replaceChildren(p);
      return;
    }
    history.length = 0;
    reportedRemovals.clear();
    $("log").replaceChildren();
    const p = document.createElement("p");
    p.className = "hello";
    p.textContent = "Ask anything, or ask about the page you are on.";
    $("log").append(p);
  });
  $("ask-form").addEventListener("submit", e => {
    e.preventDefault();
    const prompt = $("prompt").value.trim();
    if (!prompt) return;
    $("prompt").value = "";
    if (mode === "agent") {
      if (agent.running) {
        $("prompt").value = prompt;
        return;  // one agent task at a time
      }
      runAgent(prompt);
    }
    else if (mode === "compare") compareAsk({ prompt, usePage: $("use-page").checked });
    else ask({ task: "ask", prompt, usePage: $("use-page").checked });
  });
  for (const b of document.querySelectorAll(".mode button")) {
    b.addEventListener("click", () => setMode(b.dataset.mode));
  }
  setMode("chat");
  $("prompt").addEventListener("keydown", e => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      $("ask-form").requestSubmit();
    }
  });
  $("stop-btn").addEventListener("click", () => {
    if (mode === "agent") {
      stopAgent();
      return;
    }
    if (typeof stopCompare === "function" && stopCompare()) return;
    if (currentAsk && port) port.postMessage({ type: "cancel", id: currentAsk });
  });

  browser.runtime.onMessage.addListener(m => {
    if (m && m.type === "pending") takePending();
  });

  start();
});
