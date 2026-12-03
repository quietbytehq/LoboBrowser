/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/* Lobster AI background (an event page: it only runs when needed, so it costs
 * no memory while idle). It registers DSH with the browser, adds the
 * right-click menu entries, and hands a pending task to the sidebar when one is
 * opened from the menu. The conversation itself lives in the sidebar, which
 * talks to DSH directly; when the sidebar closes, DSH exits. */

"use strict";

// Resolves to "ok", "registered", "missing" (no DSH in this build) or "error".
let hostReady = null;
function ensureHost() {
  if (!hostReady) {
    hostReady = browser.lobster.ensureHost().catch(error => {
      console.error("Lobster AI: could not register DSH", error);
      hostReady = null;
      return "error";
    });
  }
  return hostReady;
}

function createMenus() {
  browser.menus.removeAll().then(() => {
    browser.menus.create({ id: "lobster-explain", title: "Explain with Lobster AI", contexts: ["selection"] });
    browser.menus.create({ id: "lobster-summarize", title: "Summarise this page with Lobster AI", contexts: ["page"] });
    browser.menus.create({ id: "lobster-share", title: "Share with Lobster AI", contexts: ["tab"] });
    browser.menus.create({ id: "lobster-unshare", title: "Stop sharing with Lobster AI", contexts: ["tab"], visible: false });
  });
}
browser.runtime.onInstalled.addListener(() => { createMenus(); ensureHost(); });
browser.runtime.onStartup.addListener(() => { createMenus(); ensureHost(); resumeInterrupted(); scheduleUpdateCheck(); });
browser.runtime.onInstalled.addListener(() => scheduleUpdateCheck());

// ---------------------------------------------------------------------------
// Updates: a minute after start and then once a day, ask DSH whether a newer,
// signed Lobster is out. If so, open the update window (update/update.html),
// which does the download, check and restart. "Later" stays quiet until the
// next start; "Skip this version" until a newer one appears.
// ---------------------------------------------------------------------------
const HOST = "io.github.quietbytehq.dsh";
const UPDATE_ALARM = "lobster-update-check";

function scheduleUpdateCheck() {
  browser.alarms.create(UPDATE_ALARM, { delayInMinutes: 1, periodInMinutes: 24 * 60 });
}

async function autoUpdateCheck() {
  const { updateAuto = true, updateSkip = "" } = await browser.storage.local.get(["updateAuto", "updateSkip"]);
  const { updateLater, updateWindow } = await browser.storage.session.get(["updateLater", "updateWindow"]);
  if (!updateAuto || updateLater) return;
  if (updateWindow && await browser.windows.get(updateWindow).then(() => true, () => false)) return;
  if (!["ok", "registered"].includes(await ensureHost())) return;
  let info;
  try {
    info = await browser.runtime.sendNativeMessage(HOST, { type: "update_check" });
  } catch (e) {
    return;
  }
  if (!info || info.type !== "update_info" || !info.newer || !info.latest) return;
  if (info.kind === "snap" || info.latest.version === updateSkip) return;
  const win = await browser.windows.create({
    url: browser.runtime.getURL("update/update.html"),
    type: "popup", width: 480, height: 560, allowScriptsToClose: true,
  });
  await browser.storage.session.set({ updateWindow: win.id });
}

// ---------------------------------------------------------------------------
// Tab sharing: which tabs the Lobster AI agent may see (kept for this session).
// ---------------------------------------------------------------------------
async function getShared() {
  const { shared } = await browser.storage.session.get("shared");
  return new Set(shared || []);
}
async function setShared(tabId, on) {
  const shared = await getShared();
  if (on) shared.add(tabId); else shared.delete(tabId);
  await browser.storage.session.set({ shared: [...shared] });
  browser.lobster.setTabShared(tabId, on).catch(() => {});
  browser.runtime.sendMessage({ type: "shared-changed" }).catch(() => {});
}
browser.menus.onShown.addListener(async (info, tab) => {
  if (!info.contexts.includes("tab") || !tab) return;
  const on = (await getShared()).has(tab.id);
  browser.menus.update("lobster-share", { visible: !on });
  browser.menus.update("lobster-unshare", { visible: on });
  browser.menus.refresh();
});
browser.tabs.onRemoved.addListener(async tabId => {
  const shared = await getShared();
  if (shared.delete(tabId)) await browser.storage.session.set({ shared: [...shared] });
});

// ---------------------------------------------------------------------------
// Download resumer: interrupted downloads resume by themselves (5 s, 30 s,
// 2 min, then every 10 min, up to 8 tries); a finished file smaller than the
// size the server announced is flagged.
// ---------------------------------------------------------------------------
const RETRY_SECONDS = [5, 30, 120, 600, 600, 600, 600, 600];
const NO_RETRY = new Set(["USER_CANCELED", "FILE_ACCESS_DENIED", "FILE_NO_SPACE", "FILE_NAME_TOO_LONG", "FILE_TOO_LARGE", "FILE_BLOCKED", "FILE_VIRUS_INFECTED", "FILE_SECURITY_CHECK_FAILED", "SERVER_FORBIDDEN", "SERVER_UNAUTHORIZED", "SERVER_BAD_CONTENT"]);

async function tries(id, add) {
  const key = "dl-" + id;
  const got = (await browser.storage.session.get(key))[key] || 0;
  if (add) await browser.storage.session.set({ [key]: got + 1 });
  return got;
}
function notify(title, message) {
  browser.notifications.create({ type: "basic", title, message, iconUrl: "icons/ai.svg" }).catch(() => {});
}
async function scheduleResume(item) {
  if (!item || NO_RETRY.has(item.error) || item.state !== "interrupted") return;
  const n = await tries(item.id, false);
  if (!item.canResume) {
    if (n === 0) notify("Download stopped", `${shortName(item)} can't be resumed: the server doesn't support it. Try downloading it again.`);
    await tries(item.id, true);
    return;
  }
  if (n >= RETRY_SECONDS.length) {
    notify("Download failed", `${shortName(item)} failed after ${n} tries. Retry it from the Downloads panel.`);
    return;
  }
  await tries(item.id, true);
  browser.alarms.create("resume-" + item.id, { when: Date.now() + RETRY_SECONDS[n] * 1000 });
}
function shortName(item) {
  return (item.filename || item.url || "The download").split(/[\\/]/).pop();
}
browser.downloads.onChanged.addListener(async delta => {
  if (delta.state && delta.state.current === "interrupted") {
    const [item] = await browser.downloads.search({ id: delta.id });
    scheduleResume(item);
  } else if (delta.state && delta.state.current === "complete") {
    const [item] = await browser.downloads.search({ id: delta.id });
    if (item && item.totalBytes > 0 && item.fileSize > 0 && item.fileSize < item.totalBytes) {
      notify("Download may be incomplete", `${shortName(item)} is smaller than the server said (${item.fileSize} of ${item.totalBytes} bytes).`);
    } else if (item && (await tries(item.id, false)) > 0) {
      notify("Download resumed and finished", `${shortName(item)} is complete.`);
    }
  }
});
browser.alarms.onAlarm.addListener(async alarm => {
  if (alarm.name === UPDATE_ALARM) {
    autoUpdateCheck().catch(e => console.warn("Lobster update check:", e));
    return;
  }
  if (!alarm.name.startsWith("resume-")) return;
  const id = Number(alarm.name.slice(7));
  const [item] = await browser.downloads.search({ id });
  if (!item || item.state !== "interrupted") return;
  browser.downloads.resume(id).catch(() => scheduleResume(item));
});
async function resumeInterrupted() {
  const items = await browser.downloads.search({ state: "interrupted" });
  for (const item of items) scheduleResume(item);
}

browser.menus.onClicked.addListener((info, tab) => {
  if (info.menuItemId === "lobster-share" || info.menuItemId === "lobster-unshare") {
    if (tab) setShared(tab.id, info.menuItemId === "lobster-share");
    return;
  }
  const pending = info.menuItemId === "lobster-explain"
    ? { task: "explain", selection: (info.selectionText || "").slice(0, 8000), tabId: tab && tab.id }
    : { task: "summarize", tabId: tab && tab.id };
  // Opening the sidebar must happen straight away, inside the click.
  browser.sidebarAction.open();
  // Kept in session storage, so it survives this page being unloaded.
  browser.storage.session.set({ pending }).then(() => {
    // If the sidebar was already open, tell it now.
    browser.runtime.sendMessage({ type: "pending" }).catch(() => {});
  });
});

browser.runtime.onMessage.addListener(message => {
  if (message && message.type === "take-pending") {
    return browser.storage.session.get("pending").then(({ pending }) =>
      browser.storage.session.remove("pending").then(() => pending || null));
  }
  if (message && message.type === "ensure-host") {
    return ensureHost();
  }
  return undefined;
});
