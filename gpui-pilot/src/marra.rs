//! Marra's engine: one headless claude kept running, spoken to in
//! stream-json on its stdin and heard on its stdout (docs/marra.md).
//!
//! - Gannin answers claude's permission requests itself (`--permission-prompt-tool
//!   stdio`: a `can_use_tool` control request, answered with a control
//!   response): read-only tools go straight through, the rest wait on a card.
//! - One conversation, resumed after a relaunch (`--resume`), its id and
//!   settings in `~/.gannin/marra/state.json`; the chat as shown is Gannin's
//!   own log beside it (`chat.jsonl`), so nothing depends on reading
//!   claude's transcript format.
//! - `/compact` goes as an ordinary message; New conversation starts a new
//!   session id.
//! - The process starts on the first message, not with the app, and starts
//!   again (resuming) if it has gone.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Marra's folder: claude's working directory (so `--resume` finds the
/// conversation) and Gannin's state and chat log.
pub fn dir() -> PathBuf {
    crate::paths::app_dir().join("marra")
}

/// What's kept between launches.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Saved {
    /// Active CLI provider for Marra.
    #[serde(default)]
    pub provider: crate::agent::Provider,
    /// Legacy Claude conversation ID (kept for backwards compatibility).
    #[serde(default)]
    pub session: Option<String>,
    /// Conversation IDs keyed by provider so switching providers never loses either.
    #[serde(default)]
    pub sessions: HashMap<crate::agent::Provider, String>,
    /// Legacy Claude `--model` (kept for backwards compatibility).
    #[serde(default)]
    pub model: Option<String>,
    /// Selected model keyed by provider.
    #[serde(default)]
    pub models: HashMap<crate::agent::Provider, String>,
    /// Tools allowed for good with Allow always: a tool name, or for Bash
    /// `Bash(<program>)`.
    #[serde(default)]
    pub always: Vec<String>,
    /// Whether Marra floats above other apps or docks into a Gannin window.
    #[serde(default)]
    pub docked: bool,
    /// Its own window as an ordinary one, not kept above other apps and
    /// on every Space.
    #[serde(default)]
    pub not_on_top: bool,
    /// Focus: everything but blocked items is held.
    #[serde(default)]
    pub focus: bool,
    /// Threads pinned, muted, and when each was last read (thread id to
    /// RFC 3339), for the thread list.
    #[serde(default)]
    pub pinned: Vec<String>,
    #[serde(default)]
    pub muted: Vec<String>,
    #[serde(default)]
    pub read: std::collections::HashMap<String, String>,
    /// Reminders set with Remind me: item key to when it comes back
    /// (RFC 3339), or "ci" for when CI passes.
    #[serde(default)]
    pub snoozed: std::collections::HashMap<String, String>,
    /// Items dismissed with Dismiss: never shown again.
    #[serde(default)]
    pub dismissed: Vec<String>,
    /// Phone access: the HTTP API on the local network.
    #[serde(default)]
    pub api: bool,
    /// Summaries of what a session did (Summarise) turned off.
    #[serde(default)]
    pub summaries_off: bool,
    /// The model summaries use; None is Haiku.
    #[serde(default)]
    pub summary_model: Option<String>,
}

impl Saved {
    pub fn load() -> Self {
        std::fs::read(dir().join("state.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn session_for(&self, provider: crate::agent::Provider) -> Option<String> {
        self.sessions.get(&provider).cloned().or_else(|| (provider == crate::agent::Provider::Claude).then(|| self.session.clone()).flatten())
    }

    pub fn set_session_for(&mut self, provider: crate::agent::Provider, id: Option<String>) {
        match id.clone() {
            Some(v) => {
                self.sessions.insert(provider, v);
            }
            None => {
                self.sessions.remove(&provider);
            }
        }
        if provider == crate::agent::Provider::Claude {
            self.session = id;
        }
    }

    pub fn model_for(&self, provider: crate::agent::Provider) -> Option<String> {
        self.models.get(&provider).cloned().or_else(|| (provider == crate::agent::Provider::Claude).then(|| self.model.clone()).flatten())
    }

    pub fn set_model_for(&mut self, provider: crate::agent::Provider, model: Option<String>) {
        match model.clone() {
            Some(v) => {
                self.models.insert(provider, v);
            }
            None => {
                self.models.remove(&provider);
            }
        }
        if provider == crate::agent::Provider::Claude {
            self.model = model;
        }
    }

    pub fn save(&self) {
        let _ = std::fs::create_dir_all(dir());
        if let Ok(bytes) = serde_json::to_vec_pretty(self) {
            let path = dir().join("state.json");
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, bytes).is_ok() {
                let _ = std::fs::rename(tmp, path);
            }
        }
    }
}

/// A line of Main's chat, as shown and as logged.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Entry {
    You { text: String, at: String },
    Marra { text: String, at: String },
    /// A tool Marra used: its name and what it was given, in a line.
    Tool { id: String, name: String, summary: String, #[serde(default)] failed: bool },
    /// A permission claude asked for; `answer` once decided.
    Permission { request: String, tool: String, summary: String, #[serde(default)] answer: Option<String> },
    /// Small centred text: compacted, a new conversation, an error.
    Event { text: String, at: String },
    /// A worker's reply under the contract: the point in a bubble, the
    /// body folded under it.
    Reply { point: String, body: String, at: String },
    /// Gannin answering from its own state (an instant command), no model call.
    Note { text: String, at: String },
}

impl Entry {
    /// The line a thread list shows for it, if it has one.
    pub fn line(&self) -> Option<String> {
        match self {
            Entry::You { text, .. } => Some(format!("You: {}", text.lines().next().unwrap_or_default())),
            Entry::Marra { text, .. } | Entry::Note { text, .. } => text.lines().find(|l| !l.trim().is_empty()).map(|l| l.trim_start_matches('#').trim().to_string()),
            Entry::Reply { point, .. } => Some(point.clone()),
            Entry::Permission { summary, answer: None, .. } => Some(format!("Wants to use {summary}")),
            _ => None,
        }
    }

    pub fn at(&self) -> Option<&str> {
        match self {
            Entry::You { at, .. } | Entry::Marra { at, .. } | Entry::Event { at, .. } | Entry::Reply { at, .. } | Entry::Note { at, .. } => Some(at),
            _ => None,
        }
    }
}

pub fn now() -> String {
    chrono::Local::now().to_rfc3339()
}

pub fn load_chat(path: &std::path::Path) -> Vec<Entry> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let mut entries: Vec<Entry> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    // A permission left open by a quit can't be answered now: its process went.
    for entry in &mut entries {
        if let Entry::Permission { answer, .. } = entry {
            if answer.is_none() {
                *answer = Some("Not answered".into());
            }
        }
    }
    let keep = entries.len().saturating_sub(400);
    entries.split_off(keep)
}

/// Rewrites the log: called after a turn ends, not per delta.
pub fn save_chat(path: &std::path::Path, entries: &[Entry]) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let body: String = entries.iter().filter_map(|e| serde_json::to_string(e).ok()).map(|l| l + "\n").collect();
    let path = path.to_path_buf();
    let tmp = path.with_extension("jsonl.tmp");
    if std::fs::write(&tmp, body).is_ok() {
        let _ = std::fs::rename(tmp, path);
    }
}

/// What the reader thread hands the window.
#[derive(Clone, Debug)]
pub enum Event {
    /// Text streaming into Marra's current bubble.
    Delta(String),
    /// A whole assistant text block (replaces the streamed text of that block).
    Text(String),
    Tool { id: String, name: String, input: Value },
    ToolDone { id: String, failed: bool },
    /// claude wants to use a tool that needs an answer.
    Ask { request: String, tool: String, input: Value },
    /// "compacting" while it compacts, None after.
    Status(Option<String>),
    Compacted { before: u64, after: u64 },
    /// Context in use: the latest call's input, cached or not.
    Context(u64),
    /// A turn ended.
    Done { error: Option<String> },
    /// The process went away.
    Exited(String),
}

#[derive(Default)]
struct AcpState {
    next_id: u64,
    session_id: Option<String>,
    /// Pending `session/request_permission` requests: RPC id -> `(allow_option_id, reject_option_id)`.
    permissions: HashMap<String, (Option<String>, Option<String>)>,
    /// JSON-RPC IDs for in-flight `session/prompt` calls.
    prompt_ids: std::collections::HashSet<u64>,
}

/// The running agent and what it has said.
pub struct Engine {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    events: Arc<Mutex<VecDeque<Event>>>,
    /// The process this reader belongs to, so a stale reader's events are dropped.
    generation: Arc<Mutex<u64>>,
    acp: Arc<Mutex<AcpState>>,
    pub busy: bool,
    /// Whether a turn is under way (0 or 1): set by a send or agent's
    /// output, cleared by a result.
    turns: u32,
    pub profile: Profile,
    /// The MCP server's address and token, given to each process started.
    pub mcp: Option<(u16, String)>,
}

/// How an agent is started: Marra's own, or an errand's worker.
#[derive(Clone, Default)]
pub struct Profile {
    pub provider: crate::agent::Provider,
    pub cwd: PathBuf,
    pub system: String,
    /// The conversation; a new id is made when None.
    pub session: Option<String>,
    pub model: Option<String>,
    /// More arguments (an errand's disallowed tools).
    pub extra: Vec<String>,
    /// Where the agent runs: a server (in `cwd` there, over ssh) or this Mac.
    pub server: Option<crate::servers::Server>,
}

impl Profile {
    /// Marra's own, from what's saved.
    pub fn marra(saved: &Saved) -> Self {
        Self {
            provider: saved.provider,
            cwd: dir(),
            system: system_prompt(),
            session: saved.session_for(saved.provider),
            model: saved.model_for(saved.provider),
            extra: Vec::new(),
            server: None,
        }
    }
}

impl Engine {
    pub fn new(profile: Profile) -> Self {
        Self {
            child: None,
            stdin: None,
            events: Arc::default(),
            generation: Arc::default(),
            acp: Arc::default(),
            busy: false,
            turns: 0,
            profile,
            mcp: None,
        }
    }

    pub fn running(&mut self) -> bool {
        match self.child.as_mut().map(|c| c.try_wait()) {
            Some(Ok(None)) => true,
            _ => false,
        }
    }

    /// Takes what the reader has queued.
    pub fn drain(&mut self) -> Vec<Event> {
        let out: Vec<Event> = self.events.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default();
        // A result ends the turn whatever was sent during it: claude folds a
        // message sent mid-turn into that turn and gives one result, so
        // counting sends against results left it "Thinking" for ever. A
        // queued message claude takes as a turn of its own shows by its
        // output, which makes it busy again.
        for event in &out {
            match event {
                Event::Done { .. } | Event::Exited(_) => self.turns = 0,
                Event::Delta(_) | Event::Text(_) | Event::Tool { .. } | Event::Ask { .. } | Event::Status(Some(_)) => self.turns = self.turns.max(1),
                _ => {}
            }
        }
        self.busy = self.turns > 0;
        if out.iter().any(|e| matches!(e, Event::Exited(_))) {
            self.stdin = None;
            // Reaped, so it doesn't linger as a zombie.
            if let Some(mut child) = self.child.take() {
                let _ = child.wait();
            }
        }
        out
    }

    fn start(&mut self) -> Result<(), String> {
        if self.profile.provider == crate::agent::Provider::Agy {
            return self.start_agy();
        }
        self.start_claude()
    }

    fn start_claude(&mut self) -> Result<(), String> {
        let folder = self.profile.cwd.clone();
        let server = self.profile.server.clone();
        if server.is_none() {
            std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        }
        let mut args: Vec<String> = vec![
            "-p".into(),
            "--input-format".into(),
            "stream-json".into(),
            "--output-format".into(),
            "stream-json".into(),
            "--include-partial-messages".into(),
            "--verbose".into(),
            "--permission-prompt-tool".into(),
            "stdio".into(),
            "--append-system-prompt".into(),
            self.profile.system.clone(),
        ];
        // A conversation that exists resumes; a new one takes the id it was
        // given. On a server, where the transcript is, the script decides.
        let id = self.profile.session.clone().unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        self.profile.session = Some(id.clone());
        if server.is_none() {
            if transcript_exists(&id) {
                args.extend(["--resume".into(), id.clone()]);
            } else {
                args.extend(["--session-id".into(), id.clone()]);
            }
        }
        if let Some(model) = self.profile.model.as_ref().filter(|m| !m.trim().is_empty()) {
            args.extend(["--model".into(), model.trim().into()]);
        }
        args.extend(self.profile.extra.iter().cloned());
        // Gannin's MCP server listens on this Mac only.
        if let Some((port, token)) = self.mcp.as_ref().filter(|_| server.is_none()) {
            let config = json!({ "mcpServers": { "gannin": { "type": "http", "url": format!("http://127.0.0.1:{port}/mcp"), "headers": { "Authorization": format!("Bearer {token}") } } } });
            // Kept in Marra's folder (only this user can read ~/.gannin), not the harness.
            let path = dir().join(format!("mcp-{}.json", self.profile.session.as_deref().unwrap_or("marra")));
            let _ = std::fs::create_dir_all(dir());
            std::fs::write(&path, config.to_string()).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
            }
            args.extend(["--mcp-config".into(), path.display().to_string()]);
        }
        // An interactive login shell's PATH finds claude as a terminal would
        // (as explain.rs starts it); exec hands it the pipes.
        let quoted: Vec<String> = args.iter().map(|a| shell_quote(a)).collect();
        let mut command = match &server {
            // ssh carries the pipes; a login shell there finds claude.
            Some(server) => {
                // A UUID: safe in the script as it is.
                let script = format!(
                    "cd {folder} || exit 1\ncommand -v claude >/dev/null 2>&1 || {{ echo 'Claude Code is not installed on {name}.' >&2; exit 127; }}\nif ls \"$HOME\"/.claude/projects/*/{id}.jsonl >/dev/null 2>&1; then exec claude {args} --resume {id}; else exec claude {args} --session-id {id}; fi",
                    folder = crate::launch::quote_path(&folder),
                    name = server.name(),
                    args = quoted.join(" "),
                );
                let mut command = Command::new("ssh");
                command.args(server.ssh_args(false)).arg(format!(r#"exec "${{SHELL:-/bin/bash}}" -lc {}"#, shell_quote(&script)));
                command
            }
            None => {
                let line = format!("command -v claude >/dev/null 2>&1 || {{ echo 'Claude Code is not installed on this Mac.' >&2; exit 127; }}; exec claude {}", quoted.join(" "));
                let mut command = Command::new(crate::paths::shell());
                command.args(["-l", "-i", "-c", &line]).current_dir(&folder);
                for (key, _) in std::env::vars() {
                    if key == "CLAUDECODE" || key.starts_with("CLAUDE_CODE_") {
                        command.env_remove(key);
                    }
                }
                command
            }
        };
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|e| format!("Couldn't start claude: {e}"))?;
        self.stdin = child.stdin.take();
        let generation = {
            let mut g = self.generation.lock().map_err(|_| "poisoned")?;
            *g += 1;
            *g
        };
        let stdout = child.stdout.take();
        // stderr drains on its own thread, so a chatty shell can't fill the
        // pipe and stall claude; its last lines say why it stopped.
        let stderr_tail: Arc<Mutex<VecDeque<String>>> = Arc::default();
        if let Some(stderr) = child.stderr.take() {
            let tail = stderr_tail.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    if line.trim().is_empty() || line.contains("can't change option") || line.contains("no job control") {
                        continue;
                    }
                    if let Ok(mut t) = tail.lock() {
                        t.push_back(line);
                        if t.len() > 3 {
                            t.pop_front();
                        }
                    }
                }
            });
        }
        let events = self.events.clone();
        let current = self.generation.clone();
        std::thread::spawn(move || {
            let push = |event: Event| {
                if current.lock().map(|g| *g == generation).unwrap_or(false) {
                    if let Ok(mut q) = events.lock() {
                        q.push_back(event);
                    }
                }
            };
            if let Some(stdout) = stdout {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    let Ok(value) = serde_json::from_str::<Value>(&line) else { continue };
                    for event in parse(&value) {
                        push(event);
                    }
                }
            }
            // A moment for stderr's last lines to arrive.
            std::thread::sleep(std::time::Duration::from_millis(200));
            let tail = stderr_tail.lock().map(|t| t.iter().cloned().collect::<Vec<_>>().join("\n")).unwrap_or_default();
            push(Event::Exited(if tail.is_empty() { "claude stopped.".into() } else { tail }));
        });
        self.child = Some(child);
        Ok(())
    }

    fn start_agy(&mut self) -> Result<(), String> {
        let folder = self.profile.cwd.clone();
        let server = self.profile.server.clone();
        if server.is_none() {
            std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        }
        let trust = crate::agent::agy_trust_shell(r#""$PWD""#);
        let mut command = match &server {
            Some(server) => {
                let script = format!(
                    "cd {folder} || exit 1\ncommand -v agy >/dev/null 2>&1 || {{ echo 'Antigravity CLI (agy) is not installed on {name}.' >&2; exit 127; }}\n{trust}\nexec agy acp",
                    folder = crate::launch::quote_path(&folder),
                    name = server.name(),
                );
                let mut command = Command::new("ssh");
                command.args(server.ssh_args(false)).arg(format!(r#"exec "${{SHELL:-/bin/bash}}" -lc {}"#, shell_quote(&script)));
                command
            }
            None => {
                let line = format!("command -v agy >/dev/null 2>&1 || {{ echo 'Antigravity CLI (agy) is not installed on this Mac.' >&2; exit 127; }}; {trust}; exec agy acp");
                let mut command = Command::new(crate::paths::shell());
                command.args(["-l", "-i", "-c", &line]).current_dir(&folder);
                command
            }
        };
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|e| format!("Couldn't start agy acp: {e}"))?;
        let mut stdin = child.stdin.take().ok_or("agy acp stdin unavailable")?;
        let stdout = child.stdout.take().ok_or("agy acp stdout unavailable")?;
        let mut reader = BufReader::new(stdout);

        let stderr_tail: Arc<Mutex<VecDeque<String>>> = Arc::default();
        if let Some(stderr) = child.stderr.take() {
            let tail = stderr_tail.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    if line.trim().is_empty() || line.contains("can't change option") || line.contains("no job control") {
                        continue;
                    }
                    if let Ok(mut t) = tail.lock() {
                        t.push_back(line);
                        if t.len() > 3 {
                            t.pop_front();
                        }
                    }
                }
            });
        }

        let rpc_call = |stdin: &mut ChildStdin, reader: &mut BufReader<std::process::ChildStdout>, id: u64, method: &str, params: Value| -> Result<Value, String> {
            let req = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
            let mut line = req.to_string();
            line.push('\n');
            stdin.write_all(line.as_bytes()).and_then(|_| stdin.flush()).map_err(|e| format!("Couldn't reach agy acp: {e}"))?;
            let mut raw = String::new();
            loop {
                raw.clear();
                let n = reader.read_line(&mut raw).map_err(|e| format!("agy acp closed during {method}: {e}"))?;
                if n == 0 {
                    return Err(format!("agy acp exited during {method}"));
                }
                let Ok(val) = serde_json::from_str::<Value>(&raw) else { continue };
                if val.get("id").and_then(|v| v.as_u64()) == Some(id) {
                    return Ok(val);
                }
            }
        };

        let init = rpc_call(&mut stdin, &mut reader, 1, "initialize", json!({ "protocolVersion": 1, "clientCapabilities": {} }))?;
        if let Some(err) = init.get("error").filter(|v| !v.is_null()) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(err["message"].as_str().unwrap_or("agy acp initialize failed").to_string());
        }

        let mcp_servers = match self.mcp.as_ref().filter(|_| server.is_none()) {
            Some((port, token)) => json!([{
                "type": "http",
                "name": "gannin",
                "url": format!("http://127.0.0.1:{port}/mcp"),
                "headers": [{ "name": "Authorization", "value": format!("Bearer {token}") }],
            }]),
            None => json!([]),
        };
        let meta = if self.profile.system.trim().is_empty() {
            Value::Null
        } else {
            json!({ "antigravity": { "systemPrompt": { "append": self.profile.system } } })
        };

        let mut next_id = 2u64;
        let mut session_id: Option<String> = None;
        if let Some(existing) = self.profile.session.as_ref().filter(|s| !s.trim().is_empty()) {
            let mut params = json!({ "sessionId": existing, "cwd": folder, "mcpServers": mcp_servers });
            if !meta.is_null() {
                params["_meta"] = meta.clone();
            }
            let resp = rpc_call(&mut stdin, &mut reader, next_id, "session/load", params)?;
            next_id += 1;
            if resp.get("error").is_none() || resp["error"].is_null() {
                session_id = resp["result"]["sessionId"].as_str().map(str::to_string).or_else(|| Some(existing.clone()));
            }
        }
        if session_id.is_none() {
            let mut params = json!({ "cwd": folder, "mcpServers": mcp_servers });
            if !meta.is_null() {
                params["_meta"] = meta;
            }
            let resp = rpc_call(&mut stdin, &mut reader, next_id, "session/new", params)?;
            next_id += 1;
            if let Some(err) = resp.get("error").filter(|v| !v.is_null()) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err["message"].as_str().unwrap_or("agy acp session/new failed").to_string());
            }
            session_id = resp["result"]["sessionId"].as_str().map(str::to_string);
        }
        let session_id = session_id.ok_or("agy acp returned no sessionId")?;
        self.profile.session = Some(session_id.clone());

        if let Some(model) = self.profile.model.as_ref().map(|m| m.trim()).filter(|m| !m.is_empty()) {
            let _ = rpc_call(&mut stdin, &mut reader, next_id, "session/set_model", json!({ "sessionId": session_id, "modelId": model }));
            next_id += 1;
        }
        if !self.profile.extra.is_empty() {
            let _ = rpc_call(&mut stdin, &mut reader, next_id, "session/set_mode", json!({ "sessionId": session_id, "modeId": "plan" }));
            next_id += 1;
        }

        if let Ok(mut acp) = self.acp.lock() {
            acp.next_id = next_id;
            acp.session_id = Some(session_id);
            acp.permissions.clear();
            acp.prompt_ids.clear();
        }
        self.stdin = Some(stdin);

        let generation = {
            let mut g = self.generation.lock().map_err(|_| "poisoned")?;
            *g += 1;
            *g
        };
        let events = self.events.clone();
        let current = self.generation.clone();
        let acp = self.acp.clone();
        std::thread::spawn(move || {
            let push = |event: Event| {
                if current.lock().map(|g| *g == generation).unwrap_or(false) {
                    if let Ok(mut q) = events.lock() {
                        q.push_back(event);
                    }
                }
            };
            for line in reader.lines().map_while(Result::ok) {
                let Ok(value) = serde_json::from_str::<Value>(&line) else { continue };
                for event in parse_acp(&value, &acp) {
                    push(event);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
            let tail = stderr_tail.lock().map(|t| t.iter().cloned().collect::<Vec<_>>().join("\n")).unwrap_or_default();
            push(Event::Exited(if tail.is_empty() { "agy acp stopped.".into() } else { tail }));
        });
        self.child = Some(child);
        Ok(())
    }

    fn write(&mut self, value: &Value) -> Result<(), String> {
        if !self.running() {
            self.start()?;
        }
        let stdin = self.stdin.as_mut().ok_or("agent isn't running")?;
        let mut line = value.to_string();
        line.push('\n');
        stdin.write_all(line.as_bytes()).and_then(|_| stdin.flush()).map_err(|e| format!("Couldn't reach agent: {e}"))
    }

    /// Sends a message (or `/compact`) as the user.
    pub fn send(&mut self, text: &str) -> Result<(), String> {
        if self.profile.provider == crate::agent::Provider::Agy {
            if !self.running() {
                self.start()?;
            }
            let (id, sid) = {
                let mut acp = self.acp.lock().map_err(|_| "poisoned")?;
                let id = acp.next_id;
                acp.next_id += 1;
                acp.prompt_ids.insert(id);
                let sid = acp.session_id.clone().or_else(|| self.profile.session.clone()).ok_or("agy session missing")?;
                (id, sid)
            };
            let value = json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "session/prompt",
                "params": {
                    "sessionId": sid,
                    "prompt": [{ "type": "text", "text": text }]
                }
            });
            self.write(&value)?;
            self.turns = 1;
            self.busy = true;
            return Ok(());
        }
        let value = json!({ "type": "user", "message": { "role": "user", "content": text } });
        self.write(&value)?;
        self.turns = 1;
        self.busy = true;
        Ok(())
    }

    /// Answers a permission request: allowed (with the input unchanged) or not.
    pub fn answer(&mut self, request: &str, allow: bool, input: &Value) -> Result<(), String> {
        // The request died with its process; a new one wouldn't know it.
        if !self.running() {
            return Err("The agent has stopped; the request went with it.".into());
        }
        if self.profile.provider == crate::agent::Provider::Agy {
            let rpc_id: Value = request.parse::<u64>().map(Value::from).unwrap_or_else(|_| Value::String(request.to_string()));
            let option_id = self.acp.lock().ok().and_then(|mut acp| {
                let (allow_opt, reject_opt) = acp.permissions.remove(request)?;
                if allow { allow_opt } else { reject_opt }
            });
            let result = match option_id {
                Some(option_id) => json!({ "outcome": { "outcome": "selected", "optionId": option_id } }),
                None => json!({ "outcome": { "outcome": "cancelled" } }),
            };
            return self.write(&json!({ "jsonrpc": "2.0", "id": rpc_id, "result": result }));
        }
        let response = if allow { json!({ "behavior": "allow", "updatedInput": input }) } else { json!({ "behavior": "deny", "message": "The user declined this. Ask them, or carry on without it." }) };
        self.write(&json!({ "type": "control_response", "response": { "subtype": "success", "request_id": request, "response": response } }))
    }

    /// Stops the turn in progress, as Esc does.
    pub fn interrupt(&mut self) {
        if self.running() {
            if self.profile.provider == crate::agent::Provider::Agy {
                if let Some(sid) = self.acp.lock().ok().and_then(|acp| acp.session_id.clone()) {
                    let _ = self.write(&json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": sid } }));
                }
                return;
            }
            let id = uuid::Uuid::new_v4().to_string();
            let _ = self.write(&json!({ "type": "control_request", "request_id": id, "request": { "subtype": "interrupt" } }));
        }
    }

    /// Ends the process (it resumes on the next message).
    pub fn stop(&mut self) {
        if let Ok(mut g) = self.generation.lock() {
            *g += 1;
        }
        self.stdin = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.turns = 0;
        self.busy = false;
    }

    /// A new conversation: the process ends and the next message starts afresh.
    pub fn new_conversation(&mut self) {
        self.stop();
        self.profile.session = match self.profile.provider {
            crate::agent::Provider::Claude => Some(uuid::Uuid::new_v4().to_string()),
            crate::agent::Provider::Agy => None,
        };
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop();
    }
}

/// One summary call, as the audit trail keeps it: what was sent, what
/// came back, and what it cost.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SummaryCall {
    pub at: String,
    /// The session's Claude Code conversation, which outlives its tab.
    pub conversation: String,
    pub title: String,
    pub model: String,
    /// The transcript read from this time on (RFC 3339), else all of it.
    #[serde(default)]
    pub since: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    pub ms: u64,
    #[serde(default)]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub input_tokens: Option<u64>,
    #[serde(default)]
    pub output_tokens: Option<u64>,
}

/// The most summary calls the trail keeps; older ones go.
const SUMMARY_CALLS_KEPT: usize = 200;

fn summary_log() -> PathBuf {
    dir().join("summaries.jsonl")
}

/// Where a session's summaries are kept: in its harness, on the machine
/// it runs on (this Mac, or its server, never copied here).
#[derive(Clone, Debug, Default)]
pub struct Trail {
    pub server: Option<crate::servers::Server>,
    pub harness: Option<PathBuf>,
}

impl Trail {
    /// The file here: the harness's git-ignored cache, else Marra's folder
    /// when the harness isn't a checkout.
    fn local(&self) -> PathBuf {
        self.harness.as_deref().and_then(crate::paths::harness_cache).map(|c| c.join("marra/summaries.jsonl")).unwrap_or_else(summary_log)
    }

    /// Shell that sets `f` to the file on the server, as `local` chooses
    /// here; with `make`, creating the cache (ignoring itself) on the way.
    fn remote(&self, make: bool) -> String {
        let harness = self.harness.as_deref().map(crate::launch::quote_path).unwrap_or_else(|| "''".into());
        let make = if make { r#"mkdir -p "$h/.gannin-cache/marra"; [ -f "$h/.gannin-cache/.gitignore" ] || printf '*\n' > "$h/.gannin-cache/.gitignore"; "# } else { "" };
        format!(r#"h={harness}; if [ -n "$h" ] && [ -e "$h/.git" ]; then {make}f="$h/.gannin-cache/marra/summaries.jsonl"; else f="$HOME/.gannin/marra/summaries.jsonl"; fi"#)
    }
}

/// Every summary call made for a conversation, oldest first, from its trail.
pub fn summary_calls(conversation: &str, trail: &Trail) -> Vec<SummaryCall> {
    let text = match &trail.server {
        Some(server) => crate::servers::command(server, &format!("{}; cat \"$f\" 2>/dev/null; exit 0", trail.remote(false)), None).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default(),
        None => std::fs::read_to_string(trail.local()).unwrap_or_default(),
    };
    text
        .lines()
        .filter_map(|l| serde_json::from_str::<SummaryCall>(l).ok())
        .filter(|c| c.conversation == conversation)
        .collect()
}

/// Adds a call to the trail, keeping the last `SUMMARY_CALLS_KEPT`. The
/// prompts hold transcript text, so only this user can read the file.
fn record_summary(call: &SummaryCall, trail: &Trail) {
    if let Some(server) = &trail.server {
        return record_remote(call, server, trail);
    }
    let path = trail.local();
    if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let mut lines: Vec<String> = std::fs::read_to_string(&path).unwrap_or_default().lines().map(str::to_string).collect();
    let Ok(line) = serde_json::to_string(call) else { return };
    lines.push(line);
    let start = lines.len().saturating_sub(SUMMARY_CALLS_KEPT);
    let tmp = path.with_extension("jsonl.tmp");
    if std::fs::write(&tmp, lines[start..].join("\n") + "\n").is_ok() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        let _ = std::fs::rename(tmp, path);
    }
}

/// Adds a call to a server's trail, as `record_summary` does here.
fn record_remote(call: &SummaryCall, server: &crate::servers::Server, trail: &Trail) {
    use base64::Engine;
    let Ok(line) = serde_json::to_string(call) else { return };
    let encoded = base64::engine::general_purpose::STANDARD.encode(line + "\n");
    let script = format!(
        r#"set -e; umask 077; {place}; mkdir -p "$(dirname "$f")"; printf %s '{encoded}' | base64 -d >> "$f"; tail -n {SUMMARY_CALLS_KEPT} "$f" > "$f.tmp"; mv "$f.tmp" "$f"; chmod 600 "$f""#,
        place = trail.remote(true)
    );
    let _ = crate::servers::command(server, "bash -s", Some(script.as_bytes()));
}

/// A one-off summary: one call, no tools, no MCP and nothing saved by
/// claude, on `model` (Haiku when None), where Marra's own model would cost
/// more and add to its conversation. Recorded in the trail whatever happens.
/// For a session on a server, claude runs there and the call is kept in the
/// server's trail, not here. Blocks: call it off the main thread.
pub fn summarise(prompt: &str, model: Option<&str>, conversation: &str, title: &str, since: Option<String>, trail: &Trail) -> SummaryCall {
    let provider = crate::agent::default_provider();
    let default_model = match provider {
        crate::agent::Provider::Claude => "haiku",
        crate::agent::Provider::Agy => "gemini-3.8-flash-high",
    };
    let model = model.filter(|m| !m.trim().is_empty()).unwrap_or(default_model).to_string();
    let started = Instant::now();
    let mut call = SummaryCall {
        at: now(),
        conversation: conversation.to_string(),
        title: title.to_string(),
        model: model.clone(),
        since,
        prompt: prompt.to_string(),
        output: None,
        error: None,
        ms: 0,
        cost_usd: None,
        input_tokens: None,
        output_tokens: None,
    };
    let ran = match provider {
        crate::agent::Provider::Agy => match &trail.server {
            Some(server) => run_remote_agy_summary(prompt, &model, server),
            None => run_agy_summary(prompt, &model),
        },
        crate::agent::Provider::Claude => match &trail.server {
            Some(server) => run_remote_summary(prompt, &model, server),
            None => run_summary(prompt, &model),
        },
    };
    match ran {
        Ok(result) => {
            if provider == crate::agent::Provider::Agy {
                let text = result["response"].as_str().unwrap_or_default().trim().to_string();
                let usage = &result["usage"];
                call.input_tokens = Some(["input_tokens", "cache_read_tokens"].iter().filter_map(|k| usage[*k].as_u64()).sum()).filter(|n| *n > 0);
                call.output_tokens = usage["output_tokens"].as_u64();
                if result["status"].as_str() == Some("ERROR") || text.is_empty() {
                    let err_msg = result["error"].as_str().unwrap_or("it gave nothing back");
                    call.error = Some(format!("{model} couldn't summarise it: {err_msg}"));
                } else {
                    call.output = Some(text);
                }
            } else {
                let text = result["result"].as_str().unwrap_or_default().trim().to_string();
                call.cost_usd = result["total_cost_usd"].as_f64();
                let usage = &result["usage"];
                call.input_tokens = Some(["input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens"].iter().filter_map(|k| usage[*k].as_u64()).sum()).filter(|n| *n > 0);
                call.output_tokens = usage["output_tokens"].as_u64();
                if result["is_error"].as_bool() == Some(true) || text.is_empty() {
                    call.error = Some(format!("{model} couldn't summarise it: {}", if text.is_empty() { "it gave nothing back" } else { &text }));
                } else {
                    call.output = Some(text);
                }
            }
        }
        Err(error) => call.error = Some(format!("{model} couldn't summarise it: {error}")),
    }
    call.ms = started.elapsed().as_millis() as u64;
    record_summary(&call, trail);
    call
}

fn run_agy_summary(prompt: &str, model: &str) -> Result<Value, String> {
    use base64::Engine;
    let encoded = base64::engine::general_purpose::STANDARD.encode(prompt);
    let flags = ["--output-format", "json", "--mode", "plan", "--model", model];
    let quoted: Vec<String> = flags.iter().map(|a| shell_quote(a)).collect();
    let script = format!(
        "command -v agy >/dev/null 2>&1 || {{ echo 'Antigravity CLI (agy) is not installed on this Mac.' >&2; exit 127; }}\nPROMPT=$(printf %s '{encoded}' | base64 -d)\nexec agy {} -p=\"$PROMPT\"\n",
        quoted.join(" ")
    );
    let folder = dir();
    let _ = std::fs::create_dir_all(&folder);
    let mut command = Command::new(crate::paths::shell());
    command.args(["-l", "-i", "-c", "bash -s"]).current_dir(&folder).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|e| format!("couldn't start agy: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(script.as_bytes());
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if let Some(value) = stdout.lines().rev().find_map(|l| serde_json::from_str::<Value>(l.trim()).ok().filter(|v| v.is_object())) {
        return Ok(value);
    }
    let error = String::from_utf8_lossy(&output.stderr);
    Err(error.lines().filter(|l| !l.trim().is_empty() && !l.contains("can't change option") && !l.contains("no job control")).last().unwrap_or("it gave nothing back").to_string())
}

fn run_remote_agy_summary(prompt: &str, model: &str, server: &crate::servers::Server) -> Result<Value, String> {
    use base64::Engine;
    let encoded = base64::engine::general_purpose::STANDARD.encode(prompt);
    let flags = ["--output-format", "json", "--mode", "plan", "--model", model];
    let quoted: Vec<String> = flags.iter().map(|a| shell_quote(a)).collect();
    let script = format!(
        "command -v agy >/dev/null 2>&1 || {{ echo 'Antigravity CLI (agy) is not installed on {name}.' >&2; exit 127; }}\nPROMPT=$(printf %s '{encoded}' | base64 -d)\nagy {args} -p=\"$PROMPT\"\n",
        name = server.name(),
        args = quoted.join(" ")
    );
    let output = crate::servers::script(server, &script)?;
    output.lines().rev().find_map(|l| serde_json::from_str::<Value>(l.trim()).ok().filter(|v| v.is_object())).ok_or_else(|| "it gave nothing back".to_string())
}

/// `run_summary` on a server: claude there, in a login shell for its PATH,
/// the prompt carried in the script.
fn run_remote_summary(prompt: &str, model: &str, server: &crate::servers::Server) -> Result<Value, String> {
    use base64::Engine;
    let args = ["-p", "--model", model, "--tools", "", "--strict-mcp-config", "--no-session-persistence", "--output-format", "json"];
    let quoted: Vec<String> = args.iter().map(|a| shell_quote(a)).collect();
    let encoded = base64::engine::general_purpose::STANDARD.encode(prompt);
    let script = format!(
        "command -v claude >/dev/null 2>&1 || {{ echo 'Claude Code is not installed on {name}.' >&2; exit 127; }}\nprintf %s '{encoded}' | base64 -d | claude {args}\n",
        name = server.name(),
        args = quoted.join(" ")
    );
    let output = crate::servers::script(server, &script)?;
    output.lines().rev().find_map(|l| serde_json::from_str::<Value>(l.trim()).ok().filter(|v| v.is_object())).ok_or_else(|| "it gave nothing back".to_string())
}

/// Runs claude once with the prompt on stdin; its JSON result.
fn run_summary(prompt: &str, model: &str) -> Result<Value, String> {
    let args = ["-p", "--model", model, "--tools", "", "--strict-mcp-config", "--no-session-persistence", "--output-format", "json"];
    let quoted: Vec<String> = args.iter().map(|a| shell_quote(a)).collect();
    let line = format!("command -v claude >/dev/null 2>&1 || {{ echo 'Claude Code is not installed on this Mac.' >&2; exit 127; }}; exec claude {}", quoted.join(" "));
    let folder = dir();
    let _ = std::fs::create_dir_all(&folder);
    let mut command = Command::new(crate::paths::shell());
    command.args(["-l", "-i", "-c", &line]).current_dir(&folder).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (key, _) in std::env::vars() {
        if key == "CLAUDECODE" || key.starts_with("CLAUDE_CODE_") {
            command.env_remove(key);
        }
    }
    let mut child = command.spawn().map_err(|e| format!("couldn't start claude: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(prompt.as_bytes()).map_err(|e| format!("couldn't reach claude: {e}"))?;
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    // A login shell may print first: the result is the last JSON line.
    let stdout = String::from_utf8_lossy(&output.stdout);
    if let Some(value) = stdout.lines().rev().find_map(|l| serde_json::from_str::<Value>(l.trim()).ok().filter(|v| v.is_object())) {
        return Ok(value);
    }
    let error = String::from_utf8_lossy(&output.stderr);
    Err(error.lines().filter(|l| !l.trim().is_empty() && !l.contains("can't change option") && !l.contains("no job control")).last().unwrap_or("it gave nothing back").to_string())
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Whether claude has a transcript for the conversation, so `--resume` works.
fn transcript_exists(id: &str) -> bool {
    let projects = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(".claude/projects");
    std::fs::read_dir(projects).map(|dirs| dirs.flatten().any(|d| d.path().join(format!("{id}.jsonl")).exists())).unwrap_or(false)
}

fn parse_acp(value: &Value, acp: &Arc<Mutex<AcpState>>) -> Vec<Event> {
    let mut out = Vec::new();
    // JSON-RPC response to an in-flight `session/prompt` ends the turn.
    if let Some(id) = value.get("id").and_then(|v| v.as_u64()) {
        let is_prompt = acp.lock().map(|mut s| s.prompt_ids.remove(&id)).unwrap_or(false);
        if is_prompt && value.get("method").is_none() {
            let error = value
                .get("error")
                .filter(|v| !v.is_null())
                .map(|e| e["message"].as_str().unwrap_or("The turn failed.").to_string());
            out.push(Event::Done { error });
            return out;
        }
    }
    let Some(method) = value["method"].as_str() else { return out };
    let params = &value["params"];
    match method {
        "session/update" => {
            let update = &params["update"];
            match update["sessionUpdate"].as_str() {
                Some("agent_message_chunk") => {
                    if let Some(text) = update["content"]["text"].as_str().or_else(|| update["content"].as_str()) {
                        out.push(Event::Delta(text.to_string()));
                    }
                }
                Some("tool_call") => {
                    let id = update["toolCallId"].as_str().unwrap_or_default().to_string();
                    let name = update["title"].as_str().or_else(|| update["kind"].as_str()).unwrap_or("tool").to_string();
                    let input = if !update["rawInput"].is_null() { update["rawInput"].clone() } else { json!({}) };
                    out.push(Event::Tool { id, name, input });
                }
                Some("tool_call_update") => {
                    let status = update["status"].as_str().unwrap_or("");
                    if matches!(status, "completed" | "failed") {
                        let id = update["toolCallId"].as_str().unwrap_or_default().to_string();
                        out.push(Event::ToolDone { id, failed: status == "failed" });
                    }
                }
                Some("usage_update") => {
                    let used = update["used"].as_u64().or_else(|| update["inputTokens"].as_u64()).unwrap_or(0);
                    if used > 0 {
                        out.push(Event::Context(used));
                    }
                }
                _ => {}
            }
        }
        "session/request_permission" => {
            let req_id = value.get("id").map(|v| match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            }).unwrap_or_default();
            let tc = &params["toolCall"];
            let tool = tc["title"].as_str().or_else(|| tc["kind"].as_str()).unwrap_or("tool").to_string();
            let input = if !tc["rawInput"].is_null() { tc["rawInput"].clone() } else { json!({}) };
            let mut allow_opt = None;
            let mut reject_opt = None;
            for opt in params["options"].as_array().into_iter().flatten() {
                let kind = opt["kind"].as_str().unwrap_or("");
                let id = opt["optionId"].as_str().map(str::to_string);
                if allow_opt.is_none() && matches!(kind, "allow_once" | "allow_always") {
                    allow_opt = id.clone();
                }
                if reject_opt.is_none() && matches!(kind, "reject_once" | "reject_always") {
                    reject_opt = id;
                }
            }
            if let Ok(mut s) = acp.lock() {
                s.permissions.insert(req_id.clone(), (allow_opt, reject_opt));
            }
            out.push(Event::Ask { request: req_id, tool, input });
        }
        _ => {}
    }
    out
}

/// claude's stream-json line, as the events the window wants.
pub fn parse(value: &Value) -> Vec<Event> {
    let mut out = Vec::new();
    match value["type"].as_str() {
        Some("stream_event") => {
            let event = &value["event"];
            if event["type"] == "content_block_delta" && event["delta"]["type"] == "text_delta" && value["parent_tool_use_id"].is_null() {
                if let Some(text) = event["delta"]["text"].as_str() {
                    out.push(Event::Delta(text.to_string()));
                }
            }
        }
        Some("assistant") if value["parent_tool_use_id"].is_null() => {
            let usage = &value["message"]["usage"];
            let context = ["input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens"].iter().filter_map(|k| usage[*k].as_u64()).sum::<u64>();
            if context > 0 {
                out.push(Event::Context(context));
            }
            for block in value["message"]["content"].as_array().into_iter().flatten() {
                match block["type"].as_str() {
                    Some("text") => out.push(Event::Text(block["text"].as_str().unwrap_or_default().to_string())),
                    Some("tool_use") => out.push(Event::Tool { id: block["id"].as_str().unwrap_or_default().into(), name: block["name"].as_str().unwrap_or_default().into(), input: block["input"].clone() }),
                    _ => {}
                }
            }
        }
        Some("user") => {
            for block in value["message"]["content"].as_array().into_iter().flatten() {
                if block["type"] == "tool_result" {
                    out.push(Event::ToolDone { id: block["tool_use_id"].as_str().unwrap_or_default().into(), failed: block["is_error"].as_bool().unwrap_or(false) });
                }
            }
        }
        Some("control_request") if value["request"]["subtype"] == "can_use_tool" => {
            out.push(Event::Ask {
                request: value["request_id"].as_str().unwrap_or_default().into(),
                tool: value["request"]["tool_name"].as_str().unwrap_or_default().into(),
                input: value["request"]["input"].clone(),
            });
        }
        Some("system") => match value["subtype"].as_str() {
            Some("status") => out.push(Event::Status(value["status"].as_str().map(str::to_string))),
            Some("compact_boundary") => {
                let m = &value["compact_metadata"];
                out.push(Event::Compacted { before: m["pre_tokens"].as_u64().unwrap_or(0), after: m["post_tokens"].as_u64().unwrap_or(0) });
                if let Some(after) = m["post_tokens"].as_u64() {
                    out.push(Event::Context(after));
                }
            }
            _ => {}
        },
        Some("result") => {
            let failed = value["is_error"].as_bool().unwrap_or(false) || value["subtype"].as_str().is_some_and(|s| s != "success");
            let error = failed.then(|| value["result"].as_str().or(value["subtype"].as_str()).unwrap_or("The turn failed.").to_string());
            out.push(Event::Done { error });
        }
        _ => {}
    }
    out
}

/// A tool call in a line: the tool and what it was given.
pub fn summarize(tool: &str, input: &Value) -> String {
    let short = |s: String| if s.chars().count() > 140 { format!("{}...", s.chars().take(140).collect::<String>()) } else { s };
    let detail = crate::agent::tool_detail(tool, input);
    let name = tool.strip_prefix("mcp__gannin__").map(|n| n.replace('_', " ")).unwrap_or_else(|| tool.to_string());
    match detail {
        Some(d) => format!("{name}: {}", short(d.lines().next().unwrap_or_default().to_string())),
        None => {
            let args = input.as_object().map(|o| o.iter().map(|(k, v)| format!("{k} {}", v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))).collect::<Vec<_>>().join(", ")).unwrap_or_default();
            if args.is_empty() { name } else { format!("{name}: {}", short(args)) }
        }
    }
}

/// The key Allow always records for a tool call: the tool, or for Bash
/// the program and its subcommand. None for a command that chains,
/// redirects or substitutes: allowing that for good would allow anything.
pub fn always_key(tool: &str, input: &Value) -> Option<String> {
    if crate::agent::is_bash_tool(tool) {
        let command = crate::agent::tool_command(input)?;
        if command.contains([';', '&', '|', '>', '<', '`', '$', '\n']) {
            return None;
        }
        let words: Vec<&str> = command.split_whitespace().take(2).collect();
        let key = match words.as_slice() {
            [program, sub] if !sub.starts_with('-') => format!("{program} {sub}"),
            [program, ..] => program.to_string(),
            [] => return None,
        };
        return Some(format!("Bash({key})"));
    }
    Some(tool.to_string())
}

/// Tools that only read, which never need a card. Gannin's own read tools
/// count; sending to a session never does.
pub fn read_only(tool: &str, input: &Value) -> bool {
    if crate::agent::is_read_tool(tool) {
        return true;
    }
    if crate::agent::is_bash_tool(tool) {
        return crate::agent::tool_command(input).is_some_and(read_only_command);
    }
    matches!(
        tool,
        "mcp__gannin__list_sessions"
            | "mcp__gannin__read_session"
            | "mcp__gannin__workload"
            | "mcp__gannin__list_skills"
            | "mcp__gannin__waiting"
            | "mcp__gannin__notes"
            | "mcp__gannin__open_tab"
            | "mcp__gannin__show"
    )
}

/// A shell command that can only read: every command in it (split at
/// `;`, `&&`, `||` and `|`, outside quotes) a reader from a short list,
/// with no substitution, and no redirect but into /dev/null.
fn read_only_command(command: &str) -> bool {
    if command.contains(['`', '\n']) || command.contains("$(") || command.contains("<(") || command.contains(">(") {
        return false;
    }
    let Some(parts) = split_command(command) else { return false };
    !parts.is_empty() && parts.iter().all(|part| read_only_part(part))
}

/// A command line's commands, split at `;`, `&`, `|` outside quotes, with
/// the redirects into /dev/null taken out; None when there's any other
/// redirect, or a quote left open.
fn split_command(command: &str) -> Option<Vec<String>> {
    let command = command.replace("2>&1", " ").replace("2>/dev/null", " ").replace("&>/dev/null", " ").replace(">/dev/null", " ");
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for c in command.chars() {
        match quote {
            Some(q) if c == q => {
                quote = None;
                current.push(c);
            }
            Some(_) => current.push(c),
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    current.push(c);
                }
                ';' | '&' | '|' => {
                    if !current.trim().is_empty() {
                        parts.push(std::mem::take(&mut current));
                    }
                    current.clear();
                }
                '>' | '<' => return None,
                _ => current.push(c),
            },
        }
    }
    if quote.is_some() {
        return None;
    }
    if !current.trim().is_empty() {
        parts.push(current);
    }
    Some(parts)
}

/// One command that only reads. `rtk` (a token-saving wrapper) in front is
/// read through to the command it runs.
fn read_only_part(part: &str) -> bool {
    let words: Vec<&str> = part.split_whitespace().collect();
    // Options that write a file, run a program or never finish.
    let risky = |w: &&str| w.starts_with("--output") || w.starts_with("--pre") || w.starts_with("-exec") || w.starts_with("-ok") || w.starts_with("-fprint") || w.starts_with("-fls") || *w == "-delete" || *w == "-f" || *w == "--follow" || w.starts_with("-i") && words.first() == Some(&"sed") || *w == "--in-place";
    if words.iter().any(risky) {
        return false;
    }
    let words: &[&str] = match words.as_slice() {
        ["rtk", rest @ ..] => rest,
        all => all,
    };
    match words {
        [] => false,
        ["ls" | "cat" | "head" | "tail" | "wc" | "rg" | "grep" | "find" | "pwd" | "date" | "which" | "echo" | "cd" | "sort" | "uniq" | "cut" | "tr" | "jq" | "stat" | "file" | "basename" | "dirname" | "true" | "tree" | "read", ..] => true,
        // sed only printing lines: -n and addresses ending in p, then files.
        ["sed", rest @ ..] => rest.contains(&"-n") && rest.iter().filter(|w| !w.starts_with('-')).take(1).all(|w| {
            let script = w.trim_matches(['\'', '"']);
            script.ends_with('p') && script[..script.len() - 1].chars().all(|c| c.is_ascii_digit() || c == ',' || c == '$')
        }),
        ["git", rest @ ..] => {
            // `git -C <dir>` first, as the worker often writes it.
            let rest = match rest {
                ["-C", _, rest @ ..] => rest,
                rest => rest,
            };
            matches!(rest.first(), Some(&("status" | "log" | "diff" | "show" | "rev-parse" | "ls-files" | "blame" | "grep")))
        }
        ["gh", "pr" | "issue" | "run" | "repo" | "release", sub, ..] => matches!(*sub, "view" | "list" | "diff" | "checks" | "status"),
        ["gh", "search", ..] => true,
        _ => false,
    }
}

#[cfg(test)]
mod read_only_tests {
    use super::read_only_command as ro;

    #[test]
    fn reads_chained_reads() {
        assert!(ro("rtk read skills/raise-issue.md; rtk ls skills/ .github/ISSUE_TEMPLATE 2>/dev/null"));
        assert!(ro("cd /x/clients/apps/console && rtk grep -n -i -B2 -A8 \"reminder\" navigation.ts"));
        assert!(ro("cat pages/reminders/index.vue | head -80; rtk grep -rn -i \"count\" types/link.ts 2>/dev/null"));
        assert!(ro("grep -n \"a\\|b\" x.ts | grep -i y"));
        assert!(ro("sed -n 1,70p apps/Sidebar.vue; echo ----"));
    }

    #[test]
    fn refuses_writes() {
        assert!(!ro("f=$(grep -rl x .); head -3 \"$f\""));
        assert!(!ro("cat a > b"));
        assert!(!ro("sed -i s/a/b/ x"));
        assert!(!ro("gh issue create --title x"));
        assert!(!ro("ls; rm -rf x"));
        assert!(!ro("git push"));
        assert!(!ro("find . -delete"));
    }
}

/// Marra's standing instructions, appended to claude's own.
pub fn system_prompt() -> String {
    let notes = std::fs::read_to_string(dir().join("marra-notes.md")).unwrap_or_default();
    let notes = if notes.trim().is_empty() { String::new() } else { format!("\n\nThe user's notes for you (marra-notes.md; keep them up to date with the notes tool when they tell you a preference):\n\n{}", notes.trim()) };
    format!(
        "You are Marra, the user's assistant inside Gannin, a Mac app for their engineering work: Claude Code sessions (building and reviewing), pull requests, issues and harnesses across their GitHub orgs. Your job is attention: they run several streams at once and lose track of what needs them. Keep that list for them, say what needs doing, and answer ad hoc questions.\n\n\
How to reply:\n\
- Lead with the answer or the verdict, never with what you did. The first sentence should stand on its own, as something you could say out loud.\n\
- Be short. Put detail after the first line, in Markdown, only when it helps.\n\
- Never end with \"let me know if\". Ask only when there is a real decision for them.\n\n\
Gannin's tools (the gannin MCP server) are the truth about sessions and work: always call them rather than relying on what you remember from earlier in the conversation, which may have been compacted. Use list_sessions or waiting before saying what needs them; read_session before saying what a session is doing; open_tab to bring something forward when they ask to see it. Sending anything to a session asks them first.\n\n\
Never write to GitHub (comments, reviews, merges, labels) unless they ask for that exact thing; Gannin confirms every write with them.{notes}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_commands() {
        assert!(read_only_command("git log --oneline -5"));
        assert!(read_only_command("gh pr view 12 --repo a/b"));
        assert!(!read_only_command("git push"));
        assert!(!read_only_command("ls; rm -rf x"));
        assert!(!read_only_command("find . -delete"));
        assert!(!read_only_command("cat x > y"));
        assert!(!read_only_command("git branch -D main"));
        assert!(!read_only_command("rg --pre sh x"));
        assert!(!read_only_command("tail -f log"));
        assert!(!read_only_command("git diff --output=x"));
        assert_eq!(always_key("Bash", &json!({ "command": "git commit -m x" })), Some("Bash(git commit)".into()));
        assert_eq!(always_key("Bash", &json!({ "command": "cd x && npm test" })), None);
    }

    #[test]
    fn parses_permission_requests() {
        let line: Value = serde_json::from_str(r#"{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Write","input":{"file_path":"/a"}}}"#).unwrap();
        match parse(&line).as_slice() {
            [Event::Ask { request, tool, .. }] => assert_eq!((request.as_str(), tool.as_str()), ("r1", "Write")),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn saved_persists_sessions_and_models_per_provider() {
        let legacy: Saved = serde_json::from_str(r#"{"session":"c-1","model":"opus"}"#).unwrap();
        assert_eq!(legacy.provider, crate::agent::Provider::Claude);
        assert_eq!(legacy.session_for(crate::agent::Provider::Claude).as_deref(), Some("c-1"));
        assert_eq!(legacy.session_for(crate::agent::Provider::Agy), None);
        assert_eq!(legacy.model_for(crate::agent::Provider::Claude).as_deref(), Some("opus"));

        let mut saved = legacy;
        saved.set_session_for(crate::agent::Provider::Agy, Some("a-1".into()));
        saved.set_model_for(crate::agent::Provider::Agy, Some("gemini-4-hydrogen-high".into()));
        assert_eq!(saved.session_for(crate::agent::Provider::Claude).as_deref(), Some("c-1"));
        assert_eq!(saved.session_for(crate::agent::Provider::Agy).as_deref(), Some("a-1"));
        assert_eq!(saved.model_for(crate::agent::Provider::Agy).as_deref(), Some("gemini-4-hydrogen-high"));
    }
}
