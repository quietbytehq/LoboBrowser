/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

/* globals ExtensionAPI, Services */

"use strict";

const HOST_NAME = "io.github.quietbytehq.dsh";
const EXTENSION_ID = "lobster-ai@quietbyte";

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

        async setAgentState(state) {
          Services.obs.notifyObservers(null, "lobster-ai-state", state);
        },

        // The browser ships DSH next to its own binary. Native messaging finds
        // hosts through a small JSON file in ~/.mozilla/native-messaging-hosts,
        // so write (or refresh) that file to point at our copy. AppImages mount
        // at a new path on every launch, which is why this runs each start.
        async ensureHost() {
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
