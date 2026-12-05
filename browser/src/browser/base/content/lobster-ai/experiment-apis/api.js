/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/* globals ExtensionAPI, Services */

"use strict";

const HOST_NAME = "io.github.quietbytehq.dsh";
const EXTENSION_ID = "lobster-ai@quietbyte";

// Runs after Lobster has quit: waits for the browser process to end, moves the
// verified update into place, and starts the new version if asked. Arguments
// are passed separately (never pasted into the script), so paths can't inject.
const FINISH_SCRIPT = `
pid="$1"; kind="$2"; staged="$3"; target="$4"; relaunch="$5"
i=0
while kill -0 "$pid" 2>/dev/null; do
  i=$((i+1)); [ "$i" -gt 240 ] && exit 1
  sleep 0.25
done
if [ "$kind" = appimage ]; then
  mv -f "$staged" "$target" || exit 1
  [ "$relaunch" = 1 ] && exec "$target"
else
  rm -rf "$target.old"
  if mv "$target" "$target.old"; then
    if mv "$staged" "$target"; then rm -rf "$target.old"; else mv "$target.old" "$target"; exit 1; fi
  else
    exit 1
  fi
  [ "$relaunch" = 1 ] && exec "$target/lobster"
fi
exit 0
`;

// A staged update waiting for the browser to close ("Restart later").
let pendingUpdate = null;
const quitObserver = {
  observe() {
    if (pendingUpdate) {
      runFinish(pendingUpdate, false);
      pendingUpdate = null;
    }
  },
};
let quitObserverAdded = false;

function checkStagedPaths(kind, staged, target) {
  if (Services.appinfo.OS != "Linux") {
    throw new Error("Updates from inside Lobster are only available on Linux for now.");
  }
  if (kind == "appimage") {
    const app = Services.env.get("APPIMAGE");
    const name = PathUtils.filename(staged);
    if (!app || target != app || PathUtils.parent(staged) != PathUtils.parent(app) ||
        !/^\.Lobster_Browser-\d+\.\d+\.\d+-x86_64\.AppImage\.staged$/.test(name)) {
      throw new Error("The staged update is not where Lobster expects it.");
    }
  } else {
    const dir = Services.dirsvc.get("GreBinD", Ci.nsIFile).path;
    if (target != dir || staged != dir + ".new") {
      throw new Error("The staged update is not where Lobster expects it.");
    }
  }
}

function runFinish({ kind, staged, target }, relaunch) {
  const sh = Cc["@mozilla.org/file/local;1"].createInstance(Ci.nsIFile);
  sh.initWithPath("/bin/sh");
  const proc = Cc["@mozilla.org/process/util;1"].createInstance(Ci.nsIProcess);
  proc.init(sh);
  const args = ["-c", FINISH_SCRIPT, "lobster-update", String(Services.appinfo.processID), kind, staged, target, relaunch ? "1" : "0"];
  proc.run(false, args, args.length);
}


// The self-updater replaces the AppImage, but the app-menu entry and its icon
// (written by install-local.sh) live outside it. Keep them in step: copy the
// icon bundled in this AppImage and make sure the entry matches the window
// (Wayland app id "lobster-lobster"), so the dock shows the right icon.
async function refreshDesktopEntry() {
  const appimage = Services.env.get("APPIMAGE");
  const appdir = Services.env.get("APPDIR");
  if (Services.appinfo.OS != "Linux" || !appimage || !appdir) {
    return;
  }
  const home = Services.dirsvc.get("Home", Ci.nsIFile).path;
  const desktop = PathUtils.join(home, ".local", "share", "applications", "lobster-browser.desktop");
  if (!(await IOUtils.exists(desktop))) {
    return; // Not installed with install-local.sh: leave the system alone.
  }
  let text = await IOUtils.readUTF8(desktop);
  if (!text.includes(appimage)) {
    return; // The entry points at another copy of Lobster.
  }
  const fixed = text.replace(/^StartupWMClass=.*$/m, "StartupWMClass=lobster-lobster");
  if (fixed != text) {
    await IOUtils.writeUTF8(desktop, fixed, { tmpPath: desktop + ".tmp" });
  }
  const bundled = PathUtils.join(appdir, "lobster.png");
  const icon = PathUtils.join(home, ".local", "share", "icons", "hicolor", "256x256", "apps", "lobster-browser.png");
  if (!(await IOUtils.exists(bundled))) {
    return;
  }
  const want = await IOUtils.read(bundled);
  let have = null;
  try {
    have = await IOUtils.read(icon);
  } catch (e) {
    // No icon yet.
  }
  if (!have || have.length != want.length || have.some((b, i) => b != want[i])) {
    await IOUtils.makeDirectory(PathUtils.parent(icon), { createAncestors: true, ignoreExisting: true });
    await IOUtils.write(icon, want, { tmpPath: icon + ".tmp" });
  }
}

this.lobster = class extends ExtensionAPI {
  getAPI(context) {
    return {
      lobster: {
        async setTabShared(tabId, shared) {
          const tab = context.extension.tabManager.get(tabId, null);
          if (tab && tab.nativeTab) {
            tab.nativeTab.toggleAttribute("lobster-shared", !!shared);
          }
        },

        async getTheme() {
          const t = Services.prefs.getStringPref("lobster.theme", "neon");
          return ["neon", "pastel", "holo"].includes(t) ? t : "neon";
        },

        async finishUpdate(kind, staged, target, restart) {
          checkStagedPaths(kind, staged, target);
          if (!restart) {
            pendingUpdate = { kind, staged, target };
            if (!quitObserverAdded) {
              Services.obs.addObserver(quitObserver, "quit-application-granted");
              quitObserverAdded = true;
            }
            return "on-quit";
          }
          pendingUpdate = null;
          // Bring the tabs back after the restart.
          Services.prefs.setBoolPref("browser.sessionstore.resume_session_once", true);
          runFinish({ kind, staged, target }, true);
          Services.startup.quit(Ci.nsIAppStartup.eAttemptQuit);
          return "restarting";
        },

        async setAgentState(state) {
          Services.obs.notifyObservers(null, "lobster-ai-state", state);
        },

        // The browser ships DSH next to its own binary. Native messaging finds
        // hosts through a small JSON file in ~/.mozilla/native-messaging-hosts,
        // so write (or refresh) that file to point at our copy. AppImages mount
        // at a new path on every launch, which is why this runs each start.
        async ensureHost() {
          refreshDesktopEntry().catch(() => {});
          const exe = Services.dirsvc.get("GreBinD", Ci.nsIFile);
          exe.append(Services.appinfo.OS == "WINNT" ? "dsh.exe" : "dsh");
          if (!exe.exists()) {
            return "missing";
          }
          if (Services.appinfo.OS == "WINNT") {
            // Windows uses the registry; handled by the installer in Phase 5.
            return "unsupported";
          }
          const dir = Services.dirsvc.get("XREUserNativeManifests", Ci.nsIFile);
          dir.append("native-messaging-hosts");
          const file = PathUtils.join(dir.path, HOST_NAME + ".json");
          const manifest = JSON.stringify({
            name: HOST_NAME,
            description: "DSH agent for Lobster Browser",
            path: exe.path,
            type: "stdio",
            allowed_extensions: [EXTENSION_ID],
          }, null, 2);
          try {
            if ((await IOUtils.readUTF8(file)) == manifest) {
              return "ok";
            }
          } catch (e) {
            // Not there yet.
          }
          await IOUtils.makeDirectory(dir.path, { createAncestors: true, ignoreExisting: true });
          await IOUtils.writeUTF8(file, manifest, { tmpPath: file + ".tmp" });
          return "registered";
        },
      },
    };
  }
};
