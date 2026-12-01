/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this file,
 * You can obtain one at http://mozilla.org/MPL/2.0/. */

// Lobster welcome page (first run). Privileged chrome page: changes the default
// search engines and the browser theme directly.
"use strict";

const THEME_PREF = "lobster.theme";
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
  const buttons = [...document.querySelectorAll(".themes button")];
  const current = () => Services.prefs.getStringPref(THEME_PREF, "neon");
  const mark = () => {
    const value = current();
    document.documentElement.dataset.theme = value;
    for (const b of buttons) b.setAttribute("aria-checked", String(b.dataset.theme === value));
  };
  for (const b of buttons) {
    b.addEventListener("click", () => { Services.prefs.setStringPref(THEME_PREF, b.dataset.theme); mark(); });
  }
  mark();
}

document.getElementById("start").addEventListener("click", () => {
  window.location.href = "about:home";
});
setupTheme();
setupSearch().catch(e => console.error("Lobster welcome:", e));
