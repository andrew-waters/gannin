//! In-app notification sounds, played locally on this machine even when
//! agent sessions run on remote servers over SSH.
//!
//! Each event maps to a native OS sound (macOS `/System/Library/Sounds` and
//! `~/Library/Sounds`, or Linux freedesktop / `~/.local/share/sounds`), or
//! `None` for silent. Settings live in `~/.gannin/sounds.json`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Every app event that can play a sound.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundEvent {
    ReviewRequested,
    ReviewReadyToPost,
    ReadyToMerge,
    WaitingForYou,
    ChecksFailing,
    ChangesRequested,
    Conflicts,
    SessionFinished,
}

impl SoundEvent {
    pub const ALL: [SoundEvent; 8] = [
        SoundEvent::ReviewRequested,
        SoundEvent::ReviewReadyToPost,
        SoundEvent::ReadyToMerge,
        SoundEvent::WaitingForYou,
        SoundEvent::ChecksFailing,
        SoundEvent::ChangesRequested,
        SoundEvent::Conflicts,
        SoundEvent::SessionFinished,
    ];

    pub fn key(self) -> &'static str {
        match self {
            SoundEvent::ReviewRequested => "review_requested",
            SoundEvent::ReviewReadyToPost => "review_ready_to_post",
            SoundEvent::ReadyToMerge => "ready_to_merge",
            SoundEvent::WaitingForYou => "waiting_for_you",
            SoundEvent::ChecksFailing => "checks_failing",
            SoundEvent::ChangesRequested => "changes_requested",
            SoundEvent::Conflicts => "conflicts",
            SoundEvent::SessionFinished => "session_finished",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SoundEvent::ReviewRequested => "PR ready for review",
            SoundEvent::ReviewReadyToPost => "Review ready to post",
            SoundEvent::ReadyToMerge => "My PR approved & ready to merge",
            SoundEvent::WaitingForYou => "Agent waiting for you",
            SoundEvent::ChecksFailing => "PR checks failing",
            SoundEvent::ChangesRequested => "Changes requested on my PR",
            SoundEvent::Conflicts => "Merge conflicts on my PR",
            SoundEvent::SessionFinished => "Agent finished (your turn)",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            SoundEvent::ReviewRequested => "A non-draft pull request needs your review, or a reviewed PR has new commits",
            SoundEvent::ReviewReadyToPost => "An agent finished a PR review and its findings are ready to post",
            SoundEvent::ReadyToMerge => "One of your pull requests is approved with passing checks",
            SoundEvent::WaitingForYou => "A session, Marra, or a worker needs a permission or answer",
            SoundEvent::ChecksFailing => "CI checks failed on one of your open pull requests",
            SoundEvent::ChangesRequested => "A reviewer requested changes on one of your pull requests",
            SoundEvent::Conflicts => "One of your open pull requests has merge conflicts",
            SoundEvent::SessionFinished => "A build or ask session finished its turn",
        }
    }

    /// Lower number wins when multiple events fire on the same tick.
    pub fn priority(self) -> u8 {
        match self {
            SoundEvent::WaitingForYou => 0,
            SoundEvent::ReviewReadyToPost => 1,
            SoundEvent::ReadyToMerge => 2,
            SoundEvent::ReviewRequested => 3,
            SoundEvent::ChecksFailing => 4,
            SoundEvent::ChangesRequested => 5,
            SoundEvent::Conflicts => 6,
            SoundEvent::SessionFinished => 7,
        }
    }

    /// The platform's default native sound name for this event.
    pub fn default_sound(self) -> Option<&'static str> {
        if cfg!(target_os = "macos") {
            Some(match self {
                SoundEvent::ReviewRequested => "Pop",
                SoundEvent::ReviewReadyToPost => "Glass",
                SoundEvent::ReadyToMerge => "Hero",
                SoundEvent::WaitingForYou => "Tink",
                SoundEvent::ChecksFailing => "Basso",
                SoundEvent::ChangesRequested => "Morse",
                SoundEvent::Conflicts => "Sosumi",
                SoundEvent::SessionFinished => "Purr",
            })
        } else {
            Some(match self {
                SoundEvent::ReviewRequested => "message",
                SoundEvent::ReviewReadyToPost => "complete",
                SoundEvent::ReadyToMerge => "complete",
                SoundEvent::WaitingForYou => "bell",
                SoundEvent::ChecksFailing => "dialog-warning",
                SoundEvent::ChangesRequested => "dialog-warning",
                SoundEvent::Conflicts => "dialog-warning",
                SoundEvent::SessionFinished => "dialog-information",
            })
        }
    }
}

/// Available volume steps offered in Settings.
pub const VOLUME_STEPS: [(u8, &str); 4] = [(25, "25%"), (50, "50%"), (75, "75%"), (100, "100%")];

fn default_true() -> bool {
    true
}

fn default_volume() -> u8 {
    75
}

/// Sound preferences persisted in `~/.gannin/sounds.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundPrefs {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Playback volume percentage (1..=100).
    #[serde(default = "default_volume")]
    pub volume: u8,
    /// Per-event sound name; `None` means silent, absent falls back to default.
    #[serde(default)]
    pub events: BTreeMap<SoundEvent, Option<String>>,
}

impl Default for SoundPrefs {
    fn default() -> Self {
        let mut events = BTreeMap::new();
        for event in SoundEvent::ALL {
            events.insert(event, event.default_sound().map(str::to_string));
        }
        Self { enabled: true, volume: default_volume(), events }
    }
}

impl SoundPrefs {
    /// Sound name for `event`, or `None` when silenced.
    pub fn sound_for(&self, event: SoundEvent) -> Option<String> {
        match self.events.get(&event) {
            Some(choice) => choice.clone(),
            None => event.default_sound().map(str::to_string),
        }
    }

    pub fn set_sound(&mut self, event: SoundEvent, sound: Option<String>) {
        self.events.insert(event, sound);
    }

    pub fn volume_scalar(&self) -> f32 {
        (self.volume.clamp(1, 100) as f32) / 100.0
    }
}

static CACHE: Mutex<Option<SoundPrefs>> = Mutex::new(None);
static LAST_PLAYED: Mutex<Option<Instant>> = Mutex::new(None);
const COOLDOWN: Duration = Duration::from_millis(1200);

fn prefs_path() -> PathBuf {
    crate::paths::app_dir().join("sounds.json")
}

/// Current sound preferences, cached in memory.
pub fn prefs() -> SoundPrefs {
    if let Ok(mut guard) = CACHE.lock() {
        if let Some(cached) = guard.as_ref() {
            return cached.clone();
        }
        let loaded = load_from(&prefs_path());
        *guard = Some(loaded.clone());
        return loaded;
    }
    load_from(&prefs_path())
}

fn load_from(path: &Path) -> SoundPrefs {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<SoundPrefs>(&b).ok()).unwrap_or_default()
}

/// Persists `prefs` atomically and refreshes the in-memory cache.
pub fn save(prefs: &SoundPrefs) {
    if let Ok(mut guard) = CACHE.lock() {
        *guard = Some(prefs.clone());
    }
    save_to(&prefs_path(), prefs);
}

fn save_to(path: &Path, prefs: &SoundPrefs) {
    let Ok(json) = serde_json::to_vec_pretty(prefs) else { return };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// A native sound discovered on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeSound {
    pub name: String,
    pub path: PathBuf,
    pub custom: bool,
}

const AUDIO_EXTENSIONS: [&str; 8] = ["aiff", "aif", "wav", "caf", "mp3", "m4a", "oga", "ogg"];

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

/// Directories scanned for native sounds, custom user directories first so a
/// custom file can override a system sound of the same name.
fn sound_dirs() -> Vec<(PathBuf, bool)> {
    let h = home();
    if cfg!(target_os = "macos") {
        vec![(h.join("Library/Sounds"), true), (PathBuf::from("/System/Library/Sounds"), false)]
    } else {
        vec![
            (h.join(".local/share/sounds"), true),
            (PathBuf::from("/usr/share/sounds/freedesktop/stereo"), false),
            (PathBuf::from("/usr/share/sounds"), false),
        ]
    }
}

fn collect_sounds(dirs: &[(PathBuf, bool)]) -> Vec<NativeSound> {
    let mut by_name: BTreeMap<String, NativeSound> = BTreeMap::new();
    for (dir, custom) in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else { continue };
            if !AUDIO_EXTENSIONS.iter().any(|allowed| ext.eq_ignore_ascii_case(allowed)) {
                continue;
            }
            let Some(name) = path.file_stem().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).map(str::to_string) else { continue };
            let key = name.to_lowercase();
            by_name.entry(key).or_insert_with(|| NativeSound { name, path, custom: *custom });
        }
    }
    by_name.into_values().collect()
}

/// Lists all native sounds available on this machine (system + user custom).
pub fn available() -> Vec<NativeSound> {
    collect_sounds(&sound_dirs())
}

/// Resolves a sound name (or explicit file path) to a playable file on disk.
pub fn resolve(name: &str) -> Option<PathBuf> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let direct = Path::new(trimmed);
    if direct.is_file() {
        return Some(direct.to_path_buf());
    }
    let list = available();
    list.iter()
        .find(|s| s.name.eq_ignore_ascii_case(trimmed))
        .map(|s| s.path.clone())
}

/// Picks the highest-priority audible event from `events` and plays it once,
/// respecting master mute, `--beside`, and a short anti-overlap cooldown.
pub fn play_events(events: &[SoundEvent]) {
    if events.is_empty() || crate::state::beside() {
        return;
    }
    let current = prefs();
    if !current.enabled {
        return;
    }
    let chosen = events
        .iter()
        .copied()
        .filter_map(|event| current.sound_for(event).map(|name| (event, name)))
        .min_by_key(|(event, _)| event.priority());
    let Some((_, name)) = chosen else { return };
    if !claim_cooldown(Instant::now()) {
        return;
    }
    if let Some(path) = resolve(&name) {
        spawn_play(path, current.volume_scalar());
    }
}

/// Plays a sound immediately for Settings preview, bypassing mute & cooldown.
pub fn preview(name: &str, volume: u8) {
    let scalar = (volume.clamp(1, 100) as f32) / 100.0;
    if let Some(path) = resolve(name) {
        spawn_play(path, scalar);
    }
}

fn claim_cooldown(now: Instant) -> bool {
    let Ok(mut last) = LAST_PLAYED.lock() else { return true };
    if last.is_some_and(|at| now.saturating_duration_since(at) < COOLDOWN) {
        return false;
    }
    *last = Some(now);
    true
}

fn spawn_play(path: PathBuf, volume: f32) {
    std::thread::spawn(move || {
        play_blocking(&path, volume);
    });
}

#[cfg(target_os = "macos")]
fn play_blocking(path: &Path, volume: f32) {
    let _ = Command::new("/usr/bin/afplay")
        .arg("-v")
        .arg(format!("{volume:.2}"))
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(target_os = "macos"))]
fn play_blocking(path: &Path, volume: f32) {
    let run = |program: &str, args: &[String]| -> bool {
        Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    };
    let path_str = path.to_string_lossy().to_string();
    let pa_vol = ((volume.clamp(0.0, 1.0) * 65536.0).round() as u32).to_string();
    if run("pw-play", &["--volume".into(), format!("{volume:.2}"), path_str.clone()]) {
        return;
    }
    if run("paplay", &[format!("--volume={pa_vol}"), path_str.clone()]) {
        return;
    }
    if run("aplay", &["-q".into(), path_str.clone()]) {
        return;
    }
    let _ = run("canberra-gtk-play", &["-f".into(), path_str]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_round_trip_preserves_explicit_off_and_defaults() {
        let dir = std::env::temp_dir().join(format!("gannin-sounds-test-{}", uuid::Uuid::new_v4()));
        let path = dir.join("sounds.json");

        let mut prefs = SoundPrefs::default();
        prefs.enabled = true;
        prefs.volume = 50;
        prefs.set_sound(SoundEvent::ChecksFailing, None);
        prefs.set_sound(SoundEvent::ReadyToMerge, Some("Glass".into()));
        // Remove one key to verify older saved files fall back to the default.
        prefs.events.remove(&SoundEvent::ReviewRequested);

        save_to(&path, &prefs);
        let loaded = load_from(&path);

        assert!(loaded.enabled);
        assert_eq!(loaded.volume, 50);
        assert_eq!(loaded.sound_for(SoundEvent::ChecksFailing), None);
        assert_eq!(loaded.sound_for(SoundEvent::ReadyToMerge).as_deref(), Some("Glass"));
        assert_eq!(loaded.sound_for(SoundEvent::ReviewRequested).as_deref(), SoundEvent::ReviewRequested.default_sound());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn discovers_and_prioritizes_custom_sounds() {
        let dir = std::env::temp_dir().join(format!("gannin-sounds-scan-{}", uuid::Uuid::new_v4()));
        let custom = dir.join("custom");
        let system = dir.join("system");
        std::fs::create_dir_all(&custom).unwrap();
        std::fs::create_dir_all(&system).unwrap();
        std::fs::write(custom.join("Glass.wav"), b"").unwrap();
        std::fs::write(system.join("Glass.aiff"), b"").unwrap();
        std::fs::write(system.join("Hero.aiff"), b"").unwrap();
        std::fs::write(system.join("README.txt"), b"").unwrap();

        let found = collect_sounds(&[(custom.clone(), true), (system.clone(), false)]);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].name, "Glass");
        assert!(found[0].custom);
        assert_eq!(found[0].path, custom.join("Glass.wav"));
        assert_eq!(found[1].name, "Hero");
        assert!(!found[1].custom);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
