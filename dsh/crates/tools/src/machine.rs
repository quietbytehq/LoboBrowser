//! Shared folders and the file tools.

use dsh_protocol::MachineAccess;
use serde_json::{json, Value};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Folder and file names that are never shown to the agent, wherever they are:
/// keys, keyrings, cloud credentials, browser and mail profiles, DSH's own data.
const BLOCKED_DIRS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".password-store",
    ".aws",
    ".azure",
    ".kube",
    ".docker",
    ".mozilla",
    ".thunderbird",
    "keyrings",
    "lobster-dsh",
    ".gcloud",
    ".config/gcloud",
];
const BLOCKED_FILES: &[&str] = &[
    ".netrc",
    ".git-credentials",
    ".pgpass",
    ".npmrc",
    ".pypirc",
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
    "credentials",
    "credentials.json",
    "token.json",
];
const BLOCKED_EXTENSIONS: &[&str] = &[
    "pem", "key", "p12", "pfx", "kdbx", "keystore", "jks", "gpg", "asc",
];
/// Never share these, or anything above the home folder.
const SYSTEM_DIRS: &[&str] = &[
    "/", "/etc", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/boot", "/dev", "/proc", "/sys",
    "/root", "/var", "/run", "/snap", "/tmp", "/home",
];
/// …nor anything inside these.
const SYSTEM_TREES: &[&str] = &[
    "/etc", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/boot", "/dev", "/proc", "/sys", "/root",
    "/var", "/run", "/snap",
];

pub const READ_CHARS: usize = 60_000;
pub const WRITE_BYTES: usize = 1_000_000;
const LIST_MAX: usize = 500;
const SEARCH_FILES_MAX: usize = 5_000;
const SEARCH_HITS_MAX: usize = 100;
const SEARCH_FILE_BYTES: u64 = 1_000_000;

/// What the agent may do on this computer.
#[derive(Debug, Clone)]
pub struct Policy {
    pub access: MachineAccess,
    /// Canonical paths of the shared folders.
    pub folders: Vec<PathBuf>,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn expand(p: &str) -> PathBuf {
    if p == "~" {
        return home().unwrap_or_default();
    }
    match (p.strip_prefix("~/"), home()) {
        (Some(rest), Some(h)) => h.join(rest),
        _ => PathBuf::from(p),
    }
}

/// Why a path may not be used, if it is a secret place.
fn blocked(path: &Path) -> Option<String> {
    let text = path.to_string_lossy().to_string();
    for c in path.components() {
        if let Component::Normal(name) = c {
            let name = name.to_string_lossy();
            if BLOCKED_DIRS.contains(&name.as_ref()) || BLOCKED_FILES.contains(&name.as_ref()) {
                return Some(format!("{name} is private (keys, passwords or profiles)"));
            }
            if name == ".env" || name.starts_with(".env.") {
                return Some(format!("{name} files usually hold secrets"));
            }
        }
    }
    for d in BLOCKED_DIRS.iter().filter(|d| d.contains('/')) {
        if text.contains(&format!("/{d}/")) || text.ends_with(&format!("/{d}")) {
            return Some(format!("{d} is private"));
        }
    }
    if let Some(ext) = path.extension().map(|e| e.to_string_lossy().to_lowercase()) {
        if BLOCKED_EXTENSIONS.contains(&ext.as_str()) {
            return Some(format!(".{ext} files usually hold keys or passwords"));
        }
    }
    None
}

/// Check the folders the user wants to share. Returns the canonical folders
/// to keep and, for the others, why they were refused.
pub fn clean_folders(input: &[String]) -> (Vec<String>, Vec<String>) {
    let mut keep: Vec<String> = Vec::new();
    let mut refused = Vec::new();
    let home = home().and_then(|h| h.canonicalize().ok());
    for raw in input
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .take(20)
    {
        let p = expand(raw);
        if !p.is_absolute() {
            refused.push(format!("{raw}: use a full path, like ~/projects/app"));
            continue;
        }
        let c = match p.canonicalize() {
            Ok(c) if c.is_dir() => c,
            Ok(_) => {
                refused.push(format!("{raw}: not a folder"));
                continue;
            }
            Err(_) => {
                refused.push(format!("{raw}: folder not found"));
                continue;
            }
        };
        let s = c.to_string_lossy().to_string();
        if SYSTEM_DIRS.contains(&s.as_str())
            || SYSTEM_TREES.iter().any(|d| s.starts_with(&format!("{d}/")))
        {
            refused.push(format!("{raw}: system folders can't be shared"));
            continue;
        }
        if let Some(h) = &home {
            if &c == h || h.starts_with(&c) {
                refused.push(format!(
                    "{raw}: share a folder inside your home folder, not the whole home folder"
                ));
                continue;
            }
        }
        if let Some(why) = blocked(&c) {
            refused.push(format!("{raw}: {why}"));
            continue;
        }
        if !keep.contains(&s) {
            keep.push(s);
        }
    }
    (keep, refused)
}

impl Policy {
    pub fn new(access: MachineAccess, folders: &[String]) -> Self {
        let folders = folders
            .iter()
            .filter_map(|f| PathBuf::from(f).canonicalize().ok())
            .collect();
        Policy { access, folders }
    }

    /// Resolve a path the model gave: `~/…`, absolute, or relative to the
    /// first shared folder. It must end up inside a shared folder (after
    /// following links) and must not be a private place.
    pub fn resolve(&self, raw: &str, for_write: bool) -> Result<PathBuf, String> {
        if self.folders.is_empty() {
            return Err("No folders are shared with Lobster AI. Ask the user to add one under ⚡ Agent → This computer.".into());
        }
        let raw = raw.trim();
        let p = if raw.is_empty() || raw == "." {
            self.folders[0].clone()
        } else {
            let e = expand(raw);
            if e.is_absolute() {
                e
            } else {
                self.folders[0].join(e)
            }
        };
        if p.components().any(|c| c == Component::ParentDir) {
            // Resolve ".." through canonicalize below only for existing paths.
            if !p.exists() {
                return Err("Paths with .. are not allowed".into());
            }
        }
        let resolved = if p.exists() {
            p.canonicalize()
                .map_err(|e| format!("{}: {e}", p.display()))?
        } else if for_write {
            // New file: the nearest existing folder must be inside, the rest plain names.
            let mut existing = p.as_path();
            let mut rest = Vec::new();
            while !existing.exists() {
                rest.push(existing.file_name().ok_or("bad path")?.to_owned());
                existing = existing.parent().ok_or("bad path")?;
            }
            let mut c = existing.canonicalize().map_err(|e| e.to_string())?;
            for part in rest.iter().rev() {
                c.push(part);
            }
            c
        } else {
            return Err(format!("{} does not exist", p.display()));
        };
        let inside = self.folders.iter().find(|f| resolved.starts_with(f));
        let Some(folder) = inside else {
            return Err(format!(
                "{} is outside the folders the user shared",
                resolved.display()
            ));
        };
        if let Some(why) = blocked(resolved.strip_prefix(folder).unwrap_or(&resolved)) {
            return Err(format!("Not allowed: {why}."));
        }
        Ok(resolved)
    }
}

/// The tools offered for an access level, as OpenAI tool definitions, with
/// whether each needs the user's Allow every time.
pub fn tool_defs(access: MachineAccess, sandbox: bool) -> Vec<(Value, bool)> {
    let f = |name: &str, desc: &str, props: Value, req: &[&str]| {
        json!({"type": "function", "function": {"name": name, "description": desc,
            "parameters": {"type": "object", "properties": props, "required": req}}})
    };
    let reads = vec![
        f("fs_list", "List the files and folders in a folder on the user's computer. Only folders the user shared are available; a relative path starts in the first shared folder.",
          json!({"path": {"type": "string"}}), &[]),
        f("fs_read", "Read a text file on the user's computer (inside the shared folders). Long files come in parts: pass offset to continue.",
          json!({"path": {"type": "string"}, "offset": {"type": "integer"}}), &["path"]),
        f("fs_search", "Find files in a shared folder whose name or text contains the query (case-insensitive). Returns matching files and lines.",
          json!({"path": {"type": "string"}, "query": {"type": "string"}}), &["query"]),
    ];
    let writes = vec![
        f("fs_write", "Write a text file inside the shared folders. Refuses to replace an existing file unless overwrite is true.",
          json!({"path": {"type": "string"}, "content": {"type": "string"}, "overwrite": {"type": "boolean"}}), &["path", "content"]),
    ];
    let run = f("run_command", "Run a shell command on the user's computer inside a sandbox: only the shared folders exist, there is no network, and it stops after 2 minutes. Use it to build, test or inspect files.",
          json!({"command": {"type": "string"}, "cwd": {"type": "string"}}), &["command"]);
    match access {
        MachineAccess::Off => Vec::new(),
        MachineAccess::ReadOnly => reads.into_iter().map(|t| (t, false)).collect(),
        MachineAccess::Ask | MachineAccess::Trusted => {
            let ask = access == MachineAccess::Ask;
            let mut v: Vec<(Value, bool)> = reads.into_iter().map(|t| (t, ask)).collect();
            v.extend(writes.into_iter().map(|t| (t, ask)));
            if sandbox {
                v.push((run, ask));
            }
            v
        }
    }
}

pub fn is_machine_tool(name: &str) -> bool {
    matches!(
        name,
        "fs_list" | "fs_read" | "fs_search" | "fs_write" | "run_command"
    )
}

/// Whether a tool call needs the user's Allow at this access level.
pub fn needs_approval(access: MachineAccess, _name: &str) -> bool {
    access == MachineAccess::Ask
}

fn s<'a>(args: &'a Value, k: &str) -> &'a str {
    args.get(k).and_then(Value::as_str).unwrap_or("")
}

/// Run a machine tool. The caller has checked approval.
pub fn run(
    policy: &Policy,
    name: &str,
    args: &Value,
    cancel: &AtomicBool,
) -> Result<String, String> {
    let allowed = tool_defs(policy.access, true)
        .iter()
        .any(|(t, _)| t["function"]["name"] == name);
    if !allowed {
        return Err(match policy.access {
            MachineAccess::Off => "Access to this computer is switched off.".into(),
            _ => format!("{name} is not allowed at this access level."),
        });
    }
    match name {
        "fs_list" => list(policy, s(args, "path")),
        "fs_read" => read(
            policy,
            s(args, "path"),
            args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize,
        ),
        "fs_search" => search(policy, s(args, "path"), s(args, "query"), cancel),
        "fs_write" => write(
            policy,
            s(args, "path"),
            s(args, "content"),
            args.get("overwrite")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        ),
        "run_command" => {
            let cwd = policy.resolve(s(args, "cwd"), false)?;
            if !cwd.is_dir() {
                return Err("cwd must be a folder".into());
            }
            let out = crate::sandbox::run(
                s(args, "command"),
                &cwd,
                &policy.folders,
                true,
                cancel,
                Duration::from_secs(120),
            )?;
            Ok(out.to_text())
        }
        _ => Err(format!("unknown tool {name}")),
    }
}

fn list(policy: &Policy, path: &str) -> Result<String, String> {
    let dir = policy.resolve(path, false)?;
    if !dir.is_dir() {
        return Err(format!("{} is not a folder", dir.display()));
    }
    let mut rows = Vec::new();
    let mut entries: Vec<_> = fs::read_dir(&dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();
    entries.sort_by_key(|e| e.file_name());
    let total = entries.len();
    for e in entries.into_iter().take(LIST_MAX) {
        let p = e.path();
        if blocked(p.strip_prefix(&dir).unwrap_or(&p)).is_some() {
            continue;
        }
        let meta = e.metadata().ok();
        let kind = if p.is_dir() { "dir" } else { "file" };
        let size = meta.filter(|m| m.is_file()).map(|m| m.len()).unwrap_or(0);
        rows.push(json!({"name": e.file_name().to_string_lossy(), "type": kind, "bytes": size}));
    }
    Ok(json!({"folder": dir, "entries": rows, "more": total > LIST_MAX}).to_string())
}

fn read(policy: &Policy, path: &str, offset: usize) -> Result<String, String> {
    let file = policy.resolve(path, false)?;
    if !file.is_file() {
        return Err(format!("{} is not a file", file.display()));
    }
    let mut f = fs::File::open(&file).map_err(|e| e.to_string())?;
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let mut head = [0u8; 8192];
    let n = f.read(&mut head).map_err(|e| e.to_string())?;
    if head[..n].contains(&0) {
        return Ok(json!({"file": file, "bytes": len, "binary": true,
            "note": "Binary file: not shown as text. An analysis tool (for example REA) can inspect it."}).to_string());
    }
    if len > 20_000_000 {
        return Err("The file is over 20 MB; read a smaller file or search it.".into());
    }
    let text = fs::read_to_string(&file).map_err(|e| e.to_string())?;
    let chars: Vec<char> = text.chars().skip(offset).take(READ_CHARS + 1).collect();
    let more = chars.len() > READ_CHARS;
    let part: String = chars.into_iter().take(READ_CHARS).collect();
    Ok(json!({"file": file, "offset": offset, "text": part,
        "next_offset": if more { Some(offset + READ_CHARS) } else { None }})
    .to_string())
}

fn search(policy: &Policy, path: &str, query: &str, cancel: &AtomicBool) -> Result<String, String> {
    let q = query.trim().to_lowercase();
    if q.len() < 2 {
        return Err("The query needs at least 2 characters".into());
    }
    let root = policy.resolve(path, false)?;
    let mut stack = vec![(root.clone(), 0usize)];
    let (mut files, mut hits) = (0usize, Vec::new());
    while let Some((dir, depth)) = stack.pop() {
        if cancel.load(Ordering::Relaxed)
            || hits.len() >= SEARCH_HITS_MAX
            || files >= SEARCH_FILES_MAX
        {
            break;
        }
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let rel = p.strip_prefix(&root).unwrap_or(&p).to_path_buf();
            let name = e.file_name().to_string_lossy().to_string();
            if blocked(&rel).is_some()
                || matches!(name.as_str(), ".git" | "node_modules" | "target" | ".cache")
            {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                if depth < 12 {
                    stack.push((p, depth + 1));
                }
                continue;
            }
            files += 1;
            if name.to_lowercase().contains(&q) {
                hits.push(json!({"file": rel, "match": "name"}));
            }
            if e.metadata().map(|m| m.len()).unwrap_or(u64::MAX) > SEARCH_FILE_BYTES {
                continue;
            }
            if let Ok(text) = fs::read_to_string(&p) {
                for (i, line) in text.lines().enumerate() {
                    if line.to_lowercase().contains(&q) {
                        let shown: String = line.trim().chars().take(200).collect();
                        hits.push(json!({"file": rel, "line": i + 1, "text": shown}));
                        if hits.len() >= SEARCH_HITS_MAX {
                            break;
                        }
                    }
                }
            }
        }
    }
    Ok(
        json!({"folder": root, "files_searched": files, "matches": hits,
        "more": hits.len() >= SEARCH_HITS_MAX})
        .to_string(),
    )
}

fn write(policy: &Policy, path: &str, content: &str, overwrite: bool) -> Result<String, String> {
    if content.len() > WRITE_BYTES {
        return Err("Content is over 1 MB".into());
    }
    let file = policy.resolve(path, true)?;
    if file.is_dir() {
        return Err(format!("{} is a folder", file.display()));
    }
    let existed = file.exists();
    if existed && !overwrite {
        return Err(format!(
            "{} already exists; set overwrite to replace it",
            file.display()
        ));
    }
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(&file, content).map_err(|e| e.to_string())?;
    Ok(json!({"file": file, "bytes": content.len(), "replaced": existed}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dsh-tools-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    fn policy(access: MachineAccess, dir: &Path) -> Policy {
        Policy::new(access, &[dir.to_string_lossy().to_string()])
    }

    #[test]
    fn paths_must_stay_inside_shared_folders() {
        let d = tmp("inside");
        let outside = tmp("outside");
        fs::write(outside.join("secret.txt"), "x").unwrap();
        fs::create_dir(d.join("sub")).unwrap();
        fs::write(d.join("sub/a.txt"), "hello").unwrap();
        symlink(outside.join("secret.txt"), d.join("link.txt")).unwrap();
        let p = policy(MachineAccess::ReadOnly, &d);
        assert!(p.resolve("sub/a.txt", false).is_ok());
        assert!(p
            .resolve(&d.join("sub/a.txt").to_string_lossy(), false)
            .is_ok());
        assert!(p
            .resolve("link.txt", false)
            .unwrap_err()
            .contains("outside"));
        assert!(p.resolve("../", false).unwrap_err().contains("outside"));
        assert!(p
            .resolve(&outside.join("secret.txt").to_string_lossy(), false)
            .unwrap_err()
            .contains("outside"));
        assert!(p.resolve("new/../../x", true).is_err());
    }

    #[test]
    fn secrets_are_never_readable() {
        let d = tmp("secrets");
        for f in [
            ".env",
            ".ssh/id_ed25519",
            "server.pem",
            "conf/.env.local",
            ".aws/credentials",
        ] {
            let path = d.join(f);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "secret").unwrap();
            let p = policy(MachineAccess::Trusted, &d);
            assert!(
                p.resolve(f, false).unwrap_err().starts_with("Not allowed"),
                "{f}"
            );
        }
        let p = policy(MachineAccess::Trusted, &d);
        let listing = list(&p, "").unwrap();
        assert!(
            !listing.contains(".env")
                && !listing.contains("server.pem")
                && !listing.contains(".ssh")
        );
    }

    #[test]
    fn folders_are_checked_before_sharing() {
        let d = tmp("share");
        let (keep, refused) = clean_folders(&[
            d.to_string_lossy().to_string(),
            "/etc".into(),
            "/".into(),
            "relative/path".into(),
            "/nonexistent-folder-xyz".into(),
        ]);
        assert_eq!(keep, vec![d.to_string_lossy().to_string()]);
        assert_eq!(refused.len(), 4, "{refused:?}");
        if let Some(h) = home() {
            let (keep, _) = clean_folders(&[h.to_string_lossy().to_string()]);
            assert!(
                keep.is_empty(),
                "the whole home folder must not be shareable"
            );
        }
    }

    #[test]
    fn access_levels_limit_the_tools() {
        let d = tmp("levels");
        let stop = AtomicBool::new(false);
        let ro = policy(MachineAccess::ReadOnly, &d);
        assert!(run(
            &ro,
            "fs_write",
            &json!({"path": "a.txt", "content": "x"}),
            &stop
        )
        .is_err());
        let off = policy(MachineAccess::Off, &d);
        assert!(run(&off, "fs_list", &json!({}), &stop)
            .unwrap_err()
            .contains("switched off"));
        let rw = policy(MachineAccess::Trusted, &d);
        run(
            &rw,
            "fs_write",
            &json!({"path": "notes/a.txt", "content": "Lobster notes\nsecond line"}),
            &stop,
        )
        .unwrap();
        assert!(run(
            &rw,
            "fs_write",
            &json!({"path": "notes/a.txt", "content": "y"}),
            &stop
        )
        .unwrap_err()
        .contains("already exists"));
        let r = run(&rw, "fs_read", &json!({"path": "notes/a.txt"}), &stop).unwrap();
        assert!(r.contains("Lobster notes"));
        let s = run(&rw, "fs_search", &json!({"query": "second"}), &stop).unwrap();
        assert!(s.contains("\"line\":2"), "{s}");
        assert_eq!(tool_defs(MachineAccess::ReadOnly, true).len(), 3);
        assert!(tool_defs(MachineAccess::Ask, true)
            .iter()
            .all(|(_, ask)| *ask));
        assert!(tool_defs(MachineAccess::Trusted, false)
            .iter()
            .all(|(t, _)| t["function"]["name"] != "run_command"));
    }

    #[test]
    fn binary_files_are_not_dumped() {
        let d = tmp("binary");
        fs::write(d.join("prog"), [0x7fu8, b'E', b'L', b'F', 0, 0, 1]).unwrap();
        let p = policy(MachineAccess::ReadOnly, &d);
        let r = read(&p, "prog", 0).unwrap();
        assert!(r.contains("\"binary\":true"));
    }
}
