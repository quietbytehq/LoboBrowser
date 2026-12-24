# The agent on your computer (v0.10)

Lobster AI's agent can work with files on your computer, not only with web pages. It is **off** until you switch it on, and it only ever sees the folders you choose.

Open the sidebar, choose **⚡ Agent**, and open **🖥 This computer**.

## Access levels

| Level | What the agent can do |
|---|---|
| **Off** (default) | Nothing on your computer. |
| **Read only** | List, read and search files in the shared folders. |
| **Ask me** | Also write files and run commands. Every write and every command waits for your **Allow**. |
| **Trusted** | Write and run in the shared folders without asking each time. |

**Ask before every action** (under Tab access) also makes writes, commands and MCP tools ask, whatever the level.

## Shared folders

Type one folder per line, for example `~/projects/my-app`. DSH checks each folder and refuses:

- your home folder as a whole, `/`, and anything that contains your home folder;
- system folders (`/etc`, `/usr`, `/var`, `/proc`, `/dev`, `/boot`, …);
- secret places such as `~/.ssh`, `~/.gnupg`, browser profiles, password stores and cloud credentials.

Inside a shared folder, the agent still can't read or write secrets: SSH and GPG folders, `.env` files, private keys and similar files are always blocked, and symbolic links that point outside the shared folders are refused.

## Commands and the sandbox

Commands (`run_command`) run inside a [bubblewrap](https://github.com/containers/bubblewrap) sandbox:

- only the shared folders exist (system programs are visible read-only); the rest of your home folder does not;
- there is **no network**;
- the environment is cleared, so no keys or tokens leak in;
- a command stops after 2 minutes, output is capped at 64 KB, and **■ Stop** ends it at once.

Commands need bubblewrap: `sudo apt install bubblewrap`. Without it, Lobster still reads and writes files but offers no commands.

## MCP servers

[MCP](https://modelcontextprotocol.io) servers are programs that give the agent more tools. Add one with a name and the command that starts it (for example `npx -y some-mcp-server`), or press **+ REA (binary analysis)** to add the [REA](https://www.npmjs.com/package/rea-agents) reverse-engineering agents (needs Node.js; the first start downloads it and can take a minute).

Some servers have many tools (REA has about 285, and model providers accept at most 128 per request). When the MCP servers offer more than 30 tools, the agent gets a **find_tools** tool instead: it searches the tools by keyword and the matches become available from its next step.

MCP servers run **as you, outside the sandbox**, with your access. Only add servers you trust. Each MCP tool asks for your Allow unless you tick **no asking** for that server. **Check tools** starts the servers and shows how many tools are ready.

## What is logged

Every tool run appears in **📜 Activity** (time, tool, where it ran, and whether it worked). The file contents, commands' output and tool arguments are not stored in DSH's request log. The agent's own action log keeps a short (60-character) summary of each action.

## Rules the code enforces

The browser asks for your Allow, and DSH checks again: a tool that needs your Allow is refused by DSH unless the Allow was given. While Lobster AI is locked with a PIN, no tool can run. Everything a file or tool returns is passed to the model as untrusted data, with the same prompt-injection defences as web pages.
