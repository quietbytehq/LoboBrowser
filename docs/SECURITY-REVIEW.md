# Security review: v0.2.0

Reviewed 30 November 2026, before the v0.2.0 release. Scope: DSH (the Rust AI service), the native-messaging link, the Lobster AI add-on and sidebar, and Lobster's own browser-window code. The Firefox engine itself and uBlock Origin were not reviewed.

## Summary

No key leaks were found in testing. A fake API key entered in the setup wizard was not found in the browser profile, DSH's settings, the browser log or the sidebar page after saving. The review found one serious design gap, any Firefox-based browser being able to start DSH, and several smaller ones. All are fixed in v0.2.0.

## Findings and fixes

| # | Finding | Risk | Fix in v0.2.0 |
| --- | --- | --- | --- |
| 1 | The native-messaging registration lives in `~/.mozilla/native-messaging-hosts`, which every Firefox-based browser on the machine reads. An add-on in another browser using Lobster AI's ID could start DSH and run prompts on the user's paid keys. It could never read a key. | High | DSH checks that the process that started it lives in DSH's own folder (the Lobster install) and refuses to serve anything else. `DSH_ALLOW_ANY_PARENT=1` turns this off for tests. |
| 2 | HTTP redirects were followed. A redirect from a provider could have carried the `Authorization` header to another host. | Medium | Redirects are switched off for every provider request. |
| 3 | Page text was wrapped in `<page>` tags for the model, but a page containing `</page>` could close the wrapper and pose as the user (prompt injection). | Medium | `<page>` and `</page>` in page titles, addresses, text and selections are replaced before sending. Covered by a unit test. |
| 4 | Keys stayed in DSH's memory after use. | Low | Keys are held in `Zeroizing` strings and wiped when dropped, including the key in a `set_key` request. |
| 5 | DSH's settings folder used default permissions. It holds no keys, only the chosen provider and model. | Low | The folder is `0700` and the file `0600`. |
| 6 | No limit on simultaneous answers or answer size. A runaway model or a stuck page could pile up threads or memory. | Low | At most 3 answers stream at once, and an answer is cut off at 256 KB. Request ids are length-checked. |
| 7 | The update check opened whatever link GitHub's API returned. | Low | Only links under this project's releases page are opened, and the version must look like `1.2.3`. |

## Checked and fine

- **Keys never reach the browser.** DSH replies carry only a masked hint (`sk-…a9F2`). The key field is cleared the moment the key is sent, and the key is never put in the page, storage or logs.
- **Domain lock.** A key is attached only when the request URL's host is the provider's own host or a subdomain of it (`dsh_vault::host_allowed`, unit-tested against look-alike hosts).
- **TLS.** Cloud providers are reached over HTTPS with certificate checks (rustls). Ollama is reached only on `127.0.0.1` and never gets a key.
- **Error messages.** Provider errors pass through `redact`, which masks the key if a provider ever echoes it back.
- **Message size.** DSH refuses browser messages over 1 MiB.
- **Sidebar rendering.** Model output can be steered by a web page, so the Markdown renderer builds DOM nodes and never uses `innerHTML`. Links are limited to `http` and `https` and open with `noopener noreferrer`.
- **Add-on permissions.** `nativeMessaging`, `tabs`, `<all_urls>` (to read the page the user asks about), `menus` and `storage`. Page text is read only when the user asks, and only from `http` and `https` pages.
- **Experiment API.** It does two things: set the throbber state (a fixed list of values) and write DSH's registration file, pointing to the DSH binary next to the browser.

## Known limits (planned)

- **Personal data is not removed before a prompt leaves the computer.** *Fixed in v0.4:* the privacy gateway (Lite) removes structured personal data and the user's private words before a cloud request; see [DSH.md](DSH.md#privacy-gateway-v04).
- **Windows and macOS** register native hosts differently. The caller check there will come with the Windows installer (Phase 5).
- **No per-key spending caps yet.** *Fixed in v0.4:* daily token limits per provider with a hard stop; see [DSH.md](DSH.md#daily-limits-v04). A spending limit in the provider's dashboard is still a good second guard.
