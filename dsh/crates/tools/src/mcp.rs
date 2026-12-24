//! A small MCP client over stdio (JSON-RPC 2.0, one message per line).
//!
//! DSH starts each MCP server the user added (for example REA:
//! `npx -y rea-agents mcp`) when the agent first needs it, lists its tools,
//! and calls them. Servers run as the user, with their own access, which is
//! why every call needs the user's Allow unless they marked the server trusted.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const PROTOCOL_VERSION: &str = "2025-06-18";
const START_TIMEOUT: Duration = Duration::from_secs(120); // npx may download first
const CALL_TIMEOUT: Duration = Duration::from_secs(600);
const RESULT_CHARS: usize = 60_000;

pub struct Server {
    pub name: String,
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Value>,
    /// The last lines the server wrote to stderr, to explain a failed start.
    stderr: Arc<Mutex<String>>,
    next_id: u64,
    /// Tools as the server describes them (name, description, inputSchema).
    pub tools: Vec<Value>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Make a name safe for a tool name (`[a-zA-Z0-9_-]`).
pub fn slug(s: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    t.trim_matches('_').to_string()
}

/// The tool name the model sees: `mcp__<server>__<tool>`, at most 64 characters.
pub fn tool_name(server: &str, tool: &str) -> String {
    let mut n = format!("mcp__{}__{}", slug(server), slug(tool));
    n.truncate(64);
    n
}

impl Server {
    /// Start the server, do the MCP handshake and list its tools.
    pub fn start(name: &str, command: &str, args: &[String]) -> Result<Server, String> {
        let mut child = Command::new(command)
            .args(args)
            .env_remove("DSH_VAULT")
            .env_remove("DSH_CONFIG_DIR")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("could not start {command}: {e}"))?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let stderr = Arc::new(Mutex::new(String::new()));
        if let Some(err) = child.stderr.take() {
            let keep = stderr.clone();
            thread::spawn(move || {
                for line in BufReader::new(err).lines() {
                    let Ok(line) = line else { break };
                    let mut k = keep.lock().unwrap();
                    k.push_str(line.trim_end());
                    k.push('\n');
                    if k.len() > 2000 {
                        let cut = k.len() - 1500;
                        let cut = (cut..k.len()).find(|i| k.is_char_boundary(*i)).unwrap_or(0);
                        k.drain(..cut);
                    }
                }
            });
        }
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                // Servers sometimes print log lines on stdout; skip anything that isn't JSON.
                if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
                    if tx.send(v).is_err() {
                        break;
                    }
                }
            }
        });
        let mut s = Server {
            name: name.to_string(),
            child,
            stdin,
            rx,
            stderr,
            next_id: 1,
            tools: Vec::new(),
        };
        let never = AtomicBool::new(false);
        s.request(
            "initialize",
            json!({"protocolVersion": PROTOCOL_VERSION, "capabilities": {},
                   "clientInfo": {"name": "Lobster DSH", "version": env!("CARGO_PKG_VERSION")}}),
            START_TIMEOUT,
            &never,
        )?;
        s.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        let mut cursor: Option<String> = None;
        loop {
            let params = match &cursor {
                Some(c) => json!({"cursor": c}),
                None => json!({}),
            };
            let r = s.request("tools/list", params, START_TIMEOUT, &never)?;
            if let Some(list) = r.get("tools").and_then(Value::as_array) {
                s.tools.extend(list.iter().cloned());
            }
            cursor = r
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(String::from);
            if cursor.is_none() || s.tools.len() > 500 {
                break;
            }
        }
        Ok(s)
    }

    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Why the server stopped, with the last thing it printed.
    fn closed(&self) -> String {
        thread::sleep(Duration::from_millis(200)); // let the stderr reader catch up
        let tail = self.stderr.lock().unwrap();
        let last: Vec<&str> = tail.lines().filter(|l| !l.trim().is_empty()).collect();
        let last = last[last.len().saturating_sub(3)..].join(" | ");
        if last.is_empty() {
            format!("{} stopped", self.name)
        } else {
            format!(
                "{} stopped: {}",
                self.name,
                last.chars().take(400).collect::<String>()
            )
        }
    }

    fn send(&mut self, msg: &Value) -> Result<(), String> {
        let mut line = msg.to_string();
        line.push('\n');
        if self
            .stdin
            .write_all(line.as_bytes())
            .and_then(|_| self.stdin.flush())
            .is_err()
        {
            return Err(self.closed());
        }
        Ok(())
    }

    fn request(
        &mut self,
        method: &str,
        params: Value,
        limit: Duration,
        cancel: &AtomicBool,
    ) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        let start = Instant::now();
        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = self.send(
                    &json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                    "params": {"requestId": id, "reason": "stopped by the user"}}),
                );
                return Err("Stopped by the user.".into());
            }
            if start.elapsed() > limit {
                return Err(format!(
                    "{} did not answer {method} in {} s",
                    self.name,
                    limit.as_secs()
                ));
            }
            let msg = match self.rx.recv_timeout(Duration::from_millis(200)) {
                Ok(m) => m,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Err(self.closed()),
            };
            // A request from the server (ping, roots/list, sampling…): answer simply.
            if let (Some(m), Some(rid)) = (msg.get("method").and_then(Value::as_str), msg.get("id"))
            {
                let reply = match m {
                    "ping" => json!({"jsonrpc": "2.0", "id": rid, "result": {}}),
                    "roots/list" => json!({"jsonrpc": "2.0", "id": rid, "result": {"roots": []}}),
                    _ => {
                        json!({"jsonrpc": "2.0", "id": rid, "error": {"code": -32601, "message": "not supported by Lobster"}})
                    }
                };
                self.send(&reply)?;
                continue;
            }
            if msg.get("id").and_then(Value::as_u64) != Some(id) {
                continue; // notification or an old reply
            }
            if let Some(err) = msg.get("error") {
                return Err(format!(
                    "{}: {}",
                    self.name,
                    err.get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("error")
                ));
            }
            return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    /// Call a tool and turn its result into text for the model.
    pub fn call(
        &mut self,
        tool: &str,
        arguments: Value,
        cancel: &AtomicBool,
    ) -> Result<String, String> {
        let r = self.request(
            "tools/call",
            json!({"name": tool, "arguments": arguments}),
            CALL_TIMEOUT,
            cancel,
        )?;
        let mut parts = Vec::new();
        for c in r
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            match c.get("type").and_then(Value::as_str) {
                Some("text") => parts.push(
                    c.get("text")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                ),
                Some("resource") => parts.push(
                    c.get("resource")
                        .and_then(|r| r.get("text"))
                        .and_then(Value::as_str)
                        .unwrap_or("[resource]")
                        .to_string(),
                ),
                Some(other) => parts.push(format!("[{other} content not shown]")),
                None => {}
            }
        }
        if parts.is_empty() {
            if let Some(sc) = r.get("structuredContent") {
                parts.push(sc.to_string());
            }
        }
        let mut text = parts.join("\n");
        if text.chars().count() > RESULT_CHARS {
            text = text.chars().take(RESULT_CHARS).collect::<String>() + "\n…(cut)";
        }
        if r.get("isError").and_then(Value::as_bool) == Some(true) {
            return Err(if text.is_empty() {
                "the tool reported an error".into()
            } else {
                text
            });
        }
        Ok(text)
    }

    /// The server's tools as OpenAI tool definitions, with their model-facing names.
    pub fn tool_defs(&self) -> Vec<(String, String, Value)> {
        self.tools
            .iter()
            .filter_map(|t| {
                let name = t.get("name")?.as_str()?;
                let desc = t.get("description").and_then(Value::as_str).unwrap_or("");
                let schema = t.get("inputSchema").cloned().unwrap_or(json!({"type": "object", "properties": {}}));
                let full = tool_name(&self.name, name);
                Some((full.clone(), name.to_string(), json!({"type": "function", "function": {
                    "name": full,
                    "description": format!("[{} MCP tool] {}", self.name, desc.chars().take(900).collect::<String>()),
                    "parameters": schema}})))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAKE: &str = r#"
import sys, json
def out(m): sys.stdout.write(json.dumps(m) + "\n"); sys.stdout.flush()
print("starting fake server (log line, not JSON)", flush=True)
for line in sys.stdin:
    m = json.loads(line)
    if m.get("method") == "initialize":
        out({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "fake", "version": "1"}}})
    elif m.get("method") == "tools/list":
        out({"jsonrpc": "2.0", "method": "notifications/message", "params": {"level": "info", "data": "hi"}})
        out({"jsonrpc": "2.0", "id": m["id"], "result": {"tools": [{"name": "echo", "description": "Echo text", "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}}}, {"name": "fail", "description": "Fails", "inputSchema": {"type": "object"}}]}})
    elif m.get("method") == "tools/call":
        a = m["params"]["arguments"]
        if m["params"]["name"] == "echo":
            out({"jsonrpc": "2.0", "id": m["id"], "result": {"content": [{"type": "text", "text": "echo: " + a.get("text", "")}]}})
        else:
            out({"jsonrpc": "2.0", "id": m["id"], "result": {"content": [{"type": "text", "text": "it broke"}], "isError": True}})
"#;

    #[test]
    fn talks_to_an_mcp_server() {
        let mut s = Server::start("fake one", "python3", &["-c".into(), FAKE.into()]).unwrap();
        let defs = s.tool_defs();
        assert_eq!(defs.len(), 2);
        assert_eq!(defs[0].0, "mcp__fake_one__echo");
        let stop = AtomicBool::new(false);
        assert_eq!(
            s.call("echo", json!({"text": "lobster"}), &stop).unwrap(),
            "echo: lobster"
        );
        assert_eq!(s.call("fail", json!({}), &stop).unwrap_err(), "it broke");
        assert!(s.alive());
    }

    #[test]
    fn a_crashing_server_says_why() {
        let e = Server::start(
            "broken",
            "sh",
            &[
                "-c".into(),
                "echo 'needs a newer Node.js' >&2; exit 1".into(),
            ],
        )
        .err()
        .unwrap();
        assert!(e.contains("needs a newer Node.js"), "{e}");
    }

    #[test]
    fn missing_server_is_a_clear_error() {
        let e = Server::start("x", "/nonexistent/mcp-server", &[])
            .err()
            .unwrap();
        assert!(e.contains("could not start"));
    }
}
