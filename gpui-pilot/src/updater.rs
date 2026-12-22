//! Native self-updater for the GPUI app (no Sparkle.framework required).
//!
//! - Release builds publish `gpui-update.json` (version, build, DMG URL,
//!   SHA-256, release notes) on GitHub Releases and `https://gannin.ai/gpui-update.json`.
//! - Automatic background checks run only on signed release `.app` bundles
//!   (never on `0.1.0` / `0.0.0` dev builds). `Gannin › Check for Updates…`
//!   always checks on demand.
//! - Installing downloads the DMG, verifies its SHA-256, mounts it read-only,
//!   verifies Developer ID signing + Team ID (`AKC33ZRNL9`) + bundle ID +
//!   version on `Gannin.app`, copies it out, unmounts the DMG, and swaps the
//!   running `.app` via a detached helper that relaunches cleanly.

use serde::{Deserialize, Serialize};
#[cfg(target_os = "macos")]
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
#[cfg(target_os = "macos")]
use std::io::Read;
#[cfg(target_os = "macos")]
use std::path::Path;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};

pub const FEED_URL: &str = "https://gannin.ai/gpui-update.json";
pub const FALLBACK_FEED_URL: &str = "https://github.com/andrew-waters/gannin/releases/latest/download/gpui-update.json";
#[cfg(target_os = "macos")]
pub const TEAM_ID: &str = "AKC33ZRNL9";
#[cfg(target_os = "macos")]
pub const BUNDLE_ID: &str = "dev.andon.gannin";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinuxAsset {
    pub url: String,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub version: String,
    #[serde(default)]
    pub build: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub notes: String,
    pub dmg_url: String,
    pub sha256: String,
    #[serde(default)]
    pub min_macos: Option<String>,
    #[serde(default)]
    pub linux: BTreeMap<String, LinuxAsset>,
}

/// Download URL for the current platform and CPU architecture.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn download_url_for_platform(info: &UpdateInfo) -> String {
    if cfg!(target_os = "macos") {
        return info.dmg_url.clone();
    }
    if let Some(asset) = info.linux.get(std::env::consts::ARCH) {
        return asset.url.clone();
    }
    format!("https://github.com/andrew-waters/gannin/releases/tag/v{}", info.version)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateState {
    Idle,
    Checking,
    Available(UpdateInfo),
    Installing(String),
}

static STATE: OnceLock<Mutex<UpdateState>> = OnceLock::new();

fn lock_state() -> &'static Mutex<UpdateState> {
    STATE.get_or_init(|| Mutex::new(UpdateState::Idle))
}

pub fn state() -> UpdateState {
    lock_state().lock().map(|s| s.clone()).unwrap_or(UpdateState::Idle)
}

pub fn set_state(next: UpdateState) {
    if let Ok(mut s) = lock_state().lock() {
        *s = next;
    }
}

/// The running `.app` bundle path when launched from a macOS `.app`, else None.
pub fn current_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    // `<App>.app/Contents/MacOS/<bin>`
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && bundle.extension()? == "app").then(|| bundle.to_path_buf())
}

fn compiled_version() -> (String, u64) {
    let ver = option_env!("GANNIN_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")).to_string();
    let build = option_env!("GANNIN_BUILD").and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    (ver, build)
}

/// `(version, build)` from the running `.app`'s `Info.plist` on macOS, or from
/// `GANNIN_VERSION`/`GANNIN_BUILD` compiled into Linux release binaries, falling
/// back to `Cargo.toml`'s version.
pub fn current_version() -> (String, u64) {
    #[cfg(target_os = "macos")]
    if let Some(bundle) = current_bundle() {
        let plist = bundle.join("Contents/Info.plist");
        if let Some(ver) = plist_string(&plist, "CFBundleShortVersionString") {
            let build = plist_string(&plist, "CFBundleVersion").and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            return (ver, build);
        }
    }
    compiled_version()
}

/// Development builds (`0.0.0`, `0.1.0`, or not running inside a `.app` on macOS)
/// don't run automatic background update checks.
pub fn is_dev_build() -> bool {
    let (ver, _) = current_version();
    (cfg!(target_os = "macos") && current_bundle().is_none()) || matches!(ver.as_str(), "0.0.0" | "0.1.0")
}

#[cfg(target_os = "macos")]
fn plist_string(plist: &Path, key: &str) -> Option<String> {
    let out = Command::new("/usr/libexec/PlistBuddy")
        .args(["-c", &format!("Print :{key}")])
        .arg(plist)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!val.is_empty()).then_some(val)
}

fn parse_semver(version: &str) -> Option<(u64, u64, u64)> {
    let clean = version.trim().trim_start_matches('v');
    let mut parts = clean.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").split('-').next()?.parse().ok()?;
    Some((major, minor, patch))
}

/// True when `(remote_ver, remote_build)` is strictly newer than `(current_ver, current_build)`.
pub fn is_newer(current_ver: &str, current_build: u64, remote_ver: &str, remote_build: u64) -> bool {
    match (parse_semver(current_ver), parse_semver(remote_ver)) {
        (Some(cur), Some(rem)) => rem > cur || (rem == cur && remote_build > current_build),
        _ => remote_ver != current_ver && remote_build > current_build,
    }
}

/// Fetches the latest GPUI release metadata (blocking; call off main thread).
pub fn check() -> Result<Option<UpdateInfo>, String> {
    let info = fetch_feed(FEED_URL).or_else(|_| fetch_feed(FALLBACK_FEED_URL))?;
    let (cur_ver, cur_build) = current_version();
    if is_newer(&cur_ver, cur_build, &info.version, info.build) {
        Ok(Some(info))
    } else {
        Ok(None)
    }
}

fn fetch_feed(url: &str) -> Result<UpdateInfo, String> {
    let out = Command::new(crate::paths::curl())
        .args(["-fsSL", "--max-time", "20", "-H", "User-Agent: gannin-gpui", url])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't run curl: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() { format!("Couldn't fetch {url}") } else { err });
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("Invalid update feed: {e}"))
}

/// Downloads, verifies (SHA-256 + Developer ID signature + Team ID + bundle ID
/// + version), stages, and launches a detached swap helper that replaces the
/// running `.app` and reopens it. Blocking: call off the main thread.
#[cfg(target_os = "macos")]
pub fn install_and_relaunch(info: &UpdateInfo, on_stage: impl Fn(&str)) -> Result<(), String> {
    let target_app = current_bundle().ok_or("Updates can only be installed when running from Gannin.app.")?;
    if !info.dmg_url.starts_with("https://") {
        return Err("Refusing non-HTTPS update URL.".into());
    }
    let expected_sha = info.sha256.trim().to_ascii_lowercase();
    if expected_sha.len() != 64 || !expected_sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("Update feed has an invalid SHA-256 checksum.".into());
    }

    let work = std::env::temp_dir().join(format!("gannin-update-{}-{}", info.version, std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| format!("Couldn't create temp folder: {e}"))?;

    let dmg = work.join("Gannin-GPUI.dmg");
    let mount = work.join("mnt");
    let staged = work.join("Gannin.app");

    on_stage(&format!("Downloading Gannin {}…", info.version));
    let dl = Command::new(crate::paths::curl())
        .args(["-fsSL", "--max-time", "300", "-o"])
        .arg(&dmg)
        .arg(&info.dmg_url)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Download failed: {e}"))?;
    if !dl.status.success() {
        let _ = std::fs::remove_dir_all(&work);
        return Err(format!("Download failed: {}", String::from_utf8_lossy(&dl.stderr).trim()));
    }

    on_stage("Verifying checksum…");
    let actual_sha = sha256_file(&dmg)?;
    if actual_sha != expected_sha {
        let _ = std::fs::remove_dir_all(&work);
        return Err(format!("Checksum mismatch (expected {expected_sha}, got {actual_sha})."));
    }

    on_stage("Mounting and verifying signature…");
    std::fs::create_dir_all(&mount).map_err(|e| e.to_string())?;
    let attach = Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-quiet", "-mountpoint"])
        .arg(&mount)
        .arg(&dmg)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't mount DMG: {e}"))?;
    if !attach.status.success() {
        let _ = std::fs::remove_dir_all(&work);
        return Err(format!("Couldn't mount DMG: {}", String::from_utf8_lossy(&attach.stderr).trim()));
    }

    let verify_and_copy = (|| -> Result<(), String> {
        let mounted_app = mount.join("Gannin.app");
        if !mounted_app.is_dir() {
            return Err("Gannin.app was not found inside the downloaded DMG.".into());
        }
        verify_signed_app(&mounted_app, &info.version)?;
        let cp = Command::new("ditto")
            .arg(&mounted_app)
            .arg(&staged)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("Couldn't copy Gannin.app: {e}"))?;
        if !cp.status.success() {
            return Err(format!("Couldn't copy Gannin.app: {}", String::from_utf8_lossy(&cp.stderr).trim()));
        }
        Ok(())
    })();

    let _ = Command::new("hdiutil").args(["detach", "-quiet"]).arg(&mount).stdin(Stdio::null()).status();
    let _ = std::fs::remove_file(&dmg);
    if let Err(err) = verify_and_copy {
        let _ = std::fs::remove_dir_all(&work);
        return Err(err);
    }

    on_stage("Relaunching…");
    spawn_swap_helper(&target_app, &staged, &work)?;
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn install_and_relaunch(_info: &UpdateInfo, _on_stage: impl Fn(&str)) -> Result<(), String> {
    Err("In-app install is currently macOS only; download the release from GitHub.".into())
}

#[cfg(target_os = "macos")]
fn verify_signed_app(app: &Path, expected_version: &str) -> Result<(), String> {
    let verify = Command::new("codesign")
        .args(["--verify", "--deep", "--strict", "--verbose=2"])
        .arg(app)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("codesign verify failed: {e}"))?;
    if !verify.status.success() {
        return Err(format!("Signature verification failed: {}", String::from_utf8_lossy(&verify.stderr).trim()));
    }
    let inspect = Command::new("codesign")
        .args(["-dvv"])
        .arg(app)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("codesign inspect failed: {e}"))?;
    let info = format!("{}\n{}", String::from_utf8_lossy(&inspect.stdout), String::from_utf8_lossy(&inspect.stderr));
    if !info.contains("Authority=Developer ID Application") {
        return Err("Downloaded app is not signed with Developer ID Application.".into());
    }
    if !info.contains(&format!("TeamIdentifier={TEAM_ID}")) {
        return Err("Downloaded app Team ID does not match.".into());
    }
    let plist = app.join("Contents/Info.plist");
    if plist_string(&plist, "CFBundleIdentifier").as_deref() != Some(BUNDLE_ID) {
        return Err("Downloaded app bundle identifier does not match.".into());
    }
    if plist_string(&plist, "CFBundleShortVersionString").as_deref() != Some(expected_version) {
        return Err("Downloaded app version does not match the release feed.".into());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn spawn_swap_helper(target_app: &Path, staged_app: &Path, work_dir: &Path) -> Result<(), String> {
    let pid = std::process::id();
    let script = r#"
pid="$1"
target="$2"
staged="$3"
work="$4"
backup="${target}.old.$$"
sleep 1
kill "$pid" 2>/dev/null || true
for _ in $(seq 1 30); do
    kill -0 "$pid" 2>/dev/null || break
    sleep 0.5
done
kill -9 "$pid" 2>/dev/null || true
if [ -e "$target" ]; then
    mv "$target" "$backup" || exit 1
fi
if mv "$staged" "$target"; then
    rm -rf "$backup" "$work"
    open "$target"
else
    [ -e "$backup" ] && mv "$backup" "$target"
    rm -rf "$work"
    exit 1
fi
"#;
    Command::new("nohup")
        .args(["sh", "-c", script, "gannin-update", &pid.to_string()])
        .arg(target_app)
        .arg(staged_app)
        .arg(work_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Couldn't start updater helper: {e}"))?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|e| format!("Couldn't read downloaded DMG: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| format!("Read error: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions_and_builds() {
        assert!(is_newer("1.2.0", 10, "1.3.0", 10));
        assert!(is_newer("1.2.0", 10, "1.2.1", 5));
        assert!(is_newer("1.2.0", 10, "1.2.0", 11));
        assert!(!is_newer("1.2.0", 10, "1.2.0", 10));
        assert!(!is_newer("1.3.0", 10, "1.2.9", 99));
        assert!(is_newer("0.1.0", 0, "1.0.0", 1));
    }

    #[test]
    fn parses_update_feed_json() {
        let json = r#"{
            "version": "1.4.0",
            "build": 88,
            "title": "SBOM and faster reviews",
            "notes": "- Added Security > SBOM",
            "dmg_url": "https://github.com/andrew-waters/gannin/releases/download/v1.4.0/Gannin-GPUI-1.4.0.dmg",
            "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "min_macos": "14.0",
            "linux": {
                "x86_64": {
                    "url": "https://github.com/andrew-waters/gannin/releases/download/v1.4.0/Gannin-GPUI-1.4.0-linux-x86_64.tar.gz",
                    "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                },
                "aarch64": {
                    "url": "https://github.com/andrew-waters/gannin/releases/download/v1.4.0/Gannin-GPUI-1.4.0-linux-aarch64.tar.gz",
                    "sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
                }
            }
        }"#;
        let info: UpdateInfo = serde_json::from_str(json).unwrap();
        assert_eq!(info.version, "1.4.0");
        assert_eq!(info.build, 88);
        assert_eq!(info.linux.len(), 2);
        assert!(info.linux["x86_64"].url.ends_with("linux-x86_64.tar.gz"));
        assert!(info.linux["aarch64"].url.ends_with("linux-aarch64.tar.gz"));
    }
}
