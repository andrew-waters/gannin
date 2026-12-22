//! Continuous two-way Voice Conversation ("Talk to Gannin") engine.
//!
//! Supports three user-selectable speed tiers (configured in Settings → Voice
//! Dictation):
//! - `VoiceEngine::DirectApi`: direct HTTPS to Gemini Flash or Claude Haiku
//!   (~300-600ms, uses `GEMINI_API_KEY` / `ANTHROPIC_API_KEY` or saved key).
//! - `VoiceEngine::FastCli`: dedicated warm persistent `claude --model haiku`
//!   stream-json process (~1s, uses existing CLI login, no extra API key).
//! - `VoiceEngine::Marra`: deeper conversational turn using the full model
//!   with richer live session, waiting-on-you, and blueprint context (~2-4s).
//!
//! Every turn returns a short spoken reply (`say`) plus an optional typed
//! `AppCommand` so Gannin can simultaneously talk back and drive the UI on
//! screen (filter PRs, open tickets, start sessions, switch tabs).

use crate::dictate::VoiceEngine;
use crate::voice_cmd::{AppCommand, ContextSnapshot, RouteResult};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct VoiceApiKeys {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gemini_api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anthropic_api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub openai_api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevenlabs_api_key: Option<String>,
}

fn keys_path() -> PathBuf {
    crate::paths::app_dir().join("voice-api.json")
}

pub fn load_api_keys() -> VoiceApiKeys {
    std::fs::read_to_string(keys_path())
        .ok()
        .and_then(|s| serde_json::from_str::<VoiceApiKeys>(&s).ok())
        .unwrap_or_default()
}

pub fn save_api_keys(keys: &VoiceApiKeys) {
    let path = keys_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_string_pretty(keys) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
            }
            let _ = std::fs::rename(tmp, path);
        }
    }
}

/// Active Direct API credential: `("gemini" | "anthropic", api_key, source_label)`.
pub fn active_direct_api() -> Option<(&'static str, String, &'static str)> {
    let saved = load_api_keys();
    if let Some(k) = saved.gemini_api_key.filter(|s| !s.trim().is_empty()) {
        return Some(("gemini", k, "saved Gemini key"));
    }
    if let Some(k) = saved.anthropic_api_key.filter(|s| !s.trim().is_empty()) {
        return Some(("anthropic", k, "saved Anthropic key"));
    }
    if let Ok(k) = std::env::var("GEMINI_API_KEY") {
        if !k.trim().is_empty() {
            return Some(("gemini", k.trim().to_string(), "GEMINI_API_KEY env"));
        }
    }
    if let Ok(k) = std::env::var("ANTHROPIC_API_KEY") {
        if !k.trim().is_empty() {
            return Some(("anthropic", k.trim().to_string(), "ANTHROPIC_API_KEY env"));
        }
    }
    None
}

/// Active OpenAI API key for TTS (`(key, source_label)`).
pub fn active_openai_key() -> Option<(String, &'static str)> {
    let saved = load_api_keys();
    if let Some(k) = saved.openai_api_key.filter(|s| !s.trim().is_empty()) {
        return Some((k, "saved OpenAI key"));
    }
    if let Ok(k) = std::env::var("OPENAI_API_KEY") {
        if !k.trim().is_empty() {
            return Some((k.trim().to_string(), "OPENAI_API_KEY env"));
        }
    }
    None
}

/// Active ElevenLabs API key for TTS (`(key, source_label)`).
pub fn active_elevenlabs_key() -> Option<(String, &'static str)> {
    let saved = load_api_keys();
    if let Some(k) = saved.elevenlabs_api_key.filter(|s| !s.trim().is_empty()) {
        return Some((k, "saved ElevenLabs key"));
    }
    if let Ok(k) = std::env::var("ELEVENLABS_API_KEY") {
        if !k.trim().is_empty() {
            return Some((k.trim().to_string(), "ELEVENLABS_API_KEY env"));
        }
    }
    None
}

/// Live workspace awareness passed into each Voice Mode turn so Gannin can
/// answer questions about what needs attention as well as navigate the UI.
#[derive(Clone, Debug, Default)]
pub struct ConvoContext {
    pub nav: ContextSnapshot,
    /// Brief lines describing what's waiting on the user (reviews, failing PRs, blocked sessions).
    pub waiting: Vec<String>,
    /// Brief lines describing open sessions (`title (state)`).
    pub sessions: Vec<String>,
    /// Brief summary of recent/active blueprint runs.
    pub blueprints: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConvoReply {
    /// Plain spoken response (already sanitized for TTS).
    pub say: String,
    /// Optional UI / session command to execute alongside speaking.
    pub command: Option<AppCommand>,
    /// True when the user said goodbye / asked to end Voice Mode.
    pub end_conversation: bool,
}

#[derive(Clone, Debug)]
pub struct Turn {
    pub user: String,
    pub assistant: String,
}

/// True when the user's utterance is an explicit request to end Voice Mode.
pub fn is_stop_phrase(text: &str) -> bool {
    let clean = text
        .trim()
        .trim_end_matches(['.', '!', '?'])
        .to_ascii_lowercase();
    matches!(
        clean.as_str(),
        "stop"
            | "stop listening"
            | "that's all"
            | "thats all"
            | "that is all"
            | "goodbye"
            | "good bye"
            | "bye"
            | "end voice mode"
            | "exit voice mode"
            | "cancel"
            | "never mind"
            | "nevermind"
    )
}

/// Strips Markdown formatting, URLs, and code fences so TTS reads clean speech.
pub fn strip_markdown_for_speech(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            continue;
        }
        let cleaned = trimmed
            .trim_start_matches(['#', '>', '-', '*', '•'])
            .trim()
            .replace("**", "")
            .replace("__", "")
            .replace('`', "");
        if cleaned.is_empty() {
            continue;
        }
        // Drop bare URLs so TTS doesn't spell out https://...
        let words: Vec<&str> = cleaned
            .split_whitespace()
            .filter(|w| !w.starts_with("http://") && !w.starts_with("https://"))
            .collect();
        if !words.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&words.join(" "));
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Converts a potentially long Markdown/code coding-agent reply into a crisp,
/// natural spoken summary (skipping fenced code blocks, tables, and URLs, and
/// capping at a few clean sentences so TTS sounds like a dialogue).
pub fn summarize_for_speech(raw: &str) -> String {
    let mut prose = String::with_capacity(raw.len().min(1024));
    let mut in_fence = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || trimmed.is_empty() {
            continue;
        }
        // Skip markdown table rows / horizontal rules so TTS doesn't spell pipes.
        if (trimmed.starts_with('|') && trimmed.ends_with('|'))
            || trimmed.chars().all(|c| matches!(c, '-' | '_' | '*' | '=' | ' '))
        {
            continue;
        }
        if !prose.is_empty() {
            prose.push('\n');
        }
        prose.push_str(trimmed);
    }
    // Replace markdown links `[label](url)` with just `label`.
    let mut delinked = String::with_capacity(prose.len());
    let mut rest = prose.as_str();
    while let Some(open) = rest.find('[') {
        delinked.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        if let Some(mid) = after_open.find("](") {
            let label = &after_open[..mid];
            let after_mid = &after_open[mid + 2..];
            if let Some(close) = after_mid.find(')') {
                delinked.push_str(label);
                rest = &after_mid[close + 1..];
                continue;
            }
        }
        delinked.push('[');
        rest = after_open;
    }
    delinked.push_str(rest);

    let sentences = split_sentences(&delinked);
    if sentences.is_empty() {
        return String::new();
    }
    let mut spoken = String::new();
    for s in sentences.into_iter().take(3) {
        if !spoken.is_empty() && spoken.chars().count() + s.chars().count() + 1 > 340 {
            break;
        }
        if !spoken.is_empty() {
            spoken.push(' ');
        }
        spoken.push_str(&s);
    }
    if spoken.chars().count() > 360 {
        let clipped: String = spoken.chars().take(357).collect();
        let trimmed = clipped.rsplit_once(' ').map(|(head, _)| head).unwrap_or(&clipped);
        return format!("{trimmed}.");
    }
    spoken
}

/// Splits a reply into short sentences for responsive queued TTS playback.
pub fn split_sentences(text: &str) -> Vec<String> {
    let clean = strip_markdown_for_speech(text);
    if clean.is_empty() {
        return Vec::new();
    }
    let mut sentences = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = clean.chars().collect();
    for (i, &ch) in chars.iter().enumerate() {
        current.push(ch);
        let at_end = i + 1 == chars.len();
        let next_space = chars.get(i + 1).is_some_and(|c| c.is_whitespace());
        if matches!(ch, '.' | '!' | '?') && (at_end || next_space) && current.trim().len() >= 8 {
            sentences.push(current.trim().to_string());
            current.clear();
        }
    }
    if !current.trim().is_empty() {
        sentences.push(current.trim().to_string());
    }
    sentences
}

const CONVO_SYSTEM: &str = r#"You are Gannin in hands-free Voice Mode: a sharp, concise engineering partner talking aloud with the user while driving Gannin's UI.

The user speaks casually via macOS dictation and will NOT use rigid command phrasing. Infer what they mean from their words and live Gannin state.

Respond with ONE strict JSON object on one line (no prose outside JSON, no markdown):
{"say":"<1 to 3 short, natural spoken sentences — plain English only, NO markdown, NO backticks, NO bullet lists, NO URLs>","command":<optional command object or null>,"end_conversation":false}

Allowed "command" shapes (or null when purely answering a question):
- {"action":"navigate","page":"dashboard|inbox|pull_requests|issues|epics|repositories|projects|releases|actions|everyone|activity|standup|waiting_on_you|schedule|blueprints|scans|sbom|files|settings"}
- {"action":"filter_prs","state":"open|merged|closed|all|null","author":"<login or @me or null>","reviewer":"<login or @me or null>","requested_of_me":true|false,"repo":"<owner/repo or null>","status":"draft|in review|commented|changes requested|approved|null","checks":"failing|pending|passing|null","search":"<text or null>","date_field":"updated|created|merged|closed|null","date_preset":"today|yesterday|last_24h|last_7d|last_14d|last_30d|this_week|last_week|this_month|last_month|older_than_7d|older_than_14d|older_than_30d|null","after":"YYYY-MM-DD|null","before":"YYYY-MM-DD|null","draft":true|false|null,"bots":true|false|null,"stale":true|false|null,"min_lines":null,"max_lines":null,"min_files":null,"max_files":null,"has_linked_issue":true|false|null,"merged_by":"<login or @me or null>","branch":"<text or null>","sort":"oldest|newest|updated|merged|biggest|smallest|files|repo|author|title|null"}
- {"action":"filter_issues","state":"open|closed|all|null","assignee":"<login or @me or null>","author":"<login or @me or null>","repo":"<owner/repo or null>","label":"<label or null>","search":"<text or null>","date_field":"updated|created|closed|null","date_preset":"today|yesterday|last_24h|last_7d|last_14d|last_30d|this_week|last_week|this_month|last_month|older_than_7d|older_than_14d|older_than_30d|null","after":"YYYY-MM-DD|null","before":"YYYY-MM-DD|null","board":"<name or null>","status":"<board status or null>","milestone":"<name or null>","issue_type":"<type or null>","unassigned":true|false|null,"has_linked_pr":true|false|null,"has_sub_issues":true|false|null,"sort":"oldest|newest|updated|closed|number|title|repo|status|null"}
- {"action":"open_issue","number":1234,"repo":"<owner/repo or null>"} (or {"action":"open_issue","query":"<topic keywords>","repo":"<owner/repo or null>"})
- {"action":"open_pr","number":1234,"repo":"<owner/repo or null>"} (or {"action":"open_pr","query":"<topic keywords>","repo":"<owner/repo or null>"})
- {"action":"work_on_issue","number":1234,"repo":"<owner/repo or null>"} (or {"action":"work_on_issue","query":"<topic keywords>","repo":"<owner/repo or null>"})
- {"action":"review_pr","number":1234,"repo":"<owner/repo or null>"} (or {"action":"review_pr","query":"<topic keywords>","repo":"<owner/repo or null>"})
- {"action":"open_ask","title":"<short title>","prompt":"<clear prompt for the agent>"}
- {"action":"switch_tab","query":"<tab title keywords>"}

Rules:
- Keep "say" brief and conversational (under ~35 words when possible) so it sounds natural spoken aloud.
- Use Today's date, Active item, Open PRs, Open Issues, Waiting on user, and Open sessions to resolve natural date ranges, size/bot/stale/board/milestone filters, and topic references ("that IAM PR", "PRs merged this week", "issues opened in November", "this one") without needing numbers.
- Handle macOS dictation mishearings ("PRS"/"piers" = PRs, "Canon" = Gannin, "command tea" = Ask tab, "Mara"/"Marrow" = Marra, phonetic teammate/repo names).
- When the user wants to see, filter, open, review, work on, or investigate something in a session, include BOTH a matching "command" AND a brief confirmation in "say".
- Resolve teammate names to exact GitHub logins from People, "@me" for "my"/"me"/"I", and short repo names to owner/repo from Repos.
- Set "end_conversation": true only if the user is wrapping up / saying goodbye."#;

fn build_turn_prompt(utterance: &str, ctx: &ConvoContext, history: &[Turn]) -> String {
    let people = ctx
        .nav
        .people
        .iter()
        .take(60)
        .map(|(l, n)| if n.is_empty() { l.clone() } else { format!("{n} (@{l})") })
        .collect::<Vec<_>>()
        .join(", ");
    let repos = ctx.nav.repos.iter().take(30).cloned().collect::<Vec<_>>().join(", ");
    let active = ctx.nav.active_item.as_deref().unwrap_or("none");
    let waiting = if ctx.waiting.is_empty() {
        "None".into()
    } else {
        ctx.waiting.iter().take(10).cloned().collect::<Vec<_>>().join(" | ")
    };
    let sessions = if ctx.sessions.is_empty() {
        "None".into()
    } else {
        ctx.sessions.iter().take(12).cloned().collect::<Vec<_>>().join(" | ")
    };
    let blueprints = if ctx.blueprints.is_empty() {
        String::new()
    } else {
        format!("\nBlueprints: {}", ctx.blueprints.iter().take(6).cloned().collect::<Vec<_>>().join(" | "))
    };
    let open_prs = if ctx.nav.open_prs.is_empty() {
        String::new()
    } else {
        format!("\nOpen PRs:\n- {}", ctx.nav.open_prs.iter().take(25).cloned().collect::<Vec<_>>().join("\n- "))
    };
    let open_issues = if ctx.nav.open_issues.is_empty() {
        String::new()
    } else {
        format!("\nOpen Issues:\n- {}", ctx.nav.open_issues.iter().take(25).cloned().collect::<Vec<_>>().join("\n- "))
    };
    let hist = if history.is_empty() {
        String::new()
    } else {
        let lines: Vec<String> = history
            .iter()
            .rev()
            .take(6)
            .rev()
            .map(|t| format!("User: {}\nGannin: {}", t.user, t.assistant))
            .collect();
        format!("\nRecent conversation:\n{}\n", lines.join("\n"))
    };
    let today = chrono::Local::now().format("%Y-%m-%d (%A)").to_string();
    format!(
        "Live Gannin state: today={}, org={}, me={}, page={}\nActive item: {}\nRepos: {}\nPeople: {}\nWaiting on user: {}\nOpen sessions: {}{}{}{}{}\nUser just said: {}",
        today,
        ctx.nav.org.as_deref().unwrap_or("none"),
        ctx.nav.me.as_deref().unwrap_or("unknown"),
        ctx.nav.current_page,
        active,
        repos,
        people,
        waiting,
        sessions,
        blueprints,
        open_prs,
        open_issues,
        hist,
        utterance
    )
}

/// Parses the structured JSON conversational reply from any backend.
pub fn parse_convo_json(raw: &str, ctx: &ContextSnapshot) -> Result<ConvoReply, String> {
    if let Some(val) = crate::agent::extract_json_value(raw, |v| v.is_object() && v["say"].is_string()) {
        let say = strip_markdown_for_speech(val["say"].as_str().unwrap_or_default());
        let command = if val["command"].is_object() {
            let cmd_str = val["command"].to_string();
            match crate::voice_cmd::parse_llm_json(&cmd_str, ctx) {
                Ok(RouteResult::Command(c)) => Some(c),
                _ => None,
            }
        } else {
            None
        };
        let end_conversation = val["end_conversation"].as_bool().unwrap_or(false);
        return Ok(ConvoReply {
            say: if say.is_empty() { "Done.".into() } else { say },
            command,
            end_conversation,
        });
    }
    // Graceful fallback if the model answered in plain text instead of JSON.
    let plain = strip_markdown_for_speech(raw);
    if plain.is_empty() {
        Err("No spoken reply returned.".into())
    } else {
        Ok(ConvoReply { say: plain, command: None, end_conversation: false })
    }
}

// MARK: - Local OpenAI-compatible / Ollama Server

/// Normalizes a user-typed local model server base URL (strips trailing slash
/// and accidental `/v1` or `/api` suffixes so we can build clean paths).
pub fn normalize_local_base(endpoint: &str) -> String {
    let trimmed = endpoint.trim().trim_end_matches('/');
    let trimmed = trimmed.strip_suffix("/v1/chat/completions").unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix("/v1").unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix("/api/chat").unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix("/api").unwrap_or(trimmed);
    if trimmed.is_empty() {
        "http://localhost:11434".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Lists models available on a local Ollama (`/api/tags`) or OpenAI-compatible
/// (`/v1/models`, e.g. LM Studio / llama.cpp) server. Run off the main thread.
pub fn discover_local_models(endpoint: &str) -> Result<Vec<String>, String> {
    let base = normalize_local_base(endpoint);
    let fetch = |url: &str| -> Option<Value> {
        let out = Command::new("curl")
            .args(["-sS", "--max-time", "3", url])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        serde_json::from_slice(&out.stdout).ok()
    };
    // 1. Ollama native `/api/tags`
    if let Some(val) = fetch(&format!("{base}/api/tags")) {
        let names: Vec<String> = val["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m["name"].as_str().map(str::to_string))
            .collect();
        if !names.is_empty() {
            return Ok(names);
        }
    }
    // 2. OpenAI-compatible `/v1/models` (LM Studio, llama-server, vLLM, Ollama v1)
    if let Some(val) = fetch(&format!("{base}/v1/models")) {
        let names: Vec<String> = val["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m["id"].as_str().map(str::to_string))
            .collect();
        if !names.is_empty() {
            return Ok(names);
        }
    }
    Err(format!("No local models found at {base} (is Ollama or LM Studio running?)."))
}

/// Calls a local OpenAI-compatible chat completions endpoint (supported by
/// Ollama `/v1/chat/completions`, LM Studio, llama-server, vLLM, etc.).
pub fn call_local_model(endpoint: &str, model: &str, system: &str, prompt: &str) -> Result<String, String> {
    let base = normalize_local_base(endpoint);
    let model = model.trim();
    if model.is_empty() {
        return Err("No local model name configured in Settings.".into());
    }
    let url = format!("{base}/v1/chat/completions");
    let body = json!({
        "model": model,
        "temperature": 0.1,
        "max_tokens": 300,
        "response_format": { "type": "json_object" },
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": prompt }
        ]
    });
    let output = Command::new("curl")
        .args(["-sS", "--max-time", "20", "-X", "POST", "-H", "Content-Type: application/json", "--data-binary", "@-", &url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(body.to_string().as_bytes());
            }
            child.wait_with_output()
        })
        .map_err(|e| format!("Couldn't reach local model server at {base}: {e}"))?;

    if let Ok(val) = serde_json::from_slice::<Value>(&output.stdout) {
        if let Some(err) = val["error"]["message"].as_str().or_else(|| val["error"].as_str()) {
            return Err(format!("Local model ({model}): {err}"));
        }
        if let Some(text) = val["choices"][0]["message"]["content"].as_str() {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_string());
            }
        }
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(format!(
        "Local model at {base} didn't respond ({}).",
        stderr.lines().last().unwrap_or("check server & model name")
    ))
}

// MARK: - Direct HTTPS API (Fastest ~300-600ms)

pub fn call_direct_api_with_system(system: &str, prompt: &str) -> Result<String, String> {
    let (provider, key, _) = active_direct_api().ok_or("No Direct API key configured")?;
    match provider {
        "gemini" => call_gemini_api(&key, system, prompt),
        "anthropic" => call_anthropic_api(&key, system, prompt),
        _ => Err("Unknown API provider".into()),
    }
}

fn call_direct_api(prompt: &str) -> Result<String, String> {
    call_direct_api_with_system(CONVO_SYSTEM, prompt)
}

fn call_gemini_api(key: &str, system: &str, prompt: &str) -> Result<String, String> {
    let url = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:generateContent?key={key}"
    );
    let body = json!({
        "systemInstruction": { "parts": [{ "text": system }] },
        "contents": [{ "role": "user", "parts": [{ "text": prompt }] }],
        "generationConfig": {
            "responseMimeType": "application/json",
            "temperature": 0.2,
            "maxOutputTokens": 300
        }
    });
    let output = Command::new("curl")
        .args(["-sS", "--max-time", "20", "-X", "POST", "-H", "Content-Type: application/json", "--data-binary", "@-", &url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(body.to_string().as_bytes());
            }
            child.wait_with_output()
        })
        .map_err(|e| format!("Gemini API request failed: {e}"))?;
    let val: Value = serde_json::from_slice(&output.stdout).map_err(|_| "Invalid Gemini API response".to_string())?;
    if let Some(err) = val["error"]["message"].as_str() {
        return Err(format!("Gemini API: {err}"));
    }
    val["candidates"][0]["content"]["parts"][0]["text"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "Empty Gemini API reply".into())
}

fn call_anthropic_api(key: &str, system: &str, prompt: &str) -> Result<String, String> {
    let body = json!({
        "model": "claude-haiku-4-5-20251001",
        "max_tokens": 300,
        "system": system,
        "messages": [{ "role": "user", "content": prompt }]
    });
    let output = Command::new("curl")
        .args([
            "-sS",
            "--max-time",
            "20",
            "-X",
            "POST",
            "-H",
            "Content-Type: application/json",
            "-H",
            &format!("x-api-key: {key}"),
            "-H",
            "anthropic-version: 2023-06-01",
            "--data-binary",
            "@-",
            "https://api.anthropic.com/v1/messages",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(body.to_string().as_bytes());
            }
            child.wait_with_output()
        })
        .map_err(|e| format!("Anthropic API request failed: {e}"))?;
    let val: Value = serde_json::from_slice(&output.stdout).map_err(|_| "Invalid Anthropic API response".to_string())?;
    if let Some(err) = val["error"]["message"].as_str() {
        return Err(format!("Anthropic API: {err}"));
    }
    val["content"][0]["text"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "Empty Anthropic API reply".into())
}

// MARK: - Warm Persistent CLI (FastCli = haiku, Deep = sonnet)

struct WarmConvoCli {
    model: String,
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Drop for WarmConvoCli {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

impl WarmConvoCli {
    fn spawn(model: &str) -> Result<Self, String> {
        let args = [
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--tools",
            "",
            "--strict-mcp-config",
            "--no-session-persistence",
            "--model",
            model,
            "--append-system-prompt",
            CONVO_SYSTEM,
        ];
        let quoted: Vec<String> = args.iter().map(|a| shell_quote(a)).collect();
        let line = format!("command -v claude >/dev/null 2>&1 || exit 127; exec claude {}", quoted.join(" "));
        let folder = crate::paths::app_dir().join("voice-convo");
        let _ = std::fs::create_dir_all(&folder);
        let mut cmd = Command::new(crate::paths::shell());
        cmd.args(["-l", "-i", "-c", &line])
            .current_dir(&folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (key, _) in std::env::vars() {
            if key == "CLAUDECODE" || key.starts_with("CLAUDE_CODE_") {
                cmd.env_remove(key);
            }
        }
        let mut child = cmd.spawn().map_err(|e| format!("Couldn't start voice CLI: {e}"))?;
        let stdin = child.stdin.take().ok_or("No stdin on voice CLI")?;
        let stdout = BufReader::new(child.stdout.take().ok_or("No stdout on voice CLI")?);
        Ok(Self { model: model.to_string(), child, stdin, stdout })
    }

    fn query(&mut self, prompt: &str) -> Result<String, String> {
        let msg = json!({
            "type": "user",
            "message": { "role": "user", "content": prompt }
        });
        writeln!(self.stdin, "{msg}").map_err(|e| format!("Voice CLI write failed: {e}"))?;
        self.stdin.flush().map_err(|e| format!("Voice CLI flush failed: {e}"))?;
        let mut line = String::new();
        loop {
            line.clear();
            let n = self.stdout.read_line(&mut line).map_err(|e| format!("Voice CLI read failed: {e}"))?;
            if n == 0 {
                return Err("Voice CLI exited".into());
            }
            let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if v["type"].as_str() == Some("result") {
                let text = v["result"].as_str().unwrap_or_default().trim().to_string();
                if v["is_error"].as_bool() == Some(true) || text.is_empty() {
                    return Err(if text.is_empty() { "Empty response".into() } else { text });
                }
                return Ok(text);
            }
        }
    }
}

static WARM_CONVO: OnceLock<Mutex<Option<WarmConvoCli>>> = OnceLock::new();

fn warm_convo() -> &'static Mutex<Option<WarmConvoCli>> {
    WARM_CONVO.get_or_init(|| Mutex::new(None))
}

/// Pre-warms the local CLI conversation process in the background when Voice Mode opens.
pub fn prewarm(engine: VoiceEngine) {
    let model = match engine {
        VoiceEngine::FastCli => "haiku",
        VoiceEngine::Marra => "sonnet",
        VoiceEngine::DirectApi | VoiceEngine::LocalModel => return,
    };
    std::thread::spawn(move || {
        let Ok(mut guard) = warm_convo().lock() else { return };
        if guard.as_ref().is_none_or(|p| p.model != model) {
            *guard = WarmConvoCli::spawn(model).ok();
        }
    });
}

fn call_warm_cli(model: &str, prompt: &str) -> Result<String, String> {
    let mut guard = warm_convo().lock().map_err(|_| "Voice CLI lock poisoned".to_string())?;
    for attempt in 0..2 {
        if guard.as_ref().is_none_or(|p| p.model != model) {
            *guard = Some(WarmConvoCli::spawn(model)?);
        }
        match guard.as_mut().unwrap().query(prompt) {
            Ok(text) => return Ok(text),
            Err(err) => {
                *guard = None;
                if attempt == 1 {
                    return Err(err);
                }
            }
        }
    }
    Err("Voice CLI failed".into())
}

fn call_agy_convo(deep: bool, prompt: &str) -> Result<String, String> {
    crate::voice_cmd::query_agy_json(CONVO_SYSTEM, prompt, deep)
}

/// Runs one Voice Mode conversational turn off the main thread using the user's
/// preferred speed tier (`LocalModel`, `DirectApi`, `FastCli`, or `Marra`).
pub fn respond(engine: VoiceEngine, utterance: &str, ctx: &ConvoContext, history: &[Turn]) -> Result<ConvoReply, String> {
    if is_stop_phrase(utterance) {
        return Ok(ConvoReply {
            say: "Okay, stopping voice mode.".into(),
            command: None,
            end_conversation: true,
        });
    }
    // Instant local fast-path for direct navigation/filter commands so simple
    // UI hops reply and speak back in ~0ms.
    if let Some(cmd) = crate::voice_cmd::parse_fast(utterance, &ctx.nav) {
        let say = match &cmd {
            AppCommand::Navigate { page } => format!("Opening {}.", page.label()),
            AppCommand::FilterPrs(_) => format!("Showing {}.", cmd.summary()),
            AppCommand::FilterIssues(_) => format!("Showing {}.", cmd.summary()),
            AppCommand::OpenIssue { number, .. } => format!("Opening issue {number}."),
            AppCommand::OpenPr { number, .. } => format!("Opening pull request {number}."),
            AppCommand::WorkOnIssue { number, .. } => format!("Starting work on ticket {number}."),
            AppCommand::ReviewPr { number, .. } => format!("Starting a review on pull request {number}."),
            AppCommand::FindIssue { query, work, .. } => {
                if *work {
                    format!("Looking up the issue about {query} to start work.")
                } else {
                    format!("Looking up issues about {query}.")
                }
            }
            AppCommand::FindPr { query, review, .. } => {
                if *review {
                    format!("Looking up the pull request about {query} to review.")
                } else {
                    format!("Looking up pull requests about {query}.")
                }
            }
            AppCommand::OpenAsk { .. } => "Opening a new Ask session with that prompt.".into(),
            AppCommand::SwitchTab { query } => format!("Switching to {query}."),
        };
        return Ok(ConvoReply { say, command: Some(cmd), end_conversation: false });
    }

    let prompt = build_turn_prompt(utterance, ctx, history);
    let raw = match engine {
        VoiceEngine::LocalModel => {
            let p = crate::dictate::prefs();
            call_local_model(&p.local_endpoint, &p.local_model, CONVO_SYSTEM, &prompt)?
        }
        VoiceEngine::DirectApi => call_direct_api(&prompt)
            .or_else(|_| call_warm_cli("haiku", &prompt))
            .or_else(|e| call_agy_convo(false, &prompt).map_err(|agy_e| format!("{e} (agy fallback: {agy_e})")))?,
        VoiceEngine::FastCli => call_warm_cli("haiku", &prompt)
            .or_else(|e| call_agy_convo(false, &prompt).map_err(|agy_e| format!("{e} (agy fallback: {agy_e})")))?,
        VoiceEngine::Marra => call_warm_cli("sonnet", &prompt)
            .or_else(|e| call_agy_convo(true, &prompt).map_err(|agy_e| format!("{e} (agy fallback: {agy_e})")))?,
    };
    parse_convo_json(&raw, &ctx.nav)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_local_model_endpoints() {
        assert_eq!(normalize_local_base("http://localhost:11434/"), "http://localhost:11434");
        assert_eq!(normalize_local_base("http://localhost:1234/v1/chat/completions"), "http://localhost:1234");
        assert_eq!(normalize_local_base("http://127.0.0.1:11434/v1"), "http://127.0.0.1:11434");
        assert_eq!(normalize_local_base("  "), "http://localhost:11434");
    }

    #[test]
    fn sanitizes_markdown_and_splits_sentences_for_tts() {
        let md = "Here's **two** things:\n- `mono#1857` is low risk. https://github.com/a/b\n- Ready to review? Let's go!";
        let clean = strip_markdown_for_speech(md);
        assert!(!clean.contains("https://"));
        assert!(!clean.contains('`'));
        assert!(!clean.contains("**"));
        let sentences = split_sentences("You have two reviews waiting. Ian's PR is low risk. Want me to open it?");
        assert_eq!(sentences.len(), 3);
        assert_eq!(sentences[0], "You have two reviews waiting.");
    }

    #[test]
    fn parses_conversational_json_with_and_without_command() {
        let ctx = ContextSnapshot {
            people: vec![("cheeryfella".into(), "Ian Wood".into())],
            ..Default::default()
        };
        let raw = r#"{"say":"Showing Ian's open PRs now. Want me to review one?","command":{"action":"filter_prs","state":"open","author":"Ian"},"end_conversation":false}"#;
        let reply = parse_convo_json(raw, &ctx).unwrap();
        assert_eq!(reply.say, "Showing Ian's open PRs now. Want me to review one?");
        assert!(matches!(reply.command, Some(AppCommand::FilterPrs(ref s)) if s.author.as_deref() == Some("cheeryfella")));
        assert!(!reply.end_conversation);

        assert!(is_stop_phrase("That's all."));
        assert!(is_stop_phrase("goodbye!"));
        assert!(!is_stop_phrase("open pull requests"));

        let agent_reply = "I fixed the race condition in [dictate_macos.m](file:///tmp/dictate_macos.m).\n\n```objc\n[g_active_utterances removeObject:utterance];\n```\n\n| File | Status |\n| --- | --- |\n| dictate_macos.m | Fixed |\n\nReady to test whenever you are.";
        let spoken = summarize_for_speech(agent_reply);
        assert!(spoken.contains("dictate_macos.m"));
        assert!(!spoken.contains("file://"));
        assert!(!spoken.contains("removeObject"));
        assert!(!spoken.contains('|'));
        assert!(spoken.contains("Ready to test whenever you are."));
    }
}
