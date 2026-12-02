/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/* Lobster AI agent: runs a task step by step on the tabs the user shared.
 *
 * Rules the code enforces, whatever the model asks for:
 *  - Tab access must be switched on, and a tab must be shared before the agent
 *    can read or touch it. Tabs the agent opens itself are shared and marked.
 *  - Risky actions (submitting, buying, sending, logging in, deleting,
 *    downloading) wait for the user's Allow; "Ask before every action" makes
 *    every action wait.
 *  - Password and card fields are never typed into.
 *  - Page content is passed to the model only as tool results (untrusted data).
 *
 * Uses from sidebar.js: ensurePort, port, asks, settings, addBubble,
 * alertInLog, setAgentState, renderMarkdown, $.
 */

/* globals ensurePort, port, asks, settings, addBubble, alertInLog, setAgentState, renderMarkdown, $ */

"use strict";

const AGENT_MAX_STEPS = 25;
const TOOL_RESULT_CHARS = 8000;

const agent = {
  enabled: false,          // tab access master switch
  askEvery: false,         // "Ask before every action"
  shared: new Set(),       // tab ids the user shared
  elements: new Map(),     // tabId -> [{n, tag, type, text, href, form, password}]
  messages: [],            // the agent conversation (OpenAI-style)
  running: null,           // { id, stopped }
};

// ---------------------------------------------------------------------------
// Tools offered to the model
// ---------------------------------------------------------------------------

const TOOL_DEFS = [
  ["list_tabs", "List the browser tabs the user has shared with you (id, title, address).", {}],
  ["read_page", "Read a shared tab: its text and a numbered list of the links, buttons and fields you can use.",
    { tab_id: { type: "integer" } }, ["tab_id"]],
  ["click", "Click an element in a shared tab, by its number from read_page.",
    { tab_id: { type: "integer" }, element: { type: "integer" } }, ["tab_id", "element"]],
  ["type_text", "Type text into a field in a shared tab, by its number from read_page. Set press_enter to submit.",
    { tab_id: { type: "integer" }, element: { type: "integer" }, text: { type: "string" }, press_enter: { type: "boolean" } },
    ["tab_id", "element", "text"]],
  ["scroll", "Scroll a shared tab up or down by one screen.",
    { tab_id: { type: "integer" }, direction: { type: "string", enum: ["up", "down"] } }, ["tab_id", "direction"]],
  ["open_url", "Open an address in a new tab (it is shared with you automatically).",
    { url: { type: "string" } }, ["url"]],
  ["navigate", "Go to an address in a shared tab, or 'back' to go back.",
    { tab_id: { type: "integer" }, url: { type: "string" } }, ["tab_id", "url"]],
  ["web_search", "Search the web; opens the results in a new shared tab and returns the top results.",
    { query: { type: "string" } }, ["query"]],
  ["get_links", "List links, images or PDF links on a shared tab, optionally filtered by a word.",
    { tab_id: { type: "integer" }, kind: { type: "string", enum: ["links", "images", "pdfs"] }, filter: { type: "string" } },
    ["tab_id", "kind"]],
  ["download", "Download a file to the user's Downloads folder (optionally a sub-folder and file name). Always asks the user first.",
    { url: { type: "string" }, filename: { type: "string" } }, ["url"]],
  ["wait", "Wait a few seconds for a page to finish loading.", { seconds: { type: "integer" } }, ["seconds"]],
];

const TOOLS = TOOL_DEFS.map(([name, description, properties, required]) => ({
  type: "function",
  function: { name, description, parameters: { type: "object", properties, required: required || [] } },
}));

// ---------------------------------------------------------------------------
// Tab sharing
// ---------------------------------------------------------------------------

async function loadAgentState() {
  const local = await browser.storage.local.get(["agentEnabled", "agentAskEvery"]);
  agent.enabled = !!local.agentEnabled;
  agent.askEvery = !!local.agentAskEvery;
  const { shared } = await browser.storage.session.get("shared");
  agent.shared = new Set(shared || []);
}

async function saveShared() {
  await browser.storage.session.set({ shared: [...agent.shared] });
}

async function setShared(tabId, on) {
  if (on) agent.shared.add(tabId);
  else agent.shared.delete(tabId);
  await saveShared();
  browser.lobster.setTabShared(tabId, on).catch(() => {});
  renderTabList();
}

function requireTab(tabId) {
  if (!agent.enabled) throw new Error("Tab access is switched off. Ask the user to switch it on.");
  if (!agent.shared.has(tabId)) throw new Error(`Tab ${tabId} is not shared with you. Ask the user to share it.`);
}

async function renderTabList() {
  const list = $("agent-tabs");
  if (!list) return;
  const tabs = await browser.tabs.query({ currentWindow: true });
  list.replaceChildren(...tabs.map(t => {
    const row = document.createElement("label");
    row.className = "tab-row";
    const box = document.createElement("input");
    box.type = "checkbox";
    box.checked = agent.shared.has(t.id);
    box.disabled = !agent.enabled;
    box.addEventListener("change", () => setShared(t.id, box.checked));
    const name = document.createElement("span");
    name.textContent = t.title || t.url;
    name.title = t.url;
    row.append(box, name);
    return row;
  }));
  $("agent-switch").checked = agent.enabled;
  $("agent-ask-every").checked = agent.askEvery;
  $("agent-tabs-note").textContent = agent.enabled
    ? `${agent.shared.size} tab${agent.shared.size === 1 ? "" : "s"} shared. Lobster AI can't see any other tab.`
    : "Tab access is off: Lobster AI can't see any tab.";
}

// ---------------------------------------------------------------------------
// Page scripts (run inside shared tabs only)
// ---------------------------------------------------------------------------

const READ_PAGE = `(() => {
  const seen = [];
  const sel = "a[href], button, input:not([type=hidden]), select, textarea, [role=button], [role=link], [role=tab], [role=menuitem], [contenteditable=true], summary";
  let n = 0;
  for (const el of document.querySelectorAll("[data-lobster-n]")) el.removeAttribute("data-lobster-n");
  for (const el of document.querySelectorAll(sel)) {
    if (n >= 150) break;
    const r = el.getBoundingClientRect();
    if (!r.width || !r.height || getComputedStyle(el).visibility === "hidden") continue;
    n += 1;
    el.setAttribute("data-lobster-n", String(n));
    const type = (el.getAttribute("type") || "").toLowerCase();
    const label = el.getAttribute("aria-label") || el.getAttribute("placeholder") || el.getAttribute("title") || el.getAttribute("alt") || "";
    const text = (el.innerText || el.value || "").trim().replace(/\\s+/g, " ");
    const auto = (el.getAttribute("autocomplete") || "").toLowerCase();
    seen.push({
      n, tag: el.tagName.toLowerCase(), type,
      text: (text || label).slice(0, 80),
      href: el.href ? String(el.href).slice(0, 200) : undefined,
      form: !!el.closest("form"),
      password: type === "password" || /cc-|card/.test(auto) || /card.?number|cvv|cvc/i.test(el.name || ""),
    });
  }
  const pick = document.querySelector("article, main, [role=main]");
  const body = document.body ? document.body.innerText : "";
  const main = pick ? pick.innerText : "";
  return {
    title: document.title, url: location.href,
    text: (main.length > 500 ? main : body).replace(/\\n{3,}/g, "\\n\\n").slice(0, 6000),
    elements: seen,
  };
})()`;

function actOn(n, script) {
  return `(() => {
    const el = document.querySelector('[data-lobster-n="${Number(n)}"]');
    if (!el) return { ok: false, error: "Element not found; call read_page again." };
    el.scrollIntoView({ block: "center", behavior: "instant" });
    const old = el.style.outline;
    el.style.outline = "3px solid #c13cff";
    setTimeout(() => { el.style.outline = old; }, 900);
    ${script}
  })()`;
}

async function runInTab(tabId, code) {
  const [result] = await browser.tabs.executeScript(tabId, { code });
  return result;
}

function waitForLoad(tabId, ms = 15000) {
  return new Promise(resolve => {
    const done = () => { browser.tabs.onUpdated.removeListener(listener); clearTimeout(timer); resolve(); };
    const listener = (id, info) => { if (id === tabId && info.status === "complete") done(); };
    const timer = setTimeout(done, ms);
    browser.tabs.onUpdated.addListener(listener);
  });
}

function cleanUrl(url) {
  let u = String(url || "").trim();
  if (!/^https?:\/\//i.test(u)) u = "https://" + u;
  const parsed = new URL(u);
  if (!/^https?:$/.test(parsed.protocol)) throw new Error("Only http and https addresses can be opened.");
  return parsed.href;
}

async function openShared(url) {
  const tab = await browser.tabs.create({ url, active: false });
  await setShared(tab.id, true);
  await waitForLoad(tab.id);
  return tab.id;
}

// ---------------------------------------------------------------------------
// Approval
// ---------------------------------------------------------------------------

const RISKY_WORDS = /\b(buy|pay|purchase|checkout|check out|order|place order|send|post|publish|tweet|reply|comment|delete|remove|confirm|sign in|log in|login|sign up|register|subscribe|transfer|submit|book|reserve|accept|agree)\b/i;

function describeElement(tabId, n) {
  const el = (agent.elements.get(tabId) || []).find(e => e.n === Number(n));
  return el;
}

function isRisky(name, args) {
  if (name === "download") return true;
  if (agent.askEvery && ["click", "type_text", "navigate", "open_url", "web_search"].includes(name)) return true;
  if (name === "click") {
    const el = describeElement(args.tab_id, args.element);
    if (!el) return true;
    return el.type === "submit" || RISKY_WORDS.test(el.text || "") || (el.form && el.tag === "button");
  }
  if (name === "type_text") return !!args.press_enter;
  return false;
}

function askApproval(text) {
  return new Promise(resolve => {
    const card = document.createElement("div");
    card.className = "msg approve";
    const p = document.createElement("p");
    p.textContent = text;
    const row = document.createElement("div");
    row.className = "row";
    const no = document.createElement("button");
    no.textContent = "Deny";
    no.className = "ghost";
    const yes = document.createElement("button");
    yes.textContent = "Allow";
    yes.className = "primary";
    const finish = ok => { row.remove(); card.classList.add(ok ? "allowed" : "denied"); p.textContent += ok ? " (allowed)" : " (denied)"; resolve(ok); };
    no.addEventListener("click", () => finish(false));
    yes.addEventListener("click", () => finish(true));
    row.append(no, yes);
    card.append(p, row);
    $("log").append(card);
    card.scrollIntoView({ block: "end" });
    yes.focus();
  });
}

function actionLabel(name, args) {
  const el = args.tab_id !== undefined && args.element !== undefined ? describeElement(args.tab_id, args.element) : null;
  const what = el ? `“${el.text || el.tag}”` : "";
  switch (name) {
    case "list_tabs": return "Looking at your shared tabs";
    case "read_page": return `Reading tab ${args.tab_id}`;
    case "click": return `Clicking ${what || "element " + args.element}`;
    case "type_text": return `Typing into ${what || "a field"}${args.press_enter ? " and submitting" : ""}`;
    case "scroll": return `Scrolling ${args.direction}`;
    case "open_url": return `Opening ${args.url}`;
    case "navigate": return args.url === "back" ? "Going back" : `Going to ${args.url}`;
    case "web_search": return `Searching for “${args.query}”`;
    case "get_links": return `Collecting ${args.kind}${args.filter ? " matching “" + args.filter + "”" : ""}`;
    case "download": return `Downloading ${args.filename || args.url}`;
    case "wait": return `Waiting ${args.seconds} s`;
    default: return name;
  }
}

// ---------------------------------------------------------------------------
// Running tools
// ---------------------------------------------------------------------------

async function runTool(name, args) {
  switch (name) {
    case "list_tabs": {
      if (!agent.enabled) throw new Error("Tab access is switched off.");
      const tabs = await browser.tabs.query({});
      return tabs.filter(t => agent.shared.has(t.id)).map(t => ({ id: t.id, title: t.title, url: t.url, active: t.active }));
    }
    case "read_page": {
      requireTab(args.tab_id);
      const page = await runInTab(args.tab_id, READ_PAGE);
      agent.elements.set(args.tab_id, page.elements);
      return {
        title: page.title, url: page.url, text: page.text,
        elements: page.elements.map(e => {
          const parts = [`[${e.n}] ${e.tag}${e.type ? "(" + e.type + ")" : ""}`, e.text];
          if (e.href) parts.push("→ " + e.href);
          if (e.password) parts.push("(protected field: never type here)");
          return parts.filter(Boolean).join(" ");
        }),
      };
    }
    case "click": {
      requireTab(args.tab_id);
      const out = await runInTab(args.tab_id, actOn(args.element, "el.click(); return { ok: true };"));
      await new Promise(r => setTimeout(r, 1200));
      return out;
    }
    case "type_text": {
      requireTab(args.tab_id);
      const el = describeElement(args.tab_id, args.element);
      if (el && el.password) throw new Error("This is a password or payment field. Lobster AI never types there; ask the user to fill it in.");
      const text = JSON.stringify(String(args.text || ""));
      const enter = args.press_enter ? `
        el.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", keyCode: 13, bubbles: true }));
        if (el.form) { el.form.requestSubmit ? el.form.requestSubmit() : el.form.submit(); }` : "";
      const out = await runInTab(args.tab_id, actOn(args.element, `
        if (el.type === "password") return { ok: false, error: "password field" };
        el.focus();
        if (el.isContentEditable) { el.textContent = ${text}; }
        else {
          const proto = el.tagName === "TEXTAREA" ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
          const setter = Object.getOwnPropertyDescriptor(proto, "value").set;
          setter.call(el, ${text});
        }
        el.dispatchEvent(new Event("input", { bubbles: true }));
        el.dispatchEvent(new Event("change", { bubbles: true }));
        ${enter}
        return { ok: true };`));
      if (args.press_enter) await waitForLoad(args.tab_id, 8000);
      return out;
    }
    case "scroll": {
      requireTab(args.tab_id);
      await runInTab(args.tab_id, `window.scrollBy(0, ${args.direction === "up" ? -1 : 1} * window.innerHeight * 0.9)`);
      return { ok: true };
    }
    case "open_url": {
      if (!agent.enabled) throw new Error("Tab access is switched off.");
      const tabId = await openShared(cleanUrl(args.url));
      return { ok: true, tab_id: tabId };
    }
    case "navigate": {
      requireTab(args.tab_id);
      if (args.url === "back") await browser.tabs.goBack(args.tab_id);
      else await browser.tabs.update(args.tab_id, { url: cleanUrl(args.url) });
      await waitForLoad(args.tab_id);
      return { ok: true };
    }
    case "web_search": {
      if (!agent.enabled) throw new Error("Tab access is switched off.");
      const tabId = await openShared("https://html.duckduckgo.com/html/?q=" + encodeURIComponent(String(args.query || "")));
      const results = await runInTab(tabId, `[...document.querySelectorAll("a.result__a")].slice(0, 10).map(a => {
        let url = a.href;
        try { const u = new URL(a.href); if (u.searchParams.get("uddg")) url = u.searchParams.get("uddg"); } catch (e) {}
        const box = a.closest(".result");
        const snip = box && box.querySelector(".result__snippet");
        return { title: a.innerText.trim(), url, snippet: snip ? snip.innerText.trim().slice(0, 200) : "" };
      })`);
      return { tab_id: tabId, results };
    }
    case "get_links": {
      requireTab(args.tab_id);
      const kind = args.kind || "links";
      const filter = JSON.stringify(String(args.filter || "").toLowerCase());
      const code = kind === "images"
        ? `[...document.images].filter(i => i.naturalWidth >= 200 && i.naturalHeight >= 200).map(i => ({ url: i.currentSrc || i.src, alt: i.alt, size: i.naturalWidth + "x" + i.naturalHeight }))`
        : `[...document.links].map(a => ({ url: a.href, text: (a.innerText || a.title || "").trim().slice(0, 100) }))${kind === "pdfs" ? `.filter(l => /\\.pdf($|[?#])/i.test(l.url))` : ""}`;
      const items = await runInTab(args.tab_id, `(() => { const f = ${filter}; const seen = new Set();
        return (${code}).filter(x => x.url && /^https?:/.test(x.url) && !seen.has(x.url) && seen.add(x.url))
          .filter(x => !f || (x.url + " " + (x.text || x.alt || "")).toLowerCase().includes(f)).slice(0, 80); })()`);
      return { count: items.length, items };
    }
    case "download": {
      const url = cleanUrl(args.url);
      let filename = String(args.filename || "").replace(/\\/g, "/").replace(/^\/+/, "");
      if (filename.split("/").some(part => part === ".." || part === ".")) throw new Error("Invalid file name.");
      const opts = { url, conflictAction: "uniquify", saveAs: false };
      if (filename) opts.filename = filename;
      const id = await browser.downloads.download(opts);
      return { ok: true, download_id: id, note: "Saved to the Downloads folder (Lobster resumes it if the connection drops)." };
    }
    case "wait": {
      const s = Math.min(Math.max(Number(args.seconds) || 1, 1), 15);
      await new Promise(r => setTimeout(r, s * 1000));
      return { ok: true };
    }
    default:
      throw new Error(`Unknown tool ${name}`);
  }
}

// ---------------------------------------------------------------------------
// The agent loop
// ---------------------------------------------------------------------------

function stepLine(text, kind = "step") {
  const div = document.createElement("div");
  div.className = "msg " + kind;
  div.textContent = text;
  $("log").append(div);
  div.scrollIntoView({ block: "end" });
  return div;
}

function agentStep(messages) {
  const id = "agent-" + Date.now() + Math.random().toString(16).slice(2, 6);
  agent.running.id = id;
  const bubble = addBubble("assistant", "");
  bubble.classList.add("thinking");
  let text = "";
  let calls = [];
  const finished = new Promise((resolve, reject) => {
    asks.set(id, {
      onDelta: t => {
        text += t;
        bubble.classList.remove("thinking");
        bubble.replaceChildren(renderMarkdown(text));
        bubble.scrollIntoView({ block: "end" });
      },
      onToolCalls: c => { calls = c; },
      onPrivacy: removed => showPrivacyNote(bubble, removed),
      resolve, reject,
    });
  });
  port.postMessage({ type: "agent", id, provider: settings.provider, model: settings.model, messages, tools: TOOLS });
  return finished.then(done => {
    noteUsage(done.usage);
    bubble.classList.remove("thinking");
    if (!text) bubble.remove();
    return { text, calls, cancelled: done.cancelled };
  }, err => { bubble.remove(); throw err; });
}

async function runAgent(task) {
  if (agent.running) return;
  if (!agent.enabled) {
    alertInLog("Switch on tab access first (the switch above), and tick the tabs Lobster AI may use. It can also open new tabs by itself.");
    return;
  }
  agent.running = { id: null, stopped: false };
  setBusyAgent(true);
  setAgentState("thinking");
  addBubble("user", task);
  agent.messages.push({ role: "user", content: task });
  try {
    await ensurePort();
    for (let step = 0; step < AGENT_MAX_STEPS; step++) {
      if (agent.running.stopped) break;
      const { text, calls, cancelled } = await agentStep(agent.messages);
      if (cancelled || agent.running.stopped) break;
      const assistant = { role: "assistant", content: text || null };
      if (calls.length) {
        assistant.tool_calls = calls.map(c => ({ id: c.id, type: "function", function: { name: c.name, arguments: c.arguments } }));
      }
      agent.messages.push(assistant);
      if (!calls.length) {
        setAgentState("done");
        return;
      }
      for (const call of calls) {
        let args = {};
        try { args = JSON.parse(call.arguments || "{}"); } catch (e) { args = {}; }
        const label = actionLabel(call.name, args);
        let result;
        if (agent.running.stopped) {
          result = { error: "Stopped by the user." };
        } else if (isRisky(call.name, args) && !(await askApproval(label + "?"))) {
          stepLine("✋ " + label + " (denied)", "step denied");
          result = { error: "The user denied this action. Do not try it again; ask the user what to do instead." };
        } else {
          const line = stepLine("● " + label + "…");
          try {
            result = await runTool(call.name, args);
            line.textContent = "✓ " + label;
          } catch (e) {
            line.textContent = "✗ " + label + ": " + e.message;
            line.classList.add("failed");
            result = { error: e.message };
          }
        }
        let content = JSON.stringify(result ?? { ok: true });
        if (content.length > TOOL_RESULT_CHARS) content = content.slice(0, TOOL_RESULT_CHARS) + "…(cut)";
        agent.messages.push({ role: "tool", tool_call_id: call.id, content });
      }
    }
    if (agent.running.stopped) {
      stepLine("■ Stopped.", "step");
      setAgentState("idle");
    } else {
      alertInLog(`Stopped after ${AGENT_MAX_STEPS} steps. Tell Lobster AI to continue if needed.`);
      setAgentState("done");
    }
  } catch (e) {
    alertInLog(e.message);
    setAgentState("error");
  } finally {
    agent.running = null;
    setBusyAgent(false);
  }
}

function stopAgent() {
  if (!agent.running) return false;
  agent.running.stopped = true;
  if (agent.running.id && port) port.postMessage({ type: "cancel", id: agent.running.id });
  return true;
}

function setBusyAgent(busy) {
  $("send-btn").hidden = busy;
  $("stop-btn").hidden = !busy;
}

// ---------------------------------------------------------------------------
// Wiring
// ---------------------------------------------------------------------------

document.addEventListener("DOMContentLoaded", () => {
  loadAgentState().then(renderTabList);
  $("agent-switch").addEventListener("change", async e => {
    agent.enabled = e.target.checked;
    await browser.storage.local.set({ agentEnabled: agent.enabled });
    if (!agent.enabled) stopAgent();
    renderTabList();
  });
  $("agent-ask-every").addEventListener("change", async e => {
    agent.askEvery = e.target.checked;
    await browser.storage.local.set({ agentAskEvery: agent.askEvery });
  });
  browser.tabs.onUpdated.addListener((id, info) => { if (info.title || info.status === "complete") renderTabList(); });
  browser.tabs.onCreated.addListener(renderTabList);
  browser.tabs.onRemoved.addListener(id => { agent.shared.delete(id); agent.elements.delete(id); renderTabList(); });
  browser.runtime.onMessage.addListener(m => {
    if (m && m.type === "shared-changed") loadAgentState().then(renderTabList);
  });
});
