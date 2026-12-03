//! Running a Work on This session through its workflow (docs/workflows.md).
//!
//! - **Prepare**: each step runs once, headless (`claude -p`, read only),
//!   in the harness before the session's claude starts; the start script
//!   waits while `preparing` is in the session's folder. Their notes go
//!   into the brief.
//! - **Local review**: a PreToolUse hook holds `git push`, `gh pr create`
//!   and `gh pr ready` until the gate is clear for the commit being pushed
//!   (`gate/clear` lists cleared commits). A held push asks for a round
//!   (`gate/request`: a token new each time, the worktree and the commit,
//!   read by `pending_request`); the app runs the local
//!   steps on it (reviewers headless and read only, commands in the
//!   worktree), and sends what they found to the session. Clear when no
//!   blocker or major is open and every command passes, or once a
//!   reviewer's rounds run out (its findings still go to the session).
//! - Its progress is kept in `workflow-run.json`, for the panel's strip.
//!
//! All of it is blocking: call it off the main thread.

use crate::workflows::{Specialist, Step, When, Workflow};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const READ_ONLY: &str = "Read,Grep,Glob,Bash(git diff:*),Bash(git diff *),Bash(git log:*),Bash(git log *),Bash(git show:*),Bash(git show *),Bash(git status:*),Bash(git status),Bash(git merge-base:*),Bash(git merge-base *),Bash(gh issue view:*),Bash(gh issue view *),Bash(gh pr view:*),Bash(gh pr view *),Bash(ls:*),Bash(ls *)";

pub(crate) fn ask_agent(provider: crate::agent::Provider, dir: &Path, prompt: &str, model: Option<&str>, timeout: Duration) -> Result<String, String> {
    ask_agent_on(provider, None, dir, prompt, model, timeout)
}

/// `ask_agent` where `dir` is: on this Mac, or on a server over ssh (claude
/// or `agy` there, in a login shell for its PATH, the prompt carried in the script).
pub(crate) fn ask_agent_on(
    provider: crate::agent::Provider,
    server: Option<&crate::servers::Server>,
    dir: &Path,
    prompt: &str,
    model: Option<&str>,
    timeout: Duration,
) -> Result<String, String> {
    let shell = crate::paths::shell();
    let model = model.filter(|m| !m.is_empty() && *m != "Each person's");
    let (mut command, input) = match provider {
        crate::agent::Provider::Claude => {
            let mut args = vec![
                "-p".to_string(),
                "--output-format".into(),
                "json".into(),
                "--allowedTools".into(),
                READ_ONLY.into(),
                "--disallowedTools".into(),
                "Edit,MultiEdit,Write,NotebookEdit".into(),
            ];
            if let Some(model) = model {
                args.push("--model".into());
                args.push(model.into());
            }
            let quoted: Vec<String> = args.iter().map(|a| format!("'{}'", a.replace('\'', "'\\''"))).collect();
            match server {
                Some(server) => {
                    use base64::Engine;
                    let encoded = base64::engine::general_purpose::STANDARD.encode(prompt);
                    let script = format!(
                        "cd {} || exit 1\ncommand -v claude >/dev/null 2>&1 || {{ echo 'Claude Code is not installed on {}.' >&2; exit 127; }}\nprintf %s '{encoded}' | base64 -d | claude {}\n",
                        crate::launch::quote_path(dir),
                        server.name(),
                        quoted.join(" ")
                    );
                    let mut command = Command::new("ssh");
                    command.args(server.ssh_args(false)).arg(r#"exec "${SHELL:-/bin/bash}" -lc 'exec bash -s'"#);
                    (command, script.into_bytes())
                }
                None => {
                    let mut command = Command::new(shell);
                    command.args(["-l", "-c", &format!("claude {}", quoted.join(" "))]).current_dir(dir);
                    for (key, _) in std::env::vars() {
                        if key == "CLAUDECODE" || key.starts_with("CLAUDE_CODE_") {
                            command.env_remove(key);
                        }
                    }
                    (command, prompt.as_bytes().to_vec())
                }
            }
        }
        crate::agent::Provider::Agy => {
            use base64::Engine;
            let encoded = base64::engine::general_purpose::STANDARD.encode(prompt);
            // Note: in `agy`, flags like `--output-format` must appear BEFORE `-p="..."`,
            // because bare `-p` consumes the next token as its prompt.
            let mut flags = vec!["--output-format".to_string(), "json".into(), "--mode".into(), "plan".into()];
            if let Some(model) = model {
                flags.push("--model".into());
                flags.push(model.into());
            }
            let quoted: Vec<String> = flags.iter().map(|a| format!("'{}'", a.replace('\'', "'\\''"))).collect();
            let body = format!(
                "command -v agy >/dev/null 2>&1 || {{ echo 'Antigravity CLI (agy) is not installed.' >&2; exit 127; }}\n{trust}\nPROMPT=$(printf %s '{encoded}' | base64 -d)\nagy {} -p=\"$PROMPT\"\n",
                quoted.join(" "),
                trust = crate::agent::agy_trust_shell(r#""$PWD""#),
            );
            match server {
                Some(server) => {
                    let script = format!("cd {} || exit 1\n{body}", crate::launch::quote_path(dir));
                    let mut command = Command::new("ssh");
                    command.args(server.ssh_args(false)).arg(r#"exec "${SHELL:-/bin/bash}" -lc 'exec bash -s'"#);
                    (command, script.into_bytes())
                }
                None => {
                    let mut command = Command::new(shell);
                    command.args(["-l", "-c", "bash -s"]).current_dir(dir);
                    (command, body.into_bytes())
                }
            }
        }
    };
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|e| format!("Couldn't start {}: {e}", provider.binary()))?;
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        let _ = stdin.write_all(&input);
    }
    let started = Instant::now();
    loop {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            break;
        }
        if started.elapsed() > timeout {
            let _ = child.kill();
            return Err("Took too long, so it was stopped.".into());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_string(&mut out);
    }
    let mut err_out = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut err_out);
    }
    // A login shell may print first: the answer is the last JSON line.
    let value: serde_json::Value = out
        .lines()
        .rev()
        .find_map(|l| serde_json::from_str::<serde_json::Value>(l.trim()).ok().filter(|v| v.is_object()))
        .ok_or_else(|| {
            let tail = err_out.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("");
            if tail.is_empty() { format!("{} didn't answer.", provider.label()) } else { tail.to_string() }
        })?;
    match provider {
        crate::agent::Provider::Claude => {
            if value["is_error"] == true {
                return Err(value["result"].as_str().unwrap_or("Claude failed.").to_string());
            }
            Ok(value["result"].as_str().unwrap_or("").trim().to_string())
        }
        crate::agent::Provider::Agy => {
            if value["status"].as_str() == Some("ERROR") {
                return Err(value["error"].as_str().unwrap_or("Antigravity failed.").to_string());
            }
            Ok(value["response"].as_str().unwrap_or("").trim().to_string())
        }
    }
}

fn step_provider(step: &Step, specialists: &[Specialist]) -> crate::agent::Provider {
    step.provider
        .as_deref()
        .or_else(|| specialist(step, specialists).and_then(|s| s.provider.as_deref()))
        .and_then(crate::agent::Provider::parse)
        .unwrap_or_else(crate::agent::default_provider)
}

fn specialist<'a>(step: &Step, specialists: &'a [Specialist]) -> Option<&'a Specialist> {
    step.specialist.as_deref().and_then(|n| specialists.iter().find(|s| s.name.eq_ignore_ascii_case(n)))
}

/// Who the step is, ahead of its task: the specialist's soul and the focus.
fn persona(step: &Step, specialists: &[Specialist]) -> String {
    let mut out = String::new();
    if let Some(s) = specialist(step, specialists) {
        out.push_str(&s.soul);
        out.push_str("\n\n");
    }
    if let Some(focus) = step.focus.as_deref().or(specialist(step, specialists).and_then(|s| s.focus.as_deref())).filter(|f| !f.is_empty()) {
        out.push_str(&format!("Focus on: {focus}\n\n"));
    }
    out
}

fn model(step: &Step, specialists: &[Specialist]) -> Option<String> {
    step.model.clone().or_else(|| specialist(step, specialists).and_then(|s| s.model.clone()))
}

// MARK: - Prepare

/// Runs the prepare steps on the brief, in the harness, and returns their
/// notes as a brief section (empty when there are none).
pub fn prepare(harness: &Path, brief: &str, workflow: &Workflow, specialists: &[Specialist]) -> String {
    let steps: Vec<Step> = workflow.steps_when(When::Prepare).into_iter().filter(|s| s.command.is_none()).cloned().collect();
    if steps.is_empty() {
        return String::new();
    }
    let handles: Vec<_> = steps
        .into_iter()
        .map(|step| {
            let (harness, brief, specialists) = (harness.to_path_buf(), brief.to_string(), specialists.to_vec());
            std::thread::spawn(move || {
                let prompt = format!(
                    "{}You're preparing the way for a Claude Code session that will work on the issue below, in this harness. Don't change anything. Read the issue and the code it touches (the code repos are under projects/), and write notes for the session: where the relevant code is, how it fits together, what to watch out for, and anything the issue leaves open. Plain Markdown, no preamble.\n\nThe session's brief:\n\n{brief}",
                    persona(&step, &specialists)
                );
                let label = step.label(&specialists);
                let provider = step_provider(&step, &specialists);
                match ask_agent(provider, &harness, &prompt, model(&step, &specialists).as_deref(), Duration::from_secs(15 * 60)) {
                    Ok(notes) => format!("### {label}\n\n{notes}"),
                    Err(error) => format!("### {label}\n\nIt couldn't prepare: {error}"),
                }
            })
        })
        .collect();
    let notes: Vec<String> = handles.into_iter().filter_map(|h| h.join().ok()).collect();
    format!("\n## Notes from the workflow's preparation\n\nWritten for you before the session started, by its prepare steps.\n\n{}\n", notes.join("\n\n"))
}

/// What the brief says about the local review, so the session works to it.
pub fn brief_section(workflow: &Workflow, specialists: &[Specialist]) -> String {
    let local = workflow.steps_when(When::Local);
    if local.is_empty() {
        return String::new();
    }
    let commands: Vec<String> = local.iter().filter_map(|s| s.command.clone()).map(|c| format!("- `{c}`")).collect();
    let reviewers: Vec<String> = local.iter().filter(|s| s.command.is_none()).map(|s| format!("- {}", s.label(specialists))).collect();
    let mut out = String::from("\n## Before you push\n\nGannin checks each commit on this Mac before it's pushed or a pull request is opened: `git push`, `gh pr create` and `gh pr ready` are held until it's clear. When one is held, wait: the check's findings come to you here. Fix blockers and majors (or say why not), commit, then push again. Minors and nits are suggestions.\n");
    if !commands.is_empty() {
        out.push_str(&format!("\nThese must pass, run in the worktree exactly as written; run them yourself as you work:\n\n{}\n", commands.join("\n")));
    }
    if !reviewers.is_empty() {
        out.push_str(&format!("\nThese review the change first:\n\n{}\n", reviewers.join("\n")));
    }
    out
}

// MARK: - The gate

/// The PreToolUse hook that holds a push until the local review is clear
/// for the commit (see the module's notes). Self-contained POSIX sh: awk,
/// grep, cut, date, mkdir, mv and git. The session's folder is named from `$HOME`
/// where it is under it, as the other hooks name it, so the hook finds it
/// on a server whose home is elsewhere.
pub fn gate_hook(session_dir: &Path) -> String {
    // GATE_SCRIPT starts with a newline, which ends the `gate=` line.
    format!("gate={}{GATE_SCRIPT}", crate::launch::quote_path(&gate_dir(session_dir)))
}

/// `gate_hook`'s script after its `gate=` line. A plain constant rather
/// than part of the `format!`, so the awk program's braces aren't doubled.
///
/// The awk program decodes the call's JSON strings (`tool_name`, `cwd` and
/// `tool_input.command`) with their escapes, so a `\"` in the command can't
/// hide what follows it. It then reads the command roughly as a shell
/// would: it splits it at `;`, `&&`, `||`, `|`, `&`, newlines and `( )`,
/// keeps quoted text in one word, skips heredoc bodies and `#` comments,
/// and reads `$( )` and backticks as commands of their own. A part is a
/// push when, after any `VAR=value` and words such as `env`, `command` or
/// `if`, its command is `git` (after global options such as `-C <dir>`
/// and `-c k=v`) with the subcommand `push`, or `git-push`, or
/// `gh pr create`, `gh pr new` or `gh pr ready`. The script given to
/// `bash -c`/`sh -c`, and `eval`'s words, are read the same way. A command
/// that only mentions the words (`echo git push`, `git pushall`) isn't one.
///
/// The awk prints `=<cwd>` and then, for each push, `+<dir>` (the call's
/// `cwd`, changed by an earlier `cd` in the same chain and by `git -C`,
/// with `~` and `$HOME` expanded) or `?` when the directory can't be told
/// (another variable, a command substitution, `--git-dir`, `cd -`).
///
/// - A push from a folder that exists and isn't in a git repo goes ahead.
/// - Otherwise the call is held unless every push's HEAD is in `clear`.
/// - A push whose directory can't be told, or that doesn't exist, is always
///   held, whatever is cleared, because the commit it sends is unknown.
///   Its request names the call's `cwd` and that HEAD, so a round can
///   still run, and the reason asks for a push the hook can read.
/// - The request is written to a temporary file named by the shell's PID
///   and moved into place, so holds running at once don't share one file.
/// - If awk fails, the call is blocked (exit 2) when its raw JSON has
///   `push` or `pr create`, `pr new` or `pr ready` anywhere in it.
///   If git is missing or the request can't be written, the call is
///   blocked with exit 2, so nothing claims a round started when it can't.
///
/// Limits: the commit checked is the directory's HEAD, whatever refspec
/// the push names, and git aliases for push aren't followed.
///
/// The awk program sits in single quotes: it has no `'` of its own (`sq`
/// makes one).
const GATE_SCRIPT: &str = r##"
input=$(cat)
if ! pushes=$(printf '%s' "$input" | awk '
function unjson(v,   n, parts, out, x) {
  gsub(/\\\\/, "\001", v)
  gsub(/\\"/, "\"", v)
  gsub(/\\\//, "/", v)
  gsub(/\\n/, "\n", v)
  gsub(/\\t/, "\t", v)
  gsub(/\\u[0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f]/, "?", v)
  gsub(/\\./, "?", v)
  # A regex, not "\001": macOS awk also splits at newlines on a one-character string.
  n = split(v, parts, /\001/)
  out = parts[1]
  for (x = 2; x <= n; x++) out = out "\\" parts[x]
  return out
}
function resolve(t, base) {
  if (t == "~" || t == "$HOME" || t == "${HOME}") t = home
  else if (substr(t, 1, 2) == "~/") t = home substr(t, 2)
  else if (substr(t, 1, 6) == "$HOME/") t = home substr(t, 6)
  else if (substr(t, 1, 8) == "${HOME}/") t = home substr(t, 8)
  if (t == "" || index(t, "$") || index(t, "`") || substr(t, 1, 1) == "~") return ""
  if (substr(t, 1, 1) == "/") return t
  if (base == "") return ""
  return base "/" t
}
function emit(d) { np++; found = found "\n" (d == "" ? "?" : "+" d) }
function queue(text, base) { qn++; Q[qn] = text; QD[qn] = base }
function add(x) { cur[lvl] = cur[lvl] x; inw[lvl] = 1 }
function endword() {
  if (inw[lvl]) {
    if (redir[lvl]) redir[lvl] = 0
    else { nw[lvl]++; W[lvl, nw[lvl]] = cur[lvl] }
  }
  cur[lvl] = ""; inw[lvl] = 0
}
function endseg() { endword(); if (nw[lvl] > 0) seg(lvl); nw[lvl] = 0; redir[lvl] = 0 }
function nest(closer, mark) {
  if (mark) add("$(")
  lvl++; st[lvl] = ""; ctx[lvl] = closer; dir[lvl] = dir[lvl - 1]
  nw[lvl] = 0; cur[lvl] = ""; inw[lvl] = 0; redir[lvl] = 0
}
function unnest() { endseg(); lvl-- }
function seg(L,   m, k, k2, w, cw, t, hc, g) {
  m = nw[L]; k = 1
  while (k <= m) {
    w = W[L, k]
    if (w ~ /^[A-Za-z_][A-Za-z0-9_]*=/) { k++; continue }
    if (w in PRE) {
      k++
      while (k <= m && (W[L, k] ~ /^-/ || W[L, k] ~ /^[0-9.]+[smhd]?$/)) k++
      continue
    }
    break
  }
  if (k > m) return
  cw = W[L, k]; sub(/.*\//, "", cw)
  if (cw == "cd" || cw == "pushd") {
    t = "~"
    for (k2 = k + 1; k2 <= m; k2++) {
      w = W[L, k2]
      if (w == "--" || w ~ /^-[LPe@]+$/) continue
      t = w; break
    }
    dir[L] = (t == "-") ? "" : resolve(t, dir[L])
    return
  }
  if (cw == "git-push") { emit(dir[L]); return }
  if (cw == "git") {
    g = dir[L]
    for (k2 = k + 1; k2 <= m; k2++) {
      w = W[L, k2]
      if (w == "-C") { k2++; g = (k2 <= m) ? resolve(W[L, k2], g) : ""; continue }
      if (w == "--git-dir" || w == "--work-tree") { k2++; g = ""; continue }
      if (w ~ /^--(git-dir|work-tree)=/) { g = ""; continue }
      if (w == "-c" || w == "--namespace" || w == "--config-env" || w == "--super-prefix" || w == "--attr-source") { k2++; continue }
      if (w ~ /^-/) continue
      if (w == "push") emit(g)
      return
    }
    return
  }
  if (cw == "gh") {
    if (k + 2 <= m && W[L, k + 1] == "pr" && (W[L, k + 2] == "create" || W[L, k + 2] == "new" || W[L, k + 2] == "ready")) emit(dir[L])
    return
  }
  if (cw == "bash" || cw == "sh" || cw == "zsh" || cw == "dash" || cw == "ksh") {
    hc = 0
    for (k2 = k + 1; k2 <= m; k2++) {
      w = W[L, k2]
      if (w == "-o" || w == "+o" || w == "-O" || w == "+O") { k2++; continue }
      if (w ~ /^-[A-Za-z]+$/) { if (w ~ /c/) hc = 1; continue }
      if (w ~ /^([+][A-Za-z]+|--.+)$/) continue
      break
    }
    if (hc && k2 <= m) queue(W[L, k2], dir[L])
    return
  }
  if (cw == "eval") {
    t = ""
    for (k2 = k + 1; k2 <= m; k2++) t = t " " W[L, k2]
    queue(t, dir[L])
  }
}
function lex(text, base,   nl, li, line, len, k, c, nx, p, s, cont, hn, h, t, delim, strip) {
  nl = split(text, LN, "\n")
  lvl = 0; st[0] = ""; ctx[0] = ""; dir[0] = base
  nw[0] = 0; cur[0] = ""; inw[0] = 0; redir[0] = 0
  hn = 0
  for (li = 1; li <= nl; li++) {
    line = LN[li]; len = length(line); k = 1; cont = 0
    while (k <= len) {
      s = st[lvl]
      if (s == "s") {
        p = index(substr(line, k), sq)
        if (p == 0) { add(substr(line, k)); k = len + 1; continue }
        add(substr(line, k, p - 1)); st[lvl] = ""; k += p; continue
      }
      if (s == "d") {
        if (!match(substr(line, k), /["\\$`]/)) { add(substr(line, k)); k = len + 1; continue }
        add(substr(line, k, RSTART - 1)); k += RSTART - 1
        c = substr(line, k, 1); nx = substr(line, k + 1, 1)
        if (c == "\"") { st[lvl] = ""; k++ }
        else if (c == "\\") {
          if (k == len) { cont = 1; k++ }
          else { if (index("$`\"\\", nx)) add(nx); else add(c nx); k += 2 }
        }
        else if (c == "$" && nx == "(") { nest(")", 1); k += 2 }
        else if (c == "`") { nest("`", 1); k++ }
        else { add(c); k++ }
        continue
      }
      c = substr(line, k, 1); nx = substr(line, k + 1, 1)
      if (c == "\\") { if (k == len) cont = 1; else add(nx); k += 2; continue }
      if (c == sq) { st[lvl] = "s"; inw[lvl] = 1; k++; continue }
      if (c == "\"") { st[lvl] = "d"; inw[lvl] = 1; k++; continue }
      if (c == "$" && nx == sq) { st[lvl] = "s"; inw[lvl] = 1; k += 2; continue }
      if (c == "$" && nx == "(") { nest(")", 1); k += 2; continue }
      if (c == "`") { if (lvl > 0 && ctx[lvl] == "`") unnest(); else nest("`", 1); k++; continue }
      if (c == "(") { endword(); nest(")", 0); k++; continue }
      if (c == ")") { if (lvl > 0 && ctx[lvl] == ")") unnest(); else endseg(); k++; continue }
      if (c == "<" && nx == "<") {
        # A heredoc: its body, from the next line to its delimiter, is skipped.
        endword(); k += 2
        if (substr(line, k, 1) == "<") { redir[lvl] = 1; k++; continue }
        strip = 0
        if (substr(line, k, 1) == "-") { strip = 1; k++ }
        while (substr(line, k, 1) == " " || substr(line, k, 1) == "\t") k++
        delim = ""
        while (k <= len) {
          t = substr(line, k, 1)
          if (index(" \t;&|()<>", t)) break
          if (t != sq && t != "\"" && t != "\\") delim = delim t
          k++
        }
        hn++; HD[hn] = delim; HS[hn] = strip
        continue
      }
      if (c == ">" || c == "<" || (c == "&" && nx == ">")) {
        # A redirection: its target word, and a file descriptor before it, are dropped.
        if (inw[lvl] && cur[lvl] ~ /^[0-9]+$/) { cur[lvl] = ""; inw[lvl] = 0 } else endword()
        k++
        while (k <= len && index(">&|", substr(line, k, 1))) k++
        if (substr(line, k, 1) != "(") redir[lvl] = 1
        continue
      }
      if (c == ";" || c == "|" || c == "&") { endseg(); k++; continue }
      if (c == " " || c == "\t") { endword(); k++; continue }
      if (c == "#" && !inw[lvl]) { k = len + 1; continue }
      add(c); k++
    }
    if (cont) continue
    s = st[lvl]
    if (s == "s" || s == "d") { add("\n"); continue }
    endseg()
    for (h = 1; h <= hn; h++) {
      while (li < nl) {
        li++; t = LN[li]
        if (HS[h]) sub(/^\t+/, "", t)
        if (t == HD[h]) break
      }
    }
    hn = 0
  }
  while (lvl > 0) unnest()
  endseg()
}
BEGIN {
  sq = sprintf("%c", 39)
  home = ENVIRON["HOME"]
  if (home == "") home = "$"
  pn = split("! { if then elif else while until do time command exec builtin nohup env sudo nice timeout xargs", pw, " ")
  for (px = 1; px <= pn; px++) PRE[pw[px]] = 1
}
{ src = src (NR > 1 ? "\n" : "") $0 }
END {
  rest = src
  while (match(rest, /"([^"\\]|\\.)*"/)) {
    key = substr(rest, RSTART + 1, RLENGTH - 2)
    rest = substr(rest, RSTART + RLENGTH)
    if (key != "tool_name" && key != "cwd" && key != "command") continue
    if (!match(rest, /^[ \t\r\n]*:[ \t\r\n]*"([^"\\]|\\.)*"/)) continue
    v = substr(rest, 1, RLENGTH)
    rest = substr(rest, RLENGTH + 1)
    sub(/^[^"]*"/, "", v)
    if (!(key in J)) J[key] = unjson(substr(v, 1, length(v) - 1))
  }
  if (!("tool_name" in J) || J["tool_name"] != "Bash" || !("command" in J)) exit 0
  cwd = ("cwd" in J) ? J["cwd"] : ""
  queue(J["command"], cwd)
  for (qi = 1; qi <= qn && qi <= 20; qi++) lex(Q[qi], QD[qi])
  if (np) print "=" cwd found
}
'); then
  printf '%s' "$input" | grep -Eq 'push|pr +(create|new|ready)'
  [ $? -eq 1 ] && exit 0
  echo "Gannin's local review couldn't read this command, so it is held to be safe." >&2
  exit 2
fi
[ -n "$pushes" ] || exit 0
command -v git >/dev/null 2>&1 || { echo "Gannin's local review needs git to tell which commit this sends, and git isn't on the PATH here, so it is held." >&2; exit 2; }
cwd= held= unknown= wt= sha=
while IFS= read -r line; do
  case $line in
    =*) cwd=${line#=}; continue ;;
    +*) d=${line#+} ;;
    *) d= ;;
  esac
  if [ -n "$d" ] && [ -d "$d" ]; then
    git -C "$d" rev-parse --git-dir >/dev/null 2>&1 || continue
    s=$(git -C "$d" rev-parse HEAD 2>/dev/null)
    [ -n "$s" ] && grep -qx "$s" "$gate/clear" 2>/dev/null && continue
    [ -z "$wt" ] && wt=$d sha=$s
  else
    unknown=1
  fi
  held=1
done <<EOF
$pushes
EOF
[ -n "$held" ] || exit 0
if [ -z "$wt" ]; then
  wt=$cwd
  [ -n "$cwd" ] && sha=$(git -C "$cwd" rev-parse HEAD 2>/dev/null)
fi
# Only a push that cannot be placed gets here with a cleared commit: it
# stays held, and a round on that commit again would find nothing new.
if ! { [ -n "$sha" ] && grep -qx "$sha" "$gate/clear" 2>/dev/null; }; then
  # A token new each time, so the app can tell a new request from one it
  # has taken up, even one for the same commit.
  token=$(date +%s)-$$
  tmp="$gate/request.$$"
  if ! { mkdir -p "$gate" && printf '%s\n%s\n%s\n' "$token" "$wt" "$sha" > "$tmp" && mv -f "$tmp" "$gate/request"; }; then
    echo "Gannin couldn't ask for its local review (it can't write to $gate), so this is held: tell the person running this session." >&2
    exit 2
  fi
fi
if [ -n "$unknown" ]; then
  why="Gannin checks each commit on this Mac before it is pushed or a pull request opened, and couldn't tell which repository this command sends from, so it is held. Run it again from the worktree as a plain git push (or gh pr create), or with git -C and a plain path, so Gannin can check that commit."
else
  why="Gannin checks each commit on this Mac before it is pushed or a pull request opened, and has started on $(printf %s "$sha" | cut -c1-7). Its findings will be sent to you here: wait for them without pushing, deal with them, then push again."
fi
printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"%s"}}' "$why"
exit 0
"##;

pub fn gate_dir(session_dir: &Path) -> PathBuf {
    session_dir.join("gate")
}

/// A round the gate hook asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct GateRequest {
    /// New each time the hook writes a request, so one for a commit already
    /// reviewed is told from the request taken up before it.
    pub token: String,
    pub worktree: PathBuf,
    pub sha: String,
}

/// The round waiting in `gate/request`, if there is one: its first three
/// lines are the token, the worktree and the commit. A file of two lines,
/// the worktree and the commit, as a hook from before the token writes it,
/// has its modification time for a token.
pub fn pending_request(session_dir: &Path) -> Option<GateRequest> {
    let path = gate_dir(session_dir).join("request");
    let text = std::fs::read_to_string(&path).ok()?;
    let lines: Vec<&str> = text.lines().collect();
    let (token, worktree, sha) = match lines.as_slice() {
        [token, worktree, sha, ..] => (token.trim().to_string(), *worktree, sha.trim()),
        [worktree, sha] => (format!("{:?}", std::fs::metadata(&path).and_then(|m| m.modified()).ok()?), *worktree, sha.trim()),
        _ => return None,
    };
    (!token.is_empty() && !worktree.is_empty()).then(|| GateRequest { token, worktree: PathBuf::from(worktree), sha: sha.to_string() })
}

/// Lets a commit through the gate (a clear round, or Push Anyway): here,
/// and for a session on a server, in its folder there, where its hook reads it.
pub fn clear(session_dir: &Path, sha: &str, server: Option<&crate::servers::Server>) {
    if let Some(server) = server {
        let gate = crate::launch::quote_path(&gate_dir(session_dir));
        let sha = crate::launch::quote(sha);
        let _ = crate::servers::command(server, &format!("mkdir -p {gate} && printf '%s\\n' {sha} >> {gate}/clear && rm -f {gate}/request"), None);
    }
    let dir = gate_dir(session_dir);
    let _ = std::fs::create_dir_all(&dir);
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("clear")) {
        let _ = writeln!(f, "{sha}");
    }
    let _ = std::fs::remove_file(dir.join("request"));
}

// MARK: - A local round

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Finding {
    pub severity: String,
    pub path: String,
    #[serde(default)]
    pub line: Option<i64>,
    pub comment: String,
    #[serde(default)]
    pub reviewer: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct StepResult {
    pub label: String,
    pub provider: String,
    /// done, failed, holding
    pub status: String,
    pub summary: String,
    pub findings: Vec<Finding>,
    /// Every finding of this reviewer's holds the push, not only blockers
    /// and majors.
    #[serde(default)]
    pub holds_all: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct LocalRun {
    pub round: u32,
    /// waiting, running, holding, clear
    pub status: String,
    pub sha: String,
    pub steps: Vec<StepResult>,
    /// Commits let through by Push Anyway.
    #[serde(default)]
    pub overridden: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Run {
    pub workflow: String,
    /// done, running, skipped
    pub prepare: String,
    pub local: LocalRun,
}

pub fn read_run(session_dir: &Path) -> Option<Run> {
    std::fs::read(session_dir.join("workflow-run.json")).ok().and_then(|b| serde_json::from_slice(&b).ok())
}

pub fn write_run(session_dir: &Path, run: &Run) {
    let _ = std::fs::write(session_dir.join("workflow-run.json"), serde_json::to_vec_pretty(run).unwrap_or_default());
}

pub fn read_workflow(session_dir: &Path) -> Option<Workflow> {
    std::fs::read(session_dir.join("workflow.json")).ok().and_then(|b| serde_json::from_slice(&b).ok())
}

/// The fenced JSON list a reviewer ends with; None when there's no list.
fn findings_in(reply: &str, reviewer: &str) -> Option<Vec<Finding>> {
    let list = crate::agent::extract_json_value(reply, |v| v.is_array())?.as_array()?.clone();
    Some(
        list.into_iter()
            .filter_map(|f| {
                Some(Finding {
                    severity: f["severity"].as_str().unwrap_or("minor").to_lowercase(),
                    path: f["path"].as_str().unwrap_or("").to_string(),
                    line: f["line"].as_i64(),
                    comment: f["comment"].as_str()?.to_string(),
                    reviewer: reviewer.to_string(),
                })
            })
            .collect(),
    )
}

fn run_command(server: Option<&crate::servers::Server>, dir: &Path, command: &str) -> (bool, String, Duration) {
    let started = Instant::now();
    if let Some(server) = server {
        // Its exit code as the last line, so a failure keeps its output.
        let script = format!("cd {} || exit 1\n( {command} ) 2>&1\necho \"__exit=$?\"\n", crate::launch::quote_path(dir));
        let out = crate::servers::command(server, r#"exec "${SHELL:-/bin/bash}" -lc 'exec bash -s'"#, Some(script.as_bytes()));
        let took = started.elapsed();
        return match out {
            Ok(out) => {
                let text = String::from_utf8_lossy(&out);
                let mut lines: Vec<&str> = text.lines().collect();
                let ok = lines.last().and_then(|l| l.strip_prefix("__exit=")).is_some_and(|code| code.trim() == "0");
                if lines.last().is_some_and(|l| l.starts_with("__exit=")) {
                    lines.pop();
                }
                (ok, lines[lines.len().saturating_sub(25)..].join("\n"), took)
            }
            Err(e) => (false, e, took),
        };
    }
    let shell = crate::paths::shell();
    let out = Command::new(shell).args(["-l", "-c", &format!("{command} 2>&1")]).current_dir(dir).output();
    let took = started.elapsed();
    match out {
        Ok(out) => {
            let text = String::from_utf8_lossy(&out.stdout);
            let lines: Vec<&str> = text.lines().collect();
            (out.status.success(), lines[lines.len().saturating_sub(25)..].join("\n"), took)
        }
        Err(e) => (false, e.to_string(), took),
    }
}

/// Runs the local steps on the worktree: reviewers (in parallel, told
/// what earlier rounds found) and commands. Their results, and whether the
/// gate is clear.
/// For a session on a server everything runs there, in its worktree.
pub fn local_round(worktree: &Path, workflow: &Workflow, specialists: &[Specialist], round: u32, earlier: &[Finding], server: Option<&crate::servers::Server>) -> (Vec<StepResult>, bool) {
    let steps: Vec<Step> = workflow.steps_when(When::Local).into_iter().cloned().collect();
    let base_ref = match server {
        Some(server) => crate::servers::git(server, worktree, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]).ok(),
        None => Command::new("git").args(["-C"]).arg(worktree).args(["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]).output().ok().map(|o| o.stdout),
    };
    let base = base_ref.map(|o| String::from_utf8_lossy(&o).trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "origin/main".into());
    let earlier_text = if earlier.is_empty() {
        String::new()
    } else {
        format!(
            "\n\nEarlier rounds found these; check whether each is now dealt with (fixed, or answered in the commits) and leave those out:\n{}",
            earlier.iter().map(|f| format!("- [{}] {}:{} {}", f.severity, f.path, f.line.unwrap_or(0), f.comment)).collect::<Vec<_>>().join("\n")
        )
    };
    let handles: Vec<_> = steps
        .into_iter()
        .map(|step| {
            let (worktree, specialists, base, earlier_text, server) = (worktree.to_path_buf(), specialists.to_vec(), base.clone(), earlier_text.clone(), server.cloned());
            std::thread::spawn(move || {
                let label = step.label(&specialists);
                let holds_all = step.holds.as_deref() == Some("all");
                if let Some(command) = &step.command {
                    let (ok, tail, took) = run_command(server.as_ref(), &worktree, command);
                    return StepResult {
                        label,
                        provider: "Command".into(),
                        status: if ok { "done".into() } else { "failed".into() },
                        summary: if ok { format!("Passed in {}s.", took.as_secs()) } else { format!("Failed after {}s:\n{tail}", took.as_secs()) },
                        findings: Vec::new(),
                        holds_all: false,
                    };
                }
                // A step's provider, else its specialist's.
                if step.provider.as_deref().or(specialist(&step, &specialists).and_then(|s| s.provider.as_deref())) == Some("junie") {
                    return StepResult { label, provider: "Junie".into(), status: "done".into(), summary: "Junie doesn't run here yet.".into(), findings: Vec::new(), holds_all: false };
                }
                let provider = step_provider(&step, &specialists);
                let provider_label = provider.label().to_string();
                if round > step.round_count() {
                    return StepResult { label, provider: provider_label, status: "done".into(), summary: format!("Its {} rounds are done.", step.round_count()), findings: Vec::new(), holds_all: false };
                }
                let prompt = format!(
                    "{}Review the change in this git worktree before it's pushed: everything since it left {base} (`git diff $(git merge-base HEAD {base})`), committed or not. Don't change anything. Look for bugs, missed cases, security problems and code that doesn't fit the repo; comment only on what the change touches.{earlier_text}\n\nEnd your reply with one fenced ```json block: a list of findings, most important first, each {{\"path\": \"<file>\", \"line\": <line in the new file>, \"severity\": \"blocker\" | \"major\" | \"minor\" | \"nit\", \"comment\": \"<what's wrong and what to do>\"}}. Give [] when there's nothing.",
                    persona(&step, &specialists)
                );
                match ask_agent_on(provider, server.as_ref(), &worktree, &prompt, model(&step, &specialists).as_deref(), Duration::from_secs(15 * 60)) {
                    Ok(reply) => match findings_in(&reply, &label) {
                        Some(findings) => StepResult {
                            label,
                            provider: provider_label,
                            status: "done".into(),
                            summary: if findings.is_empty() { "Found nothing.".into() } else { format!("{} finding{}.", findings.len(), if findings.len() == 1 { "" } else { "s" }) },
                            findings,
                            holds_all,
                        },
                        None => StepResult { label, provider: provider_label, status: "failed".into(), summary: "Gave no list of findings.".into(), findings: Vec::new(), holds_all },
                    },
                    Err(error) => StepResult { label, provider: provider_label, status: "failed".into(), summary: error, findings: Vec::new(), holds_all },
                }
            })
        })
        .collect();
    let mut results: Vec<StepResult> = handles.into_iter().filter_map(|h| h.join().ok()).collect();
    let blocking = |f: &Finding| matches!(f.severity.as_str(), "blocker" | "major");
    let commands_pass = results.iter().filter(|r| r.provider == "Command").all(|r| r.status == "done");
    let open_blocking = results.iter().any(|r| r.findings.iter().any(|f| r.holds_all || blocking(f)));
    // Out of rounds: a reviewer's findings no longer hold the push.
    let rounds_left = workflow.steps_when(When::Local).iter().any(|s| s.command.is_none() && s.provider.as_deref() != Some("junie") && round < s.round_count());
    let clear = commands_pass && (!open_blocking || !rounds_left);
    for r in &mut results {
        if r.provider != "Command" && r.findings.iter().any(|f| r.holds_all || blocking(f)) && !clear {
            r.status = "holding".into();
        }
    }
    (results, clear)
}

/// What the session is told after a round.
pub fn round_message(round: u32, sha: &str, results: &[StepResult], clear: bool) -> String {
    let short = &sha[..sha.len().min(7)];
    let all: Vec<&Finding> = results.iter().flat_map(|r| r.findings.iter()).collect();
    let line = |f: &&Finding| format!("- [{}] {}{}: {} ({})", f.severity, f.path, f.line.map(|l| format!(":{l}")).unwrap_or_default(), f.comment, f.reviewer);
    let blocking: Vec<String> = all.iter().filter(|f| matches!(f.severity.as_str(), "blocker" | "major")).map(line).collect();
    let suggestions: Vec<String> = all.iter().filter(|f| !matches!(f.severity.as_str(), "blocker" | "major")).map(line).collect();
    let failed: Vec<String> = results.iter().filter(|r| r.provider == "Command" && r.status == "failed").map(|r| format!("- `{}`: {}", r.label, r.summary)).collect();
    let mut out = if clear {
        format!("Gannin's local review is clear for {short} (round {round}): push when you're ready.")
    } else {
        format!("Gannin's local review, round {round}, on {short}, holds the push.")
    };
    if !failed.is_empty() {
        out.push_str(&format!("\n\nCommands that failed (make them pass):\n{}", failed.join("\n")));
    }
    if !blocking.is_empty() {
        out.push_str(&format!(
            "\n\n{}:\n{}",
            if clear { "Blockers and majors from its last round (its rounds are done, so these no longer hold the push; still deal with them)" } else { "Blockers and majors (fix them or say why not, commit, then push again)" },
            blocking.join("\n")
        ));
    }
    if !suggestions.is_empty() {
        out.push_str(&format!("\n\nSuggestions (minors and nits; take them or leave them, no need for another round):\n{}", suggestions.join("\n")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// Runs git in `dir` with no global or system config, so a developer's
    /// settings (signing, hooks) can't change what the tests see.
    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// A folder of its own for one test, removed when dropped. It is the
    /// hook's `$HOME`, and holds the session folder and the hook's script.
    struct Scratch {
        home: PathBuf,
        session: PathBuf,
        script: PathBuf,
    }

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let home = std::env::temp_dir().join(format!("gannin-gate-test-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&home);
            let session = home.join("session dir");
            std::fs::create_dir_all(&session).unwrap();
            let script = home.join("gate.sh");
            std::fs::write(&script, gate_hook(&session)).unwrap();
            Scratch { home, session, script }
        }

        /// A repo at `home/<name>` with one commit, and that commit.
        fn repo(&self, name: &str) -> (PathBuf, String) {
            let path = self.home.join(name);
            std::fs::create_dir_all(&path).unwrap();
            git(&path, &["init", "-q"]);
            git(&path, &["-c", "user.name=T", "-c", "user.email=t@example.com", "commit", "-q", "--allow-empty", "-m", name]);
            let head = git(&path, &["rev-parse", "HEAD"]);
            (path, head)
        }

        fn clear(&self, sha: &str) {
            let dir = gate_dir(&self.session);
            std::fs::create_dir_all(&dir).unwrap();
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("clear")).unwrap();
            writeln!(f, "{sha}").unwrap();
        }

        /// Runs the hook on a tool call, as Claude Code would: whether it
        /// held the call, and the round it asked for (worktree and commit).
        fn run(&self, tool: &str, cwd: &Path, command: &str) -> (bool, Option<(PathBuf, String)>) {
            let _ = std::fs::remove_file(gate_dir(&self.session).join("request"));
            let input = serde_json::json!({
                "session_id": "s",
                "transcript_path": "/t.jsonl",
                "cwd": cwd.to_str().unwrap(),
                "permission_mode": "default",
                "hook_event_name": "PreToolUse",
                "tool_name": tool,
                "tool_input": { "command": command, "description": "d" },
                "tool_use_id": "x",
            })
            .to_string();
            let mut child = Command::new("bash")
                .arg(&self.script)
                .current_dir(&self.home)
                .env("HOME", &self.home)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success(), "{command}: {:?}, {}", out.status, String::from_utf8_lossy(&out.stderr));
            let stdout = String::from_utf8_lossy(&out.stdout);
            let held = !stdout.trim().is_empty();
            if held {
                let decision: serde_json::Value = serde_json::from_str(&stdout).unwrap();
                assert_eq!(decision["hookSpecificOutput"]["permissionDecision"], "deny", "{command}: {stdout}");
            }
            // The request is written under a name of its own and moved into place.
            if let Ok(entries) = std::fs::read_dir(gate_dir(&self.session)) {
                for entry in entries {
                    let name = entry.unwrap().file_name().to_string_lossy().to_string();
                    assert!(name == "request" || name == "clear", "{command}: left {name} behind");
                }
            }
            (held, pending_request(&self.session).map(|r| (r.worktree, r.sha)))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.home);
        }
    }

    #[test]
    fn pending_request_reads_a_token_and_the_older_two_lines() {
        let dir = std::env::temp_dir().join(format!("gannin-gate-test-request-{}", std::process::id()));
        std::fs::create_dir_all(gate_dir(&dir)).unwrap();
        let file = gate_dir(&dir).join("request");
        std::fs::write(&file, "123-4\n/work/tree\nabc123\n").unwrap();
        assert_eq!(pending_request(&dir), Some(GateRequest { token: "123-4".into(), worktree: "/work/tree".into(), sha: "abc123".into() }));
        std::fs::write(&file, "/work/tree\nabc123\n").unwrap();
        let old = pending_request(&dir).unwrap();
        assert_eq!((old.worktree, old.sha), (PathBuf::from("/work/tree"), "abc123".to_string()));
        assert!(!old.token.is_empty());
        std::fs::write(&file, "/work/tree\n").unwrap();
        assert_eq!(pending_request(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gate_hook_names_a_session_folder_under_home_from_home() {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        if home.as_os_str().is_empty() {
            return;
        }
        let hook = gate_hook(&home.join("gannin's sessions/one"));
        assert!(hook.starts_with("gate=\"$HOME\"/'gannin'\\''s sessions/one/gate'\n"), "{hook}");
    }

    #[test]
    fn gate_hook_holds_a_push_after_a_quote_in_the_command() {
        let s = Scratch::new("quotes");
        let (repo, head) = s.repo("repo");
        for command in [
            "git push",
            "git commit -m \"fix it\" && git push",
            "git commit -m \"$(cat <<'EOF'\nFix the thing\n\nCo-Authored-By: C <c@example.com>\nEOF\n)\" && git push -u origin HEAD",
            "GIT_SSH_COMMAND=\"ssh -i k\" git push",
            "bash -c \"git push\"",
            "npm test; git push",
            "git add .\ngit commit -m wip\ngit push",
            "git -c push.default=current push",
            "git --no-pager push",
            "git push 2>&1 | tail -5",
            "(git push)",
            "gh pr create --title \"t\" --body \"b\"",
            "gh pr ready",
        ] {
            assert_eq!(s.run("Bash", &repo, command), (true, Some((repo.clone(), head.clone()))), "{command}");
        }
    }

    #[test]
    fn gate_hook_holds_a_push_in_the_directory_it_names() {
        let s = Scratch::new("dirs");
        let (repo, head) = s.repo("repo");
        let (spaced, spaced_head) = s.repo("my repo");
        let (harness, _) = s.repo("harness");
        let in_repo = (true, Some((repo.clone(), head.clone())));
        let in_spaced = (true, Some((spaced.clone(), spaced_head.clone())));
        let (r, sp) = (repo.display(), spaced.display());
        assert_eq!(s.run("Bash", &harness, &format!("git -C \"{sp}\" push")), in_spaced);
        assert_eq!(s.run("Bash", &harness, &format!("cd \"{sp}\" && git push")), in_spaced);
        assert_eq!(s.run("Bash", &harness, &format!("git -C '{r}' push")), in_repo);
        assert_eq!(s.run("Bash", &harness, &format!("git  -C  {r}  push")), in_repo);
        assert_eq!(s.run("Bash", &harness, &format!("cd {r}; git push")), in_repo);
        assert_eq!(s.run("Bash", &harness, &format!("cd {r}\ngit push")), in_repo);
        assert_eq!(s.run("Bash", &harness, "git -C ~/repo push"), in_repo);
        assert_eq!(s.run("Bash", &harness, "git -C $HOME/repo push"), in_repo);
        assert_eq!(s.run("Bash", &s.home, "git -C repo push"), in_repo);
    }

    #[test]
    fn gate_hook_holds_a_push_it_cannot_place_whatever_is_cleared() {
        let s = Scratch::new("unknown");
        let (harness, head) = s.repo("harness");
        for command in ["git -C $WORKTREE push", "git -C /no/such/folder push", "cd \"$(mktemp -d)\" && git push"] {
            assert_eq!(s.run("Bash", &harness, command), (true, Some((harness.clone(), head.clone()))), "{command}");
        }
        // The commit it asks a round on being clear doesn't let it through.
        s.clear(&head);
        assert_eq!(s.run("Bash", &harness, "git -C $WORKTREE push"), (true, None));
    }

    #[test]
    fn gate_hook_holds_until_every_push_in_the_call_is_cleared() {
        let s = Scratch::new("both");
        let (repo, head) = s.repo("repo");
        let (_, harness_head) = s.repo("harness");
        let command = "git -C repo push && git -C harness push";
        s.clear(&harness_head);
        assert_eq!(s.run("Bash", &s.home, command), (true, Some((repo.clone(), head.clone()))));
        s.clear(&head);
        assert_eq!(s.run("Bash", &s.home, command), (false, None));
    }

    #[test]
    fn gate_hook_lets_through_what_isnt_a_push_to_check() {
        let s = Scratch::new("through");
        let (repo, head) = s.repo("repo");
        for command in [
            "ls",
            "echo git push",
            "grep -rn git push docs",
            "git pushall",
            "git stash push -m x",
            "git commit -m \"then gh pr create\"",
            "cat > notes.md <<'EOF'\ngit push\nEOF",
        ] {
            assert_eq!(s.run("Bash", &repo, command), (false, None), "{command}");
        }
        // Another tool, a push from a folder outside any repo, a cleared commit.
        assert_eq!(s.run("Read", &repo, "git push"), (false, None));
        let plain = s.home.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(s.run("Bash", &plain, "git push"), (false, None));
        s.clear(&head);
        assert_eq!(s.run("Bash", &repo, "git commit -m \"x\" && git push"), (false, None));
    }
}
