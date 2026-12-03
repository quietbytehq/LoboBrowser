/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/* The update window. DSH does the work: it finds the newest release on
 * GitHub, downloads the file for this kind of install, checks its signature
 * against the keys built into Lobster and stages it. This page only shows
 * progress and asks before restarting. Nothing here decides what gets
 * installed: DSH re-checks the version and signature itself. */

/* globals renderMarkdown */

"use strict";

const HOST = "io.github.quietbytehq.dsh";
const $ = id => document.getElementById(id);
const manual = new URLSearchParams(location.search).has("manual");

let info = null;
let port = null;

function mb(bytes) {
  return (bytes / 1048576).toFixed(bytes < 10 * 1048576 ? 1 : 0) + " MB";
}

function setStatus(text, kind) {
  const st = $("status");
  st.hidden = !text;
  st.textContent = text || "";
  st.className = "status" + (kind ? " " + kind : "");
}

function buttons(list) {
  $("actions").replaceChildren(...list.map(([label, cls, fn]) => {
    const b = document.createElement("button");
    b.textContent = label;
    if (cls) b.className = cls;
    b.addEventListener("click", fn);
    return b;
  }));
}

// Opened either as a small window (automatic check) or as a tab (menu).
async function closeWindow() {
  const tab = await browser.tabs.getCurrent().catch(() => null);
  if (tab) browser.tabs.remove(tab.id);
  else window.close();
}

async function check() {
  $("title").textContent = "Checking for updates…";
  $("subtitle").textContent = "";
  $("notes").hidden = true;
  $("notes-link").hidden = true;
  $("progress").hidden = true;
  setStatus("");
  buttons([]);
  try {
    await browser.lobster.ensureHost();
    info = await browser.runtime.sendNativeMessage(HOST, { type: "update_check" });
  } catch (e) {
    info = null;
    showError("Lobster could not check for updates: " + e.message);
    return;
  }
  if (!info || info.type !== "update_info") {
    showError((info && info.message) || "Lobster could not check for updates.");
    return;
  }
  show();
}

function show() {
  const rel = info.latest;
  if (!rel) {
    $("title").textContent = "Couldn't check for updates";
    $("subtitle").textContent = `You have Lobster ${info.current}.`;
    setStatus(info.reason, "bad");
    buttons([["Close", "ghost", closeWindow], ["Try again", "primary", check]]);
    return;
  }
  if (!info.newer) {
    $("title").textContent = "Lobster is up to date";
    $("subtitle").textContent = `You have the newest version, ${info.current}.`;
    buttons([["Close", "primary", closeWindow]]);
    return;
  }
  $("title").textContent = `Lobster ${rel.version} is available`;
  $("subtitle").textContent = `You have ${info.current}` + (rel.size ? ` · ${mb(rel.size)} download` : "");
  if (rel.notes) {
    $("notes").replaceChildren(renderMarkdown(rel.notes));
    $("notes").hidden = false;
  }
  $("notes-link").hidden = false;
  $("notes-link").onclick = e => {
    e.preventDefault();
    browser.tabs.create({ url: rel.url });
  };
  if (info.can_install) {
    buttons([
      ["Skip this version", "ghost", skip],
      ["Later", "ghost", later],
      ["Update now", "primary", download],
    ]);
  } else if (info.kind === "snap") {
    setStatus(info.reason);
    buttons([["Close", "primary", closeWindow]]);
  } else {
    setStatus(info.reason);
    buttons([
      ["Later", "ghost", later],
      ["Download from GitHub", "primary", () => { browser.tabs.create({ url: rel.url }); closeWindow(); }],
    ]);
  }
}

function showError(text) {
  $("title").textContent = "Update problem";
  setStatus(text, "bad");
  buttons([["Close", "ghost", closeWindow], ["Try again", "primary", check]]);
}

async function skip() {
  await browser.storage.local.set({ updateSkip: info.latest.version });
  closeWindow();
}

async function later() {
  await browser.storage.session.set({ updateLater: true });
  closeWindow();
}

function download() {
  const version = info.latest.version;
  $("progress").hidden = false;
  $("bar-fill").style.width = "0%";
  $("progress-text").textContent = "Starting the download…";
  setStatus("");
  buttons([["Cancel", "ghost", cancel]]);
  port = browser.runtime.connectNative(HOST);
  port.onMessage.addListener(msg => {
    if (msg.type === "update_progress") {
      const pct = msg.total ? Math.floor((msg.done / msg.total) * 100) : 0;
      $("bar-fill").style.width = pct + "%";
      $("progress-text").textContent = `Downloading… ${mb(msg.done)} of ${mb(msg.total)}`;
      if (msg.done === msg.total) $("progress-text").textContent = "Checking the signature…";
    } else if (msg.type === "update_staged") {
      port.disconnect();
      port = null;
      ready(msg);
    } else if (msg.type === "error") {
      port.disconnect();
      port = null;
      $("progress").hidden = true;
      showError(msg.message);
    }
  });
  port.onDisconnect.addListener(p => {
    if (port === p) {
      port = null;
      $("progress").hidden = true;
      showError("The download stopped. Try again; it picks up where it left off.");
    }
  });
  port.postMessage({ type: "update_download", id: "update", version });
}

function cancel() {
  if (port) {
    port.postMessage({ type: "cancel", id: "update" });
    port.disconnect();
    port = null;
  }
  $("progress").hidden = true;
  show();
}

function ready(staged) {
  $("bar-fill").style.width = "100%";
  $("title").textContent = `Lobster ${staged.version} is ready`;
  $("subtitle").textContent = "Downloaded and verified.";
  $("progress-text").textContent = "Restart to finish. Your tabs will come back.";
  buttons([
    ["Restart later", "ghost", async () => {
      await browser.lobster.finishUpdate(staged.kind, staged.staged, staged.target, false);
      setStatus("The update will be installed when you close Lobster.", "good");
      buttons([["Close", "primary", closeWindow]]);
    }],
    ["Restart now", "primary", async () => {
      try {
        await browser.lobster.finishUpdate(staged.kind, staged.staged, staged.target, true);
      } catch (e) {
        showError(e.message);
      }
    }],
  ]);
}

document.addEventListener("DOMContentLoaded", async () => {
  try {
    document.documentElement.dataset.theme = await browser.lobster.getTheme();
  } catch (e) { /* default look */ }
  const { updateAuto = true } = await browser.storage.local.get("updateAuto");
  $("auto").checked = updateAuto;
  $("auto").addEventListener("change", e => browser.storage.local.set({ updateAuto: e.target.checked }));
  if (manual) {
    // A manual check also clears "Skip this version".
    await browser.storage.local.remove("updateSkip");
  }
  check();
});
