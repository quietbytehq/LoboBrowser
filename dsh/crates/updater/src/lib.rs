//! Signed self-updates for Lobster Browser.
//!
//! How an update works:
//!
//! 1. [`latest_release`] asks GitHub for the project's releases and picks the
//!    newest one (pre-releases included while Lobster is below 1.0).
//! 2. [`detect_install`] works out how this copy was installed: an AppImage
//!    (the `APPIMAGE` variable its runtime sets), a tarball folder the user can
//!    write to, a snap (the Snap Store updates it), or something we can't update.
//! 3. [`download_and_stage`] downloads the matching file next to the install,
//!    resuming if the connection drops, then checks its **minisign signature**
//!    against the public keys built into DSH ([`trusted_keys`]). The signature's
//!    trusted comment must name exactly this file and version, so a valid
//!    signature for one file or an older version can't be reused.
//! 4. The staged file is only moved into place after the browser has quit (the
//!    browser runs a tiny shell script for that), so the running browser never
//!    has its files changed under it.
//!
//! Nothing here is trusted from the browser: DSH fetches the release list itself
//! and only installs a version newer than its own.

use dsh_protocol::{UpdateInfo, UpdateRelease};
use minisign_verify::{PublicKey, Signature};
use serde_json::Value;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The GitHub repository releases come from.
pub const REPO: &str = "quietbytehq/LoboBrowser";
/// Every download must start under this address.
pub const DOWNLOAD_PREFIX: &str = "https://github.com/quietbytehq/LoboBrowser/releases/download/";
/// Where releases are listed and downloaded from. Debug builds can point both
/// at a fake server with `DSH_TEST_UPDATE_BASE` (for tests); release builds can't.
fn api_url() -> String {
    #[cfg(debug_assertions)]
    if let Ok(b) = std::env::var("DSH_TEST_UPDATE_BASE") {
        return format!("{b}/releases");
    }
    format!("https://api.github.com/repos/{REPO}/releases?per_page=15")
}

fn download_prefix() -> String {
    #[cfg(debug_assertions)]
    if let Ok(b) = std::env::var("DSH_TEST_UPDATE_BASE") {
        return format!("{b}/download/");
    }
    DOWNLOAD_PREFIX.to_string()
}

/// Largest update file accepted.
pub const MAX_UPDATE_BYTES: u64 = 600 * 1024 * 1024;
/// Longest release notes passed to the browser.
pub const MAX_NOTES_CHARS: usize = 4000;

const MAIN_KEY: &str = include_str!("../keys/lobster-main.pub");
const RESCUE_KEY: &str = include_str!("../keys/lobster-rescue.pub");

/// The public keys an update may be signed with. Empty while the key files
/// are still placeholders (a development build): then nothing can be installed.
pub fn trusted_keys() -> Vec<PublicKey> {
    #[allow(unused_mut)]
    let mut keys: Vec<String> = vec![MAIN_KEY.to_string(), RESCUE_KEY.to_string()];
    // Debug builds only: an extra key for testing against a fake release server.
    #[cfg(debug_assertions)]
    if let Ok(k) = std::env::var("DSH_TEST_UPDATE_KEY") {
        keys.push(k);
    }
    keys.iter()
        .filter_map(|k| PublicKey::decode(k.trim()).ok())
        .collect()
}

// ---------------------------------------------------------------------------
// Versions
// ---------------------------------------------------------------------------

/// `1.2.3` or `v1.2.3` → (1, 2, 3). Anything else is rejected.
pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.strip_prefix('v').unwrap_or(s);
    let mut it = s.split('.');
    let mut part = || -> Option<u64> {
        let p = it.next()?;
        if p.is_empty() || p.len() > 6 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        p.parse().ok()
    };
    let v = (part()?, part()?, part()?);
    if it.next().is_some() {
        return None;
    }
    Some(v)
}

/// Whether `candidate` is a newer version than `current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// How Lobster is installed
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Install {
    /// The AppImage file at this path (the user's copy, not the mounted one).
    AppImage(PathBuf),
    /// An unpacked tarball: this folder holds `lobster` and `dsh`.
    Tarball(PathBuf),
    /// Installed from the Snap Store, which updates it.
    Snap,
    /// Can't be updated from inside Lobster; the reason is shown to the user.
    Unsupported(String),
}

impl Install {
    pub fn kind(&self) -> &'static str {
        match self {
            Install::AppImage(_) => "appimage",
            Install::Tarball(_) => "tarball",
            Install::Snap => "snap",
            Install::Unsupported(_) => "unsupported",
        }
    }

    /// The file name of the release asset for this kind of install.
    pub fn asset_name(&self, version: &str) -> Option<String> {
        match self {
            Install::AppImage(_) => Some(format!("Lobster_Browser-{version}-x86_64.AppImage")),
            Install::Tarball(_) => Some(format!("lobster-{version}-linux-x86_64.tar.xz")),
            _ => None,
        }
    }
}

fn writable_dir(dir: &Path) -> bool {
    let probe = dir.join(format!(".lobster-write-test-{}", std::process::id()));
    match File::create(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Work out how this copy of Lobster was installed. `exe_dir` is the folder
/// DSH runs from (the browser's own folder).
pub fn detect_install(exe_dir: &Path, env: impl Fn(&str) -> Option<String>) -> Install {
    if env("SNAP").is_some() {
        return Install::Snap;
    }
    if !cfg!(target_os = "linux") {
        return Install::Unsupported(
            "Updates from inside Lobster arrive with the Windows installer.".into(),
        );
    }
    if let Some(app) = env("APPIMAGE") {
        let app = PathBuf::from(app);
        if !app.is_absolute() || !app.is_file() {
            return Install::Unsupported("Lobster could not find its AppImage file.".into());
        }
        return match app.parent() {
            Some(dir) if writable_dir(dir) => Install::AppImage(app),
            _ => Install::Unsupported(format!(
                "The folder {} can't be written to, so Lobster can't replace itself there.",
                app.parent()
                    .map(|d| d.display().to_string())
                    .unwrap_or_default()
            )),
        };
    }
    let has_browser = exe_dir.join("lobster").is_file();
    match exe_dir.parent() {
        Some(parent) if has_browser && writable_dir(parent) && writable_dir(exe_dir) => Install::Tarball(exe_dir.to_path_buf()),
        _ if has_browser => Install::Unsupported(format!(
            "Lobster is installed in {}, which you can't write to. Download the new version from GitHub.",
            exe_dir.display()
        )),
        _ => Install::Unsupported("This copy of Lobster can't update itself (it is a development build).".into()),
    }
}

// ---------------------------------------------------------------------------
// GitHub releases
// ---------------------------------------------------------------------------

/// One release asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

/// A release as DSH sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub url: String,
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name == name)
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .user_agent(concat!("Lobster-DSH-Updater/", env!("CARGO_PKG_VERSION")))
        // GitHub sends release downloads on to its file servers. Following
        // redirects is safe here: nothing secret is sent, and every file is
        // checked against its signature before use.
        .redirects(5)
        .build()
}

fn truncate(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

/// Pick the newest usable release from GitHub's release list JSON.
pub fn pick_release(list: &Value) -> Option<Release> {
    let mut best: Option<(u64, u64, u64, Release)> = None;
    for r in list.as_array()? {
        if r.get("draft").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let tag = r.get("tag_name").and_then(Value::as_str).unwrap_or("");
        let Some(v) = parse_version(tag) else {
            continue;
        };
        let version = format!("{}.{}.{}", v.0, v.1, v.2);
        let html = r.get("html_url").and_then(Value::as_str).unwrap_or("");
        let url = if html.starts_with(&format!("https://github.com/{REPO}/releases/")) {
            html.to_string()
        } else {
            format!("https://github.com/{REPO}/releases")
        };
        let assets = r
            .get("assets")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| {
                        Some(Asset {
                            name: x.get("name")?.as_str()?.to_string(),
                            url: x.get("browser_download_url")?.as_str()?.to_string(),
                            size: x.get("size")?.as_u64()?,
                        })
                    })
                    .filter(|a| a.url.starts_with(&download_prefix()))
                    .collect()
            })
            .unwrap_or_default();
        let notes = truncate(
            r.get("body").and_then(Value::as_str).unwrap_or("").trim(),
            MAX_NOTES_CHARS,
        );
        let rel = Release {
            version,
            notes,
            url,
            assets,
        };
        if best.as_ref().is_none_or(|b| (b.0, b.1, b.2) < v) {
            best = Some((v.0, v.1, v.2, rel));
        }
    }
    best.map(|b| b.3)
}

/// The newest release on GitHub.
pub fn latest_release() -> Result<Option<Release>, String> {
    let url = api_url();
    let resp = agent()
        .get(&url)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(403 | 429, _) => {
                "GitHub is limiting requests right now. Try again in an hour.".to_string()
            }
            ureq::Error::Status(c, _) => format!("GitHub answered with an error ({c})."),
            ureq::Error::Transport(t) => format!("Could not reach GitHub: {t}"),
        })?;
    let list: Value = resp
        .into_json()
        .map_err(|e| format!("GitHub sent an unreadable release list: {e}"))?;
    Ok(pick_release(&list))
}

/// Everything the update window needs to know.
pub fn check(current: &str, exe_dir: &Path, env: impl Fn(&str) -> Option<String>) -> UpdateInfo {
    let install = detect_install(exe_dir, env);
    let keys_ready = !trusted_keys().is_empty();
    let mut info = UpdateInfo {
        current: current.to_string(),
        kind: install.kind().to_string(),
        can_install: false,
        reason: String::new(),
        newer: false,
        latest: None,
    };
    match latest_release() {
        Err(e) => info.reason = e,
        Ok(None) => info.reason = "No releases were found.".into(),
        Ok(Some(rel)) => {
            info.newer = is_newer(&rel.version, current);
            let asset = install
                .asset_name(&rel.version)
                .and_then(|n| rel.asset(&n).map(|a| (n, a.size)));
            let signed = install
                .asset_name(&rel.version)
                .map(|n| rel.asset(&format!("{n}.minisig")).is_some())
                .unwrap_or(false);
            info.reason = match (&install, &asset) {
                (Install::Snap, _) => "The Snap Store keeps Lobster up to date.".into(),
                (Install::Unsupported(why), _) => why.clone(),
                _ if !keys_ready => {
                    "This copy of Lobster has no update keys (it is a development build).".into()
                }
                (_, None) => "This release has no file for your kind of install yet.".into(),
                _ if !signed => "This release is not signed yet. Try again a little later.".into(),
                _ => String::new(),
            };
            info.can_install = info.newer && info.reason.is_empty();
            info.latest = Some(UpdateRelease {
                version: rel.version.clone(),
                notes: rel.notes.clone(),
                url: rel.url.clone(),
                size: asset.map(|a| a.1).unwrap_or(0),
            });
        }
    }
    info
}

// ---------------------------------------------------------------------------
// Download, verify, stage
// ---------------------------------------------------------------------------

/// Download `url` into `part`, resuming a partial file, calling `progress(done, total)`.
pub fn download(
    url: &str,
    part: &Path,
    total: u64,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64, u64),
) -> Result<(), String> {
    if !url.starts_with(&download_prefix()) {
        return Err("Refused to download from outside the project's releases.".into());
    }
    if total == 0 || total > MAX_UPDATE_BYTES {
        return Err("The update file has an unexpected size.".into());
    }
    let mut attempts = 0;
    loop {
        attempts += 1;
        let have = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
        if have > total {
            let _ = fs::remove_file(part);
            continue;
        }
        if have == total {
            return Ok(());
        }
        let mut req = agent().get(url).timeout(Duration::from_secs(3600));
        if have > 0 {
            req = req.set("Range", &format!("bytes={have}-"));
        }
        let result = (|| -> Result<(), String> {
            let resp = req.call().map_err(|e| format!("Download failed: {e}"))?;
            let resumed = resp.status() == 206;
            let mut file = if resumed {
                OpenOptions::new().append(true).open(part)
            } else {
                File::create(part)
            }
            .map_err(|e| format!("Could not write the update file: {e}"))?;
            let mut done = if resumed { have } else { 0 };
            let mut reader = resp.into_reader().take(total - done + 1);
            let mut buf = vec![0u8; 256 * 1024];
            let mut last = 0u64;
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err("cancelled".into());
                }
                let n = reader
                    .read(&mut buf)
                    .map_err(|e| format!("Download interrupted: {e}"))?;
                if n == 0 {
                    break;
                }
                file.write_all(&buf[..n])
                    .map_err(|e| format!("Could not write the update file: {e}"))?;
                done += n as u64;
                if done > total {
                    return Err("The download is larger than expected.".into());
                }
                if done - last >= 1024 * 1024 || done == total {
                    progress(done, total);
                    last = done;
                }
            }
            file.flush().map_err(|e| e.to_string())?;
            if done < total {
                return Err("Download interrupted before the end.".into());
            }
            Ok(())
        })();
        match result {
            Ok(()) => return Ok(()),
            Err(e) if e == "cancelled" => return Err(e),
            Err(e) if attempts >= 4 => return Err(e),
            Err(_) => std::thread::sleep(Duration::from_secs(2 * attempts)),
        }
    }
}

/// Fetch a small signature file (at most 4 KB).
fn fetch_signature(url: &str) -> Result<String, String> {
    if !url.starts_with(&download_prefix()) {
        return Err("Refused to download from outside the project's releases.".into());
    }
    let resp = agent()
        .get(url)
        .call()
        .map_err(|e| format!("Could not download the signature: {e}"))?;
    let mut text = String::new();
    resp.into_reader()
        .take(4096)
        .read_to_string(&mut text)
        .map_err(|e| format!("Could not read the signature: {e}"))?;
    Ok(text)
}

/// The trusted comment a release file's signature must carry.
pub fn expected_comment(file_name: &str, version: &str) -> String {
    format!("lobster-update file={file_name} version={version}")
}

/// Check `path` against `signature_text` with any of `keys`, and that the
/// signed comment names exactly this file and version.
pub fn verify_file(
    path: &Path,
    signature_text: &str,
    keys: &[PublicKey],
    comment: &str,
) -> Result<(), String> {
    let sig = Signature::decode(signature_text)
        .map_err(|_| "The signature file is not valid.".to_string())?;
    if sig.trusted_comment() != comment {
        return Err("The signature belongs to a different file or version.".into());
    }
    for key in keys {
        let Ok(mut v) = key.verify_stream(&sig) else {
            continue;
        };
        let mut f = File::open(path).map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; 1024 * 1024];
        loop {
            let n = f.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            v.update(&buf[..n]);
        }
        return v.finalize().map_err(|_| {
            "The update file does not match its signature. It was not installed.".to_string()
        });
    }
    Err("The update is not signed with a Lobster key. It was not installed.".into())
}

/// A verified update, ready to be moved into place after the browser quits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    pub version: String,
    pub kind: &'static str,
    /// The new AppImage file, or the new `lobster` folder.
    pub staged: PathBuf,
    /// What it replaces.
    pub target: PathBuf,
}

/// Download, verify and stage `version` for this install.
pub fn download_and_stage(
    current: &str,
    version: &str,
    install: &Install,
    cancel: &AtomicBool,
    progress: impl FnMut(u64, u64),
) -> Result<Staged, String> {
    let keys = trusted_keys();
    if keys.is_empty() {
        return Err("This copy of Lobster has no update keys (it is a development build).".into());
    }
    if !is_newer(version, current) {
        return Err(format!("{version} is not newer than {current}."));
    }
    let name = install
        .asset_name(version)
        .ok_or("This kind of install can't be updated from inside Lobster.")?;
    let rel = latest_release()?.ok_or("No releases were found.")?;
    if rel.version != version {
        return Err(format!(
            "The newest release is now {}; check again.",
            rel.version
        ));
    }
    let asset = rel
        .asset(&name)
        .ok_or("This release has no file for your kind of install.")?;
    let sig = rel
        .asset(&format!("{name}.minisig"))
        .ok_or("This release is not signed yet. Try again a little later.")?;
    let signature = fetch_signature(&sig.url)?;
    let comment = expected_comment(&name, version);

    match install {
        Install::AppImage(app) => {
            let dir = app.parent().ok_or("bad AppImage path")?;
            let part = dir.join(format!(".{name}.part"));
            let staged = dir.join(format!(".{name}.staged"));
            download(&asset.url, &part, asset.size, cancel, progress)?;
            if let Err(e) = verify_file(&part, &signature, &keys, &comment) {
                let _ = fs::remove_file(&part);
                return Err(e);
            }
            fs::rename(&part, &staged).map_err(|e| format!("Could not stage the update: {e}"))?;
            set_executable(&staged)?;
            Ok(Staged {
                version: version.into(),
                kind: "appimage",
                staged,
                target: app.clone(),
            })
        }
        Install::Tarball(dir) => {
            let parent = dir.parent().ok_or("bad install folder")?;
            let part = parent.join(format!(".{name}.part"));
            download(&asset.url, &part, asset.size, cancel, progress)?;
            if let Err(e) = verify_file(&part, &signature, &keys, &comment) {
                let _ = fs::remove_file(&part);
                return Err(e);
            }
            let unpack = parent.join(format!(".lobster-{version}-unpack"));
            let _ = fs::remove_dir_all(&unpack);
            fs::create_dir_all(&unpack).map_err(|e| e.to_string())?;
            let status = std::process::Command::new("tar")
                .arg("-xJf")
                .arg(&part)
                .arg("-C")
                .arg(&unpack)
                .arg("--no-same-owner")
                .status()
                .map_err(|e| format!("Could not unpack the update (is `tar` installed?): {e}"))?;
            let _ = fs::remove_file(&part);
            let unpacked = unpack.join("lobster");
            if !status.success() || !unpacked.join("lobster").is_file() {
                let _ = fs::remove_dir_all(&unpack);
                return Err("The update could not be unpacked.".into());
            }
            let staged = PathBuf::from(format!("{}.new", dir.display()));
            let _ = fs::remove_dir_all(&staged);
            fs::rename(&unpacked, &staged)
                .map_err(|e| format!("Could not stage the update: {e}"))?;
            let _ = fs::remove_dir_all(&unpack);
            Ok(Staged {
                version: version.into(),
                kind: "tarball",
                staged,
                target: dir.clone(),
            })
        }
        _ => Err("This kind of install can't be updated from inside Lobster.".into()),
    }
}

fn set_executable(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    let _ = path;
    Ok(())
}

/// Remove leftovers of an earlier, unfinished update next to the install.
pub fn clean_leftovers(install: &Install) -> io::Result<()> {
    if let Install::AppImage(app) = install {
        if let Some(dir) = app.parent() {
            for e in fs::read_dir(dir)?.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if n.starts_with(".Lobster_Browser-") && n.ends_with(".part") {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

    fn key(name: &str) -> PublicKey {
        PublicKey::decode(&fs::read_to_string(format!("{FIX}/{name}")).unwrap()).unwrap()
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version("v0.5.1"), Some((0, 5, 1)));
        assert_eq!(parse_version("0.5"), None);
        assert_eq!(parse_version("0.5.1-beta"), None);
        assert_eq!(parse_version("0.5.1.2"), None);
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(!is_newer("0.5.0", "0.5.0"));
        assert!(!is_newer("0.4.9", "0.5.0"));
        assert!(!is_newer("junk", "0.5.0"));
    }

    #[test]
    fn picks_newest_non_draft_release_and_ignores_foreign_links() {
        let list = json!([
            {"tag_name": "v0.6.0", "draft": true, "assets": []},
            {"tag_name": "v0.5.1", "html_url": "https://evil.example/x", "body": "fixes",
             "assets": [
                {"name": "Lobster_Browser-0.5.1-x86_64.AppImage", "size": 10,
                 "browser_download_url": "https://github.com/quietbytehq/LoboBrowser/releases/download/v0.5.1/Lobster_Browser-0.5.1-x86_64.AppImage"},
                {"name": "evil", "size": 1, "browser_download_url": "https://evil.example/evil"}
             ]},
            {"tag_name": "v0.5.0", "assets": []},
            {"tag_name": "nightly", "assets": []}
        ]);
        let r = pick_release(&list).unwrap();
        assert_eq!(r.version, "0.5.1");
        assert_eq!(r.url, "https://github.com/quietbytehq/LoboBrowser/releases");
        assert_eq!(r.assets.len(), 1);
        assert_eq!(r.notes, "fixes");
    }

    #[test]
    fn signature_must_match_key_file_and_version() {
        let file = Path::new(FIX).join("Lobster_Browser-9.9.9-x86_64.AppImage");
        let good = fs::read_to_string(format!(
            "{FIX}/Lobster_Browser-9.9.9-x86_64.AppImage.minisig"
        ))
        .unwrap();
        let other = fs::read_to_string(format!("{FIX}/other.minisig")).unwrap();
        let comment = expected_comment("Lobster_Browser-9.9.9-x86_64.AppImage", "9.9.9");
        let a = key("test-a.pub");
        let b = key("test-b.pub");

        assert!(verify_file(&file, &good, std::slice::from_ref(&a), &comment).is_ok());
        // Trusted keys are tried in turn.
        assert!(verify_file(&file, &good, &[b.clone(), a.clone()], &comment).is_ok());
        // Wrong key.
        assert!(verify_file(&file, &good, std::slice::from_ref(&b), &comment).is_err());
        // Right key, but signed for another version: rejected.
        assert!(verify_file(&file, &other, &[a.clone(), b.clone()], &comment).is_err());
        // Tampered file.
        let tmp = std::env::temp_dir().join(format!("lobster-upd-test-{}", std::process::id()));
        fs::write(&tmp, b"pretend AppImage bytes!\n").unwrap();
        assert!(verify_file(&tmp, &good, &[a], &comment).is_err());
        let _ = fs::remove_file(tmp);
    }

    #[test]
    fn detects_installs() {
        let none = |_: &str| None::<String>;
        assert_eq!(
            detect_install(Path::new("/x"), |k| (k == "SNAP").then(|| "/snap/x".into())),
            Install::Snap
        );
        assert!(matches!(
            detect_install(Path::new("/nonexistent"), none),
            Install::Unsupported(_)
        ));

        let base = std::env::temp_dir().join(format!("lobster-inst-{}", std::process::id()));
        let dir = base.join("lobster");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("lobster"), b"").unwrap();
        assert_eq!(detect_install(&dir, none), Install::Tarball(dir.clone()));

        let app = base.join("Lobster_Browser.AppImage");
        fs::write(&app, b"").unwrap();
        let p = app.display().to_string();
        let got = detect_install(Path::new("/tmp/.mount_x/usr/lib/lobster"), |k| {
            (k == "APPIMAGE").then(|| p.clone())
        });
        assert_eq!(got, Install::AppImage(app));
        assert_eq!(
            got.asset_name("0.5.1").unwrap(),
            "Lobster_Browser-0.5.1-x86_64.AppImage"
        );
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn downloads_only_from_the_project() {
        let stop = AtomicBool::new(false);
        let err = download(
            "https://evil.example/x",
            Path::new("/tmp/x"),
            10,
            &stop,
            |_, _| {},
        )
        .unwrap_err();
        assert!(err.contains("Refused"));
    }

    #[test]
    fn real_keys_are_placeholders_or_valid() {
        for k in [MAIN_KEY, RESCUE_KEY] {
            assert!(
                k.trim() == "PLACEHOLDER" || PublicKey::decode(k.trim()).is_ok(),
                "bad key file"
            );
        }
    }
}
