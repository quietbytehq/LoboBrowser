/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/* Compare mode: ask up to three models the same question side by side.
 * Each answer streams into its own card with timing and token use. The first
 * answer to finish is kept for follow-up questions; "Keep this" picks another.
 * DSH runs at most three requests at once, which is why there are three slots. */

/* globals $, status, settings, history, providerInfo, rpc, ensurePort, port, asks,
   addBubble, alertInLog, renderMarkdown, showPrivacyNote, noteUsage, readPage,
   setBusy, setAgentState, touch, updateChip, currentAsk:writable */

"use strict";

const SLOT_COUNT = 3;
const compare = {
  slots: [], // [{ provider, model }], provider "" = slot off
  ids: [], // request ids of the comparison that is running
  modelCache: new Map(), // provider -> [models]
};

function readyProviders() {
  return status.providers.filter(p => !p.needs_key || p.has_key);
}

function shortName(p) {
  return p.name.replace(/ \(.*\)$/, "");
}

async function loadCompareSlots() {
  const stored = await browser.storage.local.get("compareSlots").catch(() => ({}));
  let slots = Array.isArray(stored.compareSlots) ? stored.compareSlots : [];
  const ready = readyProviders().map(p => p.id);
  slots = slots.filter(s => s && (s.provider === "" || ready.includes(s.provider)));
  if (!slots.some(s => s.provider)) {
    // First time: the current model plus the next one or two ready providers.
    slots = [{ provider: settings.provider, model: settings.model || "" }];
    for (const id of ready) {
      if (slots.length >= SLOT_COUNT) break;
      if (!slots.some(s => s.provider === id)) slots.push({ provider: id, model: "" });
    }
  }
  while (slots.length < SLOT_COUNT) slots.push({ provider: "", model: "" });
  compare.slots = slots.slice(0, SLOT_COUNT);
}

function saveCompareSlots() {
  browser.storage.local.set({ compareSlots: compare.slots }).catch(() => {});
}

async function modelsFor(provider) {
  if (compare.modelCache.has(provider)) return compare.modelCache.get(provider);
  const m = await rpc({ type: "list_models", provider }, ["models"], 45000).catch(() => ({ models: [] }));
  compare.modelCache.set(provider, m.models || []);
  return m.models || [];
}

async function renderCompareSlots() {
  await loadCompareSlots();
  const ready = readyProviders();
  const box = $("compare-slots");
  box.replaceChildren(...compare.slots.map((slot, i) => {
    const row = document.createElement("div");
    row.className = "compare-slot";
    const sel = document.createElement("select");
    sel.setAttribute("aria-label", `Model ${i + 1}: provider`);
    const off = document.createElement("option");
    off.value = "";
    off.textContent = i < 2 ? "Choose…" : "— none —";
    sel.append(off, ...ready.map(p => {
      const o = document.createElement("option");
      o.value = p.id;
      o.textContent = shortName(p);
      return o;
    }));
    sel.value = slot.provider;
    const model = document.createElement("input");
    model.spellcheck = false;
    model.setAttribute("aria-label", `Model ${i + 1}: model`);
    const list = document.createElement("datalist");
    list.id = "compare-models-" + i;
    model.setAttribute("list", list.id);
    const setPlaceholder = () => {
      const p = providerInfo(sel.value);
      model.placeholder = p ? p.default_model || "default model" : "";
      model.disabled = !p;
    };
    model.value = slot.model;
    setPlaceholder();
    sel.addEventListener("change", () => {
      slot.provider = sel.value;
      slot.model = "";
      model.value = "";
      list.replaceChildren();
      setPlaceholder();
      saveCompareSlots();
    });
    model.addEventListener("change", () => {
      slot.model = model.value.trim();
      saveCompareSlots();
    });
    model.addEventListener("focus", async () => {
      if (!sel.value || list.childElementCount) return;
      const models = await modelsFor(sel.value);
      list.replaceChildren(...models.map(v => {
        const o = document.createElement("option");
        o.value = v;
        return o;
      }));
    });
    row.append(sel, model, list);
    return row;
  }));
  if (ready.length < 2) {
    const note = document.createElement("p");
    note.className = "note";
    note.textContent = "Add a second provider in ⚙ Settings (a key, or Ollama on this computer) to compare models.";
    box.append(note);
  }
}

function fmtSeconds(ms) {
  return (ms / 1000).toFixed(ms < 10000 ? 1 : 0) + " s";
}

// One card per model: a header with name and progress, then the answer.
function compareCard(p, model) {
  const card = document.createElement("div");
  card.className = "compare-card";
  const head = document.createElement("div");
  head.className = "compare-head";
  const name = document.createElement("strong");
  name.textContent = `${shortName(p)} · ${model || p.default_model || "default model"}`;
  const meta = document.createElement("span");
  meta.className = "compare-meta";
  meta.textContent = "waiting…";
  head.append(name, meta);
  const body = document.createElement("div");
  body.className = "msg assistant thinking";
  const actions = document.createElement("div");
  actions.className = "compare-actions";
  actions.hidden = true;
  card.append(head, body, actions);
  return { card, meta, body, actions };
}

async function compareAsk({ prompt, usePage }) {
  if (currentAsk) return;
  let slots = compare.slots.filter(s => s.provider && providerInfo(s.provider));
  // DSH runs at most three requests at once; a working agent uses one.
  if (typeof agent !== "undefined" && agent.running && slots.length > 2) slots = slots.slice(0, 2);
  if (slots.length < 2) {
    alertInLog("Choose at least two models to compare (above the chat).");
    return;
  }
  let page = null;
  if (usePage) page = (await readPage(null)).page;

  addBubble("user", prompt);
  const group = document.createElement("div");
  group.className = "compare-group";
  const hello = $("log").querySelector(".hello");
  if (hello) hello.remove();
  $("log").append(group);

  currentAsk = "compare";
  setBusy(true);
  setAgentState("thinking");
  const t0 = performance.now();
  const priorHistory = history.slice(-10);
  const userTurn = { role: "user", text: prompt };
  let kept = null; // index of the answer used for follow-ups
  let keptTurn = null; // its entry in the history
  const results = [];

  const keep = i => {
    kept = i;
    const r = results[i];
    const last = history[history.length - 1];
    if (last && last === keptTurn) last.text = r.text;
    else { keptTurn = { role: "assistant", text: r.text }; history.push(userTurn, keptTurn); }
    results.forEach((x, j) => {
      x.ui.card.classList.toggle("kept", j === i);
      if (x.keepBtn) x.keepBtn.textContent = j === i ? "✓ Kept for follow-ups" : "Keep this";
      if (x.keepBtn) x.keepBtn.disabled = j === i;
    });
  };

  try {
    await ensurePort();
  } catch (e) {
    group.remove();
    alertInLog(e.message);
    currentAsk = null;
    setBusy(false);
    setAgentState("error");
    return;
  }
  let privacyShown = false;

  const runs = slots.map((slot, i) => {
    const p = providerInfo(slot.provider);
    const ui = compareCard(p, slot.model);
    group.append(ui.card);
    const r = { ui, text: "", ok: false, slot, keepBtn: null };
    results.push(r);
    const id = String(Date.now()) + Math.random().toString(16).slice(2, 8) + i;
    compare.ids.push(id);
    let first = 0;
    const tick = setInterval(() => {
      if (!first) ui.meta.textContent = "waiting… " + fmtSeconds(performance.now() - t0);
    }, 500);
    const finished = new Promise((resolve, reject) => {
      asks.set(id, {
        onDelta: t => {
          if (!first) first = performance.now() - t0;
          r.text += t;
          ui.body.classList.remove("thinking");
          ui.body.replaceChildren(renderMarkdown(r.text));
          ui.meta.textContent = "writing… first words after " + fmtSeconds(first);
        },
        onPrivacy: removed => {
          if (!privacyShown) { privacyShown = true; showPrivacyNote(group, removed); }
        },
        resolve,
        reject,
      });
    });
    port.postMessage({
      type: "ask", id, task: "ask", prompt,
      provider: slot.provider, model: slot.model,
      page, history: priorHistory,
    });
    return finished.then(done => {
      clearInterval(tick);
      const total = performance.now() - t0;
      ui.body.classList.remove("thinking");
      const parts = [];
      if (first) parts.push("first words " + fmtSeconds(first));
      parts.push("done " + fmtSeconds(total));
      if (done.usage && done.usage.tokens) parts.push(done.usage.tokens.toLocaleString() + " tokens");
      if (done.cancelled) parts.push("stopped");
      ui.meta.textContent = parts.join(" · ");
      if (!r.text) ui.body.replaceChildren(renderMarkdown(done.cancelled ? "*(stopped)*" : "*(no answer)*"));
      noteUsage(done.usage);
      r.ok = !!r.text && !done.cancelled;
      if (r.ok && kept === null) keep(i);
    }, e => {
      clearInterval(tick);
      ui.body.classList.remove("thinking");
      ui.body.classList.add("error");
      ui.body.textContent = e.message;
      ui.meta.textContent = "failed after " + fmtSeconds(performance.now() - t0);
    });
  });

  await Promise.all(runs);
  compare.ids = [];
  currentAsk = null;
  setBusy(false);
  touch();
  setAgentState(results.some(r => r.ok) ? "done" : "error");

  // Buttons only once everything has finished, so the cards don't jump around.
  results.forEach((r, i) => {
    if (!r.ok) return;
    const keepBtn = document.createElement("button");
    keepBtn.type = "button";
    keepBtn.className = "ghost";
    keepBtn.addEventListener("click", () => keep(i));
    r.keepBtn = keepBtn;
    const useBtn = document.createElement("button");
    useBtn.type = "button";
    useBtn.className = "ghost";
    useBtn.textContent = "Make this my model";
    useBtn.title = "Use this provider and model for Chat and Agent";
    useBtn.addEventListener("click", async () => {
      try {
        const s = await rpc({ type: "save_settings", settings: { setup_done: true, provider: r.slot.provider, model: r.slot.model } }, ["settings"]);
        Object.assign(settings, s.settings);
        updateChip();
        useBtn.textContent = "✓ Now your model";
        useBtn.disabled = true;
      } catch (e) {
        alertInLog(e.message);
      }
    });
    r.ui.actions.append(keepBtn, useBtn);
    r.ui.actions.hidden = false;
  });
  if (kept !== null) keep(kept);
}

// Stop every model of a running comparison. Returns true if there was one.
function stopCompare() {
  if (!compare.ids.length || !port) return false;
  for (const id of compare.ids) port.postMessage({ type: "cancel", id });
  return true;
}
