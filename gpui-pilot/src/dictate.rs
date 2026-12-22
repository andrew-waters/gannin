//! Local voice dictation for prompt composers and terminal sessions.
//!
//! Audio capture and speech-to-text run locally on this Mac using Apple's
//! Speech framework (`SFSpeechRecognizer` + `AVAudioEngine`), so dictating
//! works identically for both local and remote SSH LLM sessions: the Mac
//! transcribes speech into text, and the active panel or session sends that
//! text over the local or SSH terminal.

use crate::charts::Theme;
use gpui::{div, prelude::*, px, Context, Entity, Focusable, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, SharedString, Task, Window};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);
static NEXT_GEN: AtomicU64 = AtomicU64::new(1);
static RECORDING_SHORTCUT: AtomicBool = AtomicBool::new(false);

/// Default keyboard shortcut string for voice dictation.
pub fn default_shortcut() -> String {
    if cfg!(target_os = "macos") {
        "cmd-shift-d".into()
    } else {
        "ctrl-shift-d".into()
    }
}

/// Default keyboard shortcut string for the global Voice Command Bar.
pub fn default_command_shortcut() -> String {
    if cfg!(target_os = "macos") {
        "alt-cmd-space".into()
    } else {
        "ctrl-alt-space".into()
    }
}

/// Built-in preset keybindings for the Voice Command Bar: `(stored, label)`.
pub fn command_preset_shortcuts() -> Vec<(&'static str, &'static str)> {
    if cfg!(target_os = "macos") {
        vec![
            ("alt-cmd-space", "⌥⌘Space"),
            ("cmd-k", "⌘K"),
            ("ctrl-cmd-space", "⌃⌘Space"),
            ("f6", "F6"),
        ]
    } else {
        vec![
            ("ctrl-alt-space", "Ctrl+Alt+Space"),
            ("ctrl-k", "Ctrl+K"),
            ("f6", "F6"),
        ]
    }
}

/// Built-in preset keybindings shown in Settings: `(stored, label)`.
pub fn preset_shortcuts() -> Vec<(&'static str, &'static str)> {
    if cfg!(target_os = "macos") {
        vec![
            ("cmd-shift-d", "⌘⇧D"),
            ("alt-space", "⌥Space"),
            ("ctrl-space", "⌃Space"),
            ("cmd-.", "⌘."),
            ("f5", "F5"),
        ]
    } else {
        vec![
            ("ctrl-shift-d", "Ctrl+Shift+D"),
            ("alt-space", "Alt+Space"),
            ("ctrl-space", "Ctrl+Space"),
            ("f5", "F5"),
        ]
    }
}

/// Speed / backend choice for Voice Command Bar & continuous Voice Conversation mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VoiceEngine {
    /// Local OpenAI-compatible / Ollama server (e.g. Ollama, LM Studio, llama.cpp).
    LocalModel,
    /// Direct HTTPS API to Gemini Flash or Claude Haiku (~0.4s, needs API key).
    DirectApi,
    /// Warm persistent local Haiku/Flash CLI (~1s, uses existing CLI login, £0 extra).
    #[default]
    FastCli,
    /// Full Marra / Sonnet conversational tier (~2-4s, deeper context).
    Marra,
}

impl VoiceEngine {
    pub const ALL: [VoiceEngine; 4] = [VoiceEngine::LocalModel, VoiceEngine::DirectApi, VoiceEngine::FastCli, VoiceEngine::Marra];

    pub fn label(self) -> &'static str {
        match self {
            VoiceEngine::LocalModel => "Local Model",
            VoiceEngine::DirectApi => "Direct API (Fast)",
            VoiceEngine::FastCli => "Fast CLI (Haiku)",
            VoiceEngine::Marra => "Deep (Marra)",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            VoiceEngine::LocalModel => "100% local via Ollama, LM Studio, or any OpenAI-compatible endpoint (private, offline, ultra-low latency on Apple Silicon).",
            VoiceEngine::DirectApi => "Sub-second direct HTTPS to Gemini Flash or Claude Haiku (uses GEMINI_API_KEY / ANTHROPIC_API_KEY or saved key).",
            VoiceEngine::FastCli => "Warm local Haiku / Flash CLI process (~1s). Uses your existing CLI sign-in with no extra API key.",
            VoiceEngine::Marra => "Deeper Sonnet/Marra conversational turn (~2–4s) with full live session, PR, and blueprint awareness.",
        }
    }
}

fn default_local_endpoint() -> String {
    "http://localhost:11434".into()
}

fn default_local_model() -> String {
    "llama3.2".into()
}

fn default_tts_rate() -> f32 {
    1.05
}

fn default_silence_ms() -> u64 {
    1300
}

/// User preferences for voice dictation & continuous Voice Mode, saved at
/// `~/.gannin/dictation.json`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DictatePrefs {
    /// Send the dictated prompt to the LLM automatically once dictation stops.
    #[serde(default)]
    pub auto_send: bool,
    /// Hold-to-talk mode: hold the keybinding (or mic button) while speaking
    /// and release to finish; when false, press once to start and again to stop.
    #[serde(default)]
    pub hold_to_talk: bool,
    /// Keyboard shortcut that triggers in-session dictation (e.g. `"cmd-shift-d"`, `"alt-space"`).
    #[serde(default = "default_shortcut")]
    pub shortcut: String,
    /// Keyboard shortcut that opens the global Voice Command Bar (e.g. `"alt-cmd-space"`).
    #[serde(default = "default_command_shortcut")]
    pub command_shortcut: String,
    /// Automatically run side-effecting voice commands (Work on This, Review, Ask)
    /// without waiting for Enter confirmation.
    #[serde(default)]
    pub command_auto_run: bool,
    /// Speed / backend choice for continuous Voice Mode ("Talk to Gannin").
    #[serde(default)]
    pub voice_engine: VoiceEngine,
    /// Voice Output (TTS) provider: macOS Built-in, Local Kokoro, OpenAI TTS, or ElevenLabs.
    #[serde(default)]
    pub tts_provider: crate::tts::TtsProvider,
    /// Preferred macOS `AVSpeechSynthesisVoice` identifier (`None` = system default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tts_voice: Option<String>,
    /// Selected Kokoro-82M voice ID (e.g. `"bm_george"`, `"bf_emma"`, `"af_heart"`).
    #[serde(default = "crate::tts::default_kokoro_voice")]
    pub kokoro_voice: String,
    /// Optional custom OpenAI-compatible `/v1/audio/speech` server URL for Local Kokoro.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kokoro_endpoint: Option<String>,
    /// Selected OpenAI TTS voice (e.g. `"ash"`, `"coral"`, `"sage"`).
    #[serde(default = "crate::tts::default_openai_voice")]
    pub openai_voice: String,
    /// Selected ElevenLabs voice ID.
    #[serde(default = "crate::tts::default_elevenlabs_voice")]
    pub elevenlabs_voice: String,
    /// Speech rate multiplier (`1.0` = Normal, `1.12` = Brisk, `1.25` = Fast).
    #[serde(default = "default_tts_rate")]
    pub tts_rate: f32,
    /// Silence duration (ms) after speaking before Voice Mode submits a turn.
    #[serde(default = "default_silence_ms")]
    pub silence_ms: u64,
    /// Base URL for a local OpenAI-compatible / Ollama server (e.g. `http://localhost:11434`).
    #[serde(default = "default_local_endpoint")]
    pub local_endpoint: String,
    /// Model name on the local server (e.g. `llama3.2`, `qwen2.5:7b`, `gemma3:4b`).
    #[serde(default = "default_local_model")]
    pub local_model: String,
}

impl Default for DictatePrefs {
    fn default() -> Self {
        Self {
            auto_send: false,
            hold_to_talk: false,
            shortcut: default_shortcut(),
            command_shortcut: default_command_shortcut(),
            command_auto_run: false,
            voice_engine: VoiceEngine::FastCli,
            tts_provider: crate::tts::TtsProvider::MacOs,
            tts_voice: None,
            kokoro_voice: crate::tts::default_kokoro_voice(),
            kokoro_endpoint: None,
            openai_voice: crate::tts::default_openai_voice(),
            elevenlabs_voice: crate::tts::default_elevenlabs_voice(),
            tts_rate: default_tts_rate(),
            silence_ms: default_silence_ms(),
            local_endpoint: default_local_endpoint(),
            local_model: default_local_model(),
        }
    }
}

fn prefs_path() -> PathBuf {
    crate::paths::app_dir().join("dictation.json")
}

static PREFS: OnceLock<Mutex<DictatePrefs>> = OnceLock::new();

fn prefs_store() -> &'static Mutex<DictatePrefs> {
    PREFS.get_or_init(|| {
        let loaded = std::fs::read_to_string(prefs_path())
            .ok()
            .and_then(|s| serde_json::from_str::<DictatePrefs>(&s).ok())
            .map(|mut p| {
                if Shortcut::parse(&p.shortcut).is_none() {
                    p.shortcut = default_shortcut();
                }
                if Shortcut::parse(&p.command_shortcut).is_none() {
                    p.command_shortcut = default_command_shortcut();
                }
                p
            })
            .unwrap_or_default();
        Mutex::new(loaded)
    })
}

/// Current in-memory dictation preferences (fast to read on key events).
pub fn prefs() -> DictatePrefs {
    prefs_store().lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Updates and persists dictation preferences.
pub fn save_prefs(next: &DictatePrefs) {
    if let Ok(mut guard) = prefs_store().lock() {
        *guard = next.clone();
    }
    let path = prefs_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_string_pretty(next) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }
}

pub fn set_recording_shortcut(recording: bool) {
    RECORDING_SHORTCUT.store(recording, Ordering::SeqCst);
}

pub fn is_recording_shortcut() -> bool {
    RECORDING_SHORTCUT.load(Ordering::SeqCst)
}

/// Parsed keyboard shortcut for matching key-down, key-up, and modifier-release events.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub platform: bool,
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: String,
}

fn is_function_key(key: &str) -> bool {
    key.strip_prefix('f')
        .and_then(|rest| rest.parse::<u8>().ok())
        .is_some_and(|n| (1..=20).contains(&n))
}

fn normalize_key(key: &str) -> String {
    match key.trim().to_ascii_lowercase().as_str() {
        " " | "spacebar" | "space" => "space".into(),
        "return" | "enter" => "enter".into(),
        "esc" | "escape" => "escape".into(),
        "period" => ".".into(),
        "comma" => ",".into(),
        "slash" => "/".into(),
        "backslash" => "\\".into(),
        other => other.to_string(),
    }
}

impl Shortcut {
    /// Parses strings like `"cmd-shift-d"`, `"alt-space"`, `"ctrl-space"`, `"f5"`.
    pub fn parse(spec: &str) -> Option<Self> {
        let mut platform = false;
        let mut control = false;
        let mut alt = false;
        let mut shift = false;
        let mut key: Option<String> = None;
        for raw in spec.split('-').map(str::trim).filter(|s| !s.is_empty()) {
            match raw.to_ascii_lowercase().as_str() {
                "cmd" | "command" | "meta" | "super" | "platform" => platform = true,
                "ctrl" | "control" => control = true,
                "alt" | "opt" | "option" => alt = true,
                "shift" => shift = true,
                other => {
                    if key.is_some() {
                        return None;
                    }
                    key = Some(normalize_key(other));
                }
            }
        }
        let key = key?;
        if key.is_empty() {
            return None;
        }
        Some(Self { platform, control, alt, shift, key })
    }

    /// Converts a live GPUI `Keystroke` recorded in Settings into a valid shortcut.
    /// Requires at least one primary modifier (`cmd`, `ctrl`, or `alt`) unless the
    /// key is a function key (`F1`..`F20`), so ordinary typing keys aren't bound.
    pub fn from_keystroke(ks: &Keystroke) -> Option<Self> {
        let key = normalize_key(&ks.key);
        if key.is_empty() || matches!(key.as_str(), "escape" | "shift" | "control" | "alt" | "platform" | "cmd" | "meta" | "capslock") {
            return None;
        }
        let has_primary_mod = ks.modifiers.platform || ks.modifiers.control || ks.modifiers.alt;
        if !has_primary_mod && !is_function_key(&key) {
            return None;
        }
        Some(Self {
            platform: ks.modifiers.platform,
            control: ks.modifiers.control,
            alt: ks.modifiers.alt,
            shift: ks.modifiers.shift,
            key,
        })
    }

    /// Canonical string stored in `dictation.json` (e.g. `"cmd-shift-d"`).
    pub fn canonical(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.control {
            parts.push("ctrl");
        }
        if self.alt {
            parts.push("alt");
        }
        if self.shift {
            parts.push("shift");
        }
        if self.platform {
            parts.push("cmd");
        }
        parts.push(&self.key);
        parts.join("-")
    }

    /// Human-friendly display label (`⌘⇧D`, `⌥Space`, `Ctrl+Shift+D`, etc.).
    pub fn display(&self) -> String {
        let key_label = match self.key.as_str() {
            "space" => "Space".to_string(),
            "enter" => "Return".to_string(),
            "tab" => "Tab".to_string(),
            "backspace" => "⌫".to_string(),
            other if is_function_key(other) => other.to_ascii_uppercase(),
            other if other.len() == 1 => other.to_ascii_uppercase(),
            other => other.to_string(),
        };
        if cfg!(target_os = "macos") {
            let mut out = String::new();
            if self.control {
                out.push('⌃');
            }
            if self.alt {
                out.push('⌥');
            }
            if self.shift {
                out.push('⇧');
            }
            if self.platform {
                out.push('⌘');
            }
            out.push_str(&key_label);
            out
        } else {
            let mut parts: Vec<String> = Vec::new();
            if self.control {
                parts.push("Ctrl".into());
            }
            if self.alt {
                parts.push("Alt".into());
            }
            if self.shift {
                parts.push("Shift".into());
            }
            if self.platform {
                parts.push("Super".into());
            }
            parts.push(key_label);
            parts.join("+")
        }
    }

    pub fn matches_down(&self, event: &KeyDownEvent) -> bool {
        let m = &event.keystroke.modifiers;
        m.platform == self.platform
            && m.control == self.control
            && m.alt == self.alt
            && m.shift == self.shift
            && normalize_key(&event.keystroke.key) == self.key
    }

    pub fn matches_release_key(&self, event: &KeyUpEvent) -> bool {
        normalize_key(&event.keystroke.key) == self.key
    }

    /// True if any modifier required by this shortcut is no longer held.
    pub fn modifiers_released(&self, mods: &Modifiers) -> bool {
        (self.platform && !mods.platform)
            || (self.control && !mods.control)
            || (self.alt && !mods.alt)
            || (self.shift && !mods.shift)
    }
}

/// Active configured Voice Command Bar shortcut.
pub fn current_command_shortcut() -> Shortcut {
    let p = prefs();
    Shortcut::parse(&p.command_shortcut).unwrap_or_else(|| Shortcut::parse(&default_command_shortcut()).unwrap())
}

pub fn is_command_key_down(event: &KeyDownEvent) -> bool {
    if is_recording_shortcut() {
        return false;
    }
    current_command_shortcut().matches_down(event)
}

pub fn is_command_key_up(event: &KeyUpEvent) -> bool {
    if is_recording_shortcut() {
        return false;
    }
    current_command_shortcut().matches_release_key(event)
}

pub fn is_command_modifier_released(mods: &Modifiers) -> bool {
    if is_recording_shortcut() {
        return false;
    }
    current_command_shortcut().modifiers_released(mods)
}

/// Active configured shortcut (falls back to default if somehow malformed).
pub fn current_shortcut() -> Shortcut {
    let p = prefs();
    Shortcut::parse(&p.shortcut).unwrap_or_else(|| Shortcut::parse(&default_shortcut()).unwrap())
}

/// True when `event` matches the user's configured dictation keybinding (and we
/// aren't currently recording a new keybinding in Settings).
pub fn is_trigger_key_down(event: &KeyDownEvent) -> bool {
    if is_recording_shortcut() {
        return false;
    }
    current_shortcut().matches_down(event)
}

/// True when `event` releases the primary key of the configured shortcut.
pub fn is_trigger_key_up(event: &KeyUpEvent) -> bool {
    if is_recording_shortcut() {
        return false;
    }
    current_shortcut().matches_release_key(event)
}

/// True when a modifier required by the configured shortcut was released.
pub fn is_trigger_modifier_released(mods: &Modifiers) -> bool {
    if is_recording_shortcut() {
        return false;
    }
    current_shortcut().modifiers_released(mods)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Idle,
    Starting,
    Listening,
    Stopping,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub active: bool,
    pub status: Status,
    pub transcript: String,
    pub level: f32,
    pub error: Option<String>,
    /// Elapsed milliseconds since the transcript last changed (None until speech arrives).
    pub silent_ms: Option<u64>,
}

struct SharedState {
    owner: Option<u64>,
    generation: u64,
    status: Status,
    transcript: String,
    last_speech_at: Option<Instant>,
    level: f32,
    error: Option<String>,
}

impl Default for SharedState {
    fn default() -> Self {
        Self {
            owner: None,
            generation: 0,
            status: Status::Idle,
            transcript: String::new(),
            last_speech_at: None,
            level: 0.0,
            error: None,
        }
    }
}

static STATE: OnceLock<Mutex<SharedState>> = OnceLock::new();

fn state() -> &'static Mutex<SharedState> {
    STATE.get_or_init(|| {
        platform::init();
        Mutex::new(SharedState::default())
    })
}

/// Allocates a unique owner ID for a composer or session surface.
pub fn new_owner() -> u64 {
    NEXT_OWNER.fetch_add(1, Ordering::Relaxed)
}

/// Starts dictation for `owner`, stopping any previous active dictation.
pub fn start(owner: u64) -> u64 {
    let gen = NEXT_GEN.fetch_add(1, Ordering::Relaxed);
    let prev_gen = {
        let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
        let prev = (s.status != Status::Idle).then_some(s.generation);
        s.owner = Some(owner);
        s.generation = gen;
        s.status = Status::Starting;
        s.transcript.clear();
        s.last_speech_at = None;
        s.level = 0.0;
        s.error = None;
        prev
    };
    if let Some(prev) = prev_gen {
        platform::cancel(prev);
    }
    platform::start(gen);
    gen
}

/// Finishes dictation gracefully so the recognizer can flush its final text.
pub fn stop(owner: u64) {
    let gen = {
        let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
        if s.owner != Some(owner) || matches!(s.status, Status::Idle | Status::Stopping) {
            return;
        }
        s.status = Status::Stopping;
        s.level = 0.0;
        s.generation
    };
    platform::stop(gen);
}

/// Cancels dictation immediately without waiting for a final flush.
pub fn cancel(owner: u64) {
    let gen = {
        let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
        if s.owner != Some(owner) {
            return;
        }
        let gen = s.generation;
        s.owner = None;
        s.status = Status::Idle;
        s.level = 0.0;
        gen
    };
    platform::cancel(gen);
}

/// Current dictation state as seen by `owner`.
pub fn snapshot(owner: u64) -> Snapshot {
    let s = state().lock().unwrap_or_else(|e| e.into_inner());
    if s.owner == Some(owner) {
        Snapshot {
            active: s.status != Status::Idle,
            status: s.status,
            transcript: s.transcript.clone(),
            level: s.level,
            error: s.error.clone(),
            silent_ms: s.last_speech_at.map(|t| t.elapsed().as_millis() as u64),
        }
    } else {
        Snapshot { active: false, status: Status::Idle, transcript: String::new(), level: 0.0, error: None, silent_ms: None }
    }
}

// MARK: - Text-to-Speech (TTS)

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TtsVoice {
    pub id: String,
    pub name: String,
    pub language: String,
    /// 3 = Premium, 2 = Enhanced, 1 = Default
    pub quality: u8,
}

static TTS_SPEAKING: AtomicBool = AtomicBool::new(false);

/// True while Gannin is currently speaking via native or neural TTS.
pub fn is_speaking() -> bool {
    TTS_SPEAKING.load(Ordering::SeqCst) || crate::tts::is_speaking()
}

/// Internal fallback used by `tts.rs` when a neural TTS provider fails.
pub(crate) fn speak_macos_direct(text: &str, voice_id: Option<&str>, rate: f32) {
    let cleaned = text.trim();
    if cleaned.is_empty() {
        return;
    }
    let _ = state();
    TTS_SPEAKING.store(true, Ordering::SeqCst);
    platform::tts_speak(cleaned, voice_id, rate);
}

/// Speaks `text` aloud using the user's configured TTS provider, voice & rate.
/// Queues after any currently playing sentence so multi-sentence replies flow smoothly.
pub fn speak(text: &str) {
    let cleaned = text.trim();
    if cleaned.is_empty() {
        return;
    }
    let _ = state(); // ensures callbacks are initialized
    let p = prefs();
    match p.tts_provider {
        crate::tts::TtsProvider::MacOs => {
            TTS_SPEAKING.store(true, Ordering::SeqCst);
            platform::tts_speak(cleaned, p.tts_voice.as_deref(), p.tts_rate);
        }
        crate::tts::TtsProvider::LocalKokoro => {
            crate::tts::speak(
                p.tts_provider,
                cleaned,
                p.kokoro_voice.clone(),
                p.tts_rate,
                p.kokoro_endpoint.clone(),
                p.tts_voice.clone(),
            );
        }
        crate::tts::TtsProvider::OpenAi => {
            crate::tts::speak(
                p.tts_provider,
                cleaned,
                p.openai_voice.clone(),
                p.tts_rate,
                None,
                p.tts_voice.clone(),
            );
        }
        crate::tts::TtsProvider::ElevenLabs => {
            crate::tts::speak(
                p.tts_provider,
                cleaned,
                p.elevenlabs_voice.clone(),
                p.tts_rate,
                None,
                p.tts_voice.clone(),
            );
        }
    }
}

/// Speaks a sample using the current TTS provider & voice settings (for Settings preview).
pub fn preview_voice(voice_id: Option<&str>, rate: f32) {
    let _ = state();
    stop_speaking();
    let p = prefs();
    let sample = "Gannin voice mode is ready.";
    match p.tts_provider {
        crate::tts::TtsProvider::MacOs => {
            TTS_SPEAKING.store(true, Ordering::SeqCst);
            platform::tts_speak(sample, voice_id, rate);
        }
        crate::tts::TtsProvider::LocalKokoro => {
            let v = voice_id.map(str::to_string).unwrap_or_else(|| p.kokoro_voice.clone());
            crate::tts::speak(p.tts_provider, sample, v, rate, p.kokoro_endpoint.clone(), p.tts_voice.clone());
        }
        crate::tts::TtsProvider::OpenAi => {
            let v = voice_id.map(str::to_string).unwrap_or_else(|| p.openai_voice.clone());
            crate::tts::speak(p.tts_provider, sample, v, rate, None, p.tts_voice.clone());
        }
        crate::tts::TtsProvider::ElevenLabs => {
            let v = voice_id.map(str::to_string).unwrap_or_else(|| p.elevenlabs_voice.clone());
            crate::tts::speak(p.tts_provider, sample, v, rate, None, p.tts_voice.clone());
        }
    }
}

/// Immediately interrupts any ongoing speech (for barge-in or ending Voice Mode).
pub fn stop_speaking() {
    let _ = state();
    crate::tts::stop();
    TTS_SPEAKING.store(false, Ordering::SeqCst);
    platform::tts_stop();
}

/// Lists installed native voices, preferring English Premium/Enhanced voices first.
pub fn available_voices() -> Vec<TtsVoice> {
    let mut voices = platform::tts_list_voices();
    // Keep English voices (plus any currently selected voice) sorted best-quality first.
    voices.retain(|v| v.language.to_ascii_lowercase().starts_with("en"));
    voices.sort_by(|a, b| b.quality.cmp(&a.quality).then_with(|| a.name.cmp(&b.name)));
    // Deduplicate same name+language keeping highest quality.
    let mut out: Vec<TtsVoice> = Vec::new();
    for v in voices {
        if !out.iter().any(|e| e.name == v.name && e.language == v.language) {
            out.push(v);
        }
    }
    out.truncate(14);
    out
}

/// Combines text that was already in a composer before dictation began with the
/// live transcribed speech, inserting a single space when needed.
pub fn merge_text(prefix: &str, spoken: &str) -> String {
    let spoken = spoken.trim();
    if spoken.is_empty() {
        return prefix.to_string();
    }
    if prefix.trim().is_empty() {
        return spoken.to_string();
    }
    if prefix.ends_with(char::is_whitespace) {
        format!("{prefix}{spoken}")
    } else {
        format!("{prefix} {spoken}")
    }
}

/// Per-composer controller that streams live dictation into an `editor::Editor`,
/// with support for hold-to-talk and auto-send on stop.
pub struct Dictation {
    owner: u64,
    prefix: String,
    last_written: String,
    status: Status,
    level: f32,
    error: Option<String>,
    /// True while started by a hold-to-talk key or button press.
    holding: bool,
    /// True when explicitly cancelled (Esc / Close / manual Send) so auto-send won't fire.
    cancelled: bool,
    /// True to always invoke `on_auto_send` on clean stop (used by Voice Command Bar).
    always_finish: bool,
    _poll: Option<Task<()>>,
}

impl Default for Dictation {
    fn default() -> Self {
        Self::new()
    }
}

impl Dictation {
    pub fn new() -> Self {
        Self {
            owner: new_owner(),
            prefix: String::new(),
            last_written: String::new(),
            status: Status::Idle,
            level: 0.0,
            error: None,
            holding: false,
            cancelled: false,
            always_finish: false,
            _poll: None,
        }
    }

    pub fn is_active(&self) -> bool {
        self.status != Status::Idle
    }

    pub fn is_holding(&self) -> bool {
        self.holding && self.is_active()
    }

    pub fn status(&self) -> Status {
        self.status
    }

    pub fn level(&self) -> f32 {
        self.level
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn clear_error(&mut self) {
        self.error = None;
    }

    /// Starts or stops dictation targeting `editor` (toggle mode), or starts a
    /// hold-to-talk press when `hold` is true. When dictation finishes cleanly
    /// and `prefs().auto_send` is enabled, invokes `on_auto_send`.
    pub fn trigger<V: 'static>(
        &mut self,
        editor: Entity<editor::Editor>,
        hold: bool,
        window: &mut Window,
        cx: &mut Context<V>,
        get: fn(&mut V) -> &mut Dictation,
        on_auto_send: fn(&mut V, &mut Window, &mut Context<V>),
    ) {
        if hold {
            if !self.is_active() {
                self.start_with(editor, true, window, cx, get, on_auto_send);
            }
            return;
        }
        if self.is_active() {
            self.stop();
            cx.notify();
            return;
        }
        self.start_with(editor, false, window, cx, get, on_auto_send);
    }

    /// Releases a hold-to-talk key or button, stopping recording gracefully so
    /// the final words flush (and auto-sending if enabled).
    pub fn release_hold(&mut self) -> bool {
        if self.holding && self.is_active() {
            self.holding = false;
            self.stop();
            true
        } else {
            self.holding = false;
            false
        }
    }

    /// Starts dictating into `editor`, preserving any text already typed.
    pub fn start_with<V: 'static>(
        &mut self,
        editor: Entity<editor::Editor>,
        holding: bool,
        window: &mut Window,
        cx: &mut Context<V>,
        get: fn(&mut V) -> &mut Dictation,
        on_auto_send: fn(&mut V, &mut Window, &mut Context<V>),
    ) {
        self.start_inner(editor, holding, false, window, cx, get, on_auto_send);
    }

    /// Starts dictating into `editor` and always invokes `on_finish` when speech
    /// completes cleanly (used by the Voice Command Bar).
    pub fn start_command<V: 'static>(
        &mut self,
        editor: Entity<editor::Editor>,
        holding: bool,
        window: &mut Window,
        cx: &mut Context<V>,
        get: fn(&mut V) -> &mut Dictation,
        on_finish: fn(&mut V, &mut Window, &mut Context<V>),
    ) {
        self.start_inner(editor, holding, true, window, cx, get, on_finish);
    }

    #[allow(clippy::too_many_arguments)]
    fn start_inner<V: 'static>(
        &mut self,
        editor: Entity<editor::Editor>,
        holding: bool,
        always_finish: bool,
        window: &mut Window,
        cx: &mut Context<V>,
        get: fn(&mut V) -> &mut Dictation,
        on_auto_send: fn(&mut V, &mut Window, &mut Context<V>),
    ) {
        let existing = editor.read(cx).text(cx);
        self.prefix = existing.clone();
        self.last_written = existing;
        self.error = None;
        self.status = Status::Starting;
        self.level = 0.0;
        self.holding = holding;
        self.cancelled = false;
        self.always_finish = always_finish;
        let owner = self.owner;
        start(owner);
        window.focus(&editor.focus_handle(cx), cx);
        let handle = window.window_handle();
        self._poll = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(75)).await;
            let snap = snapshot(owner);
            let done = cx
                .update_window(handle, |_, window, cx| {
                    this.update(cx, |view, cx| {
                        let d = get(view);
                        d.status = snap.status;
                        d.level = snap.level;
                        if let Some(err) = snap.error.clone() {
                            d.error = Some(err);
                        }
                        if !snap.transcript.is_empty() {
                            let merged = merge_text(&d.prefix, &snap.transcript);
                            if merged != d.last_written {
                                d.last_written = merged.clone();
                                editor.update(cx, |ed, cx| ed.set_text(merged, window, cx));
                            }
                        }
                        if !snap.active {
                            let should_send = !d.cancelled
                                && snap.error.is_none()
                                && !snap.transcript.trim().is_empty()
                                && (d.always_finish || prefs().auto_send);
                            d.holding = false;
                            d._poll = None;
                            cx.notify();
                            if should_send {
                                on_auto_send(view, window, cx);
                            }
                            return true;
                        }
                        cx.notify();
                        false
                    })
                    .unwrap_or(true)
                })
                .unwrap_or(true);
            if done {
                break;
            }
        }));
        cx.notify();
    }

    /// Stops recording gracefully (allowing the final transcript to flush).
    pub fn stop(&mut self) {
        if self.is_active() {
            self.status = Status::Stopping;
            self.level = 0.0;
            stop(self.owner);
        }
    }

    /// Cancels recording immediately without triggering auto-send.
    pub fn cancel(&mut self) {
        self.cancelled = true;
        self.holding = false;
        if self.is_active() {
            cancel(self.owner);
            self.status = Status::Idle;
            self.level = 0.0;
            self._poll = None;
        }
    }
}

impl Drop for Dictation {
    fn drop(&mut self) {
        if self.is_active() {
            cancel(self.owner);
        }
    }
}

/// Compact microphone button for composer bars and session headers.
pub fn mic_button(
    id: impl Into<SharedString>,
    active: bool,
    status: Status,
    level: f32,
    enabled: bool,
    compact_round: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let p = prefs();
    let key_label = current_shortcut().display();
    let tip = if active {
        if p.hold_to_talk {
            format!("Release to stop ({key_label})")
        } else {
            format!("Stop dictation ({key_label})")
        }
    } else if p.hold_to_talk {
        if p.auto_send {
            format!("Hold to dictate & auto-send ({key_label})")
        } else {
            format!("Hold to dictate ({key_label})")
        }
    } else if p.auto_send {
        format!("Dictate & auto-send on stop ({key_label})")
    } else {
        format!("Dictate prompt ({key_label})")
    };
    let label = match status {
        Status::Starting => "Starting…",
        Status::Listening => "Listening",
        Status::Stopping => "Finishing…",
        Status::Idle => "",
    };
    let dot_size = px(6. + level.clamp(0.0, 1.0) * 4.);
    let base = div()
        .id(gpui::ElementId::Name(id.into()))
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap_1p5()
        .border_1()
        .when(compact_round && !active, |d| d.size(px(28.)).rounded_full())
        .when(compact_round && active, |d| d.h(px(28.)).px_2p5().rounded_full())
        .when(!compact_round, |d| d.h(px(26.)).min_w(px(26.)).px_2().rounded_md())
        .map(|d| {
            if active {
                d.bg(theme.critical().opacity(0.15))
                    .border_color(theme.critical())
                    .text_color(theme.critical())
            } else {
                d.border_color(theme.border).text_color(theme.secondary)
            }
        })
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(theme.row_selected).text_color(theme.fg)))
        .when(!enabled, |d| d.opacity(0.4))
        .tooltip(move |_, cx| cx.new(|_| crate::issues::Tooltip(tip.clone())).into());

    if active {
        base.child(div().size(dot_size).rounded_full().bg(theme.critical()))
            .child(div().text_xs().child(label))
    } else {
        base.child(
            gpui::svg()
                .path(crate::icons::MIC)
                .size(px(14.))
                .flex_none()
                .text_color(theme.secondary),
        )
    }
}

/// Reusable speaker toggle button for reading assistant replies aloud in a
/// session or Marra chat. Matches `mic_button`'s exact height and alignment.
pub fn speak_toggle_button(
    id: impl Into<SharedString>,
    enabled: bool,
    speaking: bool,
    compact: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let tip = if speaking {
        "Speaking reply aloud — click to stop and mute".to_string()
    } else if enabled {
        "Voice replies on — agent replies will be read aloud (click to turn off)".to_string()
    } else {
        "Read replies aloud — turn on for spoken dialogue in this chat".to_string()
    };

    let base = div()
        .id(gpui::ElementId::Name(id.into()))
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap_1p5()
        .border_1()
        .cursor_pointer()
        .when(compact && !speaking, |d| d.size(px(28.)).rounded_full())
        .when(compact && speaking, |d| d.h(px(28.)).px_2().rounded_full())
        .when(!compact, |d| d.h(px(26.)).min_w(px(26.)).px_2().rounded_md())
        .when(enabled, |d| {
            d.border_color(theme.good())
                .bg(theme.good().opacity(0.14))
                .text_color(theme.good())
        })
        .when(!enabled, |d| {
            d.border_color(theme.border)
                .text_color(theme.secondary)
                .hover(|s| s.bg(theme.row_selected).text_color(theme.fg))
        })
        .tooltip(move |_, cx| cx.new(|_| crate::issues::Tooltip(tip.clone())).into());

    if speaking {
        base.child(div().size(px(7.)).rounded_full().bg(theme.good()))
            .child(div().text_xs().child("Speaking"))
    } else {
        base.child(
            gpui::svg()
                .path(crate::icons::SPEAKER)
                .size(px(14.))
                .flex_none()
                .text_color(if enabled { theme.good() } else { theme.secondary }),
        )
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{state, Status, TtsVoice, TTS_SPEAKING};
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::sync::atomic::Ordering;
    use std::time::Instant;

    extern "C" {
        fn gannin_dictate_set_callbacks(
            text_cb: extern "C" fn(u64, *const c_char, i32),
            level_cb: extern "C" fn(u64, f32),
            state_cb: extern "C" fn(u64, i32, *const c_char),
        );
        fn gannin_dictate_start(gen: u64);
        fn gannin_dictate_stop(gen: u64);
        fn gannin_dictate_cancel(gen: u64);
        fn gannin_tts_set_callback(cb: extern "C" fn(i32));
        fn gannin_tts_speak(text: *const c_char, voice_id: *const c_char, rate: f32);
        fn gannin_tts_stop();
        fn gannin_tts_list_voices(
            cb: extern "C" fn(*const c_char, *const c_char, *const c_char, i32, *mut c_void),
            ctx: *mut c_void,
        );
    }

    extern "C" fn on_text(gen: u64, text: *const c_char, is_final: i32) {
        if text.is_null() {
            return;
        }
        let spoken = unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned();
        if let Ok(mut s) = state().lock() {
            if s.generation == gen {
                if spoken != s.transcript && !spoken.trim().is_empty() {
                    s.last_speech_at = Some(Instant::now());
                }
                s.transcript = spoken;
                if is_final != 0 {
                    s.status = Status::Idle;
                    s.level = 0.0;
                }
            }
        }
    }

    extern "C" fn on_level(gen: u64, level: f32) {
        if let Ok(mut s) = state().lock() {
            if s.generation == gen && s.status == Status::Listening {
                s.level = level.clamp(0.0, 1.0);
            }
        }
    }

    extern "C" fn on_state(gen: u64, code: i32, error: *const c_char) {
        let err = if error.is_null() {
            None
        } else {
            let msg = unsafe { CStr::from_ptr(error) }.to_string_lossy().trim().to_string();
            (!msg.is_empty()).then_some(msg)
        };
        if let Ok(mut s) = state().lock() {
            if s.generation == gen {
                match code {
                    1 => {
                        s.status = Status::Listening;
                        s.error = None;
                    }
                    2 => {
                        s.status = Status::Idle;
                        s.level = 0.0;
                        s.error = err.or_else(|| Some("Voice dictation failed.".into()));
                    }
                    _ => {
                        s.status = Status::Idle;
                        s.level = 0.0;
                    }
                }
            }
        }
    }

    extern "C" fn on_tts_state(speaking: i32) {
        TTS_SPEAKING.store(speaking != 0, Ordering::SeqCst);
    }

    extern "C" fn on_voice_item(
        id: *const c_char,
        name: *const c_char,
        lang: *const c_char,
        quality: i32,
        ctx: *mut c_void,
    ) {
        if ctx.is_null() || id.is_null() || name.is_null() || lang.is_null() {
            return;
        }
        let list = unsafe { &mut *(ctx as *mut Vec<TtsVoice>) };
        list.push(TtsVoice {
            id: unsafe { CStr::from_ptr(id) }.to_string_lossy().into_owned(),
            name: unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned(),
            language: unsafe { CStr::from_ptr(lang) }.to_string_lossy().into_owned(),
            quality: quality.clamp(1, 3) as u8,
        });
    }

    pub fn init() {
        unsafe {
            gannin_dictate_set_callbacks(on_text, on_level, on_state);
            gannin_tts_set_callback(on_tts_state);
        }
    }

    pub fn start(gen: u64) {
        unsafe {
            gannin_dictate_start(gen);
        }
    }

    pub fn stop(gen: u64) {
        unsafe {
            gannin_dictate_stop(gen);
        }
    }

    pub fn cancel(gen: u64) {
        unsafe {
            gannin_dictate_cancel(gen);
        }
    }

    pub fn tts_speak(text: &str, voice_id: Option<&str>, rate: f32) {
        let Ok(c_text) = CString::new(text) else { return };
        let c_voice = voice_id.and_then(|v| CString::new(v).ok());
        unsafe {
            gannin_tts_speak(c_text.as_ptr(), c_voice.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()), rate);
        }
    }

    pub fn tts_stop() {
        unsafe {
            gannin_tts_stop();
        }
    }

    pub fn tts_list_voices() -> Vec<TtsVoice> {
        let mut out = Vec::new();
        unsafe {
            gannin_tts_list_voices(on_voice_item, &mut out as *mut Vec<TtsVoice> as *mut c_void);
        }
        out
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::{state, Status, TtsVoice, TTS_SPEAKING};
    use std::sync::atomic::Ordering;

    pub fn init() {}

    pub fn start(gen: u64) {
        if let Ok(mut s) = state().lock() {
            if s.generation == gen {
                s.status = Status::Idle;
                s.level = 0.0;
                s.error = Some("Voice dictation is currently available on macOS.".into());
            }
        }
    }

    pub fn stop(_gen: u64) {}
    pub fn cancel(_gen: u64) {}
    pub fn tts_speak(_text: &str, _voice_id: Option<&str>, _rate: f32) {
        TTS_SPEAKING.store(false, Ordering::SeqCst);
    }
    pub fn tts_stop() {
        TTS_SPEAKING.store(false, Ordering::SeqCst);
    }
    pub fn tts_list_voices() -> Vec<TtsVoice> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_prefix_and_dictated_speech_cleanly() {
        assert_eq!(merge_text("", "fix the bug"), "fix the bug");
        assert_eq!(merge_text("   ", "  fix the bug  "), "fix the bug");
        assert_eq!(merge_text("please", "fix the bug"), "please fix the bug");
        assert_eq!(merge_text("please ", "fix the bug"), "please fix the bug");
        assert_eq!(merge_text("line one\n", "line two"), "line one\nline two");
        assert_eq!(merge_text("existing text", "   "), "existing text");
    }

    #[test]
    fn shortcut_parses_formats_and_checks_modifiers() {
        let s = Shortcut::parse("cmd-shift-d").unwrap();
        assert!(s.platform && s.shift && !s.alt && !s.control);
        assert_eq!(s.key, "d");
        assert_eq!(s.canonical(), "shift-cmd-d");

        let alt_space = Shortcut::parse("option-space").unwrap();
        assert!(alt_space.alt && !alt_space.platform);
        assert_eq!(alt_space.key, "space");
        assert_eq!(alt_space.canonical(), "alt-space");
        assert!(alt_space.modifiers_released(&Modifiers::default()));
        assert!(!alt_space.modifiers_released(&Modifiers { alt: true, ..Default::default() }));

        let f5 = Shortcut::parse("F5").unwrap();
        assert_eq!(f5.key, "f5");
        assert!(!f5.modifiers_released(&Modifiers::default()));

        // Plain letters without modifiers are rejected by from_keystroke.
        let plain = Keystroke { key: "d".into(), ..Default::default() };
        assert!(Shortcut::from_keystroke(&plain).is_none());
        let with_alt = Keystroke { key: "space".into(), modifiers: Modifiers { alt: true, ..Default::default() }, ..Default::default() };
        assert_eq!(Shortcut::from_keystroke(&with_alt).unwrap().canonical(), "alt-space");
    }

    #[test]
    fn prefs_round_trip_with_defaults() {
        let p: DictatePrefs = serde_json::from_str("{}").unwrap();
        assert!(!p.auto_send);
        assert!(!p.hold_to_talk);
        assert_eq!(p.shortcut, default_shortcut());

        let custom = DictatePrefs {
            auto_send: true,
            hold_to_talk: true,
            shortcut: "alt-space".into(),
            command_shortcut: "cmd-k".into(),
            command_auto_run: true,
            voice_engine: VoiceEngine::LocalModel,
            tts_provider: crate::tts::TtsProvider::LocalKokoro,
            tts_voice: Some("com.apple.voice.enhanced.en-GB.Daniel".into()),
            kokoro_voice: "bf_emma".into(),
            kokoro_endpoint: Some("http://localhost:8880".into()),
            openai_voice: "coral".into(),
            elevenlabs_voice: "JBFqnCBsd6RMkjVDRZzb".into(),
            tts_rate: 1.15,
            silence_ms: 900,
            local_endpoint: "http://localhost:1234".into(),
            local_model: "qwen2.5:7b".into(),
        };
        let json = serde_json::to_string(&custom).unwrap();
        let read: DictatePrefs = serde_json::from_str(&json).unwrap();
        assert_eq!(read, custom);
    }
}
