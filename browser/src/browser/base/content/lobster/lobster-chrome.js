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
      setOrbit(busy || item.getAttribute("ai") === "thinking");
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
      item.setAttribute("tooltiptext", { thinking: "Lobster AI is thinking…", error: "Lobster AI ran into a problem" }[state] || "Lobster AI (Alt+Shift+A)");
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
    setTimeout(() => { try { addThrobber(); } catch (e) { console.error("Lobster throbber:", e); } }, 0);
  }, { once: true });
})();
