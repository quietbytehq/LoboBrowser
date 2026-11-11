/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this file,
 * You can obtain one at http://mozilla.org/MPL/2.0/. */

// Lobster welcome page (first run). Privileged chrome page: changes the default
// search engines and the browser theme directly.
"use strict";

// Light/dark for the whole browser and websites: ui.systemUsesDarkTheme overrides the
// system setting (1 dark, 0 light); no value means "follow the system".
const THEME_PREF = "ui.systemUsesDarkTheme";
// In this Firefox version the search service is an ES module, not Services.search.
const { SearchService: search } = ChromeUtils.importESModule(
  "moz-src:///toolkit/components/search/SearchService.sys.mjs"
);

async function setupSearch() {
  await search.init();
  const engines = await search.getVisibleEngines();
  const normal = await search.getDefault();
  const priv = await search.getDefaultPrivate();
  for (const [id, current, setter] of [
    ["engine", normal, e => search.setDefault(e, search.CHANGE_REASON.USER)],
    ["engine-private", priv, e => search.setDefaultPrivate(e, search.CHANGE_REASON.USER)],
  ]) {
    const select = document.getElementById(id);
    for (const engine of engines) {
      const opt = document.createElement("option");
      opt.value = engine.name;
      opt.textContent = engine.name;
      opt.selected = engine.name === current?.name;
      select.append(opt);
    }
    select.addEventListener("change", () => {
      const engine = search.getEngineByName(select.value);
      if (engine) setter(engine);
    });
  }
}

function setupTheme() {
  const buttons = [...document.querySelectorAll(".choices button")];
  const current = () =>
    Services.prefs.prefHasUserValue(THEME_PREF) ? String(Services.prefs.getIntPref(THEME_PREF)) : "system";
  const initial = current();
  const mark = () => {
    const value = current();
    for (const b of buttons) b.setAttribute("aria-checked", String(b.dataset.theme === value));
  };
  for (const b of buttons) {
    b.addEventListener("click", () => {
      if (b.dataset.theme === "system") Services.prefs.clearUserPref(THEME_PREF);
      else Services.prefs.setIntPref(THEME_PREF, Number(b.dataset.theme));
      mark();
      document.getElementById("theme-note").hidden = current() === initial;
    });
  }
  mark();
}

document.getElementById("restart").addEventListener("click", () => {
  Services.startup.quit(Ci.nsIAppStartup.eAttemptQuit | Ci.nsIAppStartup.eRestart);
});
document.getElementById("start").addEventListener("click", () => {
  window.location.href = "about:home";
});
setupTheme();
setupSearch().catch(e => console.error("Lobster welcome:", e));
