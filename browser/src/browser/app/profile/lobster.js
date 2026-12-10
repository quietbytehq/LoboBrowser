// Lobster Browser default preferences.
// Included at the end of Firefox's default prefs (browser/app/profile/firefox.js),
// so these override Firefox's defaults. Users can still change them in about:config.
// Grouped by purpose. Each line should have a reason; remove anything that breaks sites.

// --- Telemetry and studies: off ---
pref("datareporting.policy.dataSubmissionEnabled", false);
pref("datareporting.healthreport.uploadEnabled", false);
pref("toolkit.telemetry.enabled", false);
pref("toolkit.telemetry.unified", false);
pref("toolkit.telemetry.archive.enabled", false);
pref("app.shield.optoutstudies.enabled", false);
pref("app.normandy.enabled", false);
pref("browser.discovery.enabled", false);

// --- Pocket and sponsored content: off ---
pref("extensions.pocket.enabled", false);
pref("browser.newtabpage.activity-stream.showSponsored", false);
pref("browser.newtabpage.activity-stream.showSponsoredTopSites", false);
pref("browser.newtabpage.activity-stream.feeds.section.topstories", false);
pref("browser.urlbar.suggest.quicksuggest.sponsored", false);
pref("browser.urlbar.suggest.quicksuggest.nonsponsored", false);

// --- Firefox's own AI chatbot sidebar: off (Lobster uses DSH instead) ---
pref("browser.ml.chat.enabled", false);

// --- Search: separate default engine for private windows ---
// Normal windows default to Google, private windows to DuckDuckGo
// (set by the SearchEngines policy in browser/distribution/policies.json).
pref("browser.search.separatePrivateDefault", true);
pref("browser.search.separatePrivateDefault.ui.enabled", true);

// --- Speed and memory ---
pref("browser.tabs.unloadOnLowMemory", true);
// Network: more parallel connections, longer DNS/TLS caches, no request pacing.
pref("network.http.max-connections", 1800);
pref("network.http.max-persistent-connections-per-server", 10);
pref("network.http.max-urgent-start-excessive-connections-per-host", 5);
pref("network.http.pacing.requests.enabled", false);
pref("network.dnsCacheExpiration", 3600);
pref("network.ssl_tokens_cache_capacity", 10240);
// Rendering: paint pages less often while they are still loading (fewer reflows).
pref("content.notify.interval", 100000);
// Cache: lighter compression of cached scripts, bigger media memory cache.
pref("browser.cache.jsbc_compression_level", 3);
pref("media.memory_cache_max_size", 65536);
// Session: save open tabs every 60 s instead of 15 s (less disk work).
pref("browser.sessionstore.interval", 60000);
// Memory: fewer content processes for ordinary web pages (Firefox default 8;
// site isolation still gives each site its own process), fewer pages kept
// alive for instant Back/Forward, and fewer closed tabs/windows remembered.
pref("dom.ipc.processCount", 4);
pref("browser.sessionhistory.max_total_viewers", 2);
pref("browser.sessionstore.max_tabs_undo", 10);
pref("browser.sessionstore.max_windows_undo", 1);
// Fewer spare content processes kept ready (Firefox default 3); each costs RAM
// while idle. One is enough to keep new tabs quick.
pref("dom.ipc.processPrelaunch.fission.number", 1);
// Firefox's own on-device AI (link previews, smart tab groups, AI features in
// add-ons): off. Lobster AI does this through DSH; the ML engine is a heavy
// extra process. Page translation stays available (it only loads when used).
pref("browser.ml.enable", false);
pref("browser.ml.chat.page", false);
pref("browser.ml.linkPreview.enabled", false);
pref("browser.tabs.groups.smart.enabled", false);
pref("browser.tabs.groups.smart.userEnabled", false);
pref("extensions.ml.enabled", false);
// No background fetching of add-on recommendations or region lookups.
pref("extensions.getAddons.cache.enabled", false);
pref("extensions.htmlaboutaddons.recommendations.enabled", false);
pref("browser.region.update.enabled", false);
// Background work: no crash-report prompts, no ping sending.
pref("browser.tabs.crashReporting.sendReport", false);
pref("browser.newtabpage.activity-stream.feeds.telemetry", false);
pref("browser.newtabpage.activity-stream.telemetry", false);
pref("browser.ping-centre.telemetry", false);

// --- New tab and home: Lobster's own page (see browser/extensions/newtab/prerendered/lobster-newtab.html) ---
pref("browser.startup.homepage.abouthome_cache.enabled", false);

// --- Update prefs missing from the surfer-generated branding prefs ---
// Without app.update.checkInstallTime.days, startup throws before the
// "first window ready" step, so the new tab page never initialises (blank new tabs).
// Lobster has no update server yet, so the old-build check is off as well.
pref("app.update.checkInstallTime", false);
pref("app.update.checkInstallTime.days", 2);
pref("app.update.interval", 86400);
pref("app.update.badgeWaitTime", 0);

// --- First run: no Mozilla onboarding (the Lobster GitHub page opens instead; set in the branding prefs by scripts/fix-branding-urls.sh) ---
pref("browser.aboutwelcome.enabled", false);

// --- Lobster updates (AppImage / tarball; the snap is updated by the Snap Store) ---
// Handled by the Lobster AI add-on and DSH: checked a minute after start and once a
// day, signed and verified before install. Turn automatic checks off in the update
// window (right-click the Lobster logo > Check for updates…).

// --- Look: Lobster theme (neon = Neon Night, pastel = Pastel Pop, holo = Holo Chrome) ---
// Switch on the welcome page or by right-clicking the Lobster logo at the top right.
pref("lobster.theme", "neon");

// --- Privacy quick wins ---
// Cookie banners: reject automatically where possible (normal and private windows).
pref("cookiebanners.service.mode", 1);
pref("cookiebanners.service.mode.privateBrowsing", 1);
// HTTPS-only: always load the secure version, warn if a site has none.
pref("dom.security.https_only_mode", true);
// Strict tracking protection plus fingerprinting protection.
pref("browser.contentblocking.category", "strict");
pref("privacy.trackingprotection.enabled", true);
pref("privacy.trackingprotection.socialtracking.enabled", true);
pref("privacy.fingerprintingProtection", true);
pref("network.cookie.cookieBehavior", 5);
