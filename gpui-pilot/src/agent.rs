//! Agent provider abstraction (Claude Code and Antigravity `agy`):
//!
//! - `Provider` is persisted per-session (`session.json`, `PlainSession`) and
//!   per-assistant (`marra/state.json`), so changing your default provider for
//!   new sessions never breaks resuming older sessions on the provider they
//!   started on.
//! - Normalizes hooks (`.agents/hooks.json` via `agy-hook.py`), tool names,
//!   transcript locations/formats, and model lists across both providers.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Provider {
    #[default]
    #[serde(alias = "claude-code")]
    Claude,
    #[serde(alias = "antigravity")]
    Agy,
}

impl Provider {
    pub const ALL: [Provider; 2] = [Provider::Claude, Provider::Agy];

    pub fn key(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Agy => "agy",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Provider::Claude => "Claude Code",
            Provider::Agy => "Antigravity",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Provider::Claude => "Claude",
            Provider::Agy => "Antigravity",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Provider::Claude => "Claude",
            Provider::Agy => "agy",
        }
    }

    pub fn other(self) -> Self {
        match self {
            Provider::Claude => Provider::Agy,
            Provider::Agy => Provider::Claude,
        }
    }

    pub fn binary(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Agy => "agy",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "claude" | "claude-code" | "claudecode" => Some(Provider::Claude),
            "agy" | "antigravity" | "antigravity-cli" => Some(Provider::Agy),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct AgentPrefs {
    #[serde(default)]
    default_provider: Provider,
}

fn prefs_path() -> PathBuf {
    crate::paths::app_dir().join("agent.json")
}

/// The default provider used when starting brand-new sessions or standalone
/// flows. Persisted in `~/.gannin/agent.json`.
pub fn default_provider() -> Provider {
    std::fs::read(prefs_path())
        .ok()
        .and_then(|b| serde_json::from_slice::<AgentPrefs>(&b).ok())
        .map(|p| p.default_provider)
        .unwrap_or(Provider::Claude)
}

pub fn set_default_provider(provider: Provider) {
    let path = prefs_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if let Ok(bytes) = serde_json::to_vec_pretty(&AgentPrefs { default_provider: provider }) {
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

// MARK: - Models

const CLAUDE_MODELS: [(&str, Option<&str>); 4] = [
    ("Claude's default", None),
    ("Opus", Some("opus")),
    ("Sonnet", Some("sonnet")),
    ("Haiku", Some("haiku")),
];

const AGY_FALLBACK_MODELS: [(&str, Option<&str>); 6] = [
    ("Antigravity's default", None),
    ("Gemini 4 Hydrogen (High)", Some("gemini-4-hydrogen-high")),
    ("Gemini 4 Hydrogen (Medium)", Some("gemini-4-hydrogen-medium")),
    ("Gemini 3.8 Flash (High)", Some("gemini-3.8-flash-high")),
    ("Claude Sonnet 4.6 (Thinking)", Some("claude-sonnet-4-6")),
    ("Claude Opus 4.6 (Thinking)", Some("claude-opus-4-6-thinking")),
];

static AGY_MODELS_CACHE: OnceLock<Mutex<Option<Vec<(String, Option<String>)>>>> = OnceLock::new();

/// Strips ANSI CSI escape sequences (e.g. `\x1b[K`, `\x1b[32m`).
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for esc in chars.by_ref() {
                    if esc.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Parses `agy models` output into `(label, Some(id))` pairs.
pub fn parse_agy_models(output: &str) -> Vec<(String, Option<String>)> {
    let mut out = vec![("Antigravity's default".to_string(), None)];
    for raw_line in output.lines() {
        // `agy models` writes terminal spinner frames separated by `\r` and
        // ANSI `\x1b[K` before the first model line; keep only the final clean segment.
        let segment = raw_line.rsplit('\r').next().unwrap_or(raw_line);
        let cleaned_ansi = strip_ansi(segment);
        let trimmed = cleaned_ansi.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("Available")
            || trimmed.starts_with("ID")
            || trimmed.starts_with("---")
            || trimmed.starts_with("ERROR:")
            || trimmed.starts_with("I1")
            || trimmed.starts_with("E1")
            || trimmed.starts_with("W1")
        {
            continue;
        }
        // Lines typically look like: "<id>   <display name>" or "- <id>: <name>" or "<id>"
        let cleaned = trimmed.trim_start_matches(['-', '*', ' ']);
        let mut parts = cleaned.splitn(2, |c: char| c.is_whitespace() || c == ':');
        let Some(id) = parts.next().map(str::trim).filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))) else {
            continue;
        };
        let label = parts
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.trim_start_matches([':', '-', ' ']).to_string())
            .unwrap_or_else(|| id.to_string());
        if !out.iter().any(|(_, existing)| existing.as_deref() == Some(id)) {
            out.push((label, Some(id.to_string())));
        }
    }
    out
}

/// Models offered for `provider`, querying `agy models` once when available.
pub fn models_for(provider: Provider) -> Vec<(String, Option<String>)> {
    match provider {
        Provider::Claude => CLAUDE_MODELS.iter().map(|(l, v)| ((*l).to_string(), v.map(str::to_string))).collect(),
        Provider::Agy => {
            let lock = AGY_MODELS_CACHE.get_or_init(|| Mutex::new(None));
            if let Ok(guard) = lock.lock() {
                if let Some(cached) = guard.as_ref() {
                    return cached.clone();
                }
            }
            let fetched = std::process::Command::new(crate::paths::shell())
                .args(["-l", "-c", "agy models"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| parse_agy_models(&String::from_utf8_lossy(&o.stdout)))
                .filter(|v| v.len() > 1);
            let list = fetched.unwrap_or_else(|| AGY_FALLBACK_MODELS.iter().map(|(l, v)| ((*l).to_string(), v.map(str::to_string))).collect());
            if let Ok(mut guard) = lock.lock() {
                *guard = Some(list.clone());
            }
            list
        }
    }
}

// MARK: - Tool normalization across Claude and agy

pub fn is_bash_tool(name: &str) -> bool {
    matches!(name, "Bash" | "run_command" | "execute_command")
}

pub fn is_edit_tool(name: &str) -> bool {
    matches!(
        name,
        "Edit"
            | "MultiEdit"
            | "Write"
            | "NotebookEdit"
            | "write_to_file"
            | "replace_file_content"
            | "multi_replace_file_content"
            | "write_file"
            | "edit_file"
            | "sed_file"
            | "notebook_edit"
    )
}

pub fn is_read_tool(name: &str) -> bool {
    matches!(
        name,
        "Read"
            | "Grep"
            | "Glob"
            | "LS"
            | "TodoWrite"
            | "WebSearch"
            | "WebFetch"
            | "view_file"
            | "view_file_outline"
            | "view_code_item"
            | "grep_search"
            | "find_by_name"
            | "list_dir"
            | "read_file"
            | "search_web"
            | "read_url_content"
    )
}

pub fn is_question_tool(name: &str) -> bool {
    matches!(name, "AskUserQuestion" | "ask_user_question" | "ask_question")
}

pub fn is_plan_exit_tool(name: &str) -> bool {
    matches!(name, "ExitPlanMode" | "exit_plan_mode")
}

pub fn tool_command(input: &Value) -> Option<&str> {
    input["command"]
        .as_str()
        .or_else(|| input["CommandLine"].as_str())
        .or_else(|| input["cmd"].as_str())
}

pub fn tool_file_path(input: &Value) -> Option<&str> {
    input["file_path"]
        .as_str()
        .or_else(|| input["notebook_path"].as_str())
        .or_else(|| input["TargetFile"].as_str())
        .or_else(|| input["AbsolutePath"].as_str())
        .or_else(|| input["SearchPath"].as_str())
        .or_else(|| input["SearchDirectory"].as_str())
        .or_else(|| input["path"].as_str())
        .or_else(|| input["Path"].as_str())
}

pub fn tool_detail(tool: &str, input: &Value) -> Option<String> {
    let field = |keys: &[&str]| keys.iter().find_map(|k| input[*k].as_str()).map(str::to_string);
    if is_bash_tool(tool) {
        return field(&["command", "CommandLine", "cmd"]);
    }
    if is_edit_tool(tool) || matches!(tool, "Read" | "view_file" | "view_file_outline" | "view_code_item" | "read_file" | "list_dir") {
        return field(&["file_path", "notebook_path", "TargetFile", "AbsolutePath", "Path", "path", "DirectoryPath"]);
    }
    if matches!(tool, "Grep" | "Glob" | "grep_search" | "find_by_name") {
        return field(&["pattern", "Query", "Pattern"]);
    }
    if matches!(tool, "WebFetch" | "read_url_content") {
        return field(&["url", "Url"]);
    }
    if matches!(tool, "WebSearch" | "search_web") {
        return field(&["query", "Query"]);
    }
    if matches!(tool, "Task" | "Agent" | "invoke_subagent") {
        return field(&["description", "Role", "Prompt"]);
    }
    None
}

// MARK: - Transcript resolution & normalized parsing

/// Extracts the latest JSON value matching `accepts` from an agent reply:
/// prefers the last ```` ```json ```` fence, then any ```` ``` ```` fence, then
/// the last balanced top-level `{...}` or `[...]` value.
pub fn extract_json_value<F>(reply: &str, mut accepts: F) -> Option<Value>
where
    F: FnMut(&Value) -> bool,
{
    if let Some(start_tag) = reply.rfind("```json") {
        let start = start_tag + "```json".len();
        if let Some(rel_end) = reply[start..].find("```") {
            if let Ok(v) = serde_json::from_str::<Value>(reply[start..start + rel_end].trim()) {
                if accepts(&v) {
                    return Some(v);
                }
            }
        }
    }
    // Untagged ``` ... ``` fences, newest first.
    let mut search = reply;
    while let Some(end) = search.rfind("```") {
        let before = &search[..end];
        if let Some(open) = before.rfind("```") {
            let inner = before[open + 3..].trim_start_matches(|c: char| !c.is_whitespace() && c != '{' && c != '[');
            if let Ok(v) = serde_json::from_str::<Value>(inner.trim()) {
                if accepts(&v) {
                    return Some(v);
                }
            }
            search = &search[..open];
        } else {
            break;
        }
    }
    // Bare or indented top-level `{...}` / `[...]`, newest first.
    let mut limit = reply.len();
    while let Some(end) = reply[..limit].rfind(['}', ']']) {
        let (open_ch, close_ch) = if reply.as_bytes()[end] == b'}' { ('{', b'}') } else { ('[', b']') };
        let open_byte = open_ch as u8;
        let mut step_to = end;
        for (c, _) in reply[..=end].match_indices(open_ch).rev() {
            let mut depth = 0i32;
            let mut in_str = false;
            let mut escape = false;
            let mut matched_end = None;
            for (rel, b) in reply[c..=end].bytes().enumerate() {
                if in_str {
                    if escape {
                        escape = false;
                    } else if b == b'\\' {
                        escape = true;
                    } else if b == b'"' {
                        in_str = false;
                    }
                    continue;
                }
                if b == b'"' {
                    in_str = true;
                } else if b == open_byte {
                    depth += 1;
                } else if b == close_ch {
                    depth -= 1;
                    if depth == 0 {
                        matched_end = Some(c + rel);
                        break;
                    }
                }
            }
            if matched_end == Some(end) {
                if let Ok(v) = serde_json::from_str::<Value>(&reply[c..=end]) {
                    if accepts(&v) {
                        return Some(v);
                    }
                }
                step_to = c;
                break;
            }
        }
        limit = step_to;
    }
    None
}

/// Resolves the transcript file for a session ID across both Claude and `agy`.
pub fn transcript_path(session_id: &str) -> Option<PathBuf> {
    let upper = session_id.to_uppercase();
    let lower = session_id.to_lowercase();
    let sessions_dir = crate::launch::sessions_dir();

    // 1. Direct path recorded by `agy` hook or mirrored transcript in launch dir.
    let in_launch_dir = |dir: &Path| -> Option<PathBuf> {
        let recorded = dir.join("transcript_path");
        if let Ok(path_str) = std::fs::read_to_string(&recorded) {
            let p = PathBuf::from(path_str.trim());
            if p.exists() {
                return Some(p);
            }
        }
        let mirrored = dir.join("transcript.jsonl");
        mirrored.exists().then_some(mirrored)
    };
    for dir_name in [&upper, session_id, &lower] {
        if let Some(found) = in_launch_dir(&sessions_dir.join(dir_name)) {
            return Some(found);
        }
    }
    // Reopened/resumed remote `agy` sessions query by `agent_id`, while the mirror
    // lives under the launch ID directory whose `agent_id` file matches.
    if let Ok(entries) = std::fs::read_dir(&sessions_dir) {
        for entry in entries.flatten() {
            let dir = entry.path();
            if let Ok(aid) = std::fs::read_to_string(dir.join("agent_id")) {
                if aid.trim().eq_ignore_ascii_case(session_id) {
                    if let Some(found) = in_launch_dir(&dir) {
                        return Some(found);
                    }
                }
            }
        }
    }

    // 3. Plain tab recorded transcript path (`~/.gannin/plain/<key>.transcript`).
    let plain_transcript = crate::paths::app_dir().join("plain").join(format!("{session_id}.transcript"));
    if let Ok(path_str) = std::fs::read_to_string(&plain_transcript) {
        let p = PathBuf::from(path_str.trim());
        if p.exists() {
            return Some(p);
        }
    }

    let home = std::env::var_os("HOME").map(PathBuf::from)?;

    // 4. Claude Code transcript (`~/.claude/projects/*/<id>.jsonl`).
    let projects = home.join(".claude/projects");
    if let Some(found) = std::fs::read_dir(projects)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join(format!("{lower}.jsonl")))
        .find(|p| p.exists())
    {
        return Some(found);
    }

    // 5. Antigravity CLI brain transcript (`~/.gemini/antigravity-cli/brain/<id>/.system_generated/logs/`).
    let brain = home.join(".gemini/antigravity-cli/brain").join(session_id).join(".system_generated/logs");
    for name in ["transcript_full.jsonl", "transcript.jsonl"] {
        let candidate = brain.join(name);
        if candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

#[derive(Clone, Debug)]
pub enum Block {
    Text(String),
    ToolUse { id: String, name: String, input: Value },
    ToolResult { tool_use_id: String, content: String },
}

#[derive(Clone, Debug)]
pub struct TranscriptEntry {
    pub timestamp: Option<chrono::DateTime<chrono::Utc>>,
    pub role: Role,
    pub model: Option<String>,
    pub cwd: String,
    pub input_tokens: i64,
    pub is_plain_prompt: bool,
    pub blocks: Vec<Block>,
}

/// Reads and normalizes both Claude JSONL transcripts and Antigravity
/// `transcript.jsonl` / `transcript_full.jsonl` files into uniform entries.
pub fn read_transcript_entries(path: &Path) -> Option<Vec<TranscriptEntry>> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(
        text.lines()
            .filter_map(|raw| serde_json::from_str::<Value>(raw).ok())
            .filter_map(|v| normalize_entry(&v))
            .collect(),
    )
}

fn strip_user_request_wrapper(s: &str) -> String {
    if let Some(start) = s.find("<USER_REQUEST>") {
        let rest = &s[start + "<USER_REQUEST>".len()..];
        let inner = rest.split("</USER_REQUEST>").next().unwrap_or(rest);
        return inner.trim().to_string();
    }
    s.to_string()
}

fn normalize_entry(v: &Value) -> Option<TranscriptEntry> {
    if v["isMeta"].as_bool() == Some(true) || v["isSidechain"].as_bool() == Some(true) {
        return None;
    }
    let timestamp = v["timestamp"]
        .as_str()
        .or_else(|| v["created_at"].as_str())
        .or_else(|| v["createdAt"].as_str())
        .or_else(|| v["at"].as_str())
        .and_then(|t| t.parse::<chrono::DateTime<chrono::Utc>>().ok());

    let role_str = v["type"]
        .as_str()
        .or_else(|| v["role"].as_str())
        .or_else(|| v["message"]["role"].as_str())
        .or_else(|| v["author"].as_str())
        .unwrap_or("");
    let role = match role_str.to_ascii_lowercase().as_str() {
        "user" | "human" | "user_input" => Role::User,
        "assistant" | "model" | "agent" | "planner_response" => Role::Assistant,
        _ => return None,
    };

    let cwd = v["cwd"].as_str().unwrap_or_default().to_string();
    let message = if v["message"].is_object() { &v["message"] } else { v };
    let model = message["model"]
        .as_str()
        .or_else(|| v["modelName"].as_str())
        .or_else(|| v["model"].as_str())
        .map(str::to_string);

    let usage = &message["usage"];
    let claude_tokens = ["input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens"]
        .iter()
        .filter_map(|k| usage[*k].as_i64())
        .sum::<i64>();
    let agy_top_tokens = ["input_tokens", "cache_read_tokens"]
        .iter()
        .filter_map(|k| v[*k].as_i64())
        .sum::<i64>();
    let agy_tokens = v["usageMetadata"]["promptTokenCount"]
        .as_i64()
        .or_else(|| usage["inputTokens"].as_i64())
        .unwrap_or(agy_top_tokens);
    let input_tokens = if claude_tokens > 0 { claude_tokens } else { agy_tokens };

    let mut blocks = Vec::new();
    let mut is_plain_prompt = false;

    let content = if !message["content"].is_null() {
        &message["content"]
    } else if !message["parts"].is_null() {
        &message["parts"]
    } else if !v["content"].is_null() {
        &v["content"]
    } else {
        &Value::Null
    };

    if let Some(s) = content.as_str() {
        let text = if role == Role::User { strip_user_request_wrapper(s) } else { s.to_string() };
        if !text.is_empty() {
            is_plain_prompt = role == Role::User;
            blocks.push(Block::Text(text));
        }
    } else if let Some(arr) = content.as_array() {
        let mut all_text = true;
        for b in arr {
            if let Some(s) = b.as_str() {
                blocks.push(Block::Text(s.to_string()));
                continue;
            }
            match b["type"].as_str() {
                Some("text") => {
                    blocks.push(Block::Text(b["text"].as_str().unwrap_or_default().to_string()));
                }
                Some("tool_use") | Some("tool_call") => {
                    all_text = false;
                    let name = b["name"].as_str().unwrap_or_default().to_string();
                    let id = b["id"].as_str().unwrap_or_default().to_string();
                    let input = if !b["input"].is_null() { b["input"].clone() } else { b["args"].clone() };
                    blocks.push(Block::ToolUse { id, name, input });
                }
                Some("tool_result") => {
                    all_text = false;
                    blocks.push(Block::ToolResult {
                        tool_use_id: b["tool_use_id"].as_str().or_else(|| b["id"].as_str()).unwrap_or_default().to_string(),
                        content: b["content"].to_string(),
                    });
                }
                _ => {
                    if let Some(text) = b["text"].as_str() {
                        blocks.push(Block::Text(text.to_string()));
                    } else if b["functionCall"].is_object() {
                        all_text = false;
                        let fc = &b["functionCall"];
                        blocks.push(Block::ToolUse {
                            id: fc["id"].as_str().unwrap_or_default().to_string(),
                            name: fc["name"].as_str().unwrap_or_default().to_string(),
                            input: fc["args"].clone(),
                        });
                    } else if b["functionResponse"].is_object() {
                        all_text = false;
                        let fr = &b["functionResponse"];
                        blocks.push(Block::ToolResult {
                            tool_use_id: fr["id"].as_str().unwrap_or_default().to_string(),
                            content: fr["response"].to_string(),
                        });
                    }
                }
            }
        }
        is_plain_prompt = role == Role::User && all_text;
    } else if let Some(text) = v["text"].as_str() {
        is_plain_prompt = role == Role::User;
        blocks.push(Block::Text(text.to_string()));
    }

    // Also inspect top-level `toolCalls` / `tool_calls` arrays if present (e.g., agy transcript lines).
    for key in ["toolCalls", "tool_calls"] {
        if let Some(calls) = v[key].as_array() {
            for tc in calls {
                let name = tc["name"].as_str().unwrap_or_default().to_string();
                if !name.is_empty() {
                    let id = tc["id"].as_str().unwrap_or_default().to_string();
                    let input = if !tc["args"].is_null() { tc["args"].clone() } else { tc["input"].clone() };
                    blocks.push(Block::ToolUse { id, name, input });
                }
            }
        }
    }

    if blocks.is_empty() {
        return None;
    }

    Some(TranscriptEntry {
        timestamp,
        role,
        model,
        cwd,
        input_tokens,
        is_plain_prompt,
        blocks,
    })
}

// MARK: - Antigravity hooks (.agents/hooks.json + agy-hook.py)

/// Generates `.agents/hooks.json` pointing all lifecycle events at `hook_script`.
pub fn agy_hooks_json(hook_script: &str) -> String {
    let cmd = |event: &str| {
        json!({
            "type": "command",
            "command": format!("python3 {} {event}", crate::launch::quote(hook_script)),
            "timeout": 15
        })
    };
    let doc = json!({
        "gannin": {
            "SessionStart": [cmd("SessionStart")],
            "PreInvocation": [cmd("PreInvocation")],
            "PreToolUse": [{ "matcher": "*", "hooks": [cmd("PreToolUse")] }],
            "PostToolUse": [{ "matcher": "*", "hooks": [cmd("PostToolUse")] }],
            "Stop": [cmd("Stop")]
        }
    });
    serde_json::to_string_pretty(&doc).unwrap_or_default()
}

/// Self-contained Python hook handler for `agy` sessions. Normalizes `agy`
/// camelCase hook payloads into the exact state/tool/pr/gate files Gannin reads.
pub fn agy_hook_script(
    session_dir: &Path,
    launch_id: Option<&str>,
    disallow_edits: bool,
    gate: bool,
    gap_minutes: Option<u32>,
    plain_key: Option<&str>,
) -> String {
    let dir_q = serde_json::to_string(&session_dir.to_string_lossy()).unwrap_or_else(|_| "\"\"".into());
    let launch_q = serde_json::to_string(launch_id.unwrap_or("")).unwrap_or_else(|_| "\"\"".into());
    let gap_dir_q = serde_json::to_string(&crate::schedule::gap_dir().to_string_lossy()).unwrap_or_else(|_| "\"\"".into());
    let plain_dir_q = serde_json::to_string(&crate::paths::app_dir().join("plain").to_string_lossy()).unwrap_or_else(|_| "\"\"".into());
    let plain_key_q = serde_json::to_string(plain_key.unwrap_or("")).unwrap_or_else(|_| "\"\"".into());
    let disallow_py = if disallow_edits { "True" } else { "False" };
    let gate_py = if gate { "True" } else { "False" };
    let gap_py = gap_minutes.map(|m| m.to_string()).unwrap_or_else(|| "None".into());

    format!(
        r#"#!/usr/bin/env python3
import json, os, re, subprocess, sys, time

SESSION_DIR = {dir_q}
LAUNCH_ID = {launch_q}
DISALLOW_EDITS = {disallow_py}
GATE = {gate_py}
GAP_MINUTES = {gap_py}
GAP_DIR = {gap_dir_q}
PLAIN_DIR = {plain_dir_q}
PLAIN_KEY = {plain_key_q}

EDIT_TOOLS = {{
    "Edit", "MultiEdit", "Write", "NotebookEdit",
    "write_to_file", "replace_file_content", "multi_replace_file_content",
    "write_file", "edit_file", "sed_file", "notebook_edit",
}}
READ_COMMANDS = {{
    "ls", "cat", "head", "tail", "wc", "rg", "grep", "find", "pwd", "date",
    "which", "echo", "cd", "sort", "uniq", "cut", "tr", "jq", "stat", "file",
    "basename", "dirname", "true", "tree", "read",
}}

def write_if_changed(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    try:
        with open(path, "r", encoding="utf-8") as f:
            if f.read() == text:
                return
    except FileNotFoundError:
        pass
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        f.write(text)
    os.replace(tmp, path)

def write_file(name, text):
    os.makedirs(SESSION_DIR, exist_ok=True)
    path = os.path.join(SESSION_DIR, name)
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        f.write(text)
    os.replace(tmp, path)

def record_meta(payload):
    cid = payload.get("conversationId") or ""
    tpath = payload.get("transcriptPath") or ""
    if PLAIN_KEY:
        if cid:
            write_if_changed(os.path.join(PLAIN_DIR, PLAIN_KEY), cid)
        if tpath:
            write_if_changed(os.path.join(PLAIN_DIR, PLAIN_KEY + ".transcript"), tpath)
    else:
        if cid:
            write_if_changed(os.path.join(SESSION_DIR, "agent_id"), cid)
        if tpath:
            write_if_changed(os.path.join(SESSION_DIR, "transcript_path"), tpath)
        started = os.path.join(SESSION_DIR, "started")
        if not os.path.exists(started):
            write_if_changed(started, "")

def write_state(val):
    if PLAIN_KEY:
        os.makedirs(PLAIN_DIR, exist_ok=True)
        with open(os.path.join(PLAIN_DIR, PLAIN_KEY + ".state"), "w", encoding="utf-8") as f:
            f.write(val)
    else:
        write_file("state", val)

def is_read_only_command(cmd):
    if not cmd or any(x in cmd for x in ("`", "\n", "$(", "<(", ">(")):
        return False
    cleaned = cmd.replace("2>&1", " ").replace("2>/dev/null", " ").replace("&>/dev/null", " ").replace(">/dev/null", " ")
    if ">" in cleaned or "<" in cleaned:
        return False
    parts = [p.strip() for p in re.split(r"[;&|]+", cleaned) if p.strip()]
    if not parts:
        return False
    for part in parts:
        words = part.split()
        if not words:
            return False
        if any(w.startswith(("--output", "--pre", "-exec", "-ok", "-fprint", "-fls")) or w in ("-delete", "-f", "--follow", "--in-place") for w in words):
            return False
        if words[0] == "rtk":
            words = words[1:]
        if not words:
            return False
        prog = words[0]
        if prog in READ_COMMANDS:
            continue
        if prog == "git":
            rest = words[3:] if len(words) >= 3 and words[1] == "-C" else words[1:]
            if rest and rest[0] in ("status", "log", "diff", "show", "rev-parse", "ls-files", "blame", "grep"):
                continue
            return False
        if prog == "gh":
            if len(words) >= 3 and words[1] in ("pr", "issue", "run", "repo", "release") and words[2] in ("view", "list", "diff", "checks", "status"):
                continue
            if len(words) >= 2 and words[1] in ("search", "api"):
                if words[1] == "api" and any(w in ("POST", "PUT", "PATCH", "DELETE") for w in words[2:]) and "graphql" not in " ".join(words[2:]):
                    return False
                continue
            return False
        return False
    return True

def normalize_args(args):
    if not isinstance(args, dict):
        return {{}}
    out = dict(args)
    if "CommandLine" in out and "command" not in out:
        out["command"] = out["CommandLine"]
    for k in ("TargetFile", "AbsolutePath", "SearchPath", "Path"):
        if k in out and "file_path" not in out:
            out["file_path"] = out[k]
    return out

PR_URL = r"https://github\.com/[^\"'\\\s]+/pull/[0-9]+"
PENDING = os.path.join(SESSION_DIR, "pr-pending")

def opens_pr(name, cmd):
    """Whether a tool call opens a pull request: gh pr create, an MCP
    create_pull_request, or a gh api write to /pulls (not a read of one,
    whose output names other PRs)."""
    if "create_pull_request" in name:
        return True
    if name not in ("run_command", "execute_command", "Bash"):
        return False
    if re.search(r"gh\s+pr\s+create", cmd):
        return True
    for part in re.findall(r"gh api [^&;|]*", cmd):
        if re.search(r"/pulls([\s'\"]|$)", part) and re.search(r"(-X ?|--method[ =])POST|\s(-[fF]|--field|--raw-field|--input)[ =]", part) and not re.search(r"(-X ?|--method[ =])GET", part):
            return True
    return False

def add_prs(urls):
    pr_file = os.path.join(SESSION_DIR, "pr")
    existing = set()
    if os.path.exists(pr_file):
        existing = {{l.strip() for l in open(pr_file, encoding="utf-8") if l.strip()}}
    for url in urls:
        if url not in existing:
            existing.add(url)
            with open(pr_file, "a", encoding="utf-8") as f:
                f.write(url + "\n")
            try:
                with open("/dev/tty", "w") as tty:
                    tty.write(f"\033]7777;pr:{{url}}\007")
            except Exception:
                pass

def prs_from_transcript(payload, since):
    """The PRs in the output of each PR-opening call since `since` (an ISO
    time), read from agy's transcript, and whether any is still running.
    The hook's own payload can lack the output: a command past its
    WaitMsBeforeAsync carries on in the background and prints the URL later."""
    tpath = payload.get("transcriptPath") or ""
    if not tpath:
        try:
            tpath = open(os.path.join(SESSION_DIR, "transcript_path"), encoding="utf-8").read().strip()
        except Exception:
            return [], True
    try:
        entries = [json.loads(l) for l in open(tpath, encoding="utf-8") if l.strip()]
    except Exception:
        return [], True
    urls, running = [], False
    for i, e in enumerate(entries):
        calls = e.get("tool_calls") or []
        if not calls or (e.get("created_at") or "") < since:
            continue
        # The calls' outputs follow in order, up to the next model turn.
        outputs = []
        for o in entries[i + 1:]:
            if o.get("tool_calls") or o.get("type") == "PLANNER_RESPONSE":
                break
            outputs.append(o.get("content") or "")
        for j, c in enumerate(calls):
            args = normalize_args(c.get("args") or {{}})
            if not opens_pr(c.get("name") or "", args.get("command") or ""):
                continue
            out = outputs[j] if j < len(outputs) else ""
            if "exited with code" not in out and "create_pull_request" not in (c.get("name") or ""):
                running = True
            urls.extend(u for u in re.findall(PR_URL, out) if u not in urls)
    return urls, running

def check_pending(payload):
    try:
        started = float(open(PENDING, encoding="utf-8").read().strip())
    except Exception:
        return
    since = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(started - 60))
    urls, running = prs_from_transcript(payload, since)
    add_prs(urls)
    if not running or time.time() - started > 30 * 60:
        try:
            os.remove(PENDING)
        except FileNotFoundError:
            pass

def main():
    event = sys.argv[1] if len(sys.argv) > 1 else ""
    try:
        payload = json.load(sys.stdin)
    except Exception:
        payload = {{}}

    record_meta(payload)
    if not PLAIN_KEY and os.path.exists(PENDING):
        try:
            check_pending(payload)
        except Exception:
            pass

    if event == "SessionStart":
        write_state("idle")
        print("{{}}")
        return

    if event == "PreInvocation":
        write_state("working")
        print("{{}}")
        return

    if event == "Stop":
        write_state("idle")
        print("{{}}")
        return

    tc = payload.get("toolCall") or {{}}
    name = tc.get("name") or ""
    args = normalize_args(tc.get("args") or {{}})
    cmd = args.get("command") or ""

    if event == "PreToolUse":
        if name in ("AskUserQuestion", "ask_user_question", "ask_question", "ask_permission", "ask_custom_permission"):
            write_state("needs-you")
        else:
            write_state("working")
        if not PLAIN_KEY:
            write_file("tool.json", json.dumps({{"tool_name": name, "tool_input": args}}))

        if DISALLOW_EDITS:
            if name in EDIT_TOOLS:
                print(json.dumps({{"decision": "deny", "reason": "This session is read-only; edits are disallowed."}}))
                return
            if name in ("run_command", "execute_command", "Bash") and not is_read_only_command(cmd):
                print(json.dumps({{"decision": "deny", "reason": "This review session is read-only; mutating shell commands are disallowed."}}))
                return

        if GATE and name in ("run_command", "execute_command", "Bash"):
            if re.search(r"(git(\s+-C\s+\S+)?\s+push|gh\s+pr\s+create|gh\s+pr\s+ready)", cmd):
                cwd = payload.get("cwd") or os.getcwd()
                m = re.search(r"git\s+-C\s+([^\s\"']+)\s+push", cmd) or re.search(r"cd\s+([^&;\"'\s]+)\s*&&", cmd)
                if m:
                    sub = m.group(1)
                    cwd = sub if os.path.isabs(sub) else os.path.join(cwd, sub)
                sha = ""
                try:
                    # The repository's top level, then its commit.
                    top, sha = subprocess.check_output(["git", "-C", cwd, "rev-parse", "--show-toplevel", "HEAD"], stderr=subprocess.DEVNULL, text=True).split("\n")[:2]
                    cwd = top or cwd
                except Exception:
                    pass
                gate_dir = os.path.join(SESSION_DIR, "gate")
                os.makedirs(gate_dir, exist_ok=True)
                clear_file = os.path.join(gate_dir, "clear")
                cleared = set()
                if os.path.exists(clear_file):
                    with open(clear_file, encoding="utf-8") as f:
                        cleared = {{l.strip() for l in f if l.strip()}}
                if not (sha and sha in cleared):
                    # A file of its own in gate/requests, named by its token,
                    # as the shell hook (work_flow::GATE_SCRIPT) writes one:
                    # calls held at the same moment can't replace each
                    # other's. Written under a dot name, which
                    # work_flow::pending_requests skips, and moved into place.
                    req_dir = os.path.join(gate_dir, "requests")
                    os.makedirs(req_dir, exist_ok=True)
                    base = f"{{int(time.time())}}-{{os.getpid()}}"
                    token, n = base, 0
                    while os.path.exists(os.path.join(req_dir, token)):
                        n += 1
                        token = f"{{base}}-{{n}}"
                    req_tmp = os.path.join(req_dir, "." + token)
                    with open(req_tmp, "w", encoding="utf-8") as f:
                        f.write(f"{{token}}\n{{cwd}}\n{{sha}}\n")
                    os.replace(req_tmp, os.path.join(req_dir, token))
                    short = sha[:7] if sha else "HEAD"
                    reason = f"Gannin checks each commit on this Mac before it is pushed or a pull request opened, and has started on {{short}}. Its findings will be sent to you here: wait for them without pushing, deal with them, then push again."
                    print(json.dumps({{"decision": "deny", "reason": reason}}))
                    return

        if GAP_MINUTES is not None and LAUNCH_ID and name in ("run_command", "execute_command", "Bash") and "gh pr create" in cmd:
            req_dir = os.path.join(GAP_DIR, "requests")
            allow_dir = os.path.join(GAP_DIR, "allow")
            os.makedirs(req_dir, exist_ok=True)
            os.makedirs(allow_dir, exist_ok=True)
            now = int(time.time())
            last_file = os.path.join(GAP_DIR, "last")
            try:
                last = int(open(last_file, encoding="utf-8").read().strip())
            except Exception:
                last = 0
            allow_file = os.path.join(allow_dir, LAUNCH_ID)
            if os.path.exists(allow_file) or (now - last) >= GAP_MINUTES * 60:
                for p in (allow_file, os.path.join(req_dir, LAUNCH_ID)):
                    try:
                        os.remove(p)
                    except FileNotFoundError:
                        pass
                with open(last_file, "w", encoding="utf-8") as f:
                    f.write(str(now))
            else:
                with open(os.path.join(req_dir, LAUNCH_ID), "w", encoding="utf-8") as f:
                    f.write(str(now))
                reason = f"Gannin spaces unattended pull requests {{GAP_MINUTES}} minutes apart, and another opened recently. Wait without opening this one: Gannin will tell you here when to go ahead."
                print(json.dumps({{"decision": "deny", "reason": reason}}))
                return

        print(json.dumps({{"decision": "allow"}}))
        return

    if event == "PostToolUse":
        write_state("working")
        if not PLAIN_KEY:
            if name in EDIT_TOOLS or name in ("run_command", "execute_command", "Bash"):
                write_file("changed", f"{{int(time.time())}}-{{os.getpid()}}")
            if opens_pr(name, cmd):
                add_prs(re.findall(PR_URL, json.dumps(payload).replace("\\r", " ").replace("\\n", " ")))
                # And from the transcript, now and on later events until
                # the call's output is complete.
                if not os.path.exists(PENDING):
                    write_file("pr-pending", str(time.time()))
                try:
                    check_pending(payload)
                except Exception:
                    pass
        print("{{}}")
        return

    print("{{}}")

if __name__ == "__main__":
    main()
"#
    )
}

/// The plain tabs' hook: what `ensure_plain_agy_hook` installs. Writes to
/// `~/.gannin/plain` on whichever machine the tab's agy runs.
fn plain_agy_hook_script() -> String {
    format!(
        r#"#!/usr/bin/env python3
import json, os, sys

event = sys.argv[1] if len(sys.argv) > 1 else ""
KEY = os.environ.get("GANNIN_PLAIN_KEY", "").strip()
if not KEY:
    print(json.dumps({{"decision": "allow"}}) if event == "PreToolUse" else "{{}}")
    raise SystemExit(0)

PLAIN_DIR = os.path.expanduser("~/.gannin/plain")
try:
    payload = json.load(sys.stdin)
except Exception:
    payload = {{}}

def write(suffix, text):
    os.makedirs(PLAIN_DIR, exist_ok=True)
    path = os.path.join(PLAIN_DIR, KEY + suffix)
    try:
        with open(path, "r", encoding="utf-8") as f:
            if f.read() == text:
                return
    except FileNotFoundError:
        pass
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        f.write(text)
    os.replace(tmp, path)

cid = payload.get("conversationId") or ""
tpath = payload.get("transcriptPath") or ""
if cid:
    write("", cid)
if tpath:
    write(".transcript", tpath)

if event == "SessionStart":
    write(".state", "idle")
elif event == "PreInvocation":
    write(".state", "working")
elif event == "PreToolUse":
    name = ((payload.get("toolCall") or {{}}).get("name")) or ""
    if name in ("AskUserQuestion", "ask_user_question", "ask_question", "ask_permission", "ask_custom_permission"):
        write(".state", "needs-you")
    else:
        write(".state", "working")
elif event == "PostToolUse":
    write(".state", "working")
elif event == "Stop":
    write(".state", "idle")

print(json.dumps({{"decision": "allow"}}) if event == "PreToolUse" else "{{}}")
"#
    )
}

/// A shell command installing the plain tabs' hook where it runs, as
/// `ensure_plain_agy_hook` does on this Mac. A plain tab on a server runs
/// agy there, whose plugins are the server's own: without this it never
/// records its conversation, so every reopen started a new one.
pub fn plain_agy_hook_install_shell() -> String {
    use base64::Engine;
    let literal = |text: &str| serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into());
    let plugin = serde_json::to_string_pretty(&json!({ "name": "gannin-plain", "description": "Captures session state and conversation IDs for Gannin plain Antigravity tabs." })).unwrap_or_default();
    let script = base64::engine::general_purpose::STANDARD.encode(plain_agy_hook_script());
    let installer = format!(
        r#"import base64, json, os
d = os.path.expanduser("~/.gemini/config/plugins/gannin-plain")
os.makedirs(d, exist_ok=True)
hook = os.path.join(d, "hook.py")
def put(path, text, executable=False):
    try:
        if open(path, encoding="utf-8").read() == text:
            return
    except Exception:
        pass
    with open(path, "w", encoding="utf-8") as f:
        f.write(text)
    if executable:
        os.chmod(path, 0o755)
put(os.path.join(d, "plugin.json"), {plugin})
put(os.path.join(d, "hooks.json"), {hooks}.replace("@@HOOK@@", json.dumps(hook)[1:-1]))
put(hook, base64.b64decode({script}).decode("utf-8"), True)
"#,
        plugin = literal(&plugin),
        hooks = literal(&agy_hooks_json("@@HOOK@@")),
        script = literal(&script),
    );
    let encoded = base64::engine::general_purpose::STANDARD.encode(installer);
    format!("python3 -c \"$(echo {encoded} | base64 -d)\" >/dev/null 2>&1 || true")
}

/// Installs a lightweight Antigravity plugin under `~/.gemini/config/plugins/gannin-plain`
/// so plain `agy` terminal tabs record `conversationId`, `transcriptPath`, and
/// `state` into `~/.gannin/plain/<key>` without touching the workspace's git tree.
/// Outside Gannin plain tabs (`GANNIN_PLAIN_KEY` unset), the hook exits immediately.
pub fn ensure_plain_agy_hook() {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return };
    let plugin_dir = home.join(".gemini/config/plugins/gannin-plain");
    let _ = std::fs::create_dir_all(&plugin_dir);
    let plugin_json = serde_json::json!({
        "name": "gannin-plain",
        "description": "Captures session state and conversation IDs for Gannin plain Antigravity tabs."
    });
    let hook_path = plugin_dir.join("hook.py");
    let hooks_json = agy_hooks_json(&hook_path.to_string_lossy());
    let script = plain_agy_hook_script();
    let write_if_changed = |path: &Path, content: &str, executable: bool| {
        if std::fs::read_to_string(path).ok().as_deref() != Some(content) {
            let _ = std::fs::write(path, content);
        }
        if executable {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
            }
        }
    };
    write_if_changed(&plugin_dir.join("plugin.json"), &serde_json::to_string_pretty(&plugin_json).unwrap_or_default(), false);
    write_if_changed(&plugin_dir.join("hooks.json"), &hooks_json, false);
    write_if_changed(&hook_path, &script, true);
}

/// Shell command ensuring each path argument in `paths_args` (e.g., `"$folder" "$harness"`)
/// is recorded in `~/.gemini/antigravity-cli/settings.json`'s `trustedWorkspaces`
/// so `agy` doesn't pause on an interactive workspace-trust prompt in new worktrees.
pub fn agy_trust_shell(paths_args: &str) -> String {
    format!(
        r#"python3 -c 'import fcntl,json,os,sys
p=os.path.expanduser("~/.gemini/antigravity-cli/settings.json")
os.makedirs(os.path.dirname(p),exist_ok=True)
lk=open(p+".lock","w")
fcntl.flock(lk,fcntl.LOCK_EX)
try: d=json.load(open(p,encoding="utf-8"))
except Exception: d={{}}
if not isinstance(d,dict): d={{}}
tw=d.get("trustedWorkspaces")
if not isinstance(tw,list): tw=[]
changed=False
for a in sys.argv[1:]:
 for x in (os.path.abspath(a),os.path.realpath(a)):
  if x and x not in tw: tw.append(x); changed=True
if changed:
 d["trustedWorkspaces"]=tw
 tmp=f"{{p}}.{{os.getpid()}}.tmp"
 with os.fdopen(os.open(tmp,os.O_WRONLY|os.O_CREAT|os.O_TRUNC,0o600),"w",encoding="utf-8") as f: json.dump(d,f,indent=2)
 os.replace(tmp,p)' {paths_args} >/dev/null 2>&1 || true"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_agy_hook_installs_anywhere() {
        let home = std::env::temp_dir().join(format!("gannin-plain-hook-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let status = std::process::Command::new("sh").arg("-c").arg(plain_agy_hook_install_shell()).env("HOME", &home).status().unwrap();
        assert!(status.success());
        let dir = home.join(".gemini/config/plugins/gannin-plain");
        let hooks = std::fs::read_to_string(dir.join("hooks.json")).unwrap();
        assert!(hooks.contains(&format!("python3 '{}' SessionStart", dir.join("hook.py").display())), "{hooks}");
        let hook = std::fs::read_to_string(dir.join("hook.py")).unwrap();
        assert!(hook.contains("os.path.expanduser(\"~/.gannin/plain\")"));
        // The hook records a conversation under the tab's key.
        let mut child = std::process::Command::new("python3").arg(dir.join("hook.py")).arg("SessionStart").env("HOME", &home).env("GANNIN_PLAIN_KEY", "k1").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn().unwrap();
        use std::io::Write;
        child.stdin.take().unwrap().write_all(br#"{"conversationId":"conv-9"}"#).unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(std::fs::read_to_string(home.join(".gannin/plain/k1")).unwrap(), "conv-9");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn parses_agy_models_output() {
        let sample = "\r⠋ Fetching available models...\r\x1b[K  gemini-4-hydrogen-high   Gemini 4 Hydrogen (High)\n  gemini-3.8-flash-high    Gemini 3.8 Flash (High)\n";
        let list = parse_agy_models(sample);
        assert_eq!(list[0], ("Antigravity's default".to_string(), None));
        assert_eq!(list[1], ("Gemini 4 Hydrogen (High)".to_string(), Some("gemini-4-hydrogen-high".to_string())));
        assert_eq!(list[2], ("Gemini 3.8 Flash (High)".to_string(), Some("gemini-3.8-flash-high".to_string())));
    }

    #[test]
    fn normalizes_claude_and_agy_transcripts() {
        let claude = serde_json::json!({
            "type": "assistant",
            "timestamp": "2026-11-29T18:00:00Z",
            "message": {
                "model": "claude-sonnet-5-5",
                "usage": { "input_tokens": 1200 },
                "content": [{ "type": "tool_use", "id": "t1", "name": "Bash", "input": { "command": "git status" } }]
            }
        });
        let agy_user = serde_json::json!({
            "type": "USER_INPUT",
            "created_at": "2026-11-29T18:00:30Z",
            "content": "<USER_REQUEST>\nFix the bug\n</USER_REQUEST>\n<ADDITIONAL_METADATA>ignored</ADDITIONAL_METADATA>"
        });
        let agy = serde_json::json!({
            "type": "PLANNER_RESPONSE",
            "created_at": "2026-11-29T18:01:00Z",
            "model": "gemini-4-hydrogen-high",
            "input_tokens": 3400,
            "cache_read_tokens": 200,
            "tool_calls": [{ "id": "t2", "name": "run_command", "args": { "CommandLine": "cargo test" } }]
        });
        let e1 = normalize_entry(&claude).unwrap();
        assert_eq!(e1.role, Role::Assistant);
        assert_eq!(e1.input_tokens, 1200);
        let eu = normalize_entry(&agy_user).unwrap();
        assert_eq!(eu.role, Role::User);
        assert!(eu.is_plain_prompt);
        match &eu.blocks[0] {
            Block::Text(t) => assert_eq!(t, "Fix the bug"),
            other => panic!("unexpected block: {other:?}"),
        }
        let e2 = normalize_entry(&agy).unwrap();
        assert_eq!(e2.role, Role::Assistant);
        assert_eq!(e2.model.as_deref(), Some("gemini-4-hydrogen-high"));
        assert_eq!(e2.input_tokens, 3600);
        match &e2.blocks[0] {
            Block::ToolUse { name, input, .. } => {
                assert_eq!(name, "run_command");
                assert_eq!(tool_command(input), Some("cargo test"));
            }
            other => panic!("unexpected block: {other:?}"),
        }
    }

    #[test]
    fn provider_serde_defaults_to_claude() {
        #[derive(Deserialize)]
        struct Legacy {
            #[serde(default)]
            provider: Provider,
        }
        let old: Legacy = serde_json::from_str("{}").unwrap();
        assert_eq!(old.provider, Provider::Claude);
        let agy: Legacy = serde_json::from_str(r#"{"provider":"agy"}"#).unwrap();
        assert_eq!(agy.provider, Provider::Agy);
    }

    #[test]
    fn agy_hook_allows_reads_and_records_meta_outside_session_start() {
        let dir = std::env::temp_dir().join(format!("gannin-agy-hook-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script_path = dir.join("agy-hook.py");
        std::fs::write(&script_path, agy_hook_script(&dir, None, true, false, None, None)).unwrap();

        let run = |event: &str, payload: serde_json::Value| -> serde_json::Value {
            use std::io::Write;
            let mut child = std::process::Command::new("python3")
                .arg(&script_path)
                .arg(event)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.as_mut().unwrap().write_all(payload.to_string().as_bytes()).unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success());
            serde_json::from_slice(&out.stdout).unwrap()
        };

        // Even if SessionStart never ran, PreToolUse captures conversationId & transcriptPath and outputs decision=allow.
        let res = run(
            "PreToolUse",
            serde_json::json!({
                "conversationId": "conv-123",
                "transcriptPath": "/tmp/transcript_full.jsonl",
                "toolCall": { "name": "read_file", "args": { "Path": "README.md" } }
            }),
        );
        assert_eq!(res["decision"].as_str(), Some("allow"));
        assert_eq!(std::fs::read_to_string(dir.join("agent_id")).unwrap(), "conv-123");
        assert_eq!(std::fs::read_to_string(dir.join("transcript_path")).unwrap(), "/tmp/transcript_full.jsonl");
        assert!(dir.join("started").exists());

        // Edit tools and non-read-only commands are hard-denied so reviews stay self-serve.
        let denied = run(
            "PreToolUse",
            serde_json::json!({
                "conversationId": "conv-123",
                "toolCall": { "name": "write_to_file", "args": { "TargetFile": "foo.rs" } }
            }),
        );
        assert_eq!(denied["decision"].as_str(), Some("deny"));
        let denied_cmd = run(
            "PreToolUse",
            serde_json::json!({
                "conversationId": "conv-123",
                "toolCall": { "name": "run_command", "args": { "CommandLine": "rm -rf foo" } }
            }),
        );
        assert_eq!(denied_cmd["decision"].as_str(), Some("deny"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agy_hook_finds_prs_its_payload_lacks() {
        let dir = std::env::temp_dir().join(format!("gannin-agy-pr-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script_path = dir.join("agy-hook.py");
        std::fs::write(&script_path, agy_hook_script(&dir, None, false, false, None, None)).unwrap();
        let transcript = dir.join("transcript.jsonl");
        let run = |event: &str, payload: serde_json::Value| {
            use std::io::Write;
            let mut child = std::process::Command::new("python3").arg(&script_path).arg(event).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn().unwrap();
            child.stdin.as_mut().unwrap().write_all(payload.to_string().as_bytes()).unwrap();
            assert!(child.wait().unwrap().success());
        };
        let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let create = serde_json::json!({ "name": "run_command", "args": { "CommandLine": "cd clients && gh pr create --title T --body B", "WaitMsBeforeAsync": 10000 } });
        let read = serde_json::json!({ "name": "run_command", "args": { "CommandLine": "gh api repos/o/r/pulls/9/comments" } });
        let planner = serde_json::json!({ "type": "PLANNER_RESPONSE", "created_at": now, "tool_calls": [read, create] });
        let output = |text: &str| serde_json::json!({ "type": "GENERIC", "created_at": now, "content": text }).to_string();
        let write = |second: &str| std::fs::write(&transcript, format!("{planner}\n{}\n{}\n", output("Command exited with code 0.\n\nCommand output:\nhttps://github.com/o/r/pull/9\r\n"), output(second))).unwrap();
        let payload = |call: &serde_json::Value| serde_json::json!({ "transcriptPath": transcript, "toolCall": call, "result": "Tool is running as a background command" });

        // The read names a PR without opening one.
        write("Tool is running as a background command.\nWorking...\r\n");
        run("PostToolUse", payload(&read));
        assert!(!dir.join("pr").exists());
        // The create went to the background before printing its URL.
        run("PostToolUse", payload(&create));
        assert!(!dir.join("pr").exists());
        assert!(dir.join("pr-pending").exists());
        // It finishes; the next event reads the URL from the transcript.
        write("Command exited with code 0.\n\nCommand output:\nWorking...\r\nhttps://github.com/o/r/pull/12\r\n");
        run("Stop", serde_json::json!({ "transcriptPath": transcript }));
        assert_eq!(std::fs::read_to_string(dir.join("pr")).unwrap(), "https://github.com/o/r/pull/12\n");
        assert!(!dir.join("pr-pending").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agy_hook_holds_each_push_with_a_request_of_its_own() {
        let dir = std::env::temp_dir().join(format!("gannin-agy-gate-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        std::fs::create_dir_all(repo.join("sub")).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git").arg("-C").arg(&repo).args(["-c", "user.name=T", "-c", "user.email=t@example.com"]).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1").output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        git(&["init", "-q"]);
        git(&["commit", "-q", "--allow-empty", "-m", "one"]);
        let sha = git(&["rev-parse", "HEAD"]);
        let top = git(&["rev-parse", "--show-toplevel"]);
        let script_path = dir.join("agy-hook.py");
        std::fs::write(&script_path, agy_hook_script(&dir, None, false, true, None, None)).unwrap();
        let push = || -> serde_json::Value {
            use std::io::Write;
            let payload = serde_json::json!({ "cwd": repo.join("sub"), "toolCall": { "name": "run_command", "args": { "CommandLine": "git push" } } });
            let mut child = std::process::Command::new("python3").arg(&script_path).arg("PreToolUse").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
            child.stdin.as_mut().unwrap().write_all(payload.to_string().as_bytes()).unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success());
            serde_json::from_slice(&out.stdout).unwrap()
        };
        let requests = dir.join("gate").join("requests");
        let names = || -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(&requests).map(|e| e.map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
            names.sort();
            names
        };

        // Two pushes held one after the other each leave a whole request,
        // for the repository's top level, and neither replaces the other.
        assert_eq!(push()["decision"].as_str(), Some("deny"));
        assert_eq!(push()["decision"].as_str(), Some("deny"));
        let held = names();
        assert_eq!(held.len(), 2, "{held:?}");
        for name in &held {
            assert!(crate::work_flow::is_request_name(name), "{name}");
            assert_eq!(std::fs::read_to_string(requests.join(name)).unwrap(), format!("{name}\n{top}\n{sha}\n"));
        }
        let read = crate::work_flow::pending_requests(&dir);
        assert_eq!(read.iter().map(|r| r.token.clone()).collect::<Vec<_>>(), held);

        // A cleared commit goes through and asks for nothing.
        std::fs::write(dir.join("gate").join("clear"), format!("{sha}\n")).unwrap();
        assert_eq!(push()["decision"].as_str(), Some("allow"));
        assert_eq!(names(), held);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agy_trust_shell_adds_paths_preserving_settings() {
        let base = std::env::temp_dir().join(format!("gannin-agy-trust-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let cfg_dir = base.join(".gemini/antigravity-cli");
        let work = base.join("harness/.worktrees/review-1");
        std::fs::create_dir_all(&cfg_dir).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        let settings_path = cfg_dir.join("settings.json");
        std::fs::write(&settings_path, r#"{"colorScheme":"dark","trustedWorkspaces":["/Users/existing"]}"#).unwrap();

        let cmd = agy_trust_shell(r#""$WORK" "$HARNESS""#);
        let status = std::process::Command::new("bash")
            .args(["-c", &cmd])
            .env("HOME", &base)
            .env("WORK", &work)
            .env("HARNESS", base.join("harness"))
            .status()
            .unwrap();
        assert!(status.success());

        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(saved["colorScheme"].as_str(), Some("dark"));
        let tw: Vec<&str> = saved["trustedWorkspaces"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
        assert!(tw.contains(&"/Users/existing"));
        let canon_work = std::fs::canonicalize(&work).unwrap();
        assert!(tw.iter().any(|p| p == &work.to_string_lossy() || p == &canon_work.to_string_lossy()));

        let _ = std::fs::remove_dir_all(&base);
    }
}
