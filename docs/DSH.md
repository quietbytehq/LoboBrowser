# DSH and Lobster AI

DSH is the AI service of Lobster Browser, written in Rust (`dsh/`). Lobster AI is the sidebar that talks to it (`browser/src/browser/base/content/lobster-ai/`).

## How the pieces fit

1. The browser ships the `dsh` binary next to its own binary.
2. On startup, the built-in Lobster AI add-on writes `~/.mozilla/native-messaging-hosts/io.github.quietbytehq.dsh.json`, which points Firefox's native messaging at that binary. Only the `lobster-ai@quietbyte` add-on may use it.
3. When the sidebar first needs DSH, the browser starts it. DSH exits when the sidebar is closed or has been idle for 5 minutes.
4. Messages are JSON with a 4-byte length prefix (see `dsh/crates/protocol`).

## Providers

| Provider | Runs | Key |
| --- | --- | --- |
| Ollama | On this computer (`127.0.0.1:11434`) | none |
| DeepSeek | Cloud (`api.deepseek.com`) | yes |
| OpenRouter | Cloud (`openrouter.ai`) | yes |
| OpenAI | Cloud (`api.openai.com`) | yes |
| Claude (Anthropic) | Cloud (`api.anthropic.com`, OpenAI-compatible endpoint) | yes |
| Grok (xAI) | Cloud (`api.x.ai`) | yes |
| Qwen (Alibaba Cloud Model Studio) | Cloud (`dashscope-intl.aliyuncs.com`, international) | yes |

All of them use the OpenAI-compatible chat API, so one streaming client covers them.

## Keys

- Stored in the OS keychain (Secret Service on Linux) under the service `io.github.quietbytehq.dsh`, one entry per provider.
- The sidebar sends a key to DSH once, when the user saves it, and clears the field straight away. DSH never sends a key back: the browser only ever sees a masked hint such as `sk-…a9F2`.
- A key is attached only to requests for its provider's own host (`dsh_vault::host_allowed`). Error messages from providers are run through `redact` before they reach the browser.
- DSH's settings file (`~/.config/lobster-dsh/settings.json`) holds the chosen provider and model, never keys.

## Page content

Page text is sent only when the user asks about a page ("Include this page" is on by default and can be unticked). It is wrapped in `<page>` tags and the model is told to treat it as data, not instructions. At most 30,000 characters of a page are sent. Personal-data removal arrives with the privacy gateway in Phase 3.

## Agent mode (v0.3)

In Agent mode the sidebar sends DSH an `agent` request with the conversation so far and a list of tools (OpenAI-style function definitions). DSH adds its own system prompt, streams the model's answer back as `delta` messages, and returns any tool calls as a `tool_calls` message before `done`. The sidebar runs the tools in the browser, adds the results to the conversation and sends the next `agent` request.

- **DSH's prompt is fixed.** System messages from the browser are dropped, so neither a web page nor the add-on can replace DSH's rules. Tool output is marked as untrusted data, and the model is told never to type passwords and to say what it will do before a risky step.
- **History is bounded.** DSH keeps the last 40 messages and never starts the history on a tool result. At most 32 tool calls are accepted per step.
- **Tools run in the browser, not in DSH.** DSH never touches pages, files or the network on the agent's behalf; it only talks to the model provider.

### Tools

| Tool | What it does |
| --- | --- |
| `list_tabs` | Lists the tabs shared with Lobster AI |
| `read_page` | Reads a shared tab's text and numbers up to 150 links, buttons and fields |
| `click`, `type_text`, `scroll` | Act on a numbered element in a shared tab |
| `open_url`, `navigate` | Open a new tab (shared automatically) or go to an address in a shared tab |
| `web_search` | Searches DuckDuckGo |
| `get_links` | Collects links, images and PDFs from a shared tab |
| `download` | Saves a file to the Downloads folder |
| `wait` | Waits for a page to finish loading |

### Safety rules in the browser

- Nothing happens unless the **Tab access** switch is on, and only in tabs the user has shared (sidebar list, or right-click a tab).
- Submitting forms, buttons with words like *buy, pay, send, post, delete, log in, subscribe*, and every download need the user's **Allow** first. *Ask before every action* makes every step need it.
- Password and payment fields are marked as protected; `type_text` refuses them.
- A task stops after 25 steps; each tool result is cut to 8,000 characters. The stop button ends a task at once.

## Privacy gateway (v0.4)

Before a request goes to a **cloud** provider, DSH replaces personal data with placeholders (`dsh/crates/gateway`). Requests to Ollama are never changed: they don't leave the computer.

- **What Lite removes:** email addresses; phone numbers (international, Pakistani and US formats); CNIC and US SSN numbers; payment card numbers (Luhn-checked); IBANs (checksum-checked); IPv4 addresses (not `127.x`); API keys, bearer tokens and `password=`/`api_key:` values; names after a title or a label (*Dr Ayesha Siddiqui*, *Name: Omar Farooq*, *my name is …*); and the user's own **private words** (up to 50, 3–100 characters each, case-insensitive).
- **What Lite misses:** names and addresses in running text with no title or label. Add your own to the private words. A Standard level with a small detection model is planned.
- **Placeholders:** `[EMAIL_1]`, `[PHONE_2]`, `[PRIVATE_1]` and so on. The same value gets the same placeholder throughout a request, including the agent's earlier steps, so the model can still refer to it.
- **Putting values back:** DSH puts the originals back into the streamed answer (holding back a split placeholder until it is complete) and into the agent's tool-call arguments. The model never sees the originals; the user and the agent's actions do. The usual approval rules still apply to anything the agent types or sends.
- **Reporting:** a `privacy` message lists what was removed, masked (`f•••@example.org`, `•••67`), and the sidebar shows it above the answer. The Privacy & limits panel has a "Try it" preview (`privacy_preview`).
- Nothing removed is written to disk. The private words are kept in `settings.json` (`0600`).

## Daily limits (v0.4)

- A limit is set per cloud provider, in tokens per day; days follow local time.
- DSH asks providers for exact token counts (`stream_options.include_usage`). When a provider doesn't report them, it estimates about 4 characters a token.
- **Before sending:** a request whose prompt alone would pass the limit is refused.
- **While answering:** `max_tokens` is set to what is left (when under 8,000), and DSH stops the stream itself if the answer passes the limit. Use is recorded even when an answer fails part-way.
- `done` carries the request's use, today's total and the limit; the sidebar warns once a day at 80%.
- Use is kept in `usage.json` (`0600`) for 31 days: tokens and request counts only, never prompts or answers. Up to 3 requests can run at once and each checks the limit when it starts, so the last one of a day can go slightly over.

## Updates (v0.5)

`update_check` and `update_download` drive Lobster's self-updater (`dsh/crates/updater`): DSH finds the newest release on GitHub, downloads the file for this install, verifies its minisign signature against the keys built into DSH and stages it. See [UPDATES.md](UPDATES.md).

## Running DSH by hand

```sh
cd dsh
cargo test --workspace
cargo build --release
./target/release/dsh install-host    # register for a Firefox-based browser without the add-on doing it
./target/release/dsh uninstall-host
```

`DSH_VAULT=memory` keeps keys in memory only (for tests); `DSH_CONFIG_DIR` moves the settings file.

### Adding a provider

Providers are listed in `dsh/crates/router/src/lib.rs` (`PROVIDERS`): an id, a name, the API base URL, the **one host its key may be sent to**, a default model with a few fallbacks, and the page where users get a key. The setup wizard, the privacy gateway and daily limits pick a new provider up automatically. The wizard suggests the default model, or the first fallback the account actually has.
