<p align="center">
  <img src="assets/logo/lobster-logo.png" alt="Lobster Browser logo" width="180">
</p>

<h1 align="center">Lobster Browser</h1>

<p align="center">
  A fast, ad-free Firefox-based browser with a private AI agent built in.<br>
  Hard shell outside. Your data stays inside.
</p>

---

> **Status:** v0.7.0 is out on [GitHub Releases](https://github.com/quietbytehq/LoboBrowser/releases), on Firefox 153.8.0esr. It has the Lobster AI sidebar and agent, the download resumer, three themes, the privacy gateway with daily limits (0.4), signed one-click updates (0.5), more AI providers (0.6), and model comparison plus a lighter build (0.7), agent safety with an activity log (0.8), and a PIN lock, key backup and background agent tasks (0.9).

## What it is

Lobster Browser is a Firefox ESR fork with **DSH**, a local AI agent written in Rust, built in.

- **Fast and ad-free**: ad and tracker blocking on by default, telemetry and sponsored content removed, cookie banners rejected automatically.
- **Your choice of AI**: DeepSeek, OpenAI, Claude, Grok, Qwen, OpenRouter, or local models through Ollama.
- **An agent that does things**: Lobster AI reads, clicks, types, searches and downloads in the tabs you share with it, and asks before anything risky.
- **You choose what it sees**: one switch for agent access, and only the tabs you share. It never types passwords or card numbers.
- **Keys you can trust it with**: API keys live in your OS keychain and are locked to their provider's address. The browser itself never holds a key.
- **Downloads that finish**: broken downloads resume automatically, even after a restart.
- **Three themes**: Neon Night, Pastel Pop and Holo Chrome.
- **Works with zero accounts**: search plus a local model needs no sign-in at all.

- **Privacy gateway** (0.4): emails, phone, ID and card numbers, IBANs, IP addresses, keys and your own private words are replaced with placeholders before a prompt goes to a cloud provider, and put back in the answer on your computer.
- **Updates in one click** (0.5): Lobster checks GitHub, downloads the new version, checks its signature and restarts into it. See [docs/UPDATES.md](docs/UPDATES.md).
- **Daily limits** (0.4): a token limit per provider with a warning at 80% and a hard stop, and a usage panel.
- **Compare models** (0.7): ask up to three models the same question and see their answers side by side, with timing and token use; keep the best one for follow-ups.
- **Agent safety and activity log** (0.8): the agent ignores hidden text and instructions planted in pages, warns you when a page tries, asks before sending data in a web address, and 📜 Activity shows every action and AI request.
- **PIN lock and key backup** (0.9): lock Lobster AI with a PIN, and save all your API keys in one passphrase-encrypted file for a reinstall or a new computer. The agent now keeps working in the background while you chat.

## Default search

| Window | Default engine |
| --- | --- |
| Normal | Google |
| Private | DuckDuckGo |

Both can be changed on first run or in Settings.

## User guide

A PDF user guide is in this repo: [docs/LoboBrowser-User-Guide-v0.1.0.pdf](docs/LoboBrowser-User-Guide-v0.1.0.pdf). It was written for v0.1.0, so it predates the privacy gateway, daily limits and one-click updates in 0.4/0.5 — see [docs/UPDATES.md](docs/UPDATES.md) and the Roadmap for those.

## Repository layout

```
LoboBrowser/
├── browser/            Firefox fork (managed with surfer)
│   ├── patches/        Lobster changes to Firefox, as plain patch files
│   ├── branding/       Names, icons, splash, about page
│   ├── src/            Lobster files copied into Firefox (default prefs and their patch)
│   ├── configs/        Build settings and the Lobster branding
│   └── distribution/   Enterprise policies (search engines, uBlock Origin, telemetry off)
├── dsh/                DSH agent engine (Rust workspace)
│   └── crates/
│       ├── dsh/        Service binary: starts DSH, wires the parts together
│       ├── protocol/   Messages between the browser and DSH (native messaging)
│       ├── vault/      API key vault on top of the OS keychain
│       ├── router/     Sends each request to the chosen model provider
│       ├── tools/      Agent tools on this computer: shared folders, sandbox, MCP client
│       └── gateway/    Privacy gateway and spending limits
├── docs/               Architecture, build, performance and DSH guides
└── assets/             Logo and artwork
```

## Building

See [docs/BUILD.md](docs/BUILD.md). In short: a Linux machine with about 40 GB of free disk and 16 GB+ of RAM, Node.js for surfer, and Rust for DSH.

## AI sidebar and DSH

How the sidebar, DSH and the key vault fit together: [docs/DSH.md](docs/DSH.md).

The agent can also work in folders you share, run commands in a sandbox and use MCP tools such as REA: [docs/COMPUTER.md](docs/COMPUTER.md).

## Roadmap

See [ROADMAP.md](ROADMAP.md). Linux first; Windows arrives with v1.0.

## Security

API keys and the agent's machine access are the most sensitive parts of this project. Please read [SECURITY.md](SECURITY.md) and report vulnerabilities privately.

## Licence

[Mozilla Public License 2.0](LICENSE), the same licence as Firefox.

Lobster Browser is an independent project by [Quietbyte](https://github.com/quietbytehq). It is not affiliated with or endorsed by Mozilla. Firefox is a trademark of the Mozilla Foundation.
