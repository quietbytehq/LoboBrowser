//! Messages between Lobster Browser and DSH.
//!
//! The browser talks to DSH through Firefox native messaging: each message is
//! UTF-8 JSON preceded by its length as a 32-bit unsigned integer in native
//! byte order. Every message is an object with a `type` field.
//!
//! Rule: no message from DSH to the browser ever contains an API key. The
//! only key-related data that leaves DSH is a masked hint such as `sk-…a9F2`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Read, Write};

/// Largest message DSH accepts from the browser (1 MiB).
pub const MAX_MESSAGE_BYTES: u32 = 1024 * 1024;

/// What the user wants done with an `Ask`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Task {
    /// A free question, optionally about the page.
    #[default]
    Ask,
    /// Summarise the page.
    Summarize,
    /// Explain the selected text.
    Explain,
}

/// One earlier turn of the conversation in the sidebar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    /// `user` or `assistant`.
    pub role: String,
    pub text: String,
}

/// The page the user is looking at. All of it is untrusted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Page {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub selection: String,
}

/// How much personal data DSH removes before a prompt goes to a cloud
/// provider. Local models (Ollama) never get scrubbed: nothing leaves the PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyLevel {
    /// Send prompts as they are.
    Off,
    /// Pattern-based removal: emails, phone numbers, ID and card numbers,
    /// IBANs, IP addresses, keys and tokens, titled names, and the user's own
    /// private words.
    #[default]
    Lite,
}

/// How much of this computer the agent may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MachineAccess {
    /// No access (the default).
    #[default]
    Off,
    /// List, read and search files in the shared folders.
    ReadOnly,
    /// Also write files and run commands in the sandbox, each after the user's Allow.
    Ask,
    /// Write and run in the shared folders without asking each time.
    Trusted,
}

/// An MCP server the agent can use (started by DSH as a local program).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServer {
    /// Short name shown to the user and used in tool names.
    pub name: String,
    /// Program to start, for example `npx`.
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Run this server's tools without asking each time.
    #[serde(default)]
    pub auto_approve: bool,
}

fn yes() -> bool {
    true
}

/// A tool from this computer or an MCP server, as offered to the agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolInfo {
    /// OpenAI-style tool definition.
    pub definition: serde_json::Value,
    /// `machine` or the MCP server's name.
    pub source: String,
    /// The user must allow each call.
    pub ask: bool,
}

/// User settings kept by DSH (never contains keys).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// The setup wizard has been completed.
    #[serde(default)]
    pub setup_done: bool,
    /// Provider used by default (`ollama`, `deepseek`, `openrouter`).
    #[serde(default = "default_provider")]
    pub provider: String,
    /// Model used by default; empty means the provider's default.
    #[serde(default)]
    pub model: String,
    /// Personal-data removal for cloud providers.
    #[serde(default)]
    pub privacy: PrivacyLevel,
    /// Words the user always wants removed (their name, address, employer…).
    #[serde(default)]
    pub private_terms: Vec<String>,
    /// Daily token limit per provider id; missing or 0 means no limit.
    #[serde(default)]
    pub daily_caps: BTreeMap<String, u64>,
    /// How much of this computer the agent may use.
    #[serde(default)]
    pub machine_access: MachineAccess,
    /// Folders the agent may use (absolute paths).
    #[serde(default)]
    pub trusted_folders: Vec<String>,
    /// MCP servers the agent may use.
    #[serde(default)]
    pub mcp_servers: Vec<McpServer>,
}

fn default_provider() -> String {
    "ollama".to_string()
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            setup_done: false,
            provider: default_provider(),
            model: String::new(),
            privacy: PrivacyLevel::default(),
            private_terms: Vec::new(),
            daily_caps: BTreeMap::new(),
            machine_access: MachineAccess::default(),
            trusted_folders: Vec::new(),
            mcp_servers: Vec::new(),
        }
    }
}

/// A request from the browser to DSH.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    /// Health check.
    Ping,
    /// Providers, which ones have keys, and the settings.
    Status,
    /// Store a key in the OS keychain. The key is never sent back.
    SetKey { provider: String, key: String },
    /// Delete a provider's key from the keychain.
    RemoveKey { provider: String },
    /// Check that a provider answers with the stored key (or is running, for local).
    TestProvider { provider: String },
    /// Models a provider offers.
    ListModels { provider: String },
    /// Save the setup choices. Only `setup_done`, `provider` and `model` are
    /// taken from here; privacy and limits have their own requests.
    SaveSettings { settings: Settings },
    /// Set the privacy level and the user's private words.
    SetPrivacy {
        level: PrivacyLevel,
        #[serde(default)]
        terms: Vec<String>,
    },
    /// Set a provider's daily token limit (0 removes it).
    SetCap { provider: String, daily_tokens: u64 },
    /// Token use per day and provider, and the limits.
    GetUsage,
    /// Show what the privacy gateway would remove from a piece of text.
    PrivacyPreview { text: String },
    /// The newest entries of the AI request log (no prompts or answers in it).
    GetAudit {
        #[serde(default)]
        limit: usize,
    },
    /// Empty the AI request log.
    ClearAudit,
    /// Encrypt all saved API keys with a passphrase (backup file contents come back).
    ExportKeys { passphrase: String },
    /// Restore API keys from a backup file made by `ExportKeys`.
    ImportKeys { data: String, passphrase: String },
    /// Set, change or remove (empty `new`) the PIN that locks Lobster AI.
    SetPin {
        #[serde(default)]
        current: String,
        #[serde(default)]
        new: String,
    },
    /// Unlock Lobster AI with the PIN for this session.
    Unlock { pin: String },
    /// Lock Lobster AI again now.
    Lock,
    /// Ask a model. Answers stream back as `Delta` messages, then `Done`.
    Ask {
        id: String,
        provider: String,
        #[serde(default)]
        model: String,
        #[serde(default)]
        task: Task,
        #[serde(default)]
        prompt: String,
        #[serde(default)]
        page: Option<Page>,
        #[serde(default)]
        history: Vec<Turn>,
    },
    /// One step of an agent task. The browser keeps the conversation (including
    /// tool results) and runs the tools; DSH adds its own system prompt, sends
    /// the step to the model and streams back text and any tool calls.
    Agent {
        id: String,
        provider: String,
        #[serde(default)]
        model: String,
        /// OpenAI-style chat messages: user, assistant (with tool_calls) and tool.
        messages: Vec<serde_json::Value>,
        /// OpenAI-style tool definitions.
        #[serde(default)]
        tools: Vec<serde_json::Value>,
    },
    /// Set how much of this computer the agent may use, and which folders.
    SetMachine {
        access: MachineAccess,
        #[serde(default)]
        folders: Vec<String>,
    },
    /// Replace the list of MCP servers (stops servers that were removed or changed).
    SetMcpServers { servers: Vec<McpServer> },
    /// Tools from this computer and the enabled MCP servers (starts servers as needed).
    ListTools,
    /// Run one of those tools. `approved` says the user allowed this call.
    RunTool {
        id: String,
        name: String,
        /// JSON-encoded arguments, as the model produced them.
        #[serde(default)]
        arguments: String,
        #[serde(default)]
        approved: bool,
    },
    /// Is a newer Lobster available, and can this copy install it?
    UpdateCheck,
    /// Download, verify and stage `version`. Progress comes as `UpdateProgress`,
    /// then `UpdateStaged` (or `Error`). Cancel with `Cancel { id }`.
    UpdateDownload { id: String, version: String },
    /// Stop a running `Ask` or `Agent` step.
    Cancel { id: String },
}

/// A tool the model wants the browser to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// JSON-encoded arguments, exactly as the model produced them.
    pub arguments: String,
}

/// One piece of personal data removed before sending.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removed {
    /// `email`, `phone`, `id_number`, `card`, `iban`, `ip`, `secret`, `name`, `private`.
    pub kind: String,
    /// What the model saw instead, for example `[EMAIL_1]`.
    pub placeholder: String,
    /// A masked hint of the original, for example `f•••@gmail.com`.
    pub preview: String,
}

/// One line of the AI request log: who was asked what kind of question and
/// what it cost. Never the prompt, the page or the answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AuditEntry {
    /// UTC, `YYYY-MM-DDTHH:MM:SSZ`.
    pub time: String,
    /// `ask` (chat, summarise, explain, compare) or `agent` (one agent step).
    pub kind: String,
    pub provider: String,
    #[serde(default)]
    pub model: String,
    /// `cloud` or `local`.
    #[serde(default)]
    pub location: String,
    /// Tokens used (cloud providers; 0 when unknown).
    #[serde(default)]
    pub tokens: u64,
    /// Items the privacy gateway replaced before sending.
    #[serde(default)]
    pub removed: u32,
    /// `ok`, `stopped`, or `error: …`.
    pub outcome: String,
}

/// Tokens spent with one provider on one day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Spend {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub requests: u64,
}

impl Spend {
    pub fn tokens(&self) -> u64 {
        self.prompt_tokens.saturating_add(self.completion_tokens)
    }
}

/// Use after a request, so the sidebar can warn before a limit is hit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageNote {
    pub provider: String,
    /// Tokens this request used.
    pub tokens: u64,
    /// Tokens used today with this provider, this request included.
    pub today: u64,
    /// Daily limit; 0 means none.
    pub limit: u64,
}

/// A release offered as an update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateRelease {
    pub version: String,
    /// Release notes (Markdown, shortened).
    pub notes: String,
    /// The release page on GitHub.
    pub url: String,
    /// Download size in bytes for this kind of install (0 if none).
    pub size: u64,
}

/// Result of an update check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    /// This version.
    pub current: String,
    /// `appimage`, `tarball`, `snap` or `unsupported`.
    pub kind: String,
    /// A newer, signed release exists and this install can take it.
    pub can_install: bool,
    /// Why it can't, in words for the user (empty when it can).
    pub reason: String,
    /// The newest release is newer than this version.
    pub newer: bool,
    pub latest: Option<UpdateRelease>,
}

/// Status of one provider, as shown in the sidebar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderStatus {
    pub id: String,
    pub name: String,
    /// `cloud` or `local`.
    pub location: String,
    pub needs_key: bool,
    pub has_key: bool,
    /// Masked key, for example `sk-…a9F2`. Empty when there is no key.
    pub key_hint: String,
    pub default_model: String,
    /// Where users get a key.
    pub key_url: String,
}

/// A reply from DSH to the browser. Never contains an API key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Pong {
        version: String,
    },
    Status {
        version: String,
        providers: Vec<ProviderStatus>,
        settings: Settings,
        /// A PIN is set.
        #[serde(default)]
        pin_set: bool,
        /// A PIN is set and has not been entered in this session.
        #[serde(default)]
        locked: bool,
        /// Bubblewrap works here, so the agent can run commands.
        #[serde(default)]
        sandbox: bool,
    },
    /// A key backup: the encrypted file's contents.
    KeysExported {
        data: String,
        count: u32,
    },
    /// Keys restored from a backup.
    KeysImported {
        providers: Vec<String>,
    },
    /// Machine access after `SetMachine`.
    Machine {
        access: MachineAccess,
        folders: Vec<String>,
        /// Folders that were refused, with the reason.
        #[serde(default)]
        refused: Vec<String>,
        /// Bubblewrap works on this computer, so commands can run.
        sandbox: bool,
    },
    /// Tools the agent may use now, and servers that failed to start.
    Tools {
        tools: Vec<ToolInfo>,
        #[serde(default)]
        errors: Vec<String>,
        /// MCP tools kept back because there are too many to send at once;
        /// the agent reaches them with `find_tools`.
        #[serde(default)]
        on_demand: usize,
    },
    /// Result of a `RunTool` (`error` set when it failed).
    ToolResult {
        id: String,
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// Tools that `find_tools` made available for the next steps.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tools: Vec<ToolInfo>,
    },
    /// Lock state after `SetPin`, `Unlock` or `Lock`.
    LockState {
        pin_set: bool,
        locked: bool,
    },
    KeySaved {
        provider: String,
        key_hint: String,
    },
    KeyRemoved {
        provider: String,
    },
    TestResult {
        provider: String,
        ok: bool,
        message: String,
    },
    Models {
        provider: String,
        models: Vec<String>,
        /// The model the setup wizard should preselect.
        #[serde(default)]
        suggested: String,
    },
    Settings {
        settings: Settings,
    },
    /// A piece of a streamed answer.
    Delta {
        id: String,
        text: String,
    },
    /// The model asked for tools to be run (agent steps only). Sent before `Done`.
    ToolCalls {
        id: String,
        calls: Vec<ToolCall>,
    },
    /// Personal data removed from this request before it was sent. Sent
    /// before the first `Delta`, only when something was removed. The answer
    /// comes back with the originals put back in.
    Privacy {
        id: String,
        removed: Vec<Removed>,
    },
    /// The answer is complete (or was cancelled).
    Done {
        id: String,
        cancelled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<UsageNote>,
    },
    /// Token use: `days` maps `YYYY-MM-DD` to provider id to spend.
    Usage {
        today: String,
        days: BTreeMap<String, BTreeMap<String, Spend>>,
        caps: BTreeMap<String, u64>,
    },
    /// AI request log, newest last.
    Audit {
        entries: Vec<AuditEntry>,
    },
    /// Result of an `UpdateCheck`.
    UpdateInfo(UpdateInfo),
    /// Bytes of the update downloaded so far.
    UpdateProgress {
        id: String,
        done: u64,
        total: u64,
    },
    /// The update is downloaded, verified and ready to be moved into place
    /// after the browser quits.
    UpdateStaged {
        id: String,
        version: String,
        /// `appimage` or `tarball`.
        kind: String,
        staged: String,
        target: String,
    },
    /// Result of a `PrivacyPreview`.
    PrivacyPreview {
        text: String,
        removed: Vec<Removed>,
    },
    Error {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        message: String,
    },
}

/// Read one native-messaging message. Returns `Ok(None)` at end of input.
pub fn read_message<R: Read, T: for<'de> Deserialize<'de>>(input: &mut R) -> io::Result<Option<T>> {
    let mut len = [0u8; 4];
    match input.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_ne_bytes(len);
    if len > MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too large",
        ));
    }
    let mut body = vec![0u8; len as usize];
    input.read_exact(&mut body)?;
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Write one native-messaging message.
pub fn write_message<W: Write, T: Serialize>(output: &mut W, message: &T) -> io::Result<()> {
    let body =
        serde_json::to_vec(message).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let len = u32::try_from(body.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "message too large"))?;
    output.write_all(&len.to_ne_bytes())?;
    output.write_all(&body)?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut buf = Vec::new();
        write_message(&mut buf, &Request::Ping).unwrap();
        let got: Option<Request> = read_message(&mut buf.as_slice()).unwrap();
        assert_eq!(got, Some(Request::Ping));
    }

    #[test]
    fn end_of_input_is_none() {
        let got: Option<Request> = read_message(&mut [].as_slice()).unwrap();
        assert_eq!(got, None);
    }

    #[test]
    fn rejects_oversized_message() {
        let mut buf = (MAX_MESSAGE_BYTES + 1).to_ne_bytes().to_vec();
        buf.extend_from_slice(b"{}");
        assert!(read_message::<_, Request>(&mut buf.as_slice()).is_err());
    }

    #[test]
    fn ask_from_browser_json() {
        let json = r#"{"type":"ask","id":"1","provider":"ollama","task":"summarize",
            "page":{"title":"T","url":"https://e.x","text":"body"}}"#;
        let req: Request = serde_json::from_str(json).unwrap();
        match req {
            Request::Ask {
                task, page, model, ..
            } => {
                assert_eq!(task, Task::Summarize);
                assert_eq!(page.unwrap().text, "body");
                assert!(model.is_empty());
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn old_settings_files_still_load() {
        let s: Settings =
            serde_json::from_str(r#"{"setup_done":true,"provider":"deepseek","model":""}"#)
                .unwrap();
        assert_eq!(s.privacy, PrivacyLevel::Lite);
        assert!(s.daily_caps.is_empty());
        assert_eq!(s.machine_access, MachineAccess::Off);
        assert!(s.mcp_servers.is_empty());
    }

    #[test]
    fn mcp_server_defaults() {
        let m: McpServer = serde_json::from_str(
            r#"{"name":"rea","command":"npx","args":["-y","rea-agents","mcp"]}"#,
        )
        .unwrap();
        assert!(m.enabled);
        assert!(!m.auto_approve);
        let r: Request = serde_json::from_str(
            r#"{"type":"set_machine","access":"read_only","folders":["/tmp/x"]}"#,
        )
        .unwrap();
        assert_eq!(
            r,
            Request::SetMachine {
                access: MachineAccess::ReadOnly,
                folders: vec!["/tmp/x".into()]
            }
        );
    }

    #[test]
    fn done_without_usage_omits_field() {
        let s = serde_json::to_string(&Response::Done {
            id: "1".into(),
            cancelled: false,
            usage: None,
        })
        .unwrap();
        assert_eq!(s, r#"{"type":"done","id":"1","cancelled":false}"#);
    }

    #[test]
    fn error_without_id_omits_field() {
        let s = serde_json::to_string(&Response::Error {
            id: None,
            message: "x".into(),
        })
        .unwrap();
        assert_eq!(s, r#"{"type":"error","message":"x"}"#);
    }
}
