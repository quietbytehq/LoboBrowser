/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this file,
 * You can obtain one at http://mozilla.org/MPL/2.0/. */

// Lobster additions to the main browser window: the splash after a reboot and
// the classic throbber. Loaded by browser.xhtml.

"use strict";

(function LobsterChrome() {
  const BASE = "chrome://browser/content/lobster/";

  // ---------------------------------------------------------------------------
  // Splash: shown on the first window after each reboot (or every launch / never).
  // lobster.splash.mode = "boot" (default) | "always" | "never"
  // ---------------------------------------------------------------------------
  function readBootId() {
    // Linux: changes on every boot. Other systems: no boot id yet, so "boot" mode
    // falls back to showing the splash once per browser start.
    try {
      const file = Cc["@mozilla.org/file/local;1"].createInstance(Ci.nsIFile);
      file.initWithPath("/proc/sys/kernel/random/boot_id");
      if (!file.exists()) return "";
      const stream = Cc["@mozilla.org/network/file-input-stream;1"].createInstance(Ci.nsIFileInputStream);
      stream.init(file, -1, 0, 0);
      // /proc files report a size of 0, so read the fixed 36-character id directly.
      const bin = Cc["@mozilla.org/binaryinputstream;1"].createInstance(Ci.nsIBinaryInputStream);
      bin.setInputStream(stream);
      const id = bin.readBytes(36).trim();
      stream.close();
      return id;
    } catch (e) {
      return "";
    }
  }

  function shouldShowSplash() {
    if (window.opener) return false; // only the first, normal window
    const mode = Services.prefs.getStringPref("lobster.splash.mode", "boot");
    if (mode === "never") return false;
    const others = [...Services.wm.getEnumerator("navigator:browser")].filter(w => w !== window);
    if (others.length) return false;
    if (mode === "always") return true;
    const bootId = readBootId() || "session-" + Services.startup.getStartupInfo().process?.getTime();
    if (Services.prefs.getStringPref("lobster.splash.lastBootId", "") === bootId) return false;
    Services.prefs.setStringPref("lobster.splash.lastBootId", bootId);
    return true;
  }

  function showSplash() {
    const frame = document.createElementNS("http://www.w3.org/1999/xhtml", "iframe");
    frame.id = "lobster-splash";
    frame.setAttribute("src", BASE + "splash.html");
    document.documentElement.appendChild(frame);
    // The address bar sits in the top layer (above any z-index), so hide it meanwhile.
    document.documentElement.setAttribute("lobster-splash", "true");
    let gone = false;
    const hide = () => {
      if (gone) return;
      gone = true;
      frame.classList.add("lobster-fade");
      document.documentElement.removeAttribute("lobster-splash");
      setTimeout(() => frame.remove(), 350);
    };
    // The animation lasts about 2.6 s; it never stays longer than that.
    setTimeout(hide, 2700);
    frame.addEventListener("click", hide);
    window.addEventListener("keydown", hide, { once: true, capture: true });
  }

  // ---------------------------------------------------------------------------
  // Throbber: the Lobster logo at the top right of the toolbar, as browsers
  // had in the Netscape days. While a page loads (or Lobster AI works) a gold
  // comet circles it and the logo glows. Clicking it opens Lobster AI.
  // AI states come from the sidebar: thinking (violet), done (green), error (red).
  // ---------------------------------------------------------------------------
  // ---------------------------------------------------------------------------
  // Themes: lobster.theme = "neon" (default) | "pastel" | "holo". Applied live.
  // Websites follow along: dark for Neon Night, light for the other two.
  // ---------------------------------------------------------------------------
  const THEMES = { neon: "Neon Night", pastel: "Pastel Pop", holo: "Holo Chrome" };
  function currentTheme() {
    const t = Services.prefs.getStringPref("lobster.theme", "neon");
    return t in THEMES ? t : "neon";
  }
  function applyTheme() {
    const t = currentTheme();
    document.documentElement.setAttribute("lobster-theme", t);
    // 0 = dark, 1 = light for web content.
    Services.prefs.setIntPref("layout.css.prefers-color-scheme.content-override", t === "neon" ? 0 : 1);
  }
  applyTheme();
  const themeObserver = () => applyTheme();
  Services.prefs.addObserver("lobster.theme", themeObserver);
  window.addEventListener("unload", () => Services.prefs.removeObserver("lobster.theme", themeObserver), { once: true });

  const AI_SIDEBAR = "lobster-ai_quietbyte-sidebar-action";
  function addThrobber() {
    const target = document.getElementById("nav-bar-customization-target");
    if (!target || document.getElementById("lobster-throbber")) return;
    const item = document.createXULElement("toolbaritem");
    item.id = "lobster-throbber";
    item.setAttribute("removable", "false");
    item.setAttribute("tooltiptext", "Lobster AI (Alt+Shift+A)");
    const html = tag => document.createElementNS("http://www.w3.org/1999/xhtml", tag);
    const glow = html("div");
    glow.className = "lt-glow";
    const logo = html("img");
    logo.className = "lt-logo";
    logo.setAttribute("src", BASE + "throbber-logo.png");
    logo.setAttribute("alt", "");
    const orbit = html("img");
    orbit.className = "lt-orbit";
    orbit.setAttribute("alt", "");
    item.append(glow, logo, orbit);
    target.appendChild(item);

    // The orbit image is only loaded while busy, so an idle window runs no animation at all.
    let orbitOn = false;
    const setOrbit = on => {
      if (on === orbitOn) return;
      orbitOn = on;
      if (on) orbit.setAttribute("src", BASE + "throbber-orbit.svg");
      else orbit.removeAttribute("src");
    };
    const refresh = () => {
      const busy = !!gBrowser.selectedTab?.hasAttribute("busy");
      item.toggleAttribute("busy", busy);
      setOrbit(busy || ["thinking", "acting"].includes(item.getAttribute("ai")));
    };
    gBrowser.tabContainer.addEventListener("TabAttrModified", e => {
      if (e.target === gBrowser.selectedTab && e.detail?.changed?.includes("busy")) refresh();
    });
    gBrowser.tabContainer.addEventListener("TabSelect", refresh);
    refresh();

    // Right-click the logo to switch themes.
    const menu = document.createXULElement("menupopup");
    menu.id = "lobster-theme-menu";
    for (const [key, label] of Object.entries(THEMES)) {
      const mi = document.createXULElement("menuitem");
      mi.setAttribute("type", "radio");
      mi.setAttribute("name", "lobster-theme");
      mi.setAttribute("label", label);
      mi.addEventListener("command", () => Services.prefs.setStringPref("lobster.theme", key));
      mi.dataset.theme = key;
      menu.append(mi);
    }
    menu.append(document.createXULElement("menuseparator"));
    const upd = document.createXULElement("menuitem");
    upd.setAttribute("label", "Check for updates…");
    upd.addEventListener("command", openUpdatePage);
    menu.append(upd);
    const welcome = document.createXULElement("menuitem");
    welcome.setAttribute("label", "Welcome and tips");
    welcome.addEventListener("command", () => openTrustedLinkIn(BASE + "welcome.html", "tab"));
    menu.append(welcome);
    menu.addEventListener("popupshowing", () => {
      for (const mi of menu.querySelectorAll("menuitem[type=radio]")) mi.setAttribute("checked", String(mi.dataset.theme === currentTheme()));
    });
    document.getElementById("mainPopupSet").append(menu);
    item.setAttribute("context", "lobster-theme-menu");

    item.addEventListener("click", e => {
      if (e.button !== 0) return;
      try { SidebarController.toggle(AI_SIDEBAR); } catch (err) { console.error("Lobster AI:", err); }
    });

    let aiTimer = null;
    const onAiState = (subject, topic, state) => {
      clearTimeout(aiTimer);
      if (state === "idle") item.removeAttribute("ai");
      else item.setAttribute("ai", state);
      item.setAttribute("tooltiptext", { thinking: "Lobster AI is thinking…", acting: "Lobster AI is working in a shared tab…", waiting: "Lobster AI is waiting for your OK (see the sidebar)", error: "Lobster AI ran into a problem" }[state] || "Lobster AI (Alt+Shift+A)");
      if (state === "done" || state === "error") {
        aiTimer = setTimeout(() => {
          item.removeAttribute("ai");
          item.setAttribute("tooltiptext", "Lobster AI (Alt+Shift+A)");
          refresh();
        }, state === "done" ? 2500 : 5000);
      }
      refresh();
    };
    Services.obs.addObserver(onAiState, "lobster-ai-state");
    window.addEventListener("unload", () => Services.obs.removeObserver(onAiState, "lobster-ai-state"), { once: true });
  }


  // ---------------------------------------------------------------------------
  // "Lobster" in the ☰ app menu and under Tools in the menu bar, so the theme
  // switch, Lobster AI and updates are easy to find (not only on right-click).
  // ---------------------------------------------------------------------------
  const GITHUB = "https://github.com/quietbytehq/LoboBrowser";
  const lobsterActions = () => [
    { label: "Lobster AI", key: "Alt+Shift+A", run: () => { try { SidebarController.toggle(AI_SIDEBAR); } catch (e) { console.error("Lobster AI:", e); } } },
    "-",
    ...Object.entries(THEMES).map(([theme, label]) => ({ label, theme, run: () => Services.prefs.setStringPref("lobster.theme", theme) })),
    "-",
    { label: "Check for updates…", run: openUpdatePage },
    { label: "Welcome and tips", run: () => openTrustedLinkIn(BASE + "welcome.html", "tab") },
    { label: "Lobster on GitHub", run: () => openTrustedLinkIn(GITHUB, "tab") },
  ];

  // ☰ menu: a "Lobster" button that slides to its own page, like "More tools".
  function buildLobsterView(multiView) {
    let view = document.getElementById("PanelUI-lobster");
    if (view) return view;
    view = document.createXULElement("panelview");
    view.id = "PanelUI-lobster";
    view.className = "PanelUI-subView";
    view.setAttribute("title", "Lobster");
    const body = document.createXULElement("vbox");
    body.className = "panel-subview-body";
    for (const a of lobsterActions()) {
      if (a === "-") {
        body.append(document.createXULElement("toolbarseparator"));
        continue;
      }
      const b = document.createXULElement("toolbarbutton");
      b.className = "subviewbutton";
      b.setAttribute("label", a.theme ? "Theme: " + a.label : a.label);
      if (a.key) b.setAttribute("shortcut", a.key);
      if (a.theme) {
        b.setAttribute("type", "checkbox");
        b.dataset.theme = a.theme;
      }
      b.addEventListener("command", () => {
        PanelUI.hide();
        a.run();
      });
      body.append(b);
    }
    view.append(body);
    view.addEventListener("ViewShowing", () => {
      for (const b of view.querySelectorAll("[data-theme]")) b.toggleAttribute("checked", b.dataset.theme === currentTheme());
    });
    multiView.append(view);
    return view;
  }

  function addAppMenuEntry(mainView) {
    if (mainView.querySelector("#appMenu-lobster-button")) return;
    const settings = mainView.querySelector("#appMenu-settings-button");
    const body = mainView.querySelector(".panel-subview-body");
    if (!body) return;
    const btn = document.createXULElement("toolbarbutton");
    btn.id = "appMenu-lobster-button";
    btn.className = "subviewbutton subviewbutton-nav";
    btn.setAttribute("label", "Lobster");
    btn.setAttribute("closemenu", "none");
    btn.addEventListener("command", () => {
      buildLobsterView(mainView.closest("panelmultiview"));
      PanelUI.showSubView("PanelUI-lobster", btn);
    });
    if (settings) settings.before(btn);
    else body.append(btn);
  }

  // The ☰ menu is built the first time it opens, so add the entry then.
  window.addEventListener("ViewShowing", e => {
    if (e.target.id === "appMenu-mainView") {
      try { addAppMenuEntry(e.target); } catch (err) { console.error("Lobster menu:", err); }
    }
  });

  // Menu bar (Alt): Tools > Lobster.
  function addToolsMenu() {
    const tools = document.getElementById("menu_ToolsPopup");
    if (!tools || document.getElementById("tools-lobster-menu")) return;
    const menu = document.createXULElement("menu");
    menu.id = "tools-lobster-menu";
    menu.setAttribute("label", "Lobster");
    const popup = document.createXULElement("menupopup");
    for (const a of lobsterActions()) {
      if (a === "-") {
        popup.append(document.createXULElement("menuseparator"));
        continue;
      }
      const mi = document.createXULElement("menuitem");
      mi.setAttribute("label", a.theme ? "Theme: " + a.label : a.label);
      if (a.key) mi.setAttribute("acceltext", a.key);
      if (a.theme) {
        mi.setAttribute("type", "radio");
        mi.setAttribute("name", "lobster-tools-theme");
        mi.dataset.theme = a.theme;
      }
      mi.addEventListener("command", a.run);
      popup.append(mi);
    }
    popup.addEventListener("popupshowing", () => {
      for (const mi of popup.querySelectorAll("[data-theme]")) mi.setAttribute("checked", String(mi.dataset.theme === currentTheme()));
    });
    menu.append(popup);
    tools.prepend(menu, document.createXULElement("menuseparator"));
  }

  // ---------------------------------------------------------------------------
  // Updates are handled by the Lobster AI add-on and DSH (signed, one click).
  // This opens its update page for "Check for updates…" on the logo menu.
  // ---------------------------------------------------------------------------
  function openUpdatePage() {
    const policy = WebExtensionPolicy.getByID("lobster-ai@quietbyte");
    if (!policy) return;
    openTrustedLinkIn(policy.getURL("update/update.html?manual=1"), "tab");
  }

  window.addEventListener("DOMContentLoaded", () => {
    try { if (shouldShowSplash()) showSplash(); } catch (e) { console.error("Lobster splash:", e); }
  }, { once: true });

  window.addEventListener("load", () => {
    // gBrowser is ready after the window's delayed startup begins.
    setTimeout(() => {
      try { addThrobber(); } catch (e) { console.error("Lobster throbber:", e); }
      try { addToolsMenu(); } catch (e) { console.error("Lobster menu:", e); }
    }, 0);
  }, { once: true });
})();
