# DSH and Lobster AI

DSH is the AI service of Lobster Browser, written in Rust (`dsh/`). Lobster AI is the sidebar that talks to it (`browser/src/browser/base/content/lobster-ai/`).

## How the pieces fit

1. The browser ships the `dsh` binary next to its own binary.
2. On startup, the built-in Lobster AI add-on writes `~/.mozilla/native-messaging-hosts/io.github.quietbytehq.dsh.json`, which points Firefox's native messaging at that binary. Only the `lobster-ai@quietbyte` add-on may use it.
3. When the sidebar first needs DSH, the browser starts it. DSH exits when the sidebar is closed or has been idle for 5 minutes.
4. Messages are JSON with a 4-byte length prefix (see `dsh/crates/protocol`).

## Providers (v0.2)

| Provider | Runs | Key |
| --- | --- | --- |
| Ollama | On this computer (`127.0.0.1:11434`) | none |
| DeepSeek | Cloud (`api.deepseek.com`) | yes |
| OpenRouter | Cloud (`openrouter.ai`) | yes |

All three use the OpenAI-compatible chat API, so one streaming client covers them.

## Keys

- Stored in the OS keychain (Secret Service on Linux) under the service `io.github.quietbytehq.dsh`, one entry per provider.
- The sidebar sends a key to DSH once, when the user saves it, and clears the field straight away. DSH never sends a key back: the browser only ever sees a masked hint such as `sk-…a9F2`.
- A key is attached only to requests for its provider's own host (`dsh_vault::host_allowed`). Error messages from providers are run through `redact` before they reach the browser.
- DSH's settings file (`~/.config/lobster-dsh/settings.json`) holds the chosen provider and model, never keys.

## Page content

Page text is sent only when the user asks about a page ("Include this page" is on by default and can be unticked). It is wrapped in `<page>` tags and the model is told to treat it as data, not instructions. At most 30,000 characters of a page are sent. Personal-data removal arrives with the privacy gateway in Phase 3.

## Running DSH by hand

```sh
cd dsh
cargo test --workspace
cargo build --release
./target/release/dsh install-host    # register for a Firefox-based browser without the add-on doing it
./target/release/dsh uninstall-host
```

`DSH_VAULT=memory` keeps keys in memory only (for tests); `DSH_CONFIG_DIR` moves the settings file.
