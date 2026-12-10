/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/* Activity panel (📜): what Lobster AI did. Two logs, both on this computer:
 *  - Agent actions: every tool the agent used, with the outcome (allowed,
 *    denied, failed) and any warning about a page that tried to instruct it.
 *    Kept by the sidebar in extension storage (last 500).
 *  - AI requests: every request DSH sent to a model, with provider, model,
 *    tokens and how many private items were removed. Kept by DSH in
 *    audit.jsonl. Neither log holds prompts, pages or answers. */

/* globals $, rpc, show, settings, updateChip, setStatus */

"use strict";

let activityReturn = "chat";

function fmtTime(iso) {
  const d = new Date(iso);
  if (isNaN(d)) return iso;
  const today = new Date().toDateString() === d.toDateString();
  return today
    ? d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" })
    : d.toLocaleString([], { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
}

function row(cells, cls) {
  const tr = document.createElement("tr");
  if (cls) tr.className = cls;
  for (const c of cells) {
    const td = document.createElement("td");
    td.textContent = c;
    tr.append(td);
  }
  return tr;
}

function actionText(e) {
  switch (e.kind) {
    case "task": return `Task: ${e.text}`;
    case "done": return "Finished" + (e.text ? `: ${e.text}` : "");
    case "stopped": return "Stopped by you";
    default: return e.label || e.tool;
  }
}

async function renderActivity() {
  const { activityLog = [] } = await browser.storage.local.get("activityLog");
  const actions = activityLog.slice(-200).reverse();
  const table = $("activity-actions");
  table.replaceChildren(row(["When", "What", "Result"], "head"));
  for (const e of actions) {
    const result = e.kind === "action" ? (e.outcome || "") : "";
    const cls = /denied|failed/.test(result) ? "bad" : e.warning ? "warn" : e.kind === "task" ? "task" : "";
    const tr = row([fmtTime(e.time), actionText(e), result], cls);
    if (e.warning) tr.title = "The page contained text aimed at AI agents: " + e.warning;
    if (e.hidden_chars) tr.title = (tr.title ? tr.title + "\n" : "") + `${e.hidden_chars} characters of hidden text on the page were not read.`;
    table.append(tr);
  }
  if (!actions.length) table.append(row(["", "The agent hasn't done anything yet.", ""]));

  const audit = $("activity-requests");
  audit.replaceChildren(row(["When", "Provider · model", "Tokens", "Result"], "head"));
  let entries = [];
  try {
    entries = (await rpc({ type: "get_audit", limit: 200 }, ["audit"])).entries;
  } catch (e) {
    setStatus($("activity-status"), e.message, "bad");
  }
  for (const e of entries.slice().reverse()) {
    const tr = row([
      fmtTime(e.time),
      `${e.kind === "agent" ? "⚡ " : ""}${e.provider} · ${e.model || "default"}${e.removed ? ` · 🛡${e.removed}` : ""}`,
      e.tokens ? e.tokens.toLocaleString() : (e.location === "local" ? "local" : "–"),
      e.outcome,
    ], e.outcome.startsWith("error") ? "bad" : "");
    if (e.removed) tr.title = `${e.removed} private item(s) replaced before sending`;
    audit.append(tr);
  }
  if (!entries.length) audit.append(row(["", "No AI requests yet.", "", ""]));
}

async function openActivity() {
  activityReturn = !$("wizard").hidden ? "wizard" : !$("privacy").hidden ? "privacy" : "chat";
  $("activity-status").hidden = true;
  show("activity");
  await renderActivity();
}

async function exportActivity() {
  const { activityLog = [] } = await browser.storage.local.get("activityLog");
  let requests = [];
  try { requests = (await rpc({ type: "get_audit", limit: 1000 }, ["audit"])).entries; } catch (e) { /* export what we have */ }
  const body = JSON.stringify({ exported: new Date().toISOString(), agent_actions: activityLog, ai_requests: requests }, null, 2);
  const url = URL.createObjectURL(new Blob([body], { type: "application/json" }));
  try {
    await browser.downloads.download({ url, filename: `lobster-activity-${new Date().toISOString().slice(0, 10)}.json`, saveAs: true });
  } finally {
    setTimeout(() => URL.revokeObjectURL(url), 60000);
  }
}

// Two clicks: the button first asks "Really clear?" for a few seconds.
let clearArmed = null;
async function clearActivity() {
  const btn = $("activity-clear");
  if (!clearArmed) {
    btn.textContent = "Really clear both logs?";
    btn.classList.add("danger");
    clearArmed = setTimeout(() => { clearArmed = null; btn.textContent = "Clear"; btn.classList.remove("danger"); }, 5000);
    return;
  }
  clearTimeout(clearArmed);
  clearArmed = null;
  btn.textContent = "Clear";
  btn.classList.remove("danger");
  await browser.storage.local.set({ activityLog: [] });
  try { await rpc({ type: "clear_audit" }, ["audit"]); } catch (e) { setStatus($("activity-status"), e.message, "bad"); }
  await renderActivity();
  setStatus($("activity-status"), "Cleared.", "good");
}

document.addEventListener("DOMContentLoaded", () => {
  $("activity-btn").addEventListener("click", openActivity);
  $("activity-close").addEventListener("click", () => {
    if (activityReturn === "wizard") show("wizard");
    else if (activityReturn === "privacy") show("privacy");
    else if (settings && settings.setup_done) { updateChip(); show("chat"); }
    else show("wizard");
  });
  $("activity-refresh").addEventListener("click", renderActivity);
  $("activity-export").addEventListener("click", () => exportActivity().catch(e => setStatus($("activity-status"), e.message, "bad")));
  $("activity-clear").addEventListener("click", clearActivity);
});
