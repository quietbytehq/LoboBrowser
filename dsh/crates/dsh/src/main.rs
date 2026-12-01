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

use dsh_protocol::{read_message, write_message, ProviderStatus, Request, Response, Settings};
use dsh_router as router;
use dsh_vault::{Vault, Zeroizing};
use zeroize::Zeroize;
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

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

fn save_settings(s: &Settings) -> io::Result<()> {
    let dir = config_dir().ok_or_else(|| io::Error::other("no home folder"))?;
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join("settings.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(s)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Only this user may read DSH's folder and settings.
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(tmp, dir.join("settings.json"))
}

// ---------- request handling ----------

struct State {
    vault: Vault,
    running: Mutex<HashMap<String, Arc<AtomicBool>>>,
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
            let hint = if p.needs_key { state.vault.hint(p.id) } else { String::new() };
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
    }
}

fn handle(state: &Arc<State>, out: &Out, request: Request) {
    match request {
        Request::Ping => send(out, &Response::Pong { version: VERSION.to_string() }),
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
                        let result = key_for(&state, p).and_then(|k| router::test(p, k.as_ref().map(|k| k.as_str())));
                        let (ok, message) = match result {
                            Ok(m) => (true, m),
                            Err(m) => (false, m),
                        };
                        Response::TestResult { provider: p.id.to_string(), ok, message }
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
                    Some(p) => match key_for(&state, p).and_then(|k| router::list_models(p, k.as_ref().map(|k| k.as_str()))) {
                        Ok(models) => Response::Models { provider: p.id.to_string(), models },
                        Err(m) => error(None, m),
                    },
                };
                send(&out, &reply);
            });
        }
        Request::SaveSettings { settings } => {
            let reply = if router::find(&settings.provider).is_none() {
                error(None, format!("unknown provider {}", settings.provider))
            } else {
                match save_settings(&settings) {
                    Ok(()) => Response::Settings { settings },
                    Err(e) => error(None, format!("could not save settings: {e}")),
                }
            };
            send(out, &reply);
        }
        Request::Ask { id, provider, model, task, prompt, page, history } => {
            if id.is_empty() || id.len() > 64 {
                send(out, &error(None, "invalid request id"));
                return;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            {
                let mut running = state.running.lock().unwrap();
                if running.len() >= MAX_RUNNING_ASKS {
                    drop(running);
                    send(out, &error(Some(id), "Lobster AI is already answering. Wait for it to finish, or stop it."));
                    return;
                }
                running.insert(id.clone(), cancel.clone());
            }
            let (state, out) = (state.clone(), out.clone());
            thread::spawn(move || {
                let result = (|| {
                    let p = router::find(&provider).ok_or_else(|| format!("unknown provider {provider}"))?;
                    let key = key_for(&state, p)?;
                    let key = key.as_ref().map(|k| k.as_str());
                    let model = router::pick_model(p, &model, key)?;
                    let messages = router::build_messages(task, &prompt, page.as_ref(), &history);
                    router::stream_chat(p, key, &model, messages, &cancel, |text| {
                        send(&out, &Response::Delta { id: id.clone(), text: text.to_string() });
                    })
                })();
                state.running.lock().unwrap().remove(&id);
                match result {
                    Ok(cancelled) => send(&out, &Response::Done { id, cancelled }),
                    Err(m) => send(&out, &error(Some(id), m)),
                }
            });
        }
        Request::Agent { id, provider, model, messages, tools } => {
            if id.is_empty() || id.len() > 64 {
                send(out, &error(None, "invalid request id"));
                return;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            {
                let mut running = state.running.lock().unwrap();
                if running.len() >= MAX_RUNNING_ASKS {
                    drop(running);
                    send(out, &error(Some(id), "Lobster AI is already busy. Wait for it to finish, or stop it."));
                    return;
                }
                running.insert(id.clone(), cancel.clone());
            }
            let (state, out) = (state.clone(), out.clone());
            thread::spawn(move || {
                let result = (|| {
                    let p = router::find(&provider).ok_or_else(|| format!("unknown provider {provider}"))?;
                    let key = key_for(&state, p)?;
                    let key = key.as_ref().map(|k| k.as_str());
                    let model = router::pick_model(p, &model, key)?;
                    let messages = router::build_agent_messages(&messages);
                    router::stream_agent(p, key, &model, messages, &tools, &cancel, |text| {
                        send(&out, &Response::Delta { id: id.clone(), text: text.to_string() });
                    })
                })();
                state.running.lock().unwrap().remove(&id);
                match result {
                    Ok((cancelled, calls)) => {
                        if !calls.is_empty() && !cancelled {
                            send(&out, &Response::ToolCalls { id: id.clone(), calls });
                        }
                        send(&out, &Response::Done { id, cancelled });
                    }
                    Err(m) => send(&out, &error(Some(id), m)),
                }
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
        let _ = writeln!(io::stderr(), "dsh: refusing to serve: not started by the Lobster Browser it ships with");
        let out: Out = Arc::new(Mutex::new(io::stdout()));
        send(&out, &error(None, "DSH only works with the Lobster Browser it was installed with."));
        return Ok(());
    }
    let vault = if std::env::var("DSH_VAULT").as_deref() == Ok("memory") {
        Vault::memory()
    } else {
        Vault::system()
    };
    let state = Arc::new(State { vault, running: Mutex::new(HashMap::new()) });
    let out: Out = Arc::new(Mutex::new(io::stdout()));
    let stdin = io::stdin();
    let mut input = stdin.lock();
    loop {
        match read_message::<_, Request>(&mut input) {
            Ok(Some(request)) => handle(&state, &out, request),
            Ok(None) => break,
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                send(&out, &error(None, format!("DSH could not read a request: {e}")));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

// ---------- registration with the browser ----------

fn manifest_dirs() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return vec![] };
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
