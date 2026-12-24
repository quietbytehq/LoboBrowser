//! DSH: the local agent service for Lobster Browser.
//!
//! Firefox starts DSH through native messaging the first time the AI sidebar
//! needs it, and DSH exits when the browser closes the connection (the
//! sidebar does that after a few idle minutes). Requests arrive on stdin,
//! replies go to stdout. Nothing is logged except short error notes on
//! stderr, and those never contain a key.
//!
//! Command line:
//!   dsh install-host   register DSH with Firefox-based browsers for this user
//!   dsh uninstall-host remove that registration
//!   dsh --version

#![allow(clippy::manual_is_multiple_of)]

use dsh_gateway::{clean_terms, estimate_tokens, DailyCap, Scrubber, UsageBook};
use dsh_protocol::{
    read_message, write_message, AuditEntry, McpServer, Page, PrivacyLevel, ProviderStatus,
    Request, Response, Settings, Task, ToolCall, ToolInfo, Turn, UsageNote,
};
use dsh_router as router;
use dsh_tools::{machine, mcp, sandbox};
use dsh_vault::backup as vault_backup;
use dsh_vault::{Vault, Zeroizing};
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use zeroize::Zeroize;

/// Native messaging host name the browser connects to.
const HOST_NAME: &str = "io.github.quietbytehq.dsh";
/// The built-in Lobster AI extension, the only one allowed to talk to DSH.
const EXTENSION_ID: &str = "lobster-ai@quietbyte";
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Answers that may stream at the same time; more are refused, not queued.
const MAX_RUNNING_ASKS: usize = 3;

type Out = Arc<Mutex<io::Stdout>>;

fn send(out: &Out, response: &Response) {
    let mut guard = out.lock().unwrap_or_else(|e| e.into_inner());
    if write_message(&mut *guard, response).is_err() {
        // The browser has gone; nothing more to do.
        std::process::exit(0);
    }
}

fn error(id: Option<String>, message: impl Into<String>) -> Response {
    Response::Error {
        id,
        message: message.into(),
    }
}

// ---------- settings (no keys in here, ever) ----------

fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("DSH_CONFIG_DIR") {
        return Some(PathBuf::from(dir));
    }
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("Quietbyte").join("DSH"))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|d| d.join("lobster-dsh"))
    }
}

fn load_settings() -> Settings {
    config_dir()
        .and_then(|d| std::fs::read(d.join("settings.json")).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Write a file in DSH's folder atomically; folder 0700, file 0600.
fn write_private(name: &str, body: &[u8]) -> io::Result<()> {
    let dir = config_dir().ok_or_else(|| io::Error::other("no home folder"))?;
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, body)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Only this user may read DSH's folder and files.
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(tmp, dir.join(name))
}

fn save_settings(s: &Settings) -> io::Result<()> {
    write_private("settings.json", &serde_json::to_vec_pretty(s)?)
}

/// Token use per day and provider (`usage.json`). Never holds prompts or answers.
fn load_usage() -> UsageBook {
    config_dir()
        .and_then(|d| std::fs::read(d.join("usage.json")).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_usage(b: &UsageBook) -> io::Result<()> {
    write_private("usage.json", &serde_json::to_vec(b)?)
}

// ---------- PIN lock (`pin.json`: Argon2id hash and wrong-guess counter) ----------

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct PinFile {
    hash: String,
    #[serde(default)]
    failures: u32,
    /// Unix seconds before which no guess is accepted.
    #[serde(default)]
    wait_until: u64,
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn load_pin() -> Option<PinFile> {
    config_dir()
        .and_then(|d| std::fs::read(d.join("pin.json")).ok())
        .and_then(|b| serde_json::from_slice::<PinFile>(&b).ok())
        .filter(|p| !p.hash.is_empty())
}

fn save_pin(p: &PinFile) -> io::Result<()> {
    write_private("pin.json", &serde_json::to_vec(p)?)
}

fn is_locked(state: &State) -> bool {
    !state.unlocked.load(Ordering::SeqCst) && load_pin().is_some()
}

/// Check a PIN guess. After 5 wrong guesses each further guess must wait,
/// 30 s doubling up to an hour; the counter survives restarts.
fn check_pin(pin: &str) -> Result<(), String> {
    let Some(mut p) = load_pin() else {
        return Ok(());
    };
    let now = unix_now();
    if p.wait_until > now {
        return Err(format!(
            "Too many wrong PINs. Try again in {} s.",
            p.wait_until - now
        ));
    }
    if vault_backup::verify_pin(pin, &p.hash) {
        if p.failures > 0 {
            p.failures = 0;
            p.wait_until = 0;
            let _ = save_pin(&p);
        }
        return Ok(());
    }
    p.failures += 1;
    if p.failures >= 5 {
        let wait = 30u64 << (p.failures - 5).min(7);
        p.wait_until = now + wait.min(3600);
    }
    let _ = save_pin(&p);
    Err(if p.failures >= 5 {
        format!(
            "Wrong PIN. Wait {} s before trying again.",
            p.wait_until - now
        )
    } else {
        "Wrong PIN.".to_string()
    })
}

fn lock_state(state: &State) -> Response {
    Response::LockState {
        pin_set: load_pin().is_some(),
        locked: is_locked(state),
    }
}

// ---------- AI request log (`audit.jsonl`, one JSON line per request) ----------

const AUDIT_KEEP: usize = 1000;

fn append_audit(e: &AuditEntry) {
    let Some(dir) = config_dir() else { return };
    let path = dir.join("audit.jsonl");
    let Ok(line) = serde_json::to_string(e) else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    if let Ok(mut f) = opts.open(&path) {
        let _ = writeln!(f, "{line}");
    }
    // Keep the file small: when it doubles, keep the newest entries.
    if std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > 400_000 {
        let kept = load_audit(AUDIT_KEEP);
        let body: String = kept
            .iter()
            .filter_map(|e| serde_json::to_string(e).ok())
            .map(|l| l + "\n")
            .collect();
        let _ = write_private("audit.jsonl", body.as_bytes());
    }
}

/// The newest `limit` entries (all if 0), oldest first. Bad lines are skipped.
fn load_audit(limit: usize) -> Vec<AuditEntry> {
    let body = config_dir()
        .and_then(|d| std::fs::read_to_string(d.join("audit.jsonl")).ok())
        .unwrap_or_default();
    let all: Vec<AuditEntry> = body
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let skip = if limit == 0 {
        0
    } else {
        all.len().saturating_sub(limit)
    };
    all.into_iter().skip(skip).collect()
}

/// Now in UTC, `YYYY-MM-DDTHH:MM:SSZ`.
fn now_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let t = secs % 86_400;
    format!(
        "{}T{:02}:{:02}:{:02}Z",
        utc_date(),
        t / 3600,
        (t / 60) % 60,
        t % 60
    )
}

/// Today's date in local time, `YYYY-MM-DD`; daily limits reset at local midnight.
fn today() -> String {
    #[cfg(unix)]
    {
        // SAFETY: localtime_r writes into the zeroed struct we own.
        unsafe {
            let t = libc::time(std::ptr::null_mut());
            let mut tm: libc::tm = std::mem::zeroed();
            if !libc::localtime_r(&t, &mut tm).is_null() {
                return format!(
                    "{:04}-{:02}-{:02}",
                    tm.tm_year + 1900,
                    tm.tm_mon + 1,
                    tm.tm_mday
                );
            }
        }
    }
    utc_date()
}

fn utc_date() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The folder DSH runs from: the browser's own folder.
fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok())
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_default()
}

// ---------- request handling ----------

struct State {
    vault: Vault,
    running: Mutex<HashMap<String, Arc<AtomicBool>>>,
    /// Serialises reads and writes of usage.json.
    usage: Mutex<()>,
    /// The PIN was entered in this session (or no PIN is set).
    unlocked: AtomicBool,
    /// Running MCP servers by name, with the settings they were started with.
    mcp: Mutex<HashMap<String, McpEntry>>,
    /// Model-facing MCP tool name -> (server name, the server's own tool name).
    mcp_tools: Mutex<HashMap<String, (String, String)>>,
    /// Every MCP tool, for `find_tools` when there are too many to send at once.
    mcp_catalog: Mutex<Vec<ToolInfo>>,
    /// Bubblewrap works here (checked once, on first use).
    sandbox: std::sync::OnceLock<bool>,
}

impl State {
    fn sandbox(&self) -> bool {
        *self.sandbox.get_or_init(sandbox::available)
    }
}

/// A running MCP server and the settings it was started with.
type McpEntry = (McpServer, Arc<Mutex<mcp::Server>>);

const MAX_MCP_SERVERS: usize = 10;
/// Up to this many MCP tools are sent to the model directly. Above it (REA
/// alone has about 285, and providers accept 128 at most) the agent gets
/// `find_tools` and loads the tools it needs.
const MCP_DIRECT_MAX: usize = 30;
const FIND_LIMIT: usize = 12;

fn find_tools_def() -> serde_json::Value {
    serde_json::json!({"type": "function", "function": {
        "name": "find_tools",
        "description": "Search the extra tools from the user's MCP servers (for example REA binary analysis) by keywords. \
The best matches become available from your next step. Call it with an empty query to see all tool names.",
        "parameters": {"type": "object", "properties": {"query": {"type": "string",
            "description": "Keywords, for example 'strings', 'decompile function', 'cross references'"}}, "required": []}}})
}

/// Rank catalog tools against the query words (name matches count double).
/// Returns the text for the model and the tools to make available.
fn find_tools(catalog: &[ToolInfo], query: &str) -> (String, Vec<ToolInfo>) {
    let name_of = |t: &ToolInfo| {
        t.definition["function"]["name"]
            .as_str()
            .unwrap_or("")
            .to_string()
    };
    let words: Vec<String> = query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 1)
        .map(String::from)
        .collect();
    if words.is_empty() {
        let names: Vec<String> = catalog.iter().map(name_of).collect();
        let text = serde_json::json!({"count": names.len(), "tools": names,
            "note": "Call find_tools with keywords to load the tools you need."});
        return (text.to_string(), Vec::new());
    }
    let mut scored: Vec<(usize, &ToolInfo)> = catalog
        .iter()
        .filter_map(|t| {
            let name = name_of(t).to_lowercase().replace('_', " ");
            let desc = t.definition["function"]["description"]
                .as_str()
                .unwrap_or("")
                .to_lowercase();
            let score: usize = words
                .iter()
                .map(|w| {
                    2 * usize::from(name.contains(w.as_str()))
                        + usize::from(desc.contains(w.as_str()))
                })
                .sum();
            (score > 0).then_some((score, t))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| name_of(a.1).cmp(&name_of(b.1))));
    let found: Vec<ToolInfo> = scored
        .into_iter()
        .take(FIND_LIMIT)
        .map(|(_, t)| t.clone())
        .collect();
    let listed: Vec<serde_json::Value> = found
        .iter()
        .map(|t| {
            let d: String = t.definition["function"]["description"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(200)
                .collect();
            serde_json::json!({"name": name_of(t), "description": d})
        })
        .collect();
    let note = if listed.is_empty() {
        "No tools matched. Try other words, or an empty query to see all names."
    } else {
        "These tools are available from your next step."
    };
    (
        serde_json::json!({"found": listed, "note": note}).to_string(),
        found,
    )
}

/// Check the MCP server list from the browser: names unique and usable in
/// tool names, a program to start, sane sizes.
fn clean_mcp_servers(servers: Vec<McpServer>) -> Result<Vec<McpServer>, String> {
    if servers.len() > MAX_MCP_SERVERS {
        return Err(format!("At most {MAX_MCP_SERVERS} MCP servers."));
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for mut m in servers {
        m.name = m.name.trim().to_string();
        m.command = m.command.trim().to_string();
        let slug = mcp::slug(&m.name);
        if slug.is_empty() || m.name.len() > 40 {
            return Err("Each MCP server needs a short name (letters, numbers, - or _).".into());
        }
        if !seen.insert(slug) {
            return Err(format!("Two MCP servers are called {}.", m.name));
        }
        if m.command.is_empty()
            || m.command.len() > 500
            || m.args.len() > 40
            || m.args.iter().any(|a| a.len() > 1000)
        {
            return Err(format!("{}: the command is missing or too long.", m.name));
        }
        out.push(m);
    }
    Ok(out)
}

/// The tools the agent may use now. Starts enabled MCP servers that are not
/// running yet (an `npx` server can take a while the first time).
fn list_tools(state: &State) -> Response {
    let settings = load_settings();
    let mut tools = Vec::new();
    let mut errors = Vec::new();
    let (folders, refused) = machine::clean_folders(&settings.trusted_folders);
    errors.extend(
        refused
            .into_iter()
            .map(|r| format!("Shared folder skipped: {r}")),
    );
    if !folders.is_empty() {
        for (definition, ask) in machine::tool_defs(settings.machine_access, state.sandbox()) {
            tools.push(ToolInfo {
                definition,
                source: "machine".into(),
                ask,
            });
        }
    }
    let mut names = HashMap::new();
    let mut catalog = Vec::new();
    for cfg in settings.mcp_servers.iter().filter(|m| m.enabled) {
        let existing = state
            .mcp
            .lock()
            .unwrap()
            .get(&cfg.name)
            .filter(|(c, _)| c == cfg)
            .map(|(_, s)| s.clone());
        let server = match existing {
            Some(s) if s.lock().unwrap().alive() => s,
            _ => match mcp::Server::start(&cfg.name, &cfg.command, &cfg.args) {
                Ok(s) => {
                    let s = Arc::new(Mutex::new(s));
                    state
                        .mcp
                        .lock()
                        .unwrap()
                        .insert(cfg.name.clone(), (cfg.clone(), s.clone()));
                    s
                }
                Err(e) => {
                    errors.push(format!("{}: {e}", cfg.name));
                    continue;
                }
            },
        };
        for (full, own, definition) in server.lock().unwrap().tool_defs() {
            if names.contains_key(&full) || machine::is_machine_tool(&full) {
                continue;
            }
            names.insert(full, (cfg.name.clone(), own));
            catalog.push(ToolInfo {
                definition,
                source: cfg.name.clone(),
                ask: !cfg.auto_approve,
            });
        }
    }
    *state.mcp_tools.lock().unwrap() = names;
    let on_demand = if catalog.len() > MCP_DIRECT_MAX {
        tools.push(ToolInfo {
            definition: find_tools_def(),
            source: "lobster".into(),
            ask: false,
        });
        catalog.len()
    } else {
        tools.extend(catalog.iter().cloned());
        0
    };
    *state.mcp_catalog.lock().unwrap() = catalog;
    Response::Tools {
        tools,
        errors,
        on_demand,
    }
}

/// Run one computer or MCP tool. Approval is enforced here too: a tool that
/// needs the user's Allow is refused unless the browser says it was given.
fn run_tool(
    state: &State,
    name: &str,
    arguments: &str,
    approved: bool,
    cancel: &AtomicBool,
    audit: &mut AuditEntry,
) -> Result<String, String> {
    let args: serde_json::Value = if arguments.trim().is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str(arguments)
            .map_err(|_| "The tool arguments were not valid JSON.".to_string())?
    };
    let settings = load_settings();
    if machine::is_machine_tool(name) {
        audit.provider = "this computer".into();
        if machine::needs_approval(settings.machine_access, name) && !approved {
            return Err("This action needs the user's approval.".into());
        }
        if name == "run_command" && !state.sandbox() {
            return Err(
                "Commands can't run: bubblewrap (bwrap) is not available on this computer.".into(),
            );
        }
        let policy = machine::Policy::new(settings.machine_access, &settings.trusted_folders);
        if policy.folders.is_empty() {
            return Err("No folders are shared with the agent.".into());
        }
        return machine::run(&policy, name, &args, cancel);
    }
    let (server_name, tool) = state
        .mcp_tools
        .lock()
        .unwrap()
        .get(name)
        .cloned()
        .ok_or_else(|| format!("Unknown tool {name}."))?;
    audit.provider = format!("mcp: {server_name}");
    let cfg = settings
        .mcp_servers
        .iter()
        .find(|m| m.name == server_name && m.enabled)
        .cloned()
        .ok_or_else(|| format!("The MCP server {server_name} is switched off."))?;
    if !cfg.auto_approve && !approved {
        return Err("This action needs the user's approval.".into());
    }
    let server = state
        .mcp
        .lock()
        .unwrap()
        .get(&server_name)
        .filter(|(c, _)| *c == cfg)
        .map(|(_, s)| s.clone());
    let server = match server {
        Some(s) => s,
        None => {
            let s = Arc::new(Mutex::new(mcp::Server::start(
                &cfg.name,
                &cfg.command,
                &cfg.args,
            )?));
            state
                .mcp
                .lock()
                .unwrap()
                .insert(cfg.name.clone(), (cfg.clone(), s.clone()));
            s
        }
    };
    let mut server = server.lock().unwrap();
    if !server.alive() {
        *server = mcp::Server::start(&cfg.name, &cfg.command, &cfg.args)?;
    }
    server.call(&tool, args, cancel)
}

/// What a model request is for.
enum Job {
    Ask {
        task: Task,
        prompt: String,
        page: Option<Page>,
        history: Vec<Turn>,
    },
    Agent {
        messages: Vec<serde_json::Value>,
        tools: Vec<serde_json::Value>,
    },
}

#[allow(clippy::too_many_arguments)]
/// Run one model request: privacy gateway, daily limit, streaming, putting
/// originals back, and recording token use. Returns `(cancelled, tool calls, usage)`.
fn run_job(
    state: &State,
    out: &Out,
    id: &str,
    provider: &str,
    model: &str,
    job: Job,
    cancel: &AtomicBool,
    audit: &mut AuditEntry,
) -> Result<(bool, Vec<ToolCall>, Option<UsageNote>), String> {
    let p = router::find(provider).ok_or_else(|| format!("unknown provider {provider}"))?;
    audit.location = match p.location {
        router::Location::Cloud => "cloud",
        _ => "local",
    }
    .to_string();
    let key = key_for(state, p)?;
    let key = key.as_ref().map(|k| k.as_str());
    let model = router::pick_model(p, model, key)?;
    audit.model = model.clone();
    let settings = load_settings();
    #[allow(unused_mut)]
    let mut cloud = p.location == router::Location::Cloud;
    // Debug builds only: treat the local provider as a cloud one, so tests can
    // check the gateway and limits against a fake server on 127.0.0.1.
    #[cfg(debug_assertions)]
    if std::env::var("DSH_TEST_LOCAL_AS_CLOUD").as_deref() == Ok("1") {
        cloud = true;
    }

    let (mut messages, tools) = match job {
        Job::Ask {
            task,
            prompt,
            page,
            history,
        } => (
            router::build_messages(task, &prompt, page.as_ref(), &history),
            None,
        ),
        Job::Agent { messages, tools } => (router::build_agent_messages(&messages), Some(tools)),
    };

    // Privacy gateway: only for cloud providers; DSH's own system prompt (first) is left alone.
    let mut restorer = None;
    if cloud && settings.privacy == PrivacyLevel::Lite {
        let mut scrubber = Scrubber::new(&settings.private_terms);
        for m in messages.iter_mut().skip(1) {
            scrubber.scrub_json(m);
        }
        let removed = scrubber.removed();
        audit.removed = removed.len() as u32;
        if !removed.is_empty() {
            send(
                out,
                &Response::Privacy {
                    id: id.to_string(),
                    removed,
                },
            );
        }
        restorer = Some(scrubber.restorer());
    }

    // Daily limit: refuse before sending if the prompt alone would pass it.
    let chars =
        router::prompt_chars(&messages) + tools.as_deref().map(router::prompt_chars).unwrap_or(0);
    let est_in = estimate_tokens(chars);
    let day = today();
    let limit = if cloud {
        settings.daily_caps.get(p.id).copied().unwrap_or(0)
    } else {
        0
    };
    #[cfg(debug_assertions)]
    let limit = std::env::var("DSH_TEST_CAP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(limit);
    let used = if cloud {
        let _g = state.usage.lock().unwrap_or_else(|e| e.into_inner());
        load_usage().spent(&day, p.id).tokens()
    } else {
        0
    };
    let cap = DailyCap {
        limit_tokens: limit,
        used_tokens: used,
    };
    if !cap.allows(est_in) {
        return Err(format!(
            "Daily limit reached for {}: {} of {} tokens used today. Raise it in Privacy & limits (🛡), or wait until tomorrow.",
            p.name,
            thousands(used),
            thousands(limit)
        ));
    }
    let budget = cap.remaining().map(|r| r.saturating_sub(est_in));

    let mut meter = router::Meter::default();
    let result = {
        let mut on_delta = |text: &str| {
            let text = match restorer.as_mut() {
                Some(r) => r.push(text),
                None => text.to_string(),
            };
            if !text.is_empty() {
                send(
                    out,
                    &Response::Delta {
                        id: id.to_string(),
                        text,
                    },
                );
            }
        };
        match &tools {
            None => router::stream_chat(
                p,
                key,
                &model,
                messages,
                budget,
                &mut meter,
                cancel,
                &mut on_delta,
            )
            .map(|c| (c, Vec::new())),
            Some(tools) => router::stream_agent(
                p,
                key,
                &model,
                messages,
                tools,
                budget,
                &mut meter,
                cancel,
                &mut on_delta,
            ),
        }
    };
    if let Some(r) = restorer.as_mut() {
        let rest = r.finish();
        if !rest.is_empty() {
            send(
                out,
                &Response::Delta {
                    id: id.to_string(),
                    text: rest,
                },
            );
        }
    }

    // Record what was spent, even when the answer failed part-way.
    let mut note = None;
    if cloud && (result.is_ok() || meter.reported || meter.out_chars > 0) {
        let (pt, ct) = meter.tokens(chars);
        let _g = state.usage.lock().unwrap_or_else(|e| e.into_inner());
        let mut book = load_usage();
        book.add(&day, p.id, pt, ct);
        let _ = save_usage(&book);
        note = Some(UsageNote {
            provider: p.id.to_string(),
            tokens: pt + ct,
            today: book.spent(&day, p.id).tokens(),
            limit,
        });
    }

    let (cancelled, calls) = result?;
    let calls = calls
        .into_iter()
        .map(|mut c| {
            if let Some(r) = restorer.as_ref() {
                c.arguments = r.restore_all(&c.arguments);
            }
            c
        })
        .collect();
    Ok((cancelled, calls, note))
}

/// Start a model request on its own thread, within the limit of running requests.
fn start_job(state: &Arc<State>, out: &Out, id: String, provider: String, model: String, job: Job) {
    if id.is_empty() || id.len() > 64 {
        send(out, &error(None, "invalid request id"));
        return;
    }
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut running = state.running.lock().unwrap();
        if running.len() >= MAX_RUNNING_ASKS {
            drop(running);
            send(
                out,
                &error(
                    Some(id),
                    "Lobster AI is already busy. Wait for it to finish, or stop it.",
                ),
            );
            return;
        }
        running.insert(id.clone(), cancel.clone());
    }
    let (state, out) = (state.clone(), out.clone());
    let mut audit = AuditEntry {
        time: now_utc(),
        kind: match job {
            Job::Ask { .. } => "ask",
            Job::Agent { .. } => "agent",
        }
        .to_string(),
        provider: provider.clone(),
        model: model.clone(),
        ..Default::default()
    };
    thread::spawn(move || {
        let result = run_job(
            &state, &out, &id, &provider, &model, job, &cancel, &mut audit,
        );
        state.running.lock().unwrap().remove(&id);
        audit.outcome = match &result {
            Ok((true, _, _)) => "stopped".to_string(),
            Ok(_) => "ok".to_string(),
            Err(m) => format!("error: {}", m.chars().take(120).collect::<String>()),
        };
        if let Ok((_, _, Some(u))) = &result {
            audit.tokens = u.tokens;
        }
        append_audit(&audit);
        match result {
            Ok((cancelled, calls, usage)) => {
                if !calls.is_empty() && !cancelled {
                    send(
                        &out,
                        &Response::ToolCalls {
                            id: id.clone(),
                            calls,
                        },
                    );
                }
                send(
                    &out,
                    &Response::Done {
                        id,
                        cancelled,
                        usage,
                    },
                );
            }
            Err(m) => send(&out, &error(Some(id), m)),
        }
    });
}

fn key_for(state: &State, p: &router::Provider) -> Result<Option<Zeroizing<String>>, String> {
    if !p.needs_key {
        return Ok(None);
    }
    state.vault.get(p.id).map_err(|e| e.to_string())
}

fn status(state: &State) -> Response {
    let providers = router::PROVIDERS
        .iter()
        .map(|p| {
            let hint = if p.needs_key {
                state.vault.hint(p.id)
            } else {
                String::new()
            };
            ProviderStatus {
                id: p.id.to_string(),
                name: p.name.to_string(),
                location: p.location.as_str().to_string(),
                needs_key: p.needs_key,
                has_key: !hint.is_empty(),
                key_hint: hint,
                default_model: p.default_model.to_string(),
                key_url: p.key_url.to_string(),
            }
        })
        .collect();
    Response::Status {
        version: VERSION.to_string(),
        providers,
        settings: load_settings(),
        pin_set: load_pin().is_some(),
        locked: is_locked(state),
        sandbox: state.sandbox(),
    }
}

fn handle(state: &Arc<State>, out: &Out, request: Request) {
    // While locked, only the lock screen and updates work.
    if is_locked(state)
        && !matches!(
            request,
            Request::Ping
                | Request::Status
                | Request::Unlock { .. }
                | Request::Lock
                | Request::UpdateCheck
                | Request::UpdateDownload { .. }
                | Request::Cancel { .. }
        )
    {
        let id = match &request {
            Request::Ask { id, .. } | Request::Agent { id, .. } => Some(id.clone()),
            _ => None,
        };
        send(
            out,
            &error(id, "Lobster AI is locked. Enter your PIN to continue."),
        );
        return;
    }
    match request {
        Request::Unlock { pin } => {
            let reply = match check_pin(&pin) {
                Ok(()) => {
                    state.unlocked.store(true, Ordering::SeqCst);
                    lock_state(state)
                }
                Err(m) => error(None, m),
            };
            send(out, &reply);
        }
        Request::Lock => {
            state.unlocked.store(false, Ordering::SeqCst);
            send(out, &lock_state(state));
        }
        Request::SetPin { current, new } => {
            let reply = if load_pin().is_some() && check_pin(&current).is_err() {
                error(None, "The current PIN is not right.")
            } else if new.is_empty() {
                let _ = config_dir().map(|d| std::fs::remove_file(d.join("pin.json")));
                state.unlocked.store(true, Ordering::SeqCst);
                lock_state(state)
            } else if !vault_backup::pin_ok(&new) {
                error(None, "A PIN needs 4 to 32 characters.")
            } else {
                match vault_backup::hash_pin(&new)
                    .map_err(|e| e.to_string())
                    .and_then(|hash| {
                        save_pin(&PinFile {
                            hash,
                            ..Default::default()
                        })
                        .map_err(|e| e.to_string())
                    }) {
                    Ok(()) => {
                        state.unlocked.store(true, Ordering::SeqCst);
                        lock_state(state)
                    }
                    Err(e) => error(None, format!("could not save the PIN: {e}")),
                }
            };
            send(out, &reply);
        }
        Request::ExportKeys { passphrase } => {
            let mut keys = std::collections::BTreeMap::new();
            for p in router::PROVIDERS.iter().filter(|p| p.needs_key) {
                if let Ok(Some(k)) = state.vault.get(p.id) {
                    keys.insert(p.id.to_string(), k);
                }
            }
            let reply = if keys.is_empty() {
                error(None, "There are no saved keys to back up.")
            } else {
                match vault_backup::export(&keys, &passphrase) {
                    Ok(data) => Response::KeysExported {
                        data,
                        count: keys.len() as u32,
                    },
                    Err(e) => error(None, format!("Backup failed: {e}.")),
                }
            };
            send(out, &reply);
        }
        Request::ImportKeys { data, passphrase } => {
            let reply = match vault_backup::import(&data, &passphrase) {
                Err(e) => error(None, format!("Restore failed: {e}.")),
                Ok(keys) => {
                    let mut done = Vec::new();
                    let mut failed = Vec::new();
                    for (id, key) in keys.iter() {
                        match router::find(id).filter(|p| p.needs_key) {
                            Some(p) => match state.vault.set(p.id, key.as_str()) {
                                Ok(()) => done.push(p.id.to_string()),
                                Err(e) => failed.push(format!("{}: {e}", p.name)),
                            },
                            None => failed.push(format!("{id}: unknown provider")),
                        }
                    }
                    if done.is_empty() {
                        error(
                            None,
                            format!("No key could be restored ({}).", failed.join("; ")),
                        )
                    } else {
                        Response::KeysImported { providers: done }
                    }
                }
            };
            send(out, &reply);
        }
        Request::Ping => send(
            out,
            &Response::Pong {
                version: VERSION.to_string(),
            },
        ),
        Request::Status => send(out, &status(state)),
        Request::SetKey { provider, mut key } => {
            let reply = match router::find(&provider) {
                None => error(None, format!("unknown provider {provider}")),
                Some(p) if !p.needs_key => error(None, format!("{} does not need a key", p.name)),
                Some(p) => match state.vault.set(p.id, &key) {
                    Ok(()) => Response::KeySaved {
                        provider: p.id.to_string(),
                        key_hint: state.vault.hint(p.id),
                    },
                    Err(e) => error(None, e.to_string()),
                },
            };
            key.zeroize();
            send(out, &reply);
        }
        Request::RemoveKey { provider } => {
            let reply = match state.vault.remove(&provider) {
                Ok(()) => Response::KeyRemoved { provider },
                Err(e) => error(None, e.to_string()),
            };
            send(out, &reply);
        }
        Request::TestProvider { provider } => {
            let (state, out) = (state.clone(), out.clone());
            thread::spawn(move || {
                let reply = match router::find(&provider) {
                    None => error(None, format!("unknown provider {provider}")),
                    Some(p) => {
                        let result = key_for(&state, p)
                            .and_then(|k| router::test(p, k.as_ref().map(|k| k.as_str())));
                        let (ok, message) = match result {
                            Ok(m) => (true, m),
                            Err(m) => (false, m),
                        };
                        Response::TestResult {
                            provider: p.id.to_string(),
                            ok,
                            message,
                        }
                    }
                };
                send(&out, &reply);
            });
        }
        Request::ListModels { provider } => {
            let (state, out) = (state.clone(), out.clone());
            thread::spawn(move || {
                let reply = match router::find(&provider) {
                    None => error(None, format!("unknown provider {provider}")),
                    Some(p) => match key_for(&state, p)
                        .and_then(|k| router::list_models(p, k.as_ref().map(|k| k.as_str())))
                    {
                        Ok(models) => Response::Models {
                            provider: p.id.to_string(),
                            suggested: router::suggest_model(p, &models),
                            models,
                        },
                        Err(m) => error(None, m),
                    },
                };
                send(&out, &reply);
            });
        }
        Request::SaveSettings { settings: asked } => {
            let reply = if router::find(&asked.provider).is_none() {
                error(None, format!("unknown provider {}", asked.provider))
            } else {
                // Privacy and limits are kept; they have their own requests.
                let mut settings = load_settings();
                settings.setup_done = asked.setup_done;
                settings.provider = asked.provider;
                settings.model = asked.model;
                match save_settings(&settings) {
                    Ok(()) => Response::Settings { settings },
                    Err(e) => error(None, format!("could not save settings: {e}")),
                }
            };
            send(out, &reply);
        }
        Request::SetPrivacy { level, terms } => {
            let mut settings = load_settings();
            settings.privacy = level;
            settings.private_terms = clean_terms(&terms);
            let reply = match save_settings(&settings) {
                Ok(()) => Response::Settings { settings },
                Err(e) => error(None, format!("could not save settings: {e}")),
            };
            send(out, &reply);
        }
        Request::SetCap {
            provider,
            daily_tokens,
        } => {
            let reply = match router::find(&provider) {
                Some(p) if p.location == router::Location::Cloud => {
                    let mut settings = load_settings();
                    if daily_tokens == 0 {
                        settings.daily_caps.remove(p.id);
                    } else {
                        settings.daily_caps.insert(p.id.to_string(), daily_tokens);
                    }
                    match save_settings(&settings) {
                        Ok(()) => Response::Settings { settings },
                        Err(e) => error(None, format!("could not save settings: {e}")),
                    }
                }
                Some(_) => error(None, "Models on this computer are free and have no limit"),
                None => error(None, format!("unknown provider {provider}")),
            };
            send(out, &reply);
        }
        Request::GetAudit { limit } => {
            send(
                out,
                &Response::Audit {
                    entries: load_audit(if limit == 0 {
                        200
                    } else {
                        limit.min(AUDIT_KEEP)
                    }),
                },
            );
        }
        Request::ClearAudit => {
            let reply = match write_private("audit.jsonl", b"") {
                Ok(()) => Response::Audit {
                    entries: Vec::new(),
                },
                Err(e) => error(None, format!("could not clear the log: {e}")),
            };
            send(out, &reply);
        }
        Request::GetUsage => {
            let book = {
                let _g = state.usage.lock().unwrap_or_else(|e| e.into_inner());
                load_usage()
            };
            send(
                out,
                &Response::Usage {
                    today: today(),
                    days: book.days,
                    caps: load_settings().daily_caps,
                },
            );
        }
        Request::PrivacyPreview { text } => {
            let mut scrubber = Scrubber::new(&load_settings().private_terms);
            let text = scrubber.scrub(&text);
            send(
                out,
                &Response::PrivacyPreview {
                    text,
                    removed: scrubber.removed(),
                },
            );
        }
        Request::UpdateCheck => {
            // Answered in line: the browser's background asks with a one-shot
            // message and closes the connection right after the reply.
            let info = dsh_updater::check(VERSION, &exe_dir(), |k| std::env::var(k).ok());
            send(out, &Response::UpdateInfo(info));
        }
        Request::UpdateDownload { id, version } => {
            if id.is_empty() || id.len() > 64 {
                send(out, &error(None, "invalid request id"));
                return;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            {
                let mut running = state.running.lock().unwrap();
                if running.contains_key(&id) {
                    drop(running);
                    send(out, &error(Some(id), "The update is already downloading."));
                    return;
                }
                running.insert(id.clone(), cancel.clone());
            }
            let (state, out) = (state.clone(), out.clone());
            thread::spawn(move || {
                let install = dsh_updater::detect_install(&exe_dir(), |k| std::env::var(k).ok());
                let _ = dsh_updater::clean_leftovers(&install);
                let result = dsh_updater::download_and_stage(
                    VERSION,
                    &version,
                    &install,
                    &cancel,
                    |done, total| {
                        send(
                            &out,
                            &Response::UpdateProgress {
                                id: id.clone(),
                                done,
                                total,
                            },
                        );
                    },
                );
                state.running.lock().unwrap().remove(&id);
                match result {
                    Ok(s) => send(
                        &out,
                        &Response::UpdateStaged {
                            id,
                            version: s.version,
                            kind: s.kind.to_string(),
                            staged: s.staged.display().to_string(),
                            target: s.target.display().to_string(),
                        },
                    ),
                    Err(m) => send(&out, &error(Some(id), m)),
                }
            });
        }
        Request::Ask {
            id,
            provider,
            model,
            task,
            prompt,
            page,
            history,
        } => {
            start_job(
                state,
                out,
                id,
                provider,
                model,
                Job::Ask {
                    task,
                    prompt,
                    page,
                    history,
                },
            );
        }
        Request::Agent {
            id,
            provider,
            model,
            messages,
            tools,
        } => {
            start_job(
                state,
                out,
                id,
                provider,
                model,
                Job::Agent { messages, tools },
            );
        }
        Request::SetMachine { access, folders } => {
            let (folders, refused) = machine::clean_folders(&folders);
            let mut settings = load_settings();
            settings.machine_access = access;
            settings.trusted_folders = folders.clone();
            let reply = match save_settings(&settings) {
                Ok(()) => Response::Machine {
                    access,
                    folders,
                    refused,
                    sandbox: state.sandbox(),
                },
                Err(e) => error(None, format!("could not save settings: {e}")),
            };
            send(out, &reply);
        }
        Request::SetMcpServers { servers } => {
            let reply = match clean_mcp_servers(servers) {
                Err(m) => error(None, m),
                Ok(servers) => {
                    // Stop servers that were removed, switched off or changed.
                    state.mcp.lock().unwrap().retain(|name, (cfg, _)| {
                        servers
                            .iter()
                            .any(|m| m.name == *name && m == cfg && m.enabled)
                    });
                    let mut settings = load_settings();
                    settings.mcp_servers = servers;
                    match save_settings(&settings) {
                        Ok(()) => Response::Settings { settings },
                        Err(e) => error(None, format!("could not save settings: {e}")),
                    }
                }
            };
            send(out, &reply);
        }
        Request::ListTools => {
            let (state, out) = (state.clone(), out.clone());
            thread::spawn(move || send(&out, &list_tools(&state)));
        }
        Request::RunTool {
            id,
            name,
            arguments,
            approved,
        } => {
            if id.is_empty() || id.len() > 64 {
                send(out, &error(None, "invalid request id"));
                return;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            state
                .running
                .lock()
                .unwrap()
                .insert(id.clone(), cancel.clone());
            if name == "find_tools" {
                state.running.lock().unwrap().remove(&id);
                let query = serde_json::from_str::<serde_json::Value>(&arguments)
                    .ok()
                    .and_then(|v| v.get("query").and_then(|q| q.as_str()).map(String::from))
                    .unwrap_or_default();
                let (content, tools) = find_tools(&state.mcp_catalog.lock().unwrap(), &query);
                send(
                    out,
                    &Response::ToolResult {
                        id,
                        content,
                        error: None,
                        tools,
                    },
                );
                return;
            }
            let (state, out) = (state.clone(), out.clone());
            thread::spawn(move || {
                let mut audit = AuditEntry {
                    time: now_utc(),
                    kind: "tool".into(),
                    model: name.chars().take(80).collect(),
                    location: "local".into(),
                    ..Default::default()
                };
                let result = run_tool(&state, &name, &arguments, approved, &cancel, &mut audit);
                state.running.lock().unwrap().remove(&id);
                audit.outcome = match &result {
                    _ if cancel.load(Ordering::Relaxed) => "stopped".into(),
                    Ok(_) => "ok".into(),
                    Err(m) => format!("error: {}", m.chars().take(120).collect::<String>()),
                };
                append_audit(&audit);
                let reply = match result {
                    Ok(content) => Response::ToolResult {
                        id,
                        content,
                        error: None,
                        tools: Vec::new(),
                    },
                    Err(m) => Response::ToolResult {
                        id,
                        content: String::new(),
                        error: Some(m),
                        tools: Vec::new(),
                    },
                };
                send(&out, &reply);
            });
        }
        Request::Cancel { id } => {
            if let Some(flag) = state.running.lock().unwrap().get(&id) {
                flag.store(true, Ordering::Relaxed);
            }
        }
    }
}

/// DSH only serves the browser it ships with. The native-messaging registration
/// in ~/.mozilla is shared by every Firefox-based browser, so a look-alike
/// add-on in another browser could otherwise reach DSH and spend the user's
/// keys. DSH checks that the process that started it lives in DSH's own
/// folder (the Lobster install). `DSH_ALLOW_ANY_PARENT=1` turns this off for
/// tests and for running DSH by hand.
fn started_by_lobster() -> bool {
    if std::env::var("DSH_ALLOW_ANY_PARENT").as_deref() == Ok("1") {
        return true;
    }
    #[cfg(target_os = "linux")]
    {
        let ppid = std::os::unix::process::parent_id();
        let parent = match std::fs::read_link(format!("/proc/{ppid}/exe")) {
            Ok(p) => p,
            Err(_) => return false,
        };
        let me = match std::env::current_exe().and_then(|p| p.canonicalize()) {
            Ok(p) => p,
            Err(_) => return false,
        };
        let parent = parent.canonicalize().unwrap_or(parent);
        parent.parent().is_some() && parent.parent() == me.parent()
    }
    #[cfg(not(target_os = "linux"))]
    {
        // Windows and macOS register hosts per browser; checked by the installer (Phase 5).
        true
    }
}

fn serve() -> io::Result<()> {
    if !started_by_lobster() {
        let _ = writeln!(
            io::stderr(),
            "dsh: refusing to serve: not started by the Lobster Browser it ships with"
        );
        let out: Out = Arc::new(Mutex::new(io::stdout()));
        send(
            &out,
            &error(
                None,
                "DSH only works with the Lobster Browser it was installed with.",
            ),
        );
        return Ok(());
    }
    let vault = if std::env::var("DSH_VAULT").as_deref() == Ok("memory") {
        Vault::memory()
    } else {
        Vault::system()
    };
    let state = Arc::new(State {
        vault,
        running: Mutex::new(HashMap::new()),
        usage: Mutex::new(()),
        unlocked: AtomicBool::new(load_pin().is_none()),
        mcp: Mutex::new(HashMap::new()),
        mcp_tools: Mutex::new(HashMap::new()),
        mcp_catalog: Mutex::new(Vec::new()),
        sandbox: std::sync::OnceLock::new(),
    });
    let out: Out = Arc::new(Mutex::new(io::stdout()));
    let stdin = io::stdin();
    let mut input = stdin.lock();
    loop {
        match read_message::<_, Request>(&mut input) {
            Ok(Some(request)) => handle(&state, &out, request),
            Ok(None) => break,
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                send(
                    &out,
                    &error(None, format!("DSH could not read a request: {e}")),
                );
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

// ---------- registration with the browser ----------

fn manifest_dirs() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return vec![];
    };
    vec![home.join(".mozilla").join("native-messaging-hosts")]
}

fn install_host() -> io::Result<()> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let manifest = serde_json::json!({
        "name": HOST_NAME,
        "description": "DSH agent for Lobster Browser",
        "path": exe,
        "type": "stdio",
        "allowed_extensions": [EXTENSION_ID],
    });
    for dir in manifest_dirs() {
        std::fs::create_dir_all(&dir)?;
        let file = dir.join(format!("{HOST_NAME}.json"));
        std::fs::write(&file, serde_json::to_vec_pretty(&manifest)?)?;
        println!("Registered DSH: {}", file.display());
    }
    Ok(())
}

fn uninstall_host() -> io::Result<()> {
    for dir in manifest_dirs() {
        let file = dir.join(format!("{HOST_NAME}.json"));
        match std::fs::remove_file(&file) {
            Ok(()) => println!("Removed {}", file.display()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn main() {
    let arg = std::env::args().nth(1).unwrap_or_default();
    let result = match arg.as_str() {
        "install-host" => install_host(),
        "uninstall-host" => uninstall_host(),
        "--version" | "-V" => {
            println!("dsh {VERSION}");
            Ok(())
        }
        "--help" | "-h" => {
            println!("dsh {VERSION}: AI agent service for Lobster Browser\n\n  dsh install-host     register with the browser\n  dsh uninstall-host   remove the registration\n\nThe browser starts DSH by itself; there is nothing else to run.");
            Ok(())
        }
        // Firefox passes the manifest path and the extension id.
        _ => serve(),
    };
    if let Err(e) = result {
        let _ = writeln!(io::stderr(), "dsh: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_numbers() {
        let d = utc_date();
        assert_eq!(d.len(), 10);
        assert!(d.starts_with("20"));
        assert_eq!(today().len(), 10);
        assert_eq!(thousands(1234567), "1,234,567");
        assert_eq!(thousands(12), "12");
    }

    #[test]
    fn find_tools_ranks_and_lists() {
        let t = |name: &str, desc: &str| ToolInfo {
            definition: serde_json::json!({"type": "function", "function": {"name": name, "description": desc}}),
            source: "rea".into(),
            ask: true,
        };
        let catalog = vec![
            t(
                "mcp__rea__list_strings",
                "List the strings found in the binary",
            ),
            t(
                "mcp__rea__procedure_pseudo_code",
                "Decompile a procedure to pseudo code",
            ),
            t("mcp__rea__search_strings", "Search strings by text"),
        ];
        let (text, found) = find_tools(&catalog, "strings");
        assert_eq!(found.len(), 2);
        assert!(text.contains("available from your next step"));
        let (_, found) = find_tools(&catalog, "decompile");
        assert_eq!(
            found[0].definition["function"]["name"],
            "mcp__rea__procedure_pseudo_code"
        );
        let (text, found) = find_tools(&catalog, "");
        assert!(found.is_empty() && text.contains("\"count\":3"));
        let (text, found) = find_tools(&catalog, "zzz");
        assert!(found.is_empty() && text.contains("No tools matched"));
    }

    #[test]
    fn mcp_server_list_is_checked() {
        let m = |name: &str, cmd: &str| McpServer {
            name: name.into(),
            command: cmd.into(),
            args: vec![],
            enabled: true,
            auto_approve: false,
        };
        assert!(clean_mcp_servers(vec![m("rea", "npx"), m(" other ", "x")]).is_ok());
        assert!(clean_mcp_servers(vec![m("rea", "npx"), m("rea", "y")]).is_err());
        assert!(clean_mcp_servers(vec![m("", "npx")]).is_err());
        assert!(clean_mcp_servers(vec![m("rea", " ")]).is_err());
    }
}
