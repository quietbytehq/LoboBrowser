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
  });
}
browser.runtime.onInstalled.addListener(() => { createMenus(); ensureHost(); });
browser.runtime.onStartup.addListener(() => { createMenus(); ensureHost(); });

browser.menus.onClicked.addListener((info, tab) => {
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
