//! Running commands inside bubblewrap.
//!
//! The command sees a read-only copy of the system (/usr, /etc…), an empty
//! /tmp and home, and the shared folders, and nothing else of the user's files.
//! It has no network, its own process tree, and is killed when it runs too long,
//! when the user presses Stop, or when DSH exits.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const OUTPUT_CAP: usize = 64 * 1024;

pub struct Output {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
    pub timed_out: bool,
    pub stopped: bool,
}

impl Output {
    pub fn to_text(&self) -> String {
        serde_json::json!({
            "exit_code": self.code,
            "stdout": self.stdout,
            "stderr": self.stderr,
            "output_cut": self.truncated,
            "timed_out": self.timed_out,
            "stopped_by_user": self.stopped,
        })
        .to_string()
    }
}

fn bwrap() -> Option<PathBuf> {
    ["/usr/bin/bwrap", "/bin/bwrap"]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.exists())
}

/// bubblewrap is installed and can start a sandbox here (it can't inside
/// some confined environments, such as a strict snap).
pub fn available() -> bool {
    let Some(b) = bwrap() else { return false };
    // The same sandbox commands get, with nothing shared.
    Command::new(b)
        .args(sandbox_args(Path::new("/"), &[], false))
        .args(["/bin/sh", "-c", "true"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn sandbox_args(cwd: &Path, folders: &[PathBuf], writable: bool) -> Vec<String> {
    let mut a: Vec<String> = Vec::new();
    let mut push = |v: &[&str]| a.extend(v.iter().map(|s| s.to_string()));
    push(&[
        "--die-with-parent",
        "--new-session",
        "--unshare-all",
        "--clearenv",
    ]);
    push(&["--ro-bind", "/usr", "/usr"]);
    for top in ["/bin", "/sbin", "/lib", "/lib64", "/lib32"] {
        let p = Path::new(top);
        match std::fs::read_link(p) {
            Ok(target) => push(&["--symlink", &target.to_string_lossy(), top]),
            Err(_) if p.is_dir() => push(&["--ro-bind", top, top]),
            Err(_) => {}
        }
    }
    for ro in ["/etc", "/opt"] {
        if Path::new(ro).is_dir() {
            push(&["--ro-bind", ro, ro]);
        }
    }
    push(&[
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--tmpfs",
        "/tmp",
        "--tmpfs",
        "/run",
        "--dir",
        "/tmp/home",
    ]);
    for f in folders {
        let f = f.to_string_lossy();
        push(&[if writable { "--bind" } else { "--ro-bind" }, &f, &f]);
    }
    push(&["--chdir", &cwd.to_string_lossy()]);
    push(&["--setenv", "PATH", "/usr/local/bin:/usr/bin:/bin"]);
    push(&["--setenv", "HOME", "/tmp/home"]);
    push(&["--setenv", "LANG", "C.UTF-8"]);
    push(&["--setenv", "TERM", "dumb"]);
    a
}

fn drain(mut r: impl Read + Send + 'static) -> thread::JoinHandle<(Vec<u8>, bool)> {
    thread::spawn(move || {
        let (mut out, mut buf, mut cut) = (Vec::new(), [0u8; 8192], false);
        while let Ok(n) = r.read(&mut buf) {
            if n == 0 {
                break;
            }
            if out.len() < OUTPUT_CAP {
                let take = n.min(OUTPUT_CAP - out.len());
                out.extend_from_slice(&buf[..take]);
                cut |= take < n;
            } else {
                cut = true;
            }
        }
        (out, cut)
    })
}

fn wait(child: &mut Child, cancel: &AtomicBool, limit: Duration) -> (Option<i32>, bool, bool) {
    let start = Instant::now();
    loop {
        if let Ok(Some(st)) = child.try_wait() {
            return (st.code(), false, false);
        }
        let stopped = cancel.load(Ordering::Relaxed);
        let timed_out = start.elapsed() > limit;
        if stopped || timed_out {
            let _ = child.kill();
            let code = child.wait().ok().and_then(|s| s.code());
            return (code, timed_out, stopped);
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Run `command` with /bin/sh inside the sandbox.
pub fn run(
    command: &str,
    cwd: &Path,
    folders: &[PathBuf],
    writable: bool,
    cancel: &AtomicBool,
    limit: Duration,
) -> Result<Output, String> {
    if command.trim().is_empty() {
        return Err("empty command".into());
    }
    if command.len() > 8000 {
        return Err("command too long".into());
    }
    let b = bwrap().ok_or(
        "Commands need bubblewrap, which is not installed. On Ubuntu: sudo apt install bubblewrap",
    )?;
    let mut child = Command::new(b)
        .args(sandbox_args(cwd, folders, writable))
        .args(["/bin/sh", "-c", command])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start the sandbox: {e}"))?;
    let out = drain(child.stdout.take().unwrap());
    let err = drain(child.stderr.take().unwrap());
    let (code, timed_out, stopped) = wait(&mut child, cancel, limit);
    let (o, cut1) = out.join().unwrap_or_default();
    let (e, cut2) = err.join().unwrap_or_default();
    let stderr = String::from_utf8_lossy(&e).to_string();
    if code == Some(1) && stderr.starts_with("bwrap:") {
        return Err(format!(
            "The sandbox could not start ({}). Commands are not available here.",
            stderr.trim()
        ));
    }
    Ok(Output {
        code,
        stdout: String::from_utf8_lossy(&o).to_string(),
        stderr,
        truncated: cut1 || cut2,
        timed_out,
        stopped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dsh-sandbox-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    #[test]
    fn sandbox_sees_only_shared_folders_and_no_network() {
        if !available() {
            eprintln!("bubblewrap not usable here; skipping");
            return;
        }
        let shared = tmp("shared");
        let other = tmp("other");
        std::fs::write(other.join("private.txt"), "private").unwrap();
        let stop = AtomicBool::new(false);
        let folders = vec![shared.clone()];
        let o = run(
            "echo built > out.txt && cat out.txt && pwd",
            &shared,
            &folders,
            true,
            &stop,
            Duration::from_secs(20),
        )
        .unwrap();
        assert_eq!(o.code, Some(0), "{}", o.stderr);
        assert!(o.stdout.contains("built"));
        assert_eq!(
            std::fs::read_to_string(shared.join("out.txt"))
                .unwrap()
                .trim(),
            "built"
        );
        let o = run(
            &format!("cat {}", other.join("private.txt").display()),
            &shared,
            &folders,
            true,
            &stop,
            Duration::from_secs(20),
        )
        .unwrap();
        assert_ne!(o.code, Some(0), "other folders must be invisible");
        let home = std::env::var("HOME").unwrap();
        let o = run(
            &format!("ls {home}/.ssh || echo gone"),
            &shared,
            &folders,
            true,
            &stop,
            Duration::from_secs(20),
        )
        .unwrap();
        assert!(o.stdout.contains("gone"));
        let o = run("python3 -c \"import socket; socket.create_connection(('1.1.1.1', 53), 3)\" 2>/dev/null && echo NET || echo nonet", &shared, &folders, true, &stop, Duration::from_secs(20)).unwrap();
        assert!(
            o.stdout.contains("nonet"),
            "the sandbox must have no network: {}",
            o.stdout
        );
        let ro = run(
            "touch x 2>/dev/null || echo readonly",
            &shared,
            &folders,
            false,
            &stop,
            Duration::from_secs(20),
        )
        .unwrap();
        assert!(ro.stdout.contains("readonly"));
    }

    #[test]
    fn availability_check_matches_real_runs() {
        if bwrap().is_some() {
            assert!(available(), "bwrap is installed, so the check must pass");
        }
    }

    #[test]
    fn long_commands_are_stopped() {
        if !available() {
            return;
        }
        let shared = tmp("slow");
        let stop = AtomicBool::new(false);
        let t = Instant::now();
        let o = run(
            "sleep 30",
            &shared,
            std::slice::from_ref(&shared),
            true,
            &stop,
            Duration::from_secs(1),
        )
        .unwrap();
        assert!(o.timed_out && t.elapsed() < Duration::from_secs(10));
    }
}
