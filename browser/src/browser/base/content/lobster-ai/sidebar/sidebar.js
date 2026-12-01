/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/* Lobster AI sidebar: setup wizard and chat. Talks to DSH over native
 * messaging. API keys pass through here exactly once, on their way from the
 * key field to the keychain, and are never stored or shown by the browser. */

/* globals renderMarkdown */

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
  if ((msg.type === "delta" || msg.type === "done" || msg.type === "error" || msg.type === "tool_calls") && msg.id) {
    const a = asks.get(msg.id);
    if (!a) return;
    if (msg.type === "delta") {
      a.onDelta(msg.text);
    } else if (msg.type === "tool_calls") {
      if (a.onToolCalls) a.onToolCalls(msg.calls);
    } else {
      asks.delete(msg.id);
      if (msg.type === "done") a.resolve(msg);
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
  for (const id of ["no-dsh", "wizard", "chat"]) $(id).hidden = id !== view;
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

function addBubble(role, text) {
  const div = document.createElement("div");
  div.className = "msg " + role;
  if (role === "assistant") div.append(renderMarkdown(text));
  else div.textContent = text;
  const hello = $("log").querySelector(".hello");
  if (hello) hello.remove();
  $("log").append(div);
  div.scrollIntoView({ block: "end" });
  return div;
}

function alertInLog(text) {
  const div = addBubble("error", text);
  return div;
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
  $("send-btn").hidden = busy;
  $("stop-btn").hidden = !busy;
  $("summarize-btn").disabled = busy;
  $("explain-btn").disabled = busy;
}

async function takePending() {
  if (!settings || !settings.setup_done || currentAsk) return;
  const p = await browser.runtime.sendMessage({ type: "take-pending" }).catch(() => null);
  if (!p) return;
  if (p.task === "explain") ask({ task: "explain", selection: p.selection, tabId: p.tabId });
  else ask({ task: "summarize", tabId: p.tabId });
}

// Chat (answers questions) or Agent (does things in shared tabs).
let mode = "chat";
function setMode(m) {
  mode = m;
  for (const b of document.querySelectorAll(".mode button")) b.setAttribute("aria-pressed", String(b.dataset.mode === m));
  $("agent-panel").hidden = m !== "agent";
  $("use-page-row").hidden = m === "agent";
  $("summarize-btn").hidden = m === "agent";
  $("explain-btn").hidden = m === "agent";
  $("prompt").placeholder = m === "agent"
    ? "Tell Lobster AI what to do, e.g. “Compare the laptops in my shared tabs”"
    : "Ask Lobster AI…";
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
  $("model-chip").addEventListener("click", () => { if (status) openWizard(); });
  $("retry-btn").addEventListener("click", start);

  $("summarize-btn").addEventListener("click", () => ask({ task: "summarize" }));
  $("explain-btn").addEventListener("click", () => ask({ task: "explain" }));
  $("clear-btn").addEventListener("click", () => {
    history.length = 0;
    if (typeof agent !== "undefined" && !agent.running) agent.messages.length = 0;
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
    if (mode === "agent") runAgent(prompt);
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
    if (typeof stopAgent === "function" && stopAgent()) return;
    if (currentAsk && port) port.postMessage({ type: "cancel", id: currentAsk });
  });

  browser.runtime.onMessage.addListener(m => {
    if (m && m.type === "pending") takePending();
  });

  start();
});
