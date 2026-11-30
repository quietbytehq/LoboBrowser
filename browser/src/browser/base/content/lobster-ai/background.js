/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/* Lobster AI background: registers DSH with the browser, adds the right-click
 * menu entries, and hands a pending task to the sidebar when one is opened
 * from the menu. The conversation itself lives in the sidebar, which talks to
 * DSH directly; when the sidebar closes, DSH exits. */

"use strict";

let pending = null;

// Resolves to "ok", "registered", "missing" (no DSH in this build) or "error".
const hostReady = browser.lobster.ensureHost().catch(error => {
  console.error("Lobster AI: could not register DSH", error);
  return "error";
});

browser.menus.create({
  id: "lobster-explain",
  title: "Explain with Lobster AI",
  contexts: ["selection"],
});
browser.menus.create({
  id: "lobster-summarize",
  title: "Summarise this page with Lobster AI",
  contexts: ["page"],
});

browser.menus.onClicked.addListener((info, tab) => {
  pending = info.menuItemId === "lobster-explain"
    ? { task: "explain", selection: (info.selectionText || "").slice(0, 8000), tabId: tab && tab.id }
    : { task: "summarize", tabId: tab && tab.id };
  // Opening the sidebar must happen straight away, inside the click.
  browser.sidebarAction.open();
  // If the sidebar was already open, tell it now.
  browser.runtime.sendMessage({ type: "pending" }).catch(() => {});
});

browser.runtime.onMessage.addListener(message => {
  if (message && message.type === "take-pending") {
    const p = pending;
    pending = null;
    return Promise.resolve(p);
  }
  if (message && message.type === "ensure-host") {
    return hostReady;
  }
  return undefined;
});
