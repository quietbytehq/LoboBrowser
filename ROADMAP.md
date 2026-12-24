# Roadmap

Core first: a fast, ad-free browser you can use every day, then the AI, then the agent.
Each phase ends in a tagged GitHub release. Estimates are rough, part-time.

## Phase 0 — Foundations (1–2 weeks)

- [x] Check "Lobster Browser" is free on GitHub, Flathub and the Snap Store
- [x] Create this repo with licence, README and roadmap
- [x] Logo icon sizes (16–512 px) and a flat one-colour version for the toolbar
- [x] Build environment ready (about 40 GB disk, 16 GB+ RAM)
- [x] Plain Firefox ESR builds from source through surfer
- [x] Design the Rust DSH: module layout, config format, native messaging protocol
- [ ] GitHub Actions for Linux builds (moved to Phase 5; builds are local for now)

**Gate:** stock Firefox ESR builds from the repo, locally and in CI.

## Phase 1 — Core browser (v0.1, 3–5 weeks)

- [x] Lobster branding: app name, profile, icons, about page, new-tab page
- [x] Light and dark theme
- [x] Splash on first launch after each reboot (can be turned off; still logo with reduce-motion)
- [x] Lobster throbber in the toolbar: ring orbits while a page loads
- [x] uBlock Origin bundled and on by default (per-site shield button: uBlock's own toolbar button)
- [x] Remove telemetry, Pocket, sponsored content, Firefox's AI chatbot sidebar
- [x] Tuned performance settings; unload inactive tabs
- [x] Lighter build (v0.7): no Mozilla updater, crash reporter or on-device AI runtime; uBlock without its two privacy lists (strict tracking protection covers them); fewer idle processes; measured with `scripts/measure.sh`
- [x] Search: Google (normal), DuckDuckGo (private), plus Brave Search, Startpage (SearXNG: add your own instance)
- [x] Linux tarball and AppImage

**Gate:** one week as your main browser with no blocking bugs, no slower than stock Firefox.

## Phase 2 — DSH core and AI sidebar (v0.2, 4–6 weeks)

- [x] Rust DSH service: starts on first use, stops when idle
- [x] Native messaging link between browser and DSH
- [x] Model router: DeepSeek and OpenRouter, plus Ollama for local models
- [x] Key vault: OS keychain, keys locked to provider domains, masked in the UI, never logged
- [x] Setup wizard: mode, provider and key, summary
- [x] AI sidebar: ask about the page, summarise, explain a selection
- [x] Throbber states: thinking, done, error

**Gate:** a new user installs, runs the wizard, adds a key and summarises any page; no key appears in any file, log or web page. *Passed: v0.2.0.*

## Done early, in v0.3

- [x] Web agent: read, click, type, scroll, search, collect links and download, in tabs the user shares
- [x] Tab access switch and per-tab sharing, with a dot on shared tabs
- [x] Approval before submitting, buying, sending, logging in or downloading; never types into password or card fields
- [x] Stop button; at most 25 steps per task
- [x] Download resumer with back-off, also after a restart
- [x] Themes: Neon Night, Pastel Pop, Holo Chrome; new new-tab page
- [x] Cookie-banner rejection, HTTPS-only, strict tracking and fingerprinting protection
- [x] Firefox 153.8.0esr

## Phase 3 — Privacy and limits (v0.4, 3–4 weeks)

- [x] Privacy gateway Lite (patterns), with the user's own private words; originals put back into answers and agent actions
- [ ] Privacy gateway Standard (small detection model in Rust) for names and addresses in running text
- [ ] Optional Full mode via a Presidio add-on
- [x] What was removed is shown with each message; a "Try it" preview in Privacy & limits
- [x] Per-provider daily token caps with an 80% warning and a hard stop; usage panel (last 7 days)
- [x] Audit log: every AI request (provider, model, tokens, items removed; no content), in 📜 Activity (v0.8)
- [x] Optional PIN lock (Argon2id, locks after 5 minutes idle); encrypted key backup and restore (v0.9)
- [x] More providers: Qwen, OpenAI, Claude, Grok (v0.6)

**Gate:** a test page full of fake personal data is summarised with all of it removed; caps stop requests at their limit.

## Phase 4 — Agent (v0.6, 5–8 weeks)

- [x] Web agent: read, fill and click, with approval before each submit or send (v0.3)
- [x] Compare answers from up to three models side by side (v0.7)
- [x] Background agent tasks: the agent keeps working in its own log while you chat or compare (v0.9)
- [x] MCP support in DSH, starting with the REA reverse-engineering tools (v0.10)
- [x] Machine access levels: Off, Read-only, Ask every time, Trusted folders (v0.10)
- [x] Full action log of the agent, with export (v0.8)
- [x] Sandboxed commands (bubblewrap) with a stop button (v0.10)
- [x] Throbber states: acting, waiting for approval (v0.8)
- [x] Prompt-injection defences: hidden text not read, tool results marked as untrusted, injection warnings, data-in-address guard (v0.8)
- [ ] Prompt-injection test pages (`browser/tests/agent-injection`), all passing with real models

**Gate:** 10 sample tasks done correctly; every injection test page passed.

## Phase 5 — Release (v1.0, 4–6 weeks)

- [ ] Snap Store and Flathub packages
- [ ] Windows build and installer
- [ ] Remote LAN mode (DSH server, IT-managed keys)
- [x] Signed self-updates for the AppImage and tarball (v0.5; see docs/UPDATES.md)
- [x] ESR rebase routine (`update-esr.sh` on the build machine)
- [ ] Security review of vault and agent

**Gate:** v1.0 live on GitHub, the Snap Store and Flathub, with a Windows installer.

## After 1.0

Native ad blocking with adblock-rust, a multi-connection download engine, workspaces and vertical tabs, offline page saving.
