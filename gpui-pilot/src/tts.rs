//! Multi-provider neural Text-to-Speech engine with instant barge-in.
//!
//! Supports four user-selectable voice output backends in Settings → Voice
//! Dictation:
//! - `TtsProvider::MacOs`: native `AVSpeechSynthesizer` (zero latency, offline).
//! - `TtsProvider::LocalKokoro`: on-demand local Kokoro-82M (`kokoro-onnx`)
//!   worker at `~/.gannin/kokoro` (auto-exits after 5 min idle so 0 MB RAM
//!   when unused) or any custom OpenAI-compatible `/v1/audio/speech` server.
//! - `TtsProvider::OpenAi`: OpenAI `gpt-4o-mini-tts` (`OPENAI_API_KEY` or saved key).
//! - `TtsProvider::ElevenLabs`: ElevenLabs `eleven_flash_v2_5` (`ELEVENLABS_API_KEY` or saved key).

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TtsProvider {
    /// Built-in macOS `AVSpeechSynthesizer` (offline, zero setup).
    #[default]
    MacOs,
    /// Local Kokoro-82M neural TTS (~88 MB, runs locally on Apple Silicon, 0 MB idle).
    LocalKokoro,
    /// OpenAI neural TTS (`gpt-4o-mini-tts`, uses `OPENAI_API_KEY` or saved key).
    OpenAi,
    /// ElevenLabs low-latency neural TTS (`eleven_flash_v2_5`, uses `ELEVENLABS_API_KEY` or saved key).
    ElevenLabs,
}

impl TtsProvider {
    pub const ALL: [TtsProvider; 4] = [
        TtsProvider::MacOs,
        TtsProvider::LocalKokoro,
        TtsProvider::OpenAi,
        TtsProvider::ElevenLabs,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TtsProvider::MacOs => "macOS Built-in",
            TtsProvider::LocalKokoro => "Local Kokoro",
            TtsProvider::OpenAi => "OpenAI TTS",
            TtsProvider::ElevenLabs => "ElevenLabs",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            TtsProvider::MacOs => "Native macOS AVSpeechSynthesizer (instant, offline). Download Enhanced/Premium voices in System Settings → Accessibility → Read & Speak.",
            TtsProvider::LocalKokoro => "Local Kokoro-82M neural TTS (~88 MB on Apple Silicon, free & private). Auto-exits after 5 min idle so it uses 0 MB RAM when unused.",
            TtsProvider::OpenAi => "Natural conversational voices via OpenAI gpt-4o-mini-tts (~300 ms, uses OPENAI_API_KEY or saved key).",
            TtsProvider::ElevenLabs => "Studio-quality low-latency voices via ElevenLabs Flash v2.5 (~150 ms, uses ELEVENLABS_API_KEY or saved key).",
        }
    }
}

pub const KOKORO_VOICES: &[(&str, &str)] = &[
    ("bm_george", "George (UK)"),
    ("bm_daniel", "Daniel (UK)"),
    ("bf_emma", "Emma (UK)"),
    ("bf_alice", "Alice (UK)"),
    ("af_heart", "Heart (US)"),
    ("am_michael", "Michael (US)"),
    ("af_bella", "Bella (US)"),
    ("am_fenrir", "Fenrir (US)"),
];

pub const OPENAI_VOICES: &[(&str, &str)] = &[
    ("ash", "Ash"),
    ("coral", "Coral"),
    ("sage", "Sage"),
    ("nova", "Nova"),
    ("alloy", "Alloy"),
    ("onyx", "Onyx"),
];

pub const ELEVENLABS_VOICES: &[(&str, &str)] = &[
    ("JBFqnCBsd6RMkjVDRZzb", "George (UK)"),
    ("Xb7hH8MSUJpSbSDYk0k2", "Alice (UK)"),
    ("onwK4e9ZLuTAKqWW03F9", "Daniel (UK)"),
    ("21m00Tcm4TlvDq8ikWAM", "Rachel (US)"),
    ("pNInz6obpgDQGcFmaJgB", "Adam (US)"),
    ("EXAVITQu4vr4xnSDxMaL", "Sarah (US)"),
];

pub fn default_kokoro_voice() -> String {
    "bm_george".into()
}

pub fn default_openai_voice() -> String {
    "ash".into()
}

pub fn default_elevenlabs_voice() -> String {
    "JBFqnCBsd6RMkjVDRZzb".into()
}

/// Directory storing the local Kokoro-82M model, voices, and `uv` virtualenv.
pub fn kokoro_dir() -> PathBuf {
    crate::paths::app_dir().join("kokoro")
}

/// True when the local Kokoro-82M model files and Python venv are ready.
pub fn kokoro_installed() -> bool {
    let dir = kokoro_dir();
    dir.join(".venv/bin/python").exists()
        && dir.join("kokoro-v1.0.int8.onnx").exists()
        && dir.join("voices-v1.0.bin").exists()
}

const KOKORO_WORKER_PY: &str = r#"import json, os, select, sys
import soundfile as sf
from kokoro_onnx import Kokoro

DIR = os.path.dirname(os.path.abspath(__file__))
MODEL = os.path.join(DIR, "kokoro-v1.0.int8.onnx")
VOICES = os.path.join(DIR, "voices-v1.0.bin")
IDLE_SECS = 300

kokoro = Kokoro(MODEL, VOICES)
sys.stdout.write(json.dumps({"ready": True}) + "\n")
sys.stdout.flush()

while True:
    ready, _, _ = select.select([sys.stdin], [], [], IDLE_SECS)
    if not ready:
        break
    line = sys.stdin.readline()
    if not line:
        break
    line = line.strip()
    if not line:
        continue
    try:
        req = json.loads(line)
        text = str(req.get("text", "")).strip()
        voice = str(req.get("voice", "bm_george") or "bm_george")
        speed = float(req.get("speed", 1.05) or 1.05)
        out = str(req["out"])
        lang = "en-gb" if voice.startswith("b") else "en-us"
        samples, sr = kokoro.create(text, voice=voice, speed=speed, lang=lang)
        sf.write(out, samples, sr)
        sys.stdout.write(json.dumps({"ok": True}) + "\n")
    except Exception as e:
        sys.stdout.write(json.dumps({"ok": False, "error": str(e)}) + "\n")
    sys.stdout.flush()
"#;

/// Downloads the quantized Kokoro-82M model (~88 MB) and sets up a dedicated
/// Python 3.12 virtualenv via `uv` inside `~/.gannin/kokoro`. Run off the main thread.
pub fn install_kokoro() -> Result<(), String> {
    let dir = kokoro_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    let script = format!(
        "set -e\n\
         DIR='{}'\n\
         command -v uv >/dev/null 2>&1 || {{ echo 'Install uv first (brew install uv).' >&2; exit 127; }}\n\
         [ -f \"$DIR/kokoro-v1.0.int8.onnx\" ] || curl -sSL -o \"$DIR/kokoro-v1.0.int8.onnx\" 'https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/kokoro-v1.0.int8.onnx'\n\
         [ -f \"$DIR/voices-v1.0.bin\" ] || curl -sSL -o \"$DIR/voices-v1.0.bin\" 'https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/voices-v1.0.bin'\n\
         [ -x \"$DIR/.venv/bin/python\" ] || uv venv --python 3.12 \"$DIR/.venv\"\n\
         uv pip install --python \"$DIR/.venv/bin/python\" kokoro-onnx soundfile\n",
        dir.display().to_string().replace('\'', "'\\''")
    );
    let out = Command::new(crate::paths::shell())
        .args(["-l", "-c", &script])
        .output()
        .map_err(|e| format!("Couldn't start Kokoro installer: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("Kokoro install failed").to_string());
    }
    ensure_worker_script()?;
    Ok(())
}

fn ensure_worker_script() -> Result<PathBuf, String> {
    let path = kokoro_dir().join("worker.py");
    let needs_write = std::fs::read_to_string(&path).map(|s| s != KOKORO_WORKER_PY).unwrap_or(true);
    if needs_write {
        std::fs::write(&path, KOKORO_WORKER_PY).map_err(|e| format!("Couldn't write Kokoro worker: {e}"))?;
    }
    Ok(path)
}

struct WarmKokoro {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Drop for WarmKokoro {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl WarmKokoro {
    fn spawn() -> Result<Self, String> {
        if !kokoro_installed() {
            return Err("Local Kokoro isn't installed yet (click Install Kokoro in Settings).".into());
        }
        let worker = ensure_worker_script()?;
        let python = kokoro_dir().join(".venv/bin/python");
        let mut child = Command::new(&python)
            .arg(&worker)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Couldn't start Kokoro worker: {e}"))?;
        let stdin = child.stdin.take().ok_or("No stdin on Kokoro worker")?;
        let mut stdout = BufReader::new(child.stdout.take().ok_or("No stdout on Kokoro worker")?);
        let mut ready_line = String::new();
        let n = stdout.read_line(&mut ready_line).map_err(|e| format!("Kokoro startup failed: {e}"))?;
        if n == 0 {
            return Err("Kokoro worker exited during startup".into());
        }
        Ok(Self { child, stdin, stdout })
    }

    fn synth(&mut self, text: &str, voice: &str, speed: f32, out_path: &Path) -> Result<(), String> {
        let req = json!({
            "text": text,
            "voice": voice,
            "speed": speed.clamp(0.6, 1.8),
            "out": out_path.to_string_lossy(),
        });
        writeln!(self.stdin, "{req}").map_err(|e| format!("Kokoro write failed: {e}"))?;
        self.stdin.flush().map_err(|e| format!("Kokoro flush failed: {e}"))?;
        let mut line = String::new();
        let n = self.stdout.read_line(&mut line).map_err(|e| format!("Kokoro read failed: {e}"))?;
        if n == 0 {
            return Err("Kokoro worker exited".into());
        }
        let val: Value = serde_json::from_str(line.trim()).map_err(|_| "Invalid Kokoro response".to_string())?;
        if val["ok"].as_bool() == Some(true) {
            Ok(())
        } else {
            Err(val["error"].as_str().unwrap_or("Kokoro synthesis failed").to_string())
        }
    }
}

static WARM_KOKORO: OnceLock<Mutex<Option<WarmKokoro>>> = OnceLock::new();

fn warm_kokoro() -> &'static Mutex<Option<WarmKokoro>> {
    WARM_KOKORO.get_or_init(|| Mutex::new(None))
}

fn synth_local_kokoro(text: &str, voice: &str, speed: f32, custom_endpoint: Option<&str>, out_path: &Path) -> Result<(), String> {
    if let Some(ep) = custom_endpoint.map(str::trim).filter(|s| !s.is_empty()) {
        let url = if ep.ends_with("/audio/speech") {
            ep.to_string()
        } else {
            format!("{}/v1/audio/speech", crate::voice_convo::normalize_local_base(ep))
        };
        return synth_openai_compatible(&url, None, "kokoro", text, voice, speed, "wav", out_path);
    }
    let mut guard = warm_kokoro().lock().map_err(|_| "Kokoro lock poisoned".to_string())?;
    for attempt in 0..2 {
        if guard.is_none() {
            *guard = Some(WarmKokoro::spawn()?);
        }
        match guard.as_mut().unwrap().synth(text, voice, speed, out_path) {
            Ok(()) => return Ok(()),
            Err(err) => {
                *guard = None;
                if attempt == 1 {
                    return Err(err);
                }
            }
        }
    }
    Err("Kokoro synthesis failed".into())
}

fn synth_openai_compatible(
    url: &str,
    bearer_key: Option<&str>,
    model: &str,
    text: &str,
    voice: &str,
    speed: f32,
    format: &str,
    out_path: &Path,
) -> Result<(), String> {
    let body = json!({
        "model": model,
        "input": text,
        "voice": voice,
        "speed": speed.clamp(0.5, 2.0),
        "response_format": format,
    });
    let mut cmd = Command::new(crate::paths::curl());
    cmd.args([
        "-sS",
        "--max-time",
        "20",
        "-w",
        "\n%{http_code}",
        "-X",
        "POST",
        "-H",
        "Content-Type: application/json",
    ]);
    if let Some(key) = bearer_key {
        cmd.args(["-H", &format!("Authorization: Bearer {key}")]);
    }
    cmd.args(["--data-binary", "@-", "-o", &out_path.to_string_lossy(), url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("TTS request failed: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(body.to_string().as_bytes());
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    let status_code = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if status_code.starts_with('2') && out_path.exists() {
        return Ok(());
    }
    let err_body = std::fs::read_to_string(out_path).unwrap_or_default();
    let _ = std::fs::remove_file(out_path);
    if let Ok(v) = serde_json::from_str::<Value>(&err_body) {
        if let Some(msg) = v["error"]["message"].as_str() {
            return Err(format!("TTS API ({status_code}): {msg}"));
        }
    }
    Err(format!("TTS API returned HTTP {status_code}"))
}

fn synth_elevenlabs(key: &str, text: &str, voice_id: &str, out_path: &Path) -> Result<(), String> {
    let url = format!("https://api.elevenlabs.io/v1/text-to-speech/{voice_id}?output_format=mp3_44100_128");
    let body = json!({
        "text": text,
        "model_id": "eleven_flash_v2_5",
    });
    let mut child = Command::new(crate::paths::curl())
        .args([
            "-sS",
            "--max-time",
            "20",
            "-w",
            "\n%{http_code}",
            "-X",
            "POST",
            "-H",
            "Content-Type: application/json",
            "-H",
            &format!("xi-api-key: {key}"),
            "--data-binary",
            "@-",
            "-o",
            &out_path.to_string_lossy(),
            &url,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("ElevenLabs request failed: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(body.to_string().as_bytes());
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    let status_code = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if status_code.starts_with('2') && out_path.exists() {
        return Ok(());
    }
    let err_body = std::fs::read_to_string(out_path).unwrap_or_default();
    let _ = std::fs::remove_file(out_path);
    if let Ok(v) = serde_json::from_str::<Value>(&err_body) {
        if let Some(msg) = v["detail"]["message"].as_str().or_else(|| v["detail"].as_str()) {
            return Err(format!("ElevenLabs ({status_code}): {msg}"));
        }
    }
    Err(format!("ElevenLabs returned HTTP {status_code}"))
}

// MARK: - Playback Queue with Instant Barge-In

struct SpeechJob {
    gen: u64,
    provider: TtsProvider,
    text: String,
    voice: String,
    rate: f32,
    custom_endpoint: Option<String>,
    macos_fallback_voice: Option<String>,
}

static GEN: AtomicU64 = AtomicU64::new(1);
static FILE_SEQ: AtomicU64 = AtomicU64::new(1);
static PENDING: AtomicUsize = AtomicUsize::new(0);
static SPEAKING: AtomicBool = AtomicBool::new(false);
static PLAYER: OnceLock<Mutex<Option<Child>>> = OnceLock::new();
static LAST_ERR: OnceLock<Mutex<Option<String>>> = OnceLock::new();
static TX: OnceLock<Mutex<mpsc::Sender<SpeechJob>>> = OnceLock::new();

fn player_slot() -> &'static Mutex<Option<Child>> {
    PLAYER.get_or_init(|| Mutex::new(None))
}

fn last_err_slot() -> &'static Mutex<Option<String>> {
    LAST_ERR.get_or_init(|| Mutex::new(None))
}

pub fn last_error() -> Option<String> {
    last_err_slot().lock().ok().and_then(|g| g.clone())
}

fn set_last_error(err: Option<String>) {
    if let Ok(mut g) = last_err_slot().lock() {
        *g = err;
    }
}

pub fn is_speaking() -> bool {
    SPEAKING.load(Ordering::SeqCst)
}

/// Immediately interrupts any active neural TTS playback and discards queued
/// sentences.
pub fn stop() {
    GEN.fetch_add(1, Ordering::SeqCst);
    PENDING.store(0, Ordering::SeqCst);
    SPEAKING.store(false, Ordering::SeqCst);
    if let Ok(mut guard) = player_slot().lock() {
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn sender() -> &'static Mutex<mpsc::Sender<SpeechJob>> {
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<SpeechJob>();
        std::thread::spawn(move || worker_loop(rx));
        Mutex::new(tx)
    })
}

/// Enqueues a sentence for neural TTS synthesis and playback.
pub fn speak(
    provider: TtsProvider,
    text: &str,
    voice: String,
    rate: f32,
    custom_endpoint: Option<String>,
    macos_fallback_voice: Option<String>,
) {
    let gen = GEN.load(Ordering::SeqCst);
    PENDING.fetch_add(1, Ordering::SeqCst);
    SPEAKING.store(true, Ordering::SeqCst);
    let job = SpeechJob {
        gen,
        provider,
        text: text.to_string(),
        voice,
        rate,
        custom_endpoint,
        macos_fallback_voice,
    };
    if let Ok(tx) = sender().lock() {
        let _ = tx.send(job);
    }
}

fn play_audio_file(path: &Path, gen: u64) {
    if GEN.load(Ordering::SeqCst) != gen {
        return;
    }
    let spawned = if cfg!(target_os = "macos") {
        Command::new("/usr/bin/afplay")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    } else {
        Command::new("paplay")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    };
    let Ok(child) = spawned else { return };
    if let Ok(mut guard) = player_slot().lock() {
        // Re-check generation after storing to prevent racing with `stop()`.
        if GEN.load(Ordering::SeqCst) != gen {
            let mut c = child;
            let _ = c.kill();
            let _ = c.wait();
            return;
        }
        *guard = Some(child);
    }
    loop {
        if GEN.load(Ordering::SeqCst) != gen {
            if let Ok(mut guard) = player_slot().lock() {
                if let Some(mut c) = guard.take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
            }
            return;
        }
        let finished = if let Ok(mut guard) = player_slot().lock() {
            match guard.as_mut() {
                Some(c) => match c.try_wait() {
                    Ok(Some(_)) | Err(_) => {
                        *guard = None;
                        true
                    }
                    Ok(None) => false,
                },
                None => true,
            }
        } else {
            true
        };
        if finished {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

fn worker_loop(rx: mpsc::Receiver<SpeechJob>) {
    while let Ok(job) = rx.recv() {
        if GEN.load(Ordering::SeqCst) == job.gen {
            let seq = FILE_SEQ.fetch_add(1, Ordering::Relaxed);
            let ext = match job.provider {
                TtsProvider::LocalKokoro => "wav",
                TtsProvider::OpenAi | TtsProvider::ElevenLabs | TtsProvider::MacOs => "mp3",
            };
            let out_path = std::env::temp_dir().join(format!("gannin-tts-{seq}.{ext}"));
            let res = match job.provider {
                TtsProvider::LocalKokoro => {
                    synth_local_kokoro(&job.text, &job.voice, job.rate, job.custom_endpoint.as_deref(), &out_path)
                }
                TtsProvider::OpenAi => match crate::voice_convo::active_openai_key() {
                    Some((key, _)) => synth_openai_compatible(
                        "https://api.openai.com/v1/audio/speech",
                        Some(&key),
                        "gpt-4o-mini-tts",
                        &job.text,
                        &job.voice,
                        job.rate,
                        "mp3",
                        &out_path,
                    ),
                    None => Err("No OpenAI API key configured (set OPENAI_API_KEY or save one in Settings).".into()),
                },
                TtsProvider::ElevenLabs => match crate::voice_convo::active_elevenlabs_key() {
                    Some((key, _)) => synth_elevenlabs(&key, &job.text, &job.voice, &out_path),
                    None => Err("No ElevenLabs API key configured (set ELEVENLABS_API_KEY or save one in Settings).".into()),
                },
                TtsProvider::MacOs => Err("macOS provider routed directly".into()),
            };
            match res {
                Ok(()) => {
                    set_last_error(None);
                    play_audio_file(&out_path, job.gen);
                    let _ = std::fs::remove_file(&out_path);
                }
                Err(err) => {
                    let _ = std::fs::remove_file(&out_path);
                    set_last_error(Some(err));
                    // Graceful fallback to native macOS TTS so Voice Mode never goes silent.
                    if GEN.load(Ordering::SeqCst) == job.gen {
                        crate::dictate::speak_macos_direct(&job.text, job.macos_fallback_voice.as_deref(), job.rate);
                    }
                }
            }
        }
        let mut cur = PENDING.load(Ordering::SeqCst);
        let prev = loop {
            let next = cur.saturating_sub(1);
            match PENDING.compare_exchange_weak(cur, next, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(p) => break p,
                Err(actual) => cur = actual,
            }
        };
        if prev <= 1 && PENDING.load(Ordering::SeqCst) == 0 {
            SPEAKING.store(false, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_serde_and_voice_defaults_round_trip() {
        assert_eq!(serde_json::to_string(&TtsProvider::LocalKokoro).unwrap(), "\"local_kokoro\"");
        assert_eq!(serde_json::to_string(&TtsProvider::OpenAi).unwrap(), "\"open_ai\"");
        assert_eq!(serde_json::to_string(&TtsProvider::ElevenLabs).unwrap(), "\"eleven_labs\"");
        assert_eq!(serde_json::from_str::<TtsProvider>("\"mac_os\"").unwrap(), TtsProvider::MacOs);
        assert!(KOKORO_VOICES.iter().any(|(id, _)| *id == default_kokoro_voice()));
        assert!(OPENAI_VOICES.iter().any(|(id, _)| *id == default_openai_voice()));
        assert!(ELEVENLABS_VOICES.iter().any(|(id, _)| *id == default_elevenlabs_voice()));
    }
}
