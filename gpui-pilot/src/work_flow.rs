//! Running a Work on This session through its workflow (docs/workflows.md).
//!
//! - **Prepare**: each step runs once, headless (`claude -p`, read only),
//!   in the harness before the session's claude starts; the start script
//!   waits while `preparing` is in the session's folder. Their notes go
//!   into the brief.
//! - **Local review**: a PreToolUse hook holds `git push`, `gh pr create`
//!   and `gh pr ready` until the gate is clear for the commit being pushed
//!   (`gate/clear` lists cleared commits). A held push asks for a round
//!   with a file of its own in `gate/requests`, named by a token new each
//!   time and holding the token, the repository's top level and the commit
//!   (`pending_requests`). The app runs the local steps on it (reviewers
//!   headless and read only, commands in the worktree), and sends what
//!   they found to the session. It answers each request once and removes
//!   its file then (`RequestQueue`, `remove_requests`). Clear when no
//!   blocker or major is open and every command passes, or once a
//!   reviewer's rounds run out (its findings still go to the session); and
//!   never unless the worktree's HEAD was the commit, with nothing
//!   uncommitted, when the round began and when it ended (`check_worktree`).
//! - Its progress is kept in `workflow-run.json`, for the panel's strip,
//!   with each repository's rounds and findings kept apart (`RepoCheck`).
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
/// for the commit (see the module's notes and `GATE_SCRIPT`). Claude Code
/// runs it with `sh -c`. It is POSIX sh and awk, and uses git, mkdir, mv,
/// rm and date. The session's folder is named from `$HOME` where it is
/// under it, as the other hooks name it, so the hook finds it on a server
/// whose home is elsewhere.
pub fn gate_hook(session_dir: &Path) -> String {
    // GATE_SCRIPT starts with a newline, which ends the `gate=` line.
    format!("gate={}{GATE_SCRIPT}", crate::launch::quote_path(&gate_dir(session_dir)))
}

/// Seconds Claude Code lets the gate hook run: far more than reading even
/// the largest call it reads takes. Its setting also has `onFailure:
/// "block"` (Claude Code 2.1.295 and later). Without it, a PreToolUse hook
/// that times out lets the call go ahead.
pub const GATE_TIMEOUT_SECONDS: u64 = 60;

/// `gate_hook`'s script after its `gate=` line. A plain constant rather
/// than part of the `format!`, so the awk program's braces aren't doubled.
///
/// It fails closed: the call is blocked (exit 2, with a message on stderr)
/// when awk is missing, a call that pushes finds git missing or not
/// working, the call's JSON has no `tool_name` (or, for Bash, no
/// `tool_input.command`), or awk fails or stops before saying what to do.
/// The body runs in a subshell, and any exit status but 0 or 2 is turned
/// into a block too.
///
/// One awk program reads the call. It takes `tool_name`, `cwd` and
/// `tool_input.command` from the JSON by its structure (a `command` key in
/// another object or inside a string isn't the call's) and decodes their
/// escapes, `\uXXXX` included, to the bytes they stand for. It splits the
/// command where the shell would: at newlines, `;`, `&`, `|`, brackets,
/// `$(` and backticks outside quotes, keeping quoted text one word, dropping
/// comments, redirections and here-document bodies. The text around a
/// command substitution stays one command. What is in `$( )`, backticks
/// (inside double quotes too), arithmetic and a here-document that expands
/// is read as commands of their own, and so are the scripts given to
/// `bash -c`/`sh -c`, `eval` and `env -S`, in the order they run.
///
/// Each command's word is found past `VAR=value`, `function name`, shell
/// keywords and wrappers (`env`, `command`, `exec`, `nohup`, `time`,
/// `sudo`, `nice`, `timeout`, `xargs`, `stdbuf`, `caffeinate`, `setsid`,
/// `arch`, `xcrun` and others, named by their path or not), skipping their
/// options that take a value. A command is a push when that word is `git`
/// (any letter case) with the subcommand `push` after git's own options,
/// `git-push`, or `gh pr create`, `gh pr new` or `gh pr ready`. A command
/// that only mentions the words isn't one, nor is `--dry-run`, `--help`,
/// `-n` or `-h` (in a bundle too, up to an `o`, which takes a value), a
/// deletion, `gh pr ready --undo` or `gh pr create --help`.
///
/// A push runs in the directory its `git -C` or `env -C` (`--chdir`,
/// `sudo -D`) names, else the last `cd` before it (one inside `( )`, `$( )`,
/// backticks or `bash -c` lasts to their end, one inside `eval` lasts), else
/// the call's `cwd`, taken literally. `~` and `$HOME` are expanded. A `cd`
/// follows symlinks as the shell does, `-C` as the program does.
/// `GIT_WORK_TREE=`, or `GIT_DIR=` of a `.git` folder, in front of `git`
/// names the directory instead. Then:
/// - A push from a directory that isn't in a repository, or whose
///   repository has no commit yet, goes ahead.
/// - It is reviewed at that repository's top level (as the directory was
///   reached, symlinks kept, when git agrees that is the folder), never a
///   subdirectory. Inside a `.git` folder or a bare repository there is no
///   top level, and the push is held as one it can't place.
/// - The call is held while any push's commit isn't in `clear`, and the
///   request is for the first such push.
/// - A push after a command in the same call that moves HEAD in the same
///   repository (`git commit`, a checkout of a branch, a pull,
///   `gh pr checkout`, `git update-ref`, `git branch -f` and the like) is
///   held with no request: the commit it would push isn't made yet.
/// - A push of a branch that isn't checked out (`git push origin other`,
///   `--all`, `--branches`, `--mirror` and their abbreviations, a refspec
///   with a `*` or a bare `:`) is held with no request unless that commit is
///   clear, as a round reviews what is checked out. A refspec's source is
///   judged by the commit it names; a tag pushed as a tag isn't looked at.
///   A push naming only other branches whose commits are clear goes ahead.
/// - `$(git branch --show-current)` in a refspec is the checked out branch
///   where the substitution runs; any other substitution there holds the
///   push with no request, asking for an explicit branch.
/// - A push whose directory can't be told (a variable, a substitution, a
///   folder that isn't there, `cd -`, `--git-dir`, quotes that don't pair
///   up, an earlier `export GIT_DIR`) is held. The request is for the HEAD
///   of the call's `cwd` if that isn't clear yet, else there is none, and
///   Claude is asked to push from inside the worktree.
/// - A worktree whose path has a line break in it isn't written as a
///   request: the call is held and Claude told why.
/// - The request (a token new each time, the worktree, the commit) is a
///   file of its own in `requests`, named by its token: written under the
///   name with a dot in front and moved into place. Calls held at the same
///   moment each leave theirs. The hook never removes one: the app does,
///   once it has answered it (`remove_requests`). When it can't be written
///   the call is held, saying the review couldn't start.
///
/// A call too large to read is held whatever it holds, with a message
/// saying which limit it is past: more than 400,000 bytes of JSON, 1000
/// command substitutions, 3000 commands, 10 pushes or 20 refspecs; a
/// command of more than 4000 words, a word of more than 5000 quotes and
/// escapes, or scripts nested more than 50 deep. Each is checked before the
/// work it bounds. Under them, reading is linear in the size of the call,
/// and the shell and git runs (a few for each push, one for each refspec)
/// are bounded by the pushes and refspecs.
///
/// It reads words, not what the shell would do with them, so it keeps a
/// session to the review and isn't a security boundary: a push built from a
/// variable, an alias, a script file, a wrapper it doesn't know,
/// `echo ... | sh`, a here-document fed to a shell, `git subtree push`,
/// `gh api` or `gh pr create --head <other branch>` gets round it, as does a
/// plain `git push` that the repository's configuration widens. A `cd` that
/// never runs (`false && cd /tmp`) or sits in a function body is read as
/// run, and a `case` pattern's `)` inside `$( )` ends it early.
///
/// The awk program sits in single quotes: it has no `'` of its own (`sq`
/// makes one, and its text writes `\047`).
const GATE_SCRIPT: &str = r##"
# Run in a subshell so that however the body ends, the status the hook
# exits with is 0 (let through, or a JSON denial) or 2 (blocked, with the
# body's own message on stderr). Any other status means it didn't run as
# written, and is turned into a block here.
(
export LC_ALL=C
unset CDPATH
command -v awk >/dev/null 2>&1 || { echo "Gannin's local review needs awk, which isn't on this box, so this is blocked to be safe." >&2; exit 2; }
out=$(GANNIN_GATE=$gate awk '
# Read as bytes, not characters (LC_ALL=C): in a UTF-8 locale the Mac\047s awk
# fails on a line that isn\047t valid UTF-8, so a command with such text in it
# would go unread, and decode writes UTF-8 a byte at a time with %c.
BEGIN {
  RS = "\034"; sq = sprintf("%c", 39)
  home = ENVIRON["HOME"]; gatedir = ENVIRON["GANNIN_GATE"]
  maxwords = 4000; maxpieces = 5000
  special = "[ \t\n\\\\\047\"$`;&|()<>#]"
  split("env command exec nohup time sudo nice builtin timeout xargs coproc stdbuf caffeinate setsid arch xcrun", L, " ")
  for (k in L)WRAP[L[k]] = 1
  split("! { } if then else elif do while until", L, " ")
  for (k in L)KEYWORD[L[k]] = 1
  # A wrapper option whose value is the next word, not the command.
  split("env:-u env:-P env:-a env:--unset env:--argv0 sudo:-u sudo:-g sudo:-C sudo:-h sudo:-p sudo:-r sudo:-t sudo:-U sudo:-R sudo:-T sudo:--user sudo:--group nice:-n nice:--adjustment exec:-a timeout:-s timeout:-k timeout:--signal timeout:--kill-after xargs:-n xargs:-I xargs:-L xargs:-P xargs:-d xargs:-E xargs:-s xargs:-J xargs:-R xargs:-S time:-f time:-o caffeinate:-t caffeinate:-w stdbuf:-i stdbuf:-o stdbuf:-e stdbuf:--input stdbuf:--output stdbuf:--error arch:-d arch:-e arch:-arch arch:-family xcrun:-sdk xcrun:--sdk xcrun:-toolchain xcrun:--toolchain", L, " ")
  for (k in L)VALOPT[L[k]] = 1
  # Options of git itself that take the next word as their value.
  split("-c --config-env --namespace --super-prefix --exec-path --attr-source", L, " ")
  for (k in L)GITVAL[L[k]] = 1
  split("--push-option --receive-pack --exec --repo", L, " ")
  for (k in L)PUSHVAL[L[k]] = 1
  split("-m -F -C -c -t --message --file --author --date --reuse-message --reedit-message --template", L, " ")
  for (k in L)MSGVAL[L[k]] = 1
  split("-t -b -B -H -F -a -l -m -p -r -R --title --body --base --head --body-file --assignee --label --milestone --project --reviewer --repo --template", L, " ")
  for (k in L)GHVAL[L[k]] = 1
  waiting = "Its findings will come to you here: wait for them without pushing, deal with them, then push again."
  plain = "Push with a plain git push from inside the worktree, or git -C and its full path, so Gannin can tell what is pushed."
}
# The input is read as one record (it has no \034 to split it at, and if it
# had, the records are joined by it again): adding a line at a time to the
# text is quadratic in the number of lines.
{ input = input (NR > 1 ? "\034" : "") $0 }

# ---- What the hook tells the shell after it: one action, then a "." line,
# so output cut short by a crash is never taken for a decision.
function done() { print "."; exit }
function deny(m) { print "D" m; done() }
function fail(m) { print "2" m; done() }
# Holds the call and asks for a round on commit sha in folder top. The
# request is a line a field, so a folder whose name has a line break in it
# cant be written.
function ask(top, sha, m) {
  if (index(top, "\n") || index(top, "\r")) deny("This is held, but Gannin\047s local review can\047t take a folder whose name has a line break in it. Push from a checkout whose path has none.")
  print "Q" sha; print "W" top; deny(m)
}

# ---- Reading the JSON.
# The call\047s `tool_name` and `cwd` (top-level keys) and `command` (a key of
# `tool_input`), each the first string of that name, as written in the JSON,
# escapes and all. It reads the strings and brackets, so a key of the same
# name in a string or deeper in the call isn\047t taken for one of these.
function jsonpick(s,   n, depth, key, haskey, i, c, vs, v, k, chunk, okey) {
  n = length(s); depth = 0; key = ""; haskey = 0
  for (i = 1; i <= n; i++) {
    c = substr(s, i, 1)
    if (c == "\"") {
      # Found in chunks up to its next quote or backslash and taken whole:
      # building it up a piece at a time is quadratic in its length.
      i++; vs = i
      while (i <= n) {
        chunk = substr(s, i, 2048)
        if (match(chunk, /["\\]/)) {
          i += RSTART - 1
          if (substr(s, i, 1) == "\\") { i += 2; continue }
          break
        }
        i += length(chunk)
      }
      v = substr(s, vs, i - vs)
      k = i + 1
      while (k <= n && index(" \t\r\n", substr(s, k, 1)) > 0) k++
      if (substr(s, k, 1) == ":") { key = v; haskey = 1; i = k }
      else if (haskey) {
        haskey = 0
        if (depth == 1 && key == "tool_name" && !gn) { jn = v; gn = 1 }
        else if (depth == 1 && key == "cwd" && !gd) { jd = v; gd = 1 }
        else if (depth == 2 && okey[2] == "tool_input" && key == "command" && !gc) { jc = v; gc = 1 }
      }
      continue
    }
    if (c == "{" || c == "[") { depth++; okey[depth] = haskey ? key : ""; haskey = 0; key = ""; continue }
    if (c == "}" || c == "]") { depth--; haskey = 0; continue }
    if (c == ",") haskey = 0
  }
}
function utf8(c) {
  if (c < 128) return sprintf("%c", c)
  if (c < 2048) return sprintf("%c%c", 192 + int(c / 64), 128 + c % 64)
  if (c < 65536) return sprintf("%c%c%c", 224 + int(c / 4096), 128 + int(c / 64) % 64, 128 + c % 64)
  return sprintf("%c%c%c%c", 240 + int(c / 262144), 128 + int(c / 4096) % 64, 128 + int(c / 64) % 64, 128 + c % 64)
}
function hex(h,   j, x, v) {
  v = 0
  for (j = 1; j <= 4; j++) {
    x = index("0123456789abcdef", tolower(substr(h, j, 1)))
    if (x == 0) return -1
    v = v * 16 + x - 1
  }
  return v
}
# P[lo..hi] joined, halving the range: appending one piece at a time copies
# the string each time, which is quadratic in the number of pieces.
function join(P, lo, hi,   mid, out, k) {
  if (hi - lo < 16) { out = ""; for (k = lo; k <= hi; k++) out = out P[k]; return out }
  mid = int((lo + hi) / 2)
  return join(P, lo, mid) join(P, mid + 1, hi)
}
# A JSON string without its escapes. A \uXXXX is written out as the UTF-8
# bytes of the character it names (a surrogate pair as the one character it
# spells), so a folder with an accent in its name is found as it is on disk.
# Another control character, a lone surrogate or a malformed escape becomes
# a space.
function decode(t0,   n, p, k, t, d, v, lo, P, m) {
  n = split(t0, p, /\\/)
  m = 0; P[++m] = p[1]
  for (k = 2; k <= n; k++) {
    t = p[k]
    # An empty piece is an escaped backslash; the piece after it is plain.
    if (t == "" && k < n) { P[++m] = "\\"; k++; P[++m] = p[k]; continue }
    d = substr(t, 1, 1); t = substr(t, 2)
    if (d == "n") P[++m] = "\n"
    else if (d == "t") P[++m] = "\t"
    else if (d == "r") P[++m] = "\r"
    else if (d == "u") {
      v = hex(substr(t, 1, 4)); t = substr(t, 5)
      # A high surrogate and the low one in the escape after it.
      if (v >= 55296 && v <= 56319 && t == "" && k < n && substr(p[k + 1], 1, 1) == "u") {
        lo = hex(substr(p[k + 1], 2, 4))
        if (lo >= 56320 && lo <= 57343) { v = 65536 + (v - 55296) * 1024 + (lo - 56320); k++; t = substr(p[k], 6) }
      }
      if (v == 10) P[++m] = "\n"
      else if (v == 9) P[++m] = "\t"
      else if (v == 13) P[++m] = "\r"
      else if (v >= 32 && v < 55296 || v >= 57344 && v <= 1114111) P[++m] = utf8(v)
      else P[++m] = " "
    }
    else if (d == "b" || d == "f") P[++m] = " "
    else P[++m] = d
    P[++m] = t
  }
  return join(P, 1, m)
}

# ---- Splitting a command into commands, as the shell would.
# lex(text) adds the commands of text to the segments SK/SN/SW/ST, in order,
# from NS + 1: split at newlines, `;`, `&`, `|`, `(`, `)`, `$(` and backticks
# outside quotes, with comments, redirections and here-document bodies
# dropped, quotes taken off and each word in SW[slot, k]. A `$(` or backtick
# inside double quotes is read as a command of its own, as the shell does, so
# the here-document in `git commit -m "$(cat <<EOF` is skipped whatever quotes
# its text has. Where a command substitution was in a word, the word holds a
# \007. Other kinds of segment: "(" where a subshell or command substitution
# starts and ")" where it ends, so the reader can put back the directory a
# `cd` inside it changed; "s" and the text in ST, a command substitution in
# the body of a here-document that expands, or in arithmetic; "!" when quotes
# or brackets don\047t pair up. A command with more than maxwords words, or a
# word with more than maxpieces quotes and escapes, sets big.
#
# The words of the command being read are kept by substitution depth, in
# CW[sp, k], so the words before a `$(` are still there when it ends.
function word() {
  if (inw) {
    if (drop) { if (hd) { delim = w; dq = wq; hd = 0 }; drop = 0 }
    else { CW[sp, ++CN[sp]] = w; if (CN[sp] > maxwords) big = 1 }
  }
  w = ""; inw = 0; wq = 0; npieces = 0
}
function emitk(k, t) { NS++; SK[NS] = k; ST[NS] = t; SN[NS] = 0 }
function flush(   k) {
  word()
  if (CN[sp] > 0) {
    NS++; SK[NS] = "c"; SN[NS] = CN[sp]
    for (k = 1; k <= CN[sp]; k++) SW[NS, k] = CW[sp, k]
  }
  CN[sp] = 0; drop = 0; hd = 0
}
function enter() { flush(); emitk("("); pd++ }
function leave() { flush(); if (pd > 0) { emitk(")"); pd-- } }
# A `$(` or backtick opened where the word read so far, the quote it is in
# and a pending redirection are saved, to be taken up again by subpop when
# it ends: the command around it is one command, whatever is in it. The
# \007 that marks the substitution in the word is added by the caller.
function subpush(k) {
  sp++; sw[sp] = w; sqt[sp] = q; sdrop[sp] = drop; shd[sp] = hd; swq[sp] = wq; dep[sp] = 0; kind[sp] = k
  CN[sp] = 0; w = ""; inw = 0; q = ""; drop = 0; hd = 0; wq = 0
  emitk("("); pd++
}
function subpop() {
  leave()
  w = sw[sp]; inw = 1; q = sqt[sp]; drop = sdrop[sp]; hd = shd[sp]; wq = swq[sp]; sp--
}
# A `$` or backtick that is text, not a substitution (in single quotes or
# escaped), is written as \016 or \017 so that it is not read as one later.
function lit(t) { gsub(/\$/, "\016", t); gsub(/`/, "\017", t); return t }
# Where each ( in text t is closed by a ), in out: found once for the whole
# text, so that no ( has to search the rest of it.
function pairs(t, out,   m, k, chunk, ps, stk) {
  split("", out); m = length(t); ps = 0
  for (k = 1; k <= m; k++) {
    chunk = substr(t, k, 4096)
    if (!match(chunk, /[()]/)) { k += length(chunk) - 1; continue }
    k += RSTART - 1
    if (substr(t, k, 1) == "(") stk[++ps] = k
    else if (ps > 0) { out[stk[ps]] = k; ps-- }
  }
}
# How many characters, up to and with the closing one (a regular expression
# in endre), the command at p is when it is `git branch --show-current` or
# `git rev-parse --abbrev-ref HEAD`, which print the checked out branch;
# else 0. Such a substitution is a \010 in the word, not a \007 and a
# command of its own, so a push of it can be read as a push of HEAD.
function headsub(p, endre) {
  if (!match(substr(s, p, 64), "^ *git +(branch +--show-current|rev-parse +--abbrev-ref +HEAD) *" endre)) return 0
  return RLENGTH
}
# Where the `((` at p ends, when what is there reads as arithmetic (it ends
# in `))`), else 0. Its `<<` is a shift, not a here-document.
function arithend(p,   e) {
  if (!(p in mclose)) return 0
  e = mclose[p]
  if (substr(s, e - 1, 1) != ")") return 0
  return e
}
# The commands in the arithmetic that the `((` at p begins and e ends: the
# shell runs the `$( )` and backticks in it.
function arith(p, e) { hdbody(substr(s, p + 2, e - p - 3)) }
# The commands in `$(` and backticks in the body b of a here-document that
# expands them, as "s" segments.
function hdbody(b,   m, k, e, ch, chunk, bclose) {
  m = length(b)
  pairs(b, bclose)
  for (k = 1; k <= m; k++) {
    # Jump to the next character that matters: stepping over a long body a
    # character at a time is quadratic in its length.
    chunk = substr(b, k, 4096)
    if (!match(chunk, /[\\$`]/)) { k += length(chunk) - 1; continue }
    k += RSTART - 1
    ch = substr(b, k, 1)
    if (ch == "\\") { k++; continue }
    if (ch == "$" && substr(b, k + 1, 1) == "(") {
      e = ((k + 1) in bclose) ? bclose[k + 1] : m + 1
      emitk("s", substr(b, k + 2, e - k - 2))
      k = e
    } else if (ch == "`") {
      e = index(substr(b, k + 1), "`")
      if (e > 0) { emitk("s", substr(b, k + 1, e - 1)); k = k + e }
    }
  }
}
function lex(text) {
  s = text
  # Text that is a script (what `bash -c`, `eval` and `env -S` are given)
  # has the `$` and backticks that were quoted in the outer command as \016
  # and \017; in the script they are what they are.
  gsub("\016", "$", s); gsub("\017", "`", s)
  n = length(s); q = ""; sp = 0; pd = 0; big = 0; CN[0] = 0
  w = ""; inw = 0; wq = 0; npieces = 0; drop = 0; hd = 0; delim = ""; dq = 0; strip = 0
  pairs(s, mclose)
  for (i = 1; i <= n; i++) {
    if (big) break
    # Inside quotes, text up to the next character that matters is taken in
    # chunks: appending a character at a time is quadratic in its length.
    if (q == "\047") {
      chunk = substr(s, i, 4096); k = index(chunk, "\047")
      if (k == 0) { w = w lit(chunk); i += length(chunk) - 1 }
      else { w = w lit(substr(chunk, 1, k - 1)); i += k - 1; q = "" }
      continue
    }
    if (q == "\"") {
      chunk = substr(s, i, 4096)
      if (!match(chunk, /["\\$`]/)) { w = w chunk; i += length(chunk) - 1; continue }
      if (RSTART > 1) { w = w substr(chunk, 1, RSTART - 1); i += RSTART - 1 }
    }
    c = substr(s, i, 1)
    if (q == "\"") {
      if (c == "\"") q = ""
      else if (c == "\\" && i < n && index("\"\\$`\n", substr(s, i + 1, 1))) { i++; if (++npieces > maxpieces) big = 1; if (substr(s, i, 1) != "\n") w = w lit(substr(s, i, 1)) }
      else if (c == "$" && substr(s, i + 1, 2) == "((" && (e = arithend(i + 1)) > 0) { arith(i + 1, e); w = w "0"; i = e }
      else if (c == "$" && substr(s, i + 1, 1) == "(" && (hm = headsub(i + 2, "\\)")) > 0) { w = w "\010"; i += 1 + hm }
      else if (c == "`" && (hm = headsub(i + 1, "`")) > 0) { w = w "\010"; i += hm }
      else if (c == "$" && i < n && substr(s, i + 1, 1) == "(") { i++; w = w "\007"; subpush("p") }
      else if (c == "`") { w = w "\007"; subpush("b") }
      else w = w c
      continue
    }
    if (c == "\\") { wq = 1; i++; if (++npieces > maxpieces) big = 1; if (i <= n && substr(s, i, 1) != "\n") { w = w lit(substr(s, i, 1)); inw = 1 }; continue }
    # A dollar sign before a quote is dropped: the quote is read as a plain
    # one, and the escapes a `$` and single quote allow are not followed.
    if (c == "$" && i < n && index("\047\"", substr(s, i + 1, 1))) continue
    if (c == "\047" || c == "\"") { q = c; inw = 1; wq = 1; if (++npieces > maxpieces) big = 1; continue }
    if (c == " " || c == "\t") { word(); continue }
    if (c == "\n") {
      flush()
      body = ""
      if (delim != "" && i < n && !strip) {
        # The delimiter line is found in one search: reading line by line
        # copies the rest of the command each time.
        rest = "\n" substr(s, i + 1) "\n"; k = index(rest, "\n" delim "\n")
        if (k == 0) { body = substr(rest, 2, length(rest) - 2); i = n }
        else { body = substr(rest, 2, k - 1); i += k + length(delim); if (i > n) i = n }
        if (dq) body = ""
      } else if (delim != "" && i < n) {
        # A `<<-` body, whose delimiter line may start with tabs: the body is
        # the text up to that line, taken at the end in one piece. Each line
        # is found in a chunk of the text, not by copying the rest of it.
        bs = i + 1; be = n
        while (i < n) {
          chunk = substr(s, i + 1, 4096); j = index(chunk, "\n")
          if (j == 0 && i + 4096 < n) { chunk = substr(s, i + 1); j = index(chunk, "\n") }
          line = j ? substr(chunk, 1, j - 1) : chunk
          prev = i
          i = j ? i + j : n
          sub(/^\t+/, "", line)
          if (line == delim) { be = prev; break }
        }
        if (!dq && be >= bs) body = substr(s, bs, be - bs + 1)
      }
      if (body != "") hdbody(body)
      delim = ""; strip = 0; dq = 0
      continue
    }
    # The end of a `$(` or backtick takes up the word (and quote) it was in
    # again, so the words after it are part of the same command.
    if (c == ")" && sp > 0 && kind[sp] == "p") {
      if (dep[sp] > 0) { dep[sp]--; leave() }
      else subpop()
      continue
    }
    if (c == "`" && sp > 0 && kind[sp] == "b") { subpop(); continue }
    if (c == "(") {
      if (substr(s, i + 1, 1) == "(" && CN[sp] == 0 && !inw && (e = arithend(i)) > 0) { arith(i, e); i = e; continue }
      if (sp > 0) dep[sp]++
      enter(); continue
    }
    if (c == ")") { leave(); continue }
    if (c == "$" && substr(s, i + 1, 2) == "((" && (e = arithend(i + 1)) > 0) { arith(i + 1, e); w = w "0"; inw = 1; i = e; continue }
    if (c == "$" && substr(s, i + 1, 1) == "(" && (hm = headsub(i + 2, "\\)")) > 0) { w = w "\010"; inw = 1; i += 1 + hm; continue }
    if (c == "`" && (hm = headsub(i + 1, "`")) > 0) { w = w "\010"; inw = 1; i += hm; continue }
    if (c == "$" && i < n && substr(s, i + 1, 1) == "(") { i++; w = w "\007"; subpush("p"); continue }
    if (c == "`") { w = w "\007"; subpush("b"); continue }
    if (index(";&|", c)) { flush(); continue }
    if (c == "#" && !inw) { while (i < n && substr(s, i + 1, 1) != "\n") i++; continue }
    if (c == "<" || c == ">") {
      if (inw && w ~ /^[0-9]+$/) { w = ""; inw = 0 } else word()
      if (c == "<" && substr(s, i + 1, 2) == "<<") i += 2
      else if (c == "<" && substr(s, i + 1, 1) == "<") {
        i++; hd = 1
        if (substr(s, i + 1, 1) == "-") { i++; strip = 1 }
      }
      while (i < n && index("<>&|", substr(s, i + 1, 1))) i++
      drop = 1
      continue
    }
    # The rest of a plain run, up to the next character that matters, is
    # taken at once.
    rn = 0
    if (i < n) { chunk = substr(s, i + 1, 4096); rn = match(chunk, special) ? RSTART - 1 : length(chunk) }
    w = w c (rn > 0 ? substr(s, i + 1, rn) : ""); inw = 1; i += rn
  }
  if (big) return
  flush()
  if (q != "" || sp > 0) emitk("!")
}

# ---- Directories.
# A directory is kept as shell commands that `cd` to it from nothing, and
# "" when it isn\047t known; it is resolved (one shell run) only when a push
# needs it. A `cd` that fails along the way makes the directory unknown, as
# a folder that isn\047t there does.
function shq(s,   out, k) {
  out = ""
  while ((k = index(s, sq)) > 0) { out = out substr(s, 1, k - 1) sq "\\" sq sq; s = substr(s, k + 1) }
  return sq out s sq
}
# Runs shell commands, and their output with its lines joined by newlines.
function run(cmd,   out, line, nl) {
  out = ""; nl = 0
  while ((cmd | getline line) > 0) out = out (nl++ ? "\n" : "") line
  close(cmd)
  return out
}
# Path word p of the command with `~`, `$HOME` and `${HOME}` expanded, and
# pathok 0 when it has anything else the shell would expand.
function pathword(p) {
  pathok = 0
  if (p == "~" || substr(p, 1, 2) == "~/") { if (home == "") return ""; p = home substr(p, 2) }
  else if (p == "$HOME" || substr(p, 1, 6) == "$HOME/") { if (home == "") return ""; p = home substr(p, 6) }
  else if (p == "${HOME}" || substr(p, 1, 8) == "${HOME}/") { if (home == "") return ""; p = home substr(p, 8) }
  if (index(p, "$") || index(p, "`") || index(p, "\007") || index(p, "\010") || substr(p, 1, 1) == "~" || p == "") return ""
  # A `$` or backtick that was in single quotes, or escaped, is part of the
  # name.
  gsub("\016", "$", p); gsub("\017", "`", p)
  pathok = 1
  return p
}
# The directory a `cd p` goes to from base, as the shell`s `cd` does
# (`link/..` is the folder holding the link).
function cdl(base, p) {
  p = pathword(p)
  if (!pathok) return ""
  if (substr(p, 1, 1) == "/") return "cd -- " shq(p)
  if (base == "") return ""
  return base " && cd -- " shq(p)
}
# The directory a program that changes directory itself (`git -C`, `env -C`,
# `sudo -D`) goes to from base: a `..` is the real parent of the folder. It
# is spelt as reached when that is the same folder, else as it really is.
function cdc(base, p,   f) {
  p = pathword(p)
  if (!pathok) return ""
  f = "{ _x=$(pwd -P) && _l=$(cd -- " shq(p) " && pwd) && _p=$(cd -P -- \"$_x\" && cd -P -- " shq(p) " && pwd -P) && if [ \"$(cd -- \"$_l\" && pwd -P)\" = \"$_p\" ]; then cd -- \"$_l\"; else cd -- \"$_p\"; fi; }"
  if (substr(p, 1, 1) == "/") return "cd / && " f
  if (base == "") return ""
  return base " && " f
}

# ---- Pushes.
function needgit(   r) {
  if (gitok) return
  r = run("command -v git >/dev/null 2>&1 || { echo M; exit 0; }; git --version >/dev/null 2>&1 && echo ok")
  if (r == "M") fail("Gannin\047s local review needs git, which isn\047t on this box, so this is blocked to be safe.")
  if (r != "ok") fail("Gannin\047s local review couldn\047t run git here, so this is blocked to be safe.")
  gitok = 1
}
# Whether Gannin has let commit x through: a line of `gate/clear`, spaces
# and carriage returns aside.
function cleared(x,   line, f) {
  if (!clload) {
    clload = 1; f = gatedir "/clear"
    while ((getline line < f) > 0) { gsub(/[ \t\r]/, "", line); if (line != "") CLR[line] = 1 }
    close(f)
  }
  return x != "" && (x in CLR)
}
# A command that moved HEAD (a commit, a checkout and the like) in directory
# d; every directory counts as moved (movedall) when d isn\047t known or there
# are too many to compare with each push.
function mark(d,   k) {
  if (d == "") { movedall = 1; return }
  for (k = 1; k <= NMV; k++) if (MV[k] == d) return
  if (NMV >= 5) movedall = 1; else MV[++NMV] = d
}
function repl(s, c, r,   out, k) {
  out = ""
  while ((k = index(s, c)) > 0) { out = out substr(s, 1, k - 1) r; s = substr(s, k + length(c)) }
  return out s
}
# A push from directory d (shell commands, "" when it isn\047t known),
# reviewed in that directory\047s repository top level: where the push runs
# may be a subdirectory, or a folder that isn\047t a repository root, and the
# round needs the whole checkout. The first commit not let through yet is
# the one held. A push of a branch that isn\047t the one checked out can\047t
# be reviewed from this worktree, so it is held with no request (elsewhere)
# unless that branch\047s commit is clear; one that names only other branches
# whose commits are clear doesn\047t need HEAD to be. A deletion sends no
# commit. bsub is where a `$(git branch --show-current)` in a refspec runs.
# What the push names is in PREFS (NPREFS of them), PALL and PDEL.
function push(d, bsub,   r, k, top, sha, rr, src, dst, t, alld, named, other, cur, scr, tag, cs) {
  # Counted before any git runs: each push costs several of them.
  if (++npush > 10) deny("This call has more than 10 pushes in it, more than Gannin\047s local review reads in the time it has, so it is blocked to be safe. Push in smaller calls.")
  if (movedall) { early = 1; return }
  if (NMV > 0) {
    # The commit it would push isn\047t made yet when an earlier command of
    # the call moved HEAD in the same repository.
    if (d == "") { early = 1; return }
    needgit()
    scr = "d=$( { " d "; } >/dev/null 2>&1 && pwd ) || { echo F; exit 0; }; td=$(git -C \"$d\" rev-parse --show-toplevel 2>/dev/null) || td=$d; "
    for (k = 1; k <= NMV; k++) scr = scr "m=$( { " MV[k] "; } >/dev/null 2>&1 && pwd ) || { echo F; exit 0; }; tm=$(git -C \"$m\" rev-parse --show-toplevel 2>/dev/null) || tm=$m; [ \"$tm\" = \"$td\" ] && { echo F; exit 0; }; "
    if (run(scr "echo P") != "P") { early = 1; return }
  }
  if (d == "") { unsure = 1; return }
  needgit()
  # The top level spelt as the directory was reached (`--show-cdup` up from
  # it, symlinks kept), unless that is a different folder from the one git
  # itself puts the directory in: `--show-cdup` counts the `..` of the real
  # path, so applying it to a path through a symlink can land elsewhere.
  # Inside a `.git` folder (or a bare repository) git has no top level to
  # name, which is held as a push it can\047t place.
  r = run("{ " d "; } >/dev/null 2>&1 || { echo U; exit 0; }; d=$(pwd); git -C \"$d\" rev-parse --git-dir >/dev/null 2>&1 || { echo N; exit 0; }; phys=$(git -C \"$d\" rev-parse --show-toplevel 2>/dev/null) || phys=; [ -n \"$phys\" ] || { echo U; exit 0; }; up=$(git -C \"$d\" rev-parse --show-cdup 2>/dev/null); top=$d; if [ -n \"$up\" ]; then top=$(cd -- \"$d/$up\" 2>/dev/null && pwd) || top=$phys; fi; [ \"$(git -C \"$top\" rev-parse --show-toplevel 2>/dev/null)\" = \"$phys\" ] || top=$phys; sha=$(git -C \"$top\" rev-parse --verify -q HEAD 2>/dev/null) || { echo N; exit 0; }; printf \"S%s\\n%s\\n\" \"$sha\" \"$top\"")
  # Not in a repository, or one with no commit yet: nothing to review.
  if (r == "N") return
  if (substr(r, 1, 1) != "S" || !(k = index(r, "\n"))) { unsure = 1; return }
  sha = substr(r, 2, k - 2); top = substr(r, k + 1)
  if (PDEL) return
  if (PALL) { elsewhere = 1; return }
  if (NPREFS > 0) {
    alld = 1
    for (k = 1; k <= NPREFS; k++) { rr = PREFS[k]; sub(/^\+/, "", rr); if (rr !~ /^:./) alld = 0 }
    if (alld) return
    nrefs += NPREFS
    if (nrefs > 20) deny("This call names more than 20 branches or refspecs to push in all, more than Gannin\047s local review reads in the time it has (each is looked up with git), so it is blocked to be safe. Push fewer at a time.")
    cur = ""; named = 0; other = 0
    for (k = 1; k <= NPREFS; k++) {
      rr = PREFS[k]; sub(/^\+/, "", rr)
      if (index(rr, "\007")) { undet = 1; return }
      if (rr == ":" || index(rr, "*")) { elsewhere = 1; return }
      if (rr ~ /^:./) continue
      # `$(git branch --show-current)` was read as the checked out branch,
      # where the substitution runs, which is not where `git -C` makes the
      # push run.
      if (index(rr, "\010")) {
        if (bsub == "") { unsure = 1; return }
        if (cur == "") {
          cur = run("{ " bsub "; } >/dev/null 2>&1 || { echo U; exit 0; }; printf \"B%s\\n\" \"$(git branch --show-current 2>/dev/null)\"")
          if (substr(cur, 1, 1) != "B") { unsure = 1; return }
          cur = substr(cur, 2); if (cur == "") cur = "HEAD"
        }
        rr = repl(rr, "\010", cur)
      }
      rr = repl(repl(rr, "\016", "$"), "\017", "`")
      src = rr; dst = ""
      if ((t = index(rr, ":")) > 0) { src = substr(rr, 1, t - 1); dst = substr(rr, t + 1) }
      if (src == "" || src == "HEAD" || src == "@") { other = 1; continue }
      # A tag pushed as a tag isn\047t looked at; a tag\047s commit pushed to a
      # branch is judged like any other commit.
      t = run("git -C " shq(top) " show-ref --verify -q " shq("refs/tags/" src) " 2>/dev/null && echo T; git -C " shq(top) " rev-parse --verify -q " shq(src "^{commit}") " 2>/dev/null; echo .")
      tag = (substr(t, 1, 2) == "T\n")
      if (tag) t = substr(t, 3)
      cs = (t ~ /^[0-9a-f]+\n\.$/) ? substr(t, 1, index(t, "\n") - 1) : ""
      if (tag && (dst == "" || dst ~ /^refs\/tags\//)) { other = 1; continue }
      if (cs == "") { other = 1; continue }
      if (cs == sha) other = 1
      else if (cleared(cs)) named = 1
      else { elsewhere = 1; return }
    }
    if (named && !other) return
  }
  if (cleared(sha)) return
  if (heldsha == "") { held = top; heldsha = sha }
}
# Whether the `git checkout` or `git reset` whose words are w (n of them),
# with its subcommand at j, moves HEAD. Paths (after `--`, or `.`, or more
# than one word for `reset`) restore files and leave it where it is. Any
# other word may be a branch or a commit, so it counts as a move.
function headmoves(sc, w, n, j,   k, a, dd, na, only, flag) {
  dd = 0; na = 0; only = ""; flag = 0
  for (k = j + 1; k < n; k++) {
    a = w[k]
    if (a == "--") dd = 1
    else if (a == "--soft" || a == "--hard" || a == "--keep" || a == "--merge") flag = 1
    else if (a ~ /^-/) {}
    else if (!dd) { na++; only = a }
  }
  if (sc == "checkout") return !(dd || na == 0 || (na == 1 && only == "."))
  if (flag) return 1
  return !(dd || na == 0 || na >= 2 || only == "HEAD")
}
# Whether the git command whose words are w, subcommand at j, only asks what
# it would do or for help (`--dry-run`, `--help`, a lone `-h`) and so moves
# nothing. The word after an option that takes a message or a file isn\047t
# an option: `git commit -m --help` commits.
function askedonly(w, n, j,   k, a, skip) {
  if (n - j == 2 && w[j + 1] == "-h") return 1
  skip = 0
  for (k = j + 1; k < n; k++) {
    a = w[k]
    if (skip) { skip = 0; continue }
    if (a in MSGVAL) skip = 1
    else if (a == "--dry-run" || a == "--help") return 1
  }
  return 0
}
# Whether the `gh pr` command whose words are w, subcommand at j, asks for
# help. The word after an option that takes a value isn\047t an option.
function ghhelp(w, n, j,   k, a, skip) {
  skip = 0
  for (k = j + 1; k < n; k++) {
    a = w[k]
    if (skip) { skip = 0; continue }
    if (a in GHVAL) skip = 1
    else if (a == "--help" || a == "-h") return 1
  }
  return 0
}
function prefix(a, long, min) { return length(a) >= min && substr(long, 1, length(a)) == a }

# ---- Reading the commands.
# Finds the pushes in text, following `cd` in HERE. A `cd` in a subshell or
# a command substitution lasts to its end, as in the shell; one in `eval`
# lasts, as `eval` runs in the current shell.
function scan(text, depth,   LO, HI, x, stk, ns, chg, outer, n, w, i, a, b, k, j, wrap, wname, dur, pgd, pwt, sv, sn, pre, cmdline, cmd, d, sb, skip, nth, saved, f, c, stop) {
  if (depth > 50) deny("This call has scripts inside scripts more than 50 deep (bash -c, eval or command substitutions in here-documents), more than Gannin\047s local review reads, so it is blocked to be safe. Split it into smaller calls.")
  LO = NS + 1; lex(text); HI = NS
  if (big) deny("This call is too large or too tangled (a command of more than 4000 words, or a word of more than 5000 quotes and escapes) for Gannin\047s local review to read, so it is blocked to be safe. Split it into smaller calls.")
  ns = 0; chg = 0
  for (x = LO; x <= HI; x++) {
    # The directory an `env -C` gave the last command was for it alone.
    if (chg) { HERE = outer; chg = 0 }
    if (SK[x] == "(") { stk[++ns] = HERE; continue }
    if (SK[x] == ")") { if (ns > 0) { HERE = stk[ns]; ns-- }; continue }
    if (SK[x] == "s") { saved = HERE; scan(ST[x], depth + 1); HERE = saved; continue }
    if (++nseg > 3000) deny("This call has more than 3000 commands in it, more than Gannin\047s local review reads, so it is blocked to be safe. Split it into smaller calls.")
    # Words split wrongly could hide a push, so one that may be in there is
    # held as one it can\047t place.
    if (SK[x] == "!") { if (text ~ /git.*push|gh.*pr/) unsure = 1; continue }
    split("", w); n = SN[x]
    for (k = 0; k < n; k++) w[k] = SW[x, k + 1]
    i = 0; wrap = 0; wname = ""; dur = 0; pgd = ""; pwt = ""
    NPREFS = 0; PALL = 0; PDEL = 0
    # Past `VAR=value`, wrappers such as env (named by their path or not),
    # and shell keywords. A wrapper\047s own options that take a value (`sudo
    # -u x`, `nice -n 5`, `timeout -s KILL 60`) are skipped with it, and what
    # `env -S` is given is a command of its own. The directory `env -C` or
    # `sudo -D` names is the one the command runs in, for it alone.
    stop = 0
    while (i < n) {
      a = w[i]
      # No command name is longer than this, and taking the path off a much
      # longer word is wasted work.
      b = a; if (a !~ /^-/ && length(a) <= 1000) sub(/.*\//, "", b)
      if (a ~ /^[A-Za-z_][A-Za-z0-9_]*=/) {
        if (substr(a, 1, 8) == "GIT_DIR=") pgd = substr(a, 9)
        else if (substr(a, 1, 14) == "GIT_WORK_TREE=") pwt = substr(a, 15)
        i++; continue
      }
      if (b in WRAP) { wrap = 1; wname = b; dur = (b == "timeout") }
      else if (b in KEYWORD) {}
      # `function name`: the name isn\047t a command.
      else if (b == "function") i++
      else if (a ~ /^-/) {
        if (!wrap) break
        # `env -S string` (also `-iS string`, `-Sstring` and
        # `--split-string=string`) runs the string split into words and then
        # the words after it as one command line: `env -S git push` is
        # `git push`.
        if (wname == "env") {
          sn = 0
          if (a == "--split-string") { sv = w[i + 1]; sn = 2 }
          else if (substr(a, 1, 15) == "--split-string=") { sv = substr(a, 16); sn = 1 }
          else if (a ~ /^--/) {}
          else if ((k = index(a, "S")) > 0) {
            pre = substr(a, 1, k - 1)
            if (pre !~ /[uPCa]/) { sv = substr(a, k + 1); sn = 1; if (sv == "") { sv = w[i + 1]; sn = 2 } }
          }
          if (sn > 0) {
            cmdline = sv
            for (k = i + sn; k < n; k++) cmdline = cmdline " " shq(w[k])
            saved = HERE; scan(cmdline, depth + 1); HERE = saved
            i = n; stop = 1; break
          }
        }
        f = wname ":" a
        if (f == "env:-C" || f == "env:--chdir" || f == "sudo:-D" || f == "sudo:--chdir") {
          if (!chg) outer = HERE; chg = 1
          HERE = cdc(HERE, w[i + 1]); i++
        } else if (f ~ /^(env|sudo):--chdir=/) {
          if (!chg) outer = HERE; chg = 1
          HERE = cdc(HERE, substr(a, 9))
        } else if (f ~ /^env:-C./ || f ~ /^sudo:-D./) {
          if (!chg) outer = HERE; chg = 1
          HERE = cdc(HERE, substr(a, 3))
        } else if (f in VALOPT) i++
      }
      else if (wrap && dur) dur = 0
      else break
      i++
    }
    if (stop) continue
    # Only assignments: a `GIT_DIR=` or `GIT_WORK_TREE=` among them stays
    # set for the commands after it.
    if (i >= n) { if (pgd pwt != "") gitenv = 1; continue }
    cmd = w[i]
    if (length(cmd) <= 1000) sub(/.*\//, "", cmd)
    # The Mac\047s filesystem doesn\047t tell GIT from git, so the shell runs both.
    c = tolower(cmd); if (c == "git" || c == "gh") cmd = c
    # A command word that is a substitution (`$(which git) push`) can be
    # anything: held when a word a push or pull request command has follows.
    if (index(cmd, "\007")) {
      for (k = i + 1; k < n; k++) if (w[k] == "push" || w[k] == "pr" || w[k] == "ready" || w[k] == "create" || w[k] == "new") unsure = 1
      continue
    }
    if (cmd == "export" || cmd == "declare" || cmd == "typeset" || cmd == "readonly") {
      for (k = i + 1; k < n; k++) if (w[k] ~ /^(GIT_DIR|GIT_WORK_TREE)(=|$)/) gitenv = 1
    } else if (cmd == "cd" || cmd == "pushd") {
      d = "~"
      for (j = i + 1; j < n; j++) { if (w[j] ~ /^(-[LPe@]|--)$/) continue; d = w[j]; break }
      HERE = (d == "-") ? "" : cdl(HERE, d)
    } else if (cmd == "popd") HERE = ""
    else if (cmd == "git" || cmd == "git-push") {
      d = HERE; sb = "push"; j = i
      if (cmd == "git") {
        sb = ""; j = i + 1
        while (j < n) {
          a = w[j]
          if (a == "-C") { d = cdc(d, w[j + 1]); j += 2 }
          else if (a in GITVAL) j += 2
          else if (a == "--git-dir" || a == "--work-tree") { d = ""; j += 2 }
          else if (a ~ /^--(git-dir|work-tree)=/) { d = ""; j++ }
          else if (a ~ /^-/) j++
          else { sb = a; break }
        }
      }
      # `GIT_WORK_TREE=` names the worktree; `GIT_DIR=` of a `.git` folder
      # names its parent. Any other `GIT_DIR=` can\047t be placed.
      if (pwt != "") d = cdl(d, pwt)
      else if (pgd != "") {
        if (pgd == ".git") {}
        else if (pgd ~ /\/\.git$/) d = cdl(d, substr(pgd, 1, length(pgd) - 5))
        else d = ""
      }
      else if (gitenv) d = ""
      if (index(sb, "\007")) unsure = 1
      else if (sb == "push") {
        skip = 0; nth = 0; stop = 0
        for (k = j + 1; k < n && !stop; k++) {
          a = w[k]
          if (skip) { skip = 0; continue }
          if (a == "--dry-run" || a == "--help") stop = 1
          else if (a == "--delete") PDEL = 1
          else if (a in PUSHVAL) skip = 1
          else if (a ~ /^--.*=/) {}
          # Git takes any unambiguous start of a long option. `--a` could be
          # `--atomic`, so `--all` needs `--al`; `--branches` is another name
          # for `--all`.
          else if (a ~ /^--/) {
            if (prefix(a, "--all", 4) || prefix(a, "--branches", 3) || prefix(a, "--mirror", 3)) PALL = 1
            else if (prefix(a, "--dry-run", 4)) stop = 1
          }
          # Short options bundle (`-nv`): `n` is a dry run, `h` is help, `d` a
          # deletion, and `o` takes the rest of the word, or the next word if
          # there is no rest, as its value.
          else if (a ~ /^-./) {
            for (f = 2; f <= length(a); f++) {
              c = substr(a, f, 1)
              if (c == "o") { if (f == length(a)) skip = 1; break }
              if (c == "n" || c == "h") stop = 1
              if (c == "d") PDEL = 1
            }
          }
          else if (++nth > 1) PREFS[++NPREFS] = a
        }
        if (!stop) push(d, chg ? outer : HERE)
      }
      else if (sb == "update-ref" || sb == "symbolic-ref") mark(d)
      else if (sb == "branch") {
        for (k = j + 1; k < n; k++) if (w[k] == "--force" || w[k] == "--move" || w[k] == "--copy" || w[k] ~ /^-[fMmCc]/ || w[k] ~ /^-[^-].*[fMmCc]/) mark(d)
      }
      else if (sb == "commit" || sb == "merge" || sb == "rebase" || sb == "pull" || sb == "am" || sb == "cherry-pick" || sb == "revert" || sb == "switch") { if (!askedonly(w, n, j)) mark(d) }
      else if (sb == "checkout" || sb == "reset") { if (headmoves(sb, w, n, j)) mark(d) }
    } else if (cmd == "gh") {
      j = i + 1
      while (j < n) { if (w[j] == "-R" || w[j] == "--repo" || w[j] == "--hostname") j += 2; else if (w[j] ~ /^-/) j++; else break }
      if (w[j] != "pr") { if (index(w[j], "\007")) unsure = 1; continue }
      j++
      while (j < n) { if (w[j] == "-R" || w[j] == "--repo") j += 2; else if (w[j] ~ /^-/) j++; else break }
      sb = w[j]
      if (sb == "checkout" || sb == "co") mark(HERE)
      else if (sb == "create" || sb == "new") { if (!ghhelp(w, n, j)) push(HERE, chg ? outer : HERE) }
      else if (sb == "ready") {
        stop = ghhelp(w, n, j)
        for (k = j + 1; k < n; k++) if (w[k] == "--undo") stop = 1
        if (!stop) push(HERE, chg ? outer : HERE)
      }
      else if (index(sb, "\007")) unsure = 1
    } else if (cmd == "bash" || cmd == "sh" || cmd == "zsh" || cmd == "dash" || cmd == "ksh") {
      j = i + 1
      while (j < n) {
        a = w[j]
        if (a ~ /^--/) j++
        else if (a == "-o" || a == "+o" || a == "-O" || a == "+O") j += 2
        else if (a ~ /^-.*c/) { k = j + 1; if (w[k] == "--") k++; saved = HERE; scan(w[k], depth + 1); HERE = saved; break }
        else if (a ~ /^-/) j++
        else break
      }
    } else if (cmd == "eval") {
      a = ""
      for (k = i + 1; k < n; k++) a = a (k > i + 1 ? " " : "") w[k]
      scan(a, depth + 1)
    }
  }
  if (chg) HERE = outer
}

END {
  # The output of git and of `gate/clear` is read a line at a time.
  RS = "\n"
  # Held before anything reads it: every step of reading is linear in the
  # size of the call, and this is what keeps that well inside the hook\047s
  # time.
  if (length(input) > 400000) deny("This call is larger than Gannin\047s local review reads (400,000 bytes), so it is blocked to be safe. Split it into smaller calls.")
  jsonpick(input)
  # A call whose tool, or whose command when it is a Bash call, can\047t be
  # read is held: there is no telling what it runs.
  if (!gn) fail("Gannin\047s local review couldn\047t read this tool call, so it is blocked to be safe.")
  if (decode(jn) != "Bash") done()
  if (!gc) fail("Gannin\047s local review couldn\047t read this tool call, so it is blocked to be safe.")
  cmd = decode(jc); cwd = decode(jd)
  # Each substitution in a here-document or arithmetic is a script of its own
  # to read; their number is checked before any is.
  cnt = cmd
  if (gsub(/\$\(|`|\(\(/, "&", cnt) > 1000) deny("This call has more than 1000 command substitutions in it, more than Gannin\047s local review reads, so it is blocked to be safe. Split it into smaller calls.")
  # The call\047s cwd is taken literally, whatever characters its name has.
  HERE = (substr(cwd, 1, 1) == "/") ? "cd -- " shq(cwd) : ""
  start = HERE
  scan(cmd, 0)
  # The commit isn\047t made yet, so there is nothing to review: what is
  # checked out now may already be clear, and a request for it would let
  # the new one go.
  if (early) deny("This call commits (or checks out, pulls or the like) before it pushes, and Gannin\047s local review has to see the commit that is pushed. Do that first, then push in a call of its own.")
  if (undet) deny("This push names what it pushes with a command substitution that Gannin\047s local review can\047t evaluate, so it can\047t tell what is pushed. Push with an explicit branch name (git push origin <branch>) instead.")
  # Gannin reviews what is checked out, so it can\047t clear a branch that isn\047t.
  if (elsewhere) deny("This pushes a branch that isn\047t the one checked out (or every branch), and Gannin\047s local review only covers the checked out commit. Check the branch out in its worktree, and push it from there with a plain git push.")
  if (heldsha != "") ask(held, heldsha, "This is held until Gannin\047s local review is clear, and it has started on " substr(heldsha, 1, 7) ". " waiting)
  if (!unsure) done()
  # A push it can\047t place: review what is checked out where the call runs,
  # if that isn\047t clear yet, and ask for a push it can follow.
  NPREFS = 0; PALL = 0; PDEL = 0; npush--
  push(start, "")
  if (heldsha != "") ask(held, heldsha, "Gannin couldn\047t tell which repository this pushes from, so it is held, and the local review has started on " substr(heldsha, 1, 7) ", the commit checked out where the call runs. " waiting " " plain)
  deny("Gannin couldn\047t tell which repository this pushes from, so it is held. " plain)
}
' 2>/dev/null) || out=
act= why= sha= wt=
while IFS= read -r line; do
  case $line in
    2*) act=2; why=${line#2} ;;
    D*) [ -n "$act" ] || act=D; why=${line#D} ;;
    Q*) act=Q; sha=${line#Q} ;;
    W*) wt=${line#W} ;;
    .) [ -n "$act" ] || act=. ;;
  esac
done <<EOF
$out
EOF
case $act in
  .) exit 0 ;;
  2) printf '%s\n' "$why" >&2; exit 2 ;;
  D|Q) ;;
  *) echo "Gannin's local review couldn't run here, so this is blocked to be safe." >&2; exit 2 ;;
esac
if [ "$act" = Q ]; then
  # A file for each request, named by a token new each time, in a folder of
  # their own: calls held at the same moment can't replace each other's, and
  # the app tells a new request from one it has taken up, even one for the
  # same commit. The process id keeps calls in the same second apart; a
  # name still taken (the id used again within the second) gets a count.
  # Written under a name starting with a dot and moved to its own name, so
  # the app never reads one half written.
  req="$gate/requests"
  token=$(date +%s 2>/dev/null)-$$
  base=$token; n=0
  while [ -e "$req/$token" ]; do n=$((n + 1)); token=$base-$n; done
  tmp="$req/.$token"
  if ! { mkdir -p "$req" 2>/dev/null && printf '%s\n%s\n%s\n' "$token" "$wt" "$sha" 2>/dev/null >"$tmp" && mv -f "$tmp" "$req/$token" 2>/dev/null; }; then
    rm -f "$tmp" 2>/dev/null
    why="This is held, but Gannin's local review couldn't start: it can't write to this session's folder. Tell the person running the session."
  fi
fi
printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"%s"}}\n' "$why"
exit 0
)
r=$?
case $r in 0|2) exit $r ;; esac
echo "Gannin's local review couldn't run here, so this is blocked to be safe." >&2
exit 2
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
    /// The top level of the repository the push runs in.
    pub worktree: PathBuf,
    pub sha: String,
}

/// The folder the gate hook writes its requests to: a file for each, named
/// by its token. A name starting with a dot is one still being written.
pub fn requests_dir(session_dir: &Path) -> PathBuf {
    gate_dir(session_dir).join("requests")
}

/// Whether `name` can be a request file's name: letters, digits, `-`, `_`
/// and `.`, not starting with a dot. A name from a server's mirror is
/// checked with this before it is written here.
pub fn is_request_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// A request's text: its first three lines are the token, the worktree and
/// the commit. Two lines, the worktree and the commit, as a hook from before
/// the token wrote `gate/request`, take `old_token` for a token.
fn parse_request(text: &str, old_token: impl FnOnce() -> Option<String>) -> Option<GateRequest> {
    let lines: Vec<&str> = text.lines().collect();
    let (token, worktree, sha) = match lines.as_slice() {
        [token, worktree, sha, ..] => (token.trim().to_string(), *worktree, sha.trim()),
        [worktree, sha] => (old_token()?, *worktree, sha.trim()),
        _ => return None,
    };
    (!token.is_empty() && !worktree.is_empty()).then(|| GateRequest { token, worktree: PathBuf::from(worktree), sha: sha.to_string() })
}

/// The single request a hook from before `requests` writes, with its
/// modification time for a token when it has none. A session whose claude
/// was started by an older build keeps that hook until it starts again.
fn old_request(session_dir: &Path) -> Option<GateRequest> {
    let path = gate_dir(session_dir).join("request");
    let text = std::fs::read_to_string(&path).ok()?;
    parse_request(&text, || std::fs::metadata(&path).and_then(|m| m.modified()).ok().map(|t| format!("{t:?}")))
}

/// Every round the gate hook has asked for and nobody has answered yet:
/// each file in `requests`, by name (the oldest first, as a token starts
/// with the time), then the old single `gate/request` if there is one. A
/// file still being written (a dot name), or one that doesn't read as a
/// request, is left out.
pub fn pending_requests(session_dir: &Path) -> Vec<GateRequest> {
    let folder = requests_dir(session_dir);
    let mut names: Vec<String> = std::fs::read_dir(&folder)
        .map(|entries| entries.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| is_request_name(n)).collect())
        .unwrap_or_default();
    names.sort();
    let mut requests: Vec<GateRequest> = names
        .iter()
        .filter_map(|name| std::fs::read_to_string(folder.join(name)).ok())
        .filter_map(|text| parse_request(&text, || None))
        .collect();
    requests.extend(old_request(session_dir));
    requests
}

/// Removes the requests whose tokens are in `tokens`, once each is answered:
/// here and, for a session on a server, in its folder there, where the
/// mirror would bring a file left behind back. A file left would be read
/// again by a panel opened later and start a round nobody is waiting for.
/// Any other request is another push, and stays. Blocking (a server's runs
/// over ssh): call it off the main thread.
pub fn remove_requests(session_dir: &Path, tokens: &[String], server: Option<&crate::servers::Server>) {
    let names: Vec<&String> = tokens.iter().filter(|t| is_request_name(t)).collect();
    let old = old_request(session_dir).filter(|r| tokens.contains(&r.token)).is_some();
    if names.is_empty() && !old {
        return;
    }
    if let Some(server) = server {
        let gate = crate::launch::quote_path(&gate_dir(session_dir));
        let mut files: Vec<String> = names.iter().map(|n| format!("{gate}/requests/{}", crate::launch::quote(n))).collect();
        if old {
            files.push(format!("{gate}/request"));
        }
        let _ = crate::servers::command(server, &format!("rm -f -- {}", files.join(" ")), None);
    }
    let folder = requests_dir(session_dir);
    for name in names {
        let _ = std::fs::remove_file(folder.join(name));
    }
    if old {
        let _ = std::fs::remove_file(gate_dir(session_dir).join("request"));
    }
}

/// The commits let through the gate (`gate/clear`), spaces and carriage
/// returns aside; none if it can't be read.
pub fn cleared_commits(session_dir: &Path) -> std::collections::HashSet<String> {
    std::fs::read_to_string(gate_dir(session_dir).join("clear"))
        .map(|text| text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
        .unwrap_or_default()
}

/// What to do with a request taken from `RequestQueue`.
#[derive(Clone, Debug, PartialEq)]
pub enum RequestStep {
    /// Answered by the message of the round that just ended, for the same
    /// commit of the same repository: only its file is removed.
    Answered(GateRequest),
    /// Its commit is in `gate/clear` already (Push Anyway, or a round,
    /// came first): Claude is told so, and its file is removed.
    AlreadyClear(GateRequest),
    /// Needs a round of its own.
    Run(GateRequest),
}

/// The requests a live session's panel has read and not yet answered.
/// Every request is answered exactly once, and none is dropped: the hook
/// told Claude a round had started for it, so one dropped leaves Claude
/// waiting for a message nothing sends. Rounds run one at a time; a request
/// read while one runs waits here.
#[derive(Debug, Default)]
pub struct RequestQueue {
    /// Every token read, so a request isn't taken up twice while its file is
    /// still on disk (being removed, or brought back by a server's mirror).
    seen: std::collections::HashSet<String>,
    waiting: std::collections::VecDeque<GateRequest>,
}

impl RequestQueue {
    /// Adds the requests not seen before, in the order given.
    pub fn add(&mut self, found: impl IntoIterator<Item = GateRequest>) {
        for request in found {
            if self.seen.insert(request.token.clone()) {
                self.waiting.push_back(request);
            }
        }
    }

    /// Takes waiting requests in order, up to and including the first that
    /// needs a round. `finished` is the repository and commit of the round
    /// that just ended: a request for the same commit of the same repository
    /// is answered by its message. One for another commit or repository gets
    /// a round of its own. Call only when no round is running.
    pub fn next(&mut self, finished: Option<(&Path, &str)>, cleared: &std::collections::HashSet<String>) -> Vec<RequestStep> {
        let mut steps = Vec::new();
        while let Some(request) = self.waiting.pop_front() {
            if finished.is_some_and(|(worktree, sha)| request.worktree == worktree && request.sha == sha) {
                steps.push(RequestStep::Answered(request));
            } else if cleared.contains(&request.sha) {
                steps.push(RequestStep::AlreadyClear(request));
            } else {
                steps.push(RequestStep::Run(request));
                break;
            }
        }
        steps
    }

    /// Takes every waiting request for commit `sha`: Push Anyway answers them.
    pub fn take_commit(&mut self, sha: &str) -> Vec<GateRequest> {
        let (taken, kept): (Vec<GateRequest>, Vec<GateRequest>) = std::mem::take(&mut self.waiting).into_iter().partition(|r| r.sha == sha);
        self.waiting = kept.into();
        taken
    }
}

/// Lets a commit through the gate (a clear round, or Push Anyway): here,
/// and for a session on a server, in its folder there, where its hook reads
/// it. The requests are removed apart, by token, as each is answered.
pub fn clear(session_dir: &Path, sha: &str, server: Option<&crate::servers::Server>) {
    if let Some(server) = server {
        let gate = crate::launch::quote_path(&gate_dir(session_dir));
        let sha = crate::launch::quote(sha);
        let _ = crate::servers::command(server, &format!("mkdir -p {gate} && printf '%s\\n' {sha} >> {gate}/clear"), None);
    }
    let dir = gate_dir(session_dir);
    let _ = std::fs::create_dir_all(&dir);
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("clear")) {
        let _ = writeln!(f, "{sha}");
    }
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

/// The local review as the panel shows it: the last round, in whichever
/// repository it ran.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct LocalRun {
    /// The last round's number in its repository's check.
    pub round: u32,
    /// waiting, running, holding, clear
    pub status: String,
    pub sha: String,
    pub steps: Vec<StepResult>,
    /// Commits let through by Push Anyway.
    #[serde(default)]
    pub overridden: bool,
    /// The repository the last round ran in, as its request named it.
    #[serde(default)]
    pub worktree: String,
    /// Each repository's check, by its top level as its requests name it.
    /// A file written before these were kept has none: its one count says
    /// no repository, so it is left alone and each repository starts a
    /// check of its own.
    #[serde(default)]
    pub checks: std::collections::BTreeMap<String, RepoCheck>,
}

/// What one repository's local review keeps between its rounds. A
/// session's folder can hold several repositories, each pushed on its own
/// and reviewed in turn, so nothing here is shared: one repository's rounds
/// and findings must not number, inform or run out another's.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RepoCheck {
    /// The check's last round, from 1.
    pub round: u32,
    /// The rounds its reviewers have had. A round whose worktree moved, had
    /// changes not committed or couldn't be read (`WorktreeCheck`) isn't
    /// counted: what was fixed after it would otherwise reach reviewers with
    /// no round left.
    pub reviewer_rounds: u32,
    /// What its reviewers found the last time they ran, for the next round's
    /// reviewers to check rather than raise again.
    pub earlier: Vec<Finding>,
    /// A commit of the check was let through, by a clear round or Push
    /// Anyway: the next round starts a new check.
    pub finished: bool,
}

/// Where a round stands in its repository's check, from `LocalRun::begin`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoundStart {
    /// The round's number in the check, from 1.
    pub round: u32,
    /// The round the reviewers are on, from 1 (`local_round`).
    pub reviewer_round: u32,
    pub earlier: Vec<Finding>,
}

impl LocalRun {
    fn key(worktree: &Path) -> String {
        worktree.to_string_lossy().into_owned()
    }

    /// Starts a round on commit `sha` in the repository at `worktree`: the
    /// next round of its check, or the first of a new one once a commit of
    /// the last was let through. The run shows it running.
    pub fn begin(&mut self, worktree: &Path, sha: &str) -> RoundStart {
        let check = self.checks.entry(Self::key(worktree)).or_default();
        if check.finished {
            *check = RepoCheck::default();
        }
        check.round += 1;
        let start = RoundStart { round: check.round, reviewer_round: check.reviewer_rounds + 1, earlier: check.earlier.clone() };
        self.round = start.round;
        self.status = "running".into();
        self.sha = sha.to_string();
        self.worktree = Self::key(worktree);
        self.overridden = false;
        start
    }

    /// Records a round that ended in the repository at `worktree`.
    pub fn finish(&mut self, worktree: &Path, outcome: &RoundOutcome) {
        self.steps = outcome.results.clone();
        self.status = if outcome.clear { "clear".into() } else { "holding".into() };
        let check = self.checks.entry(Self::key(worktree)).or_default();
        if outcome.worktree.is_clean() {
            check.reviewer_rounds += 1;
        }
        // Reviewers that didn't run found nothing new, and the findings
        // before still stand.
        if outcome.reviewers_ran {
            check.earlier = outcome.results.iter().flat_map(|r| r.findings.clone()).collect();
        }
        // Push Anyway pressed while the round ran has let the commit
        // through already, whatever the round decided.
        check.finished |= outcome.clear;
    }

    /// Push Anyway on the last round's commit: let through, which ends its
    /// repository's check.
    pub fn push_anyway(&mut self) {
        self.status = "clear".into();
        self.overridden = true;
        if let Some(check) = self.checks.get_mut(&self.worktree) {
            check.finished = true;
        }
    }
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

// MARK: - The worktree a round reads

/// How many uncommitted changes a round keeps, to name in its message.
const MAX_CHANGED: usize = 20;

/// More changes than this, once the tools' files are left out, and the
/// worktree reads as unchecked: a list cut short could leave out the file
/// that matters.
const MAX_STATUS_LINES: usize = 500;

/// The worktree as one reading found it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorktreeReading {
    /// The commit HEAD was at.
    pub head: Option<String>,
    /// The changes not committed, as `git status --porcelain` writes them
    /// (` M a.rs`, `?? b`), without the files the tools write (`is_tool_file`).
    pub changed: Vec<String>,
    /// Why the worktree couldn't be read. None only when HEAD and the
    /// status were both read: a reading that failed is never a clean one.
    pub problem: Option<String>,
}

/// Whether a change as `git status --porcelain` writes it is an untracked
/// file the tools write on their own, which nobody means to commit: a
/// `.DS_Store` (the Finder's) or `.claude/settings.local.json` (Claude Code
/// writes it when a permission is allowed for good). Tracked, either is a
/// change like any other.
pub fn is_tool_file(change: &str) -> bool {
    let Some(path) = change.strip_prefix("?? ") else { return false };
    let path = path.trim_matches(|c| c == '"' || c == ' ');
    path == ".DS_Store" || path.ends_with("/.DS_Store") || path == ".claude/settings.local.json" || path.ends_with("/.claude/settings.local.json")
}

/// A reading from the output of `git rev-parse --verify HEAD` and of
/// `git status --porcelain`, each Err when the run failed. Only a status
/// that ran to the end, and a HEAD that reads as a commit id, make a
/// reading with no problem.
pub fn reading_from(head: Result<Vec<u8>, String>, status: Result<Vec<u8>, String>) -> WorktreeReading {
    let head = head.ok().map(|out| String::from_utf8_lossy(&out).trim().to_string()).filter(|h| !h.is_empty() && h.chars().all(|c| c.is_ascii_hexdigit()));
    let mut reading = WorktreeReading { head, ..Default::default() };
    match status {
        Ok(out) => {
            let text = String::from_utf8_lossy(&out);
            let changed: Vec<String> = text.lines().filter(|l| !l.trim().is_empty() && !is_tool_file(l)).map(|l| l.trim_end().to_string()).collect();
            if changed.len() > MAX_STATUS_LINES {
                reading.problem = Some(format!("more than {MAX_STATUS_LINES} files have changes"));
            } else {
                reading.changed = changed;
            }
        }
        Err(e) if e.trim().is_empty() => reading.problem = Some("git status failed".into()),
        Err(e) => reading.problem = Some(format!("git status failed: {}", e.trim())),
    }
    if reading.problem.is_none() && reading.head.is_none() {
        reading.problem = Some("HEAD couldn't be read".into());
    }
    reading
}

/// git in `dir` on this Mac: its output, or Err with the last line it wrote
/// to stderr when it didn't exit 0.
fn local_git(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().map_err(|e| format!("couldn't run git: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").to_string())
    }
}

/// Reads the commit HEAD is at in `worktree` and its changes not committed:
/// untracked files one by one, not counting a submodule's own content
/// (it can't be committed from here, so it would hold every push).
/// `--no-optional-locks` keeps it off the index lock while the session runs
/// git. For a session on a server, git runs there.
pub fn read_worktree(worktree: &Path, server: Option<&crate::servers::Server>) -> WorktreeReading {
    let git = |args: &[&str]| match server {
        Some(server) => crate::servers::git(server, worktree, args),
        None => local_git(worktree, args),
    };
    let head = git(&["rev-parse", "--verify", "--quiet", "HEAD"]);
    let status = git(&["--no-optional-locks", "status", "--porcelain", "--untracked-files=all", "--ignore-submodules=dirty"]);
    reading_from(head, status)
}

/// What a round's readings of the worktree say about clearing the commit it
/// was asked about. Any of them keeps the round from clearing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorktreeCheck {
    /// The commit HEAD was at when it wasn't the one asked about, at the
    /// round's start or its end. The hook lets a push of a cleared commit
    /// through by name, so clearing it after the steps read another would
    /// send one nothing reviewed.
    pub moved: Option<String>,
    /// Changes not committed (the first `MAX_CHANGED`): the steps read the
    /// worktree as it stands, and a push sends only what is committed.
    pub dirty: Vec<String>,
    /// Why the worktree couldn't be read, at the start or the end.
    pub unchecked: Option<String>,
}

impl WorktreeCheck {
    pub fn is_clean(&self) -> bool {
        self.moved.is_none() && self.dirty.is_empty() && self.unchecked.is_none()
    }
}

fn same_commit(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// Judges a round's worktree against commit `sha` from its readings at the
/// start and at the end (None when nothing ran). At the start any change
/// counts. At the end only tracked files do: an untracked file a command
/// wrote isn't pushed, so the round can still clear, and the next round's
/// start holds on it until it is committed, removed or excluded.
pub fn check_worktree(sha: &str, start: &WorktreeReading, end: Option<&WorktreeReading>) -> WorktreeCheck {
    let mut dirty = start.changed.clone();
    for change in end.map(|r| r.changed.as_slice()).unwrap_or_default() {
        if !change.starts_with("??") && !dirty.contains(change) {
            dirty.push(change.clone());
        }
    }
    dirty.truncate(MAX_CHANGED);
    WorktreeCheck {
        moved: [Some(start), end].into_iter().flatten().filter_map(|r| r.head.clone()).find(|head| !same_commit(head, sha)),
        dirty,
        unchecked: start.problem.clone().or_else(|| end.and_then(|r| r.problem.clone())),
    }
}

/// A round's results and what it decided.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoundOutcome {
    pub results: Vec<StepResult>,
    pub clear: bool,
    pub worktree: WorktreeCheck,
    /// Whether the reviewers ran: not when the round was held at its start.
    pub reviewers_ran: bool,
}

/// Whether a round clears, from its results, whether any reviewer has a
/// round left after this one, and its worktree. A reviewer whose findings
/// hold the push is marked `holding`.
fn decide(results: &mut [StepResult], rounds_left: bool, worktree: &WorktreeCheck) -> bool {
    let blocking = |f: &Finding| matches!(f.severity.as_str(), "blocker" | "major");
    let commands_pass = results.iter().filter(|r| r.provider == "Command").all(|r| r.status == "done");
    let open_blocking = results.iter().any(|r| r.findings.iter().any(|f| r.holds_all || blocking(f)));
    // Out of rounds: a reviewer's findings no longer hold the push.
    let clear = commands_pass && worktree.is_clean() && (!open_blocking || !rounds_left);
    for r in results.iter_mut() {
        if r.provider != "Command" && r.findings.iter().any(|f| r.holds_all || blocking(f)) && !clear {
            r.status = "holding".into();
        }
    }
    clear
}

/// Runs the local steps on the worktree for commit `sha`: reviewers (in
/// parallel, told what earlier rounds found) and commands. Their results,
/// and whether the gate is clear for `sha`.
///
/// `reviewer_round` is the round the reviewers are on, from 1: a reviewer
/// past its rounds sits out, and once none has a round left after this one
/// their findings no longer hold the push.
///
/// The worktree is read before the steps and after them (`read_worktree`,
/// `check_worktree`). When HEAD isn't `sha` at the start, nothing runs.
/// When the worktree has changes not committed, or can't be read, at the
/// start, the commands run but the reviewers don't: they take long, and the
/// round is held whatever they say.
///
/// For a session on a server everything runs there, in its worktree.
pub fn local_round(worktree: &Path, sha: &str, workflow: &Workflow, specialists: &[Specialist], reviewer_round: u32, earlier: &[Finding], server: Option<&crate::servers::Server>) -> RoundOutcome {
    let steps: Vec<Step> = workflow.steps_when(When::Local).into_iter().cloned().collect();
    let start = read_worktree(worktree, server);
    let moved = start.head.as_deref().is_some_and(|head| !same_commit(head, sha));
    // Why no step runs (HEAD moved), else why the reviewers don't.
    let skip_all: Option<String> = moved.then(|| format!("the worktree's HEAD isn't {}", sha.chars().take(7).collect::<String>()));
    let skip_reviewers: Option<String> = skip_all.clone().or_else(|| {
        if !start.changed.is_empty() {
            Some("the worktree has changes that aren't committed".into())
        } else {
            start.problem.as_ref().map(|_| "the worktree couldn't be checked".into())
        }
    });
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
            let (skip_all, skip_reviewers) = (skip_all.clone(), skip_reviewers.clone());
            std::thread::spawn(move || {
                let label = step.label(&specialists);
                let holds_all = step.holds.as_deref() == Some("all");
                // Not run, and not failed either: it has nothing to report.
                let not_run = |label: String, provider: String, why: &str| StepResult { label, provider, status: "done".into(), summary: format!("Not run: {why}."), findings: Vec::new(), holds_all };
                if let Some(command) = &step.command {
                    if let Some(why) = &skip_all {
                        return not_run(label, "Command".into(), why);
                    }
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
                if let Some(why) = &skip_reviewers {
                    return not_run(label, provider_label, why);
                }
                if reviewer_round > step.round_count() {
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
    // Read again once the steps are over: a step, the session or the person
    // may have committed, checked out or changed files meanwhile.
    let end = if moved { None } else { Some(read_worktree(worktree, server)) };
    let check = check_worktree(sha, &start, end.as_ref());
    let rounds_left = workflow.steps_when(When::Local).iter().any(|s| s.command.is_none() && s.provider.as_deref() != Some("junie") && reviewer_round < s.round_count());
    let clear = decide(&mut results, rounds_left, &check);
    RoundOutcome { results, clear, worktree: check, reviewers_ran: skip_reviewers.is_none() }
}

/// What the session is told after a round.
pub fn round_message(round: u32, sha: &str, outcome: &RoundOutcome) -> String {
    let (results, clear) = (&outcome.results, outcome.clear);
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
    let check = &outcome.worktree;
    if let Some(head) = &check.moved {
        let head: String = head.chars().take(7).collect();
        out.push_str(&format!(
            "\n\nThe worktree's HEAD is {head}, not {short}, so what was checked isn't the commit you pushed: nothing was cleared, and no reviewer's round was used up. Push again from where HEAD is now."
        ));
    }
    if let Some(why) = &check.unchecked {
        out.push_str(&format!(
            "\n\nGannin couldn't check the worktree ({why}), so nothing was cleared. Make sure the worktree is there and `git status` works in it, then push again; if it can't, the person running the session can let the push through with Push Anyway."
        ));
    }
    if !check.dirty.is_empty() {
        out.push_str(&format!(
            "\n\nThe worktree has changes that aren't committed:\n{}\nA push sends only what's committed, so nothing was cleared{}. Commit them, or stash or remove them if they don't belong, then push again. A file a command generated: remove it, or add it to git's local exclude (`git rev-parse --git-path info/exclude` names the file), not to .gitignore, which would put the change in the push. An untracked `.DS_Store` or `.claude/settings.local.json` isn't counted.",
            check.dirty.iter().map(|c| format!("- {c}")).collect::<Vec<_>>().join("\n"),
            if outcome.reviewers_ran { "" } else { ", and the reviewers weren't run" }
        ));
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
    /// settings (signing, hooks, default branch) can't change what the tests see.
    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// A repository at `path` with one commit, and that commit. The commit's
    /// message is the folder's path, so two made in the same second differ.
    fn make_repo(path: &Path) -> (PathBuf, String) {
        std::fs::create_dir_all(path).unwrap();
        git(path, &["init", "-q"]);
        git(path, &["commit", "-q", "--allow-empty", "-m", path.to_str().unwrap()]);
        (path.to_path_buf(), git(path, &["rev-parse", "HEAD"]))
    }

    /// What the hook did with a tool call.
    #[derive(Debug)]
    struct Outcome {
        status: Option<i32>,
        stdout: String,
        stderr: String,
    }

    impl Outcome {
        fn decision(&self) -> serde_json::Value {
            serde_json::from_str(&self.stdout).unwrap_or(serde_json::Value::Null)
        }
        /// Denied, with the hook's exit status 0 and its JSON well formed.
        fn held(&self) -> bool {
            self.status == Some(0) && self.decision()["hookSpecificOutput"]["permissionDecision"] == "deny"
        }
        fn let_through(&self) -> bool {
            self.status == Some(0) && self.stdout.is_empty()
        }
        fn reason(&self) -> String {
            self.decision()["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap_or("").to_string()
        }
    }

    /// The call as Claude Code sends it to a PreToolUse hook.
    fn call(cwd: &Path, command: &str) -> String {
        serde_json::json!({
            "session_id": "s",
            "transcript_path": "/t.jsonl",
            "cwd": cwd.to_str().unwrap(),
            "permission_mode": "default",
            "hook_event_name": "PreToolUse",
            "tool_name": "Bash",
            "tool_input": { "command": command, "description": "d" },
            "tool_use_id": "x",
        })
        .to_string()
    }

    /// A call with `command` and `cwd` given as JSON text, so escapes in them
    /// reach the hook as they are written here.
    fn raw_call(command: &str, cwd: &str) -> String {
        format!("{{\"tool_name\":\"Bash\",\"cwd\":\"{cwd}\",\"tool_input\":{{\"command\":\"{command}\"}}}}")
    }

    /// A folder of its own for one test, removed when dropped. It is the
    /// hook's `$HOME` and holds two repositories with a commit each, `my repo`
    /// (a space in its name) and `harness`, and the session's folder.
    struct Scratch {
        home: PathBuf,
        session: PathBuf,
        repo: PathBuf,
        sha: String,
        harness: PathBuf,
        harness_sha: String,
    }

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let home = std::env::temp_dir().join(format!("gannin-gate-test-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&home);
            let session = home.join("session dir");
            std::fs::create_dir_all(&session).unwrap();
            let (repo, sha) = make_repo(&home.join("my repo"));
            let (harness, harness_sha) = make_repo(&home.join("harness"));
            Scratch { home, session, repo, sha, harness, harness_sha }
        }

        /// The round the last call asked for, as the app reads it: each call
        /// starts with no requests, so there is one at most.
        fn request(&self) -> Option<(PathBuf, String)> {
            let mut found = pending_requests(&self.session);
            assert!(found.len() <= 1, "{found:?}");
            found.pop().map(|r| (r.worktree, r.sha))
        }

        fn clear(&self, sha: &str) {
            self.clear_line(&format!("{sha}\n"));
        }

        fn clear_line(&self, line: &str) {
            let dir = gate_dir(&self.session);
            std::fs::create_dir_all(&dir).unwrap();
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("clear")).unwrap();
            f.write_all(line.as_bytes()).unwrap();
        }

        fn unclear(&self) {
            let _ = std::fs::remove_file(gate_dir(&self.session).join("clear"));
        }

        /// `{repo}` and `{harness}` in a command, as the paths of this one's.
        fn fill(&self, command: &str) -> String {
            command.replace("{repo}", self.repo.to_str().unwrap()).replace("{harness}", self.harness.to_str().unwrap())
        }

        /// Makes `side` a branch with a commit of its own in `my repo` and
        /// checks the first branch out again; the commit on `side`.
        fn side_branch(&self) -> String {
            let first = git(&self.repo, &["rev-parse", "--abbrev-ref", "HEAD"]);
            git(&self.repo, &["checkout", "-q", "-b", "side"]);
            git(&self.repo, &["commit", "-q", "--allow-empty", "-m", "side"]);
            let sha = git(&self.repo, &["rev-parse", "HEAD"]);
            git(&self.repo, &["checkout", "-q", &first]);
            sha
        }

        /// Runs the hook as Claude Code does (`sh -c`), writing to `session`,
        /// with `input` on stdin, from the folder `dir`, with `env` added.
        fn hook_with(&self, session: &Path, input: &[u8], env: &[(&str, &str)], dir: &Path) -> Outcome {
            let _ = std::fs::remove_dir_all(requests_dir(session));
            let mut command = Command::new("/bin/sh");
            command
                .arg("-c")
                .arg(gate_hook(session))
                .current_dir(dir)
                .env("HOME", &self.home)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            for (key, value) in env {
                command.env(key, value);
            }
            let mut child = command.spawn().unwrap();
            // A hook that stops reading early closes the pipe: that is its answer.
            let _ = child.stdin.take().unwrap().write_all(input);
            let out = child.wait_with_output().unwrap();
            // A request is written under a dot name and moved into place:
            // nothing else is left in the gate's folder.
            if let Ok(entries) = std::fs::read_dir(gate_dir(session)) {
                for entry in entries {
                    let name = entry.unwrap().file_name().to_string_lossy().to_string();
                    assert!(name == "requests" || name == "clear", "left {name} behind");
                }
            }
            if let Ok(entries) = std::fs::read_dir(requests_dir(session)) {
                for entry in entries {
                    let name = entry.unwrap().file_name().to_string_lossy().to_string();
                    assert!(is_request_name(&name), "left {name} behind");
                }
            }
            Outcome { status: out.status.code(), stdout: String::from_utf8_lossy(&out.stdout).to_string(), stderr: String::from_utf8_lossy(&out.stderr).to_string() }
        }

        fn raw(&self, input: &str) -> Outcome {
            self.hook_with(&self.session, input.as_bytes(), &[], &self.home)
        }

        fn decide(&self, cwd: &Path, command: &str) -> Outcome {
            self.raw(&call(cwd, command))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.home);
        }
    }

    // What it lets through

    #[test]
    fn gate_lets_through_a_call_that_only_mentions_a_push() {
        let s = Scratch::new("mentions");
        for command in [
            "ls -la && git status",
            "echo git push",
            "grep -rn \"git push\" docs",
            "git pushall",
            "git stash push -m x",
            "git push --dry-run",
            "gh pr ready --undo",
            "git commit -m \"then gh pr create\"",
            "git log --oneline | grep push",
            "echo \"a; git push\"",
            "cat > notes.txt <<'EOF'\ngit push origin main\nEOF\nls",
            "ls # git push",
            // Claude Code's own way of committing, its message mentioning a
            // push and with a quote that doesn't pair up.
            "git commit -m \"$(cat <<'EOF'\nGet it ready to push: say \"hi\n\nCo-Authored-By: C <c@example.com>\nEOF\n)\"",
            "echo \"ready",
            // Help, a deletion and a dry run send nothing.
            "git push --help",
            "git push origin --delete old-branch",
            "git push --dry-run origin main",
            "gh pr ready 5 --undo",
            "gh pr checkout 5",
            "gh pr create --help",
            "gh pr create -h",
            "gh pr ready --help",
            "git push --dry",
            "git push -nv",
            "git push -fn origin main",
            "git push -h",
            "git push -d origin old-branch",
            "git push origin :old-branch",
            // Text in a here-document that doesn't expand, with the tabs `<<-` strips.
            "cat <<'EOF'\n$(git push)\nEOF\nls",
            "cat <<-EOF\n\tgit push\n\tEOF\nls",
            // A shift is not a here-document, and nothing in it runs.
            "echo $((1 << 2)); ls",
            // `env -S` with a script that doesn't push.
            "env -S 'git push --dry-run'",
            "env -S git push --dry-run",
            "env -S git status",
            "env -S 'echo git push'",
            "env -uS ls",
        ] {
            let out = s.decide(&s.repo, command);
            assert!(out.let_through(), "{command}: {out:?}");
            assert_eq!(s.request(), None, "{command}");
        }
        // Another tool, a push from a folder outside any repository.
        assert!(s.raw(&call(&s.repo, "git push").replace("\"Bash\"", "\"Edit\"")).let_through());
        assert!(s.raw("{\"tool_name\":\"Read\",\"tool_input\":{\"file_path\":\"/tmp/x\"}}").let_through());
        assert!(s.decide(&s.home, "git push").let_through());
    }

    #[test]
    fn gate_lets_through_a_cleared_commit() {
        let s = Scratch::new("cleared");
        s.clear(&s.sha);
        assert!(s.decide(&s.repo, "git push origin main").let_through());
        assert_eq!(s.request(), None);
        // A clear list with Windows line endings and spaces still clears.
        s.unclear();
        s.clear_line(&format!("{}\r\n{} \r\n", s.harness_sha, s.sha));
        assert!(s.decide(&s.repo, "git push").let_through());
        // Each commit needs its own clearance: the next one is held.
        git(&s.repo, &["commit", "-q", "--allow-empty", "-m", "two"]);
        let second = git(&s.repo, &["rev-parse", "HEAD"]);
        assert!(s.decide(&s.repo, "git push").held());
        assert_eq!(s.request(), Some((s.repo.clone(), second)));
    }

    // What it holds

    #[test]
    fn gate_holds_a_push_and_asks_for_a_round() {
        let s = Scratch::new("asks");
        let out = s.decide(&s.repo, "git push origin main");
        assert!(out.held(), "{out:?}");
        assert!(out.reason().contains(&format!("has started on {}.", &s.sha[..7])), "{out:?}");
        let request = pending_requests(&s.session).pop().unwrap();
        assert_eq!((request.worktree, request.sha), (s.repo.clone(), s.sha.clone()));
        assert!(!request.token.is_empty());
        // A new request has a new token, even in the same second.
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg(gate_hook(&s.session)).env("HOME", &s.home).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
        let mut child = command.spawn().unwrap();
        child.stdin.take().unwrap().write_all(call(&s.repo, "git push").as_bytes()).unwrap();
        assert!(child.wait().unwrap().success());
        let both = pending_requests(&s.session);
        assert_eq!(both.len(), 2, "{both:?}");
        assert!(both.iter().any(|r| r.token == request.token) && both.iter().any(|r| r.token != request.token));
    }

    #[test]
    fn gate_holds_every_way_of_sending_the_work_out() {
        let s = Scratch::new("every");
        for command in [
            "gh pr create --fill",
            "gh pr ready",
            "git push -u origin HEAD",
            "npm test && git push",
            "npm test; git push",
            "npm test\ngit push",
            "GIT_SSH_COMMAND=\"ssh -i key\" git push",
            "bash -c \"git push\"",
            "git -c push.default=current push",
            "git --no-pager push",
            "echo \"done\" && git push",
            "git push 2>&1 | tail -5",
            "git push >/dev/null",
            "(git push)",
            "/usr/bin/git push",
            "eval git push",
            "env -i PATH=/usr/bin git push",
            "gh pr create --title \"t\" --body \"gh pr create\"",
            "git\tpush",
            "echo \"$(git push)\"",
            // A word spelt out of pieces: nothing in the raw text reads as
            // `push`, `create` or `ready`.
            "git pu''sh",
            "git p\"ush\"",
            "git pu\\sh",
            "git $'push'",
            "gh pr cre''ate --fill",
            "gh pr new --fill",
            // Wrappers with an option that takes a value, and git's name in capitals.
            "timeout 60 git push",
            "timeout -s KILL 60 git push",
            "nice -n 5 git push",
            "sudo -u someone git push",
            "env -u FOO git push",
            "exec -a foo git push",
            "echo origin | xargs git push",
            "bash -o pipefail -c 'git push'",
            "GIT push",
            "/usr/bin/env git push",
            "/usr/bin/sudo git push",
            "/usr/bin/nice git push",
            "/usr/bin/timeout 60 git push",
            "env -S 'git push'",
            "bash -c -- 'git push'",
            "stdbuf -oL git push",
            "caffeinate -i git push",
            "env -P /usr/bin git push",
            "xargs -J % git push %",
            "xargs -R 1 git push",
            "xargs -S 255 git push",
            "stdbuf -o L git push",
            "stdbuf --output L git push",
            "arch -arm64 git push",
            "arch -x86_64 git push",
            "arch -e FOO=1 git push",
            "arch -d FOO git push",
            "xcrun git push",
            "xcrun --sdk macosx git push",
            "timeout --signal KILL 60 git push",
            "timeout --kill-after 5 60 git push",
            "timeout --signal=KILL 60 git push",
            "nice --adjustment 5 git push",
            "nice --adjustment=5 git push",
            "gh pr ready 123",
            // `function` is a keyword, and its name is not the command.
            "function f { git push; }; f",
            "function f() { git push; }; f",
            // Arithmetic runs the command substitutions in it, in double quotes too.
            "echo $(( $(git push; echo 1) + 1 ))",
            "(( x = $(git push) ))",
            "echo \"$(( $(git push) + 1 ))\"",
            // The parenthesis of a subshell inside a `$( )` doesn't end it.
            "echo \"$( (true); git push )\"",
            "gh pr create --title -h",
            "echo \"`git push`\"",
            "cat <<EOF | grep x\n$(git push)\nEOF",
            "cat <<EOF\n`git push`\nEOF",
            "cat <<-EOF\n\t$(git push)\n\tEOF",
            // `<<` is a shift in arithmetic: the push on the next line is a push.
            "echo $((1<<2))\ngit push",
            "echo $(( 1 << 2 ))\ngit push",
            "(( x = 1 << 2 ))\ngit push",
            "git push -u origin main",
            "git push -fu origin main",
            // A substitution in the middle of the push keeps the command whole.
            "git -c x=$(echo y) push",
            "git -c x=`echo y` push",
            "git -c x=\"$(echo y)\" push",
            "gh -R $(gh repo view --json nameWithOwner -q .nameWithOwner) pr create --fill",
            "gh -R \"$(gh repo view --json nameWithOwner -q .nameWithOwner)\" pr create --fill",
            "git push --push-option=$(whoami)",
            "git push -o $(whoami)",
            // A push on a later line of a quoted script.
            "bash -c 'echo hi\ngit push'",
            "bash -c '\n  set -e\n  git push\n'",
            "sh -c \"npm test\ngit push origin main\"",
            "eval 'echo start\ngit push'",
            "env -S 'echo x\ngit push'",
            "bash -c 'cat <<EOF\nhello\nEOF\ngit push'",
            "bash -c 'cat <<EOF\n$(echo hi)\nEOF\ngit push'",
            "bash -c 'if true; then\n  git push\nfi'",
            "zsh -c \"echo a\necho b\ngit push\"",
        ] {
            let out = s.decide(&s.repo, command);
            assert!(out.held(), "{command}: {out:?}");
            assert_eq!(s.request(), Some((s.repo.clone(), s.sha.clone())), "{command}: {out:?}");
        }
    }

    #[test]
    fn gate_holds_a_push_after_a_commit_in_the_same_call_without_a_round() {
        let s = Scratch::new("early");
        // What is checked out now being clear doesn't let the new commit go.
        s.clear(&s.sha);
        for command in [
            "git commit -m \"fix it\" && git push",
            "git commit -m \"$(cat <<'EOF'\nFix the thing\n\nCo-Authored-By: C <c@example.com>\nEOF\n)\" && git push -u origin HEAD",
            "git add -A && git commit -m wip && git push",
            "git checkout -b fix && git push -u origin fix",
            "git commit -m \"x\" && gh pr create --fill",
            "gh pr checkout 5 && git push",
            "git update-ref refs/heads/x HEAD && git push",
            "git branch -f side HEAD && git push origin side",
            "git branch -M renamed && git push",
            "git reset --hard && git push",
            "git reset HEAD~1 && git push",
            "git checkout main && git push",
            "git checkout -b x && git push",
            "git -C \"{repo}\" commit --allow-empty -m x && git push",
            // A directory it can't work out may be this one.
            "git -C \"$X\" commit -m x && git push",
            // A message that looks like help is still a commit.
            "git commit -m --help && git push",
            "git commit --dry-run; git commit -m x && git push",
            // A commit in a substitution runs before the push.
            "git push $(git commit -qm x) origin",
            "git push `git commit -qm x` origin",
            "git push \"$(git commit -qm x)\" origin",
            "git push origin $(git commit -qm x)",
            // And on an earlier line of a quoted script.
            "bash -c 'git commit -qm x\ngit push'",
            "eval 'git commit -qm x\ngit push'",
            "sh -c \"git commit -qm x\ngit push\"",
        ] {
            let out = s.decide(&s.repo, &s.fill(command));
            assert!(out.held(), "{command}: {out:?}");
            assert!(out.reason().contains("push in a call of its own"), "{command}: {out:?}");
            assert_eq!(s.request(), None, "{command}");
        }
    }

    #[test]
    fn gate_lets_a_clear_push_through_after_commands_that_leave_head() {
        let s = Scratch::new("stays");
        s.clear(&s.sha);
        for command in [
            "git checkout -- f && git push",
            "git checkout . && git push",
            "git reset HEAD f && git push",
            "git reset && git push",
            // Another repository's HEAD is not the one pushed.
            "git -C \"{harness}\" commit --allow-empty -m x && git -C \"{repo}\" push",
            "git -C /tmp commit -m x; git push",
            "git -C \"{harness}\" commit --allow-empty -m x; git push",
            // Asking what a command would do, or for its help, moves nothing.
            "git commit --dry-run && git push",
            "git rebase --help; git push",
            "git merge -h && git push",
            "git pull --dry-run && git push",
            // A substitution that is a redirection's target isn't a word of the push.
            "git push > $(echo out) origin 2>&1",
            "echo hi > $(echo out) && ls",
        ] {
            let out = s.decide(&s.repo, &s.fill(command));
            assert!(out.let_through(), "{command}: {out:?}");
        }
    }

    // Where a push is reviewed

    #[test]
    fn gate_reviews_a_push_in_the_directory_it_runs_in() {
        let s = Scratch::new("dirs");
        // Run from another repository whose commit is clear, as a harness
        // session's claude is, so a push taken to be the harness's would go.
        s.clear(&s.harness_sha);
        for command in [
            "git -C \"{repo}\" push",
            "git -C '{repo}' push",
            "git  -C  \"{repo}\"  push",
            "git -C \"../my repo\" push",
            "cd \"{repo}\" && git push",
            "cd \"{repo}\"; git push",
            "cd \"{repo}\"\ngit push",
            "cd .. && cd \"my repo\" && git push",
            "git -C ~/\"my repo\" push",
            "git -C \"$HOME/my repo\" push",
            "cd ~ && git -C \"my repo\" push",
            "cd \"{repo}\" && gh pr create --fill",
            "bash -c 'cd \"{repo}\" && git push'",
            "env -C \"{repo}\" git push",
            "env --chdir=\"{repo}\" git push",
            "env --chdir \"{repo}\" git push",
            "sudo -D \"{repo}\" git push",
            "/usr/bin/env -C \"{repo}\" git push",
            "GIT_WORK_TREE=\"{repo}\" git push",
            "GIT_DIR=\"{repo}/.git\" git push",
            "env GIT_DIR=\"{repo}/.git\" git push",
            "{ cd \"{repo}\"; } && git push",
        ] {
            let out = s.decide(&s.harness, &s.fill(command));
            assert!(out.held(), "{command}: {out:?}");
            assert_eq!(s.request(), Some((s.repo.clone(), s.sha.clone())), "{command}");
        }
        // Escaped slashes, as some JSON writers send them.
        let out = s.raw(&call(&s.harness, &s.fill("cd \"{repo}\" && git push")).replace('/', "\\/"));
        assert!(out.held(), "{out:?}");
        assert_eq!(s.request(), Some((s.repo.clone(), s.sha.clone())));
    }

    #[test]
    fn gate_keeps_a_directory_changed_in_brackets_or_for_one_command_to_them() {
        let s = Scratch::new("brackets");
        s.clear(&s.harness_sha);
        // Had the `cd` carried over, the push would be in `/tmp` or the folder
        // above (neither a repository) and go through.
        for (command, cwd) in [
            ("(cd /tmp && ls) && git push", &s.repo),
            ("(cd .. && ls); git push", &s.repo),
            ("x=$(cd .. && pwd) && git push", &s.repo),
            ("ls $(cd ~) ; git push", &s.repo),
            ("x=`cd ..` && git push", &s.repo),
            ("echo \"$(cd ..; pwd)\" && git push", &s.repo),
            ("cd \"{repo}\" && (cd /tmp) && git push", &s.harness),
            ("(cd \"{harness}\" && ls) && git push", &s.repo),
            // `env -C` runs one command elsewhere.
            ("env -C \"{harness}\" true; git push", &s.repo),
        ] {
            let out = s.decide(cwd, &s.fill(command));
            assert!(out.held(), "{command}: {out:?}");
            assert_eq!(s.request(), Some((s.repo.clone(), s.sha.clone())), "{command}");
        }
        // Inside the brackets, or for the command it wraps, the push is in the
        // harness, which is clear.
        assert!(s.decide(&s.repo, &s.fill("(cd \"{harness}\" && git push)")).let_through());
        assert!(s.decide(&s.repo, &s.fill("env -C \"{harness}\" git push")).let_through());
        // A `cd` inside `eval` lasts; one inside a subshell or `bash -c` doesn't.
        s.unclear();
        s.clear(&s.sha);
        for command in ["eval \"cd ../harness\"; git push", "eval cd ../harness && git push", "eval 'cd ../harness' ; git push", "eval cd ../harness; git push", "eval 'cd {harness}\ngit push'", "bash -c 'cd {harness}\ngit push'", "env -S 'cd {harness}\ngit push'"] {
            let out = s.decide(&s.repo, &s.fill(command));
            assert!(out.held(), "{command}: {out:?}");
            assert_eq!(s.request(), Some((s.harness.clone(), s.harness_sha.clone())), "{command}");
        }
        for command in ["(cd ../harness); git push", "bash -c 'cd ../harness'; git push", "eval \"(cd ../harness)\"; git push"] {
            assert!(s.decide(&s.repo, command).let_through(), "{command}");
        }
    }

    #[test]
    fn gate_reviews_a_push_from_below_the_top_level_at_the_top_level() {
        let s = Scratch::new("top");
        let sub = s.repo.join("sub/dir");
        std::fs::create_dir_all(&sub).unwrap();
        for (command, cwd) in [
            ("git push".to_string(), &sub),
            ("cd sub && git push".to_string(), &s.repo),
            (s.fill("cd \"{repo}/sub/dir\" && git push"), &s.harness),
            ("git -C sub push".to_string(), &s.repo),
            (s.fill("git -C \"{repo}/sub/dir\" push"), &s.harness),
            ("env -C sub/dir git push".to_string(), &s.repo),
            ("env -C sub -S git push".to_string(), &s.repo),
        ] {
            let out = s.decide(cwd, &command);
            assert!(out.held(), "{command}: {out:?}");
            assert_eq!(s.request(), Some((s.repo.clone(), s.sha.clone())), "{command}");
        }
        // A harness issue's folder isn't a repository of its own: git finds the
        // harness around it.
        let issue = s.harness.join(".worktrees/some-issue");
        std::fs::create_dir_all(&issue).unwrap();
        assert!(s.decide(&issue, "git push").held());
        assert_eq!(s.request(), Some((s.harness.clone(), s.harness_sha.clone())));
        // A linked worktree is reviewed at that worktree.
        let linked = s.home.join("linked");
        git(&s.repo, &["worktree", "add", "-q", "-b", "wt", linked.to_str().unwrap()]);
        git(&linked, &["commit", "-q", "--allow-empty", "-m", "on wt"]);
        let linked_sha = git(&linked, &["rev-parse", "HEAD"]);
        std::fs::create_dir_all(linked.join("a/b")).unwrap();
        assert!(s.decide(&linked.join("a/b"), "git push").held());
        assert_eq!(s.request(), Some((linked.clone(), linked_sha)));
        // Clear for the repository's HEAD, a push from below it goes.
        s.clear(&s.sha);
        assert!(s.decide(&sub, "git push").let_through());
    }

    #[test]
    fn gate_reviews_a_push_through_a_symlink_where_it_really_runs() {
        let s = Scratch::new("symlink");
        // `other` has a folder `pkg`, linked from `fx` (not in a repository)
        // and from `my repo/sub`.
        let (other, other_sha) = make_repo(&s.home.join("other"));
        std::fs::create_dir_all(other.join("pkg/x")).unwrap();
        let fx = s.home.join("fx");
        std::fs::create_dir_all(&fx).unwrap();
        std::os::unix::fs::symlink(other.join("pkg"), fx.join("pkglink")).unwrap();
        std::fs::create_dir_all(s.repo.join("sub")).unwrap();
        std::os::unix::fs::symlink(other.join("pkg"), s.repo.join("sub/pkglink")).unwrap();
        // As git spells a top level, with symlinks (`/tmp`, `/var`) resolved.
        let real = std::fs::canonicalize(&other).unwrap();
        // `my repo` is clear, so a push judged in it would go.
        s.clear(&s.sha);
        let calls = [
            ("cd pkglink && git push", fx.clone()),
            ("git push", fx.join("pkglink")),
            ("git push", fx.join("pkglink/x")),
            ("git push", s.repo.join("sub/pkglink")),
            ("git -C pkglink/.. push", fx.clone()),
            ("git -C pkglink/x/../.. push", fx.clone()),
            ("env -C pkglink/.. git push", fx.clone()),
            ("cd pkglink/x && git push", fx.clone()),
        ];
        for (command, cwd) in &calls {
            let out = s.decide(cwd, command);
            assert!(out.held(), "{command} from {cwd:?}: {out:?}");
            assert_eq!(s.request(), Some((real.clone(), other_sha.clone())), "{command} from {cwd:?}");
        }
        s.clear(&other_sha);
        for (command, cwd) in &calls {
            assert!(s.decide(cwd, command).let_through(), "{command} from {cwd:?}");
        }
        // A path to the repository through a symlink is spelt as given.
        let alias = s.home.join("alias");
        std::os::unix::fs::symlink(&s.repo, &alias).unwrap();
        s.unclear();
        for cwd in [alias.clone(), alias.join("sub")] {
            assert!(s.decide(&cwd, "git push").held(), "{cwd:?}");
            assert_eq!(s.request(), Some((alias.clone(), s.sha.clone())), "{cwd:?}");
        }
    }

    #[test]
    fn gate_holds_a_push_from_inside_a_git_folder_as_one_it_cannot_place() {
        let s = Scratch::new("gitdir");
        for (command, cwd) in [("git push", s.repo.join(".git")), ("git push", s.repo.join(".git/refs")), ("cd .git && git push", s.repo.clone()), ("git -C .git push", s.repo.clone())] {
            let out = s.decide(&cwd, command);
            assert!(out.held(), "{command}: {out:?}");
            assert!(out.reason().contains("couldn't tell which repository"), "{command}: {out:?}");
            assert!(s.request().is_none_or(|(worktree, _)| !worktree.ends_with(".git")), "{command}");
        }
        let bare = s.home.join("bare.git");
        git(&s.home, &["init", "-q", "--bare", bare.to_str().unwrap()]);
        let out = s.decide(&bare, "git push");
        assert!(out.held() && out.reason().contains("couldn't tell which repository"), "{out:?}");
    }

    // Which commit a push sends

    #[test]
    fn gate_holds_a_push_of_another_branch_without_a_round() {
        let s = Scratch::new("branches");
        s.side_branch();
        // The checked out commit being clear doesn't let `side` go.
        s.clear(&s.sha);
        for command in [
            "git push origin side",
            "git push origin +side",
            "git push origin side:refs/heads/x",
            "git push -u origin side",
            "git push --all origin",
            "git push --mirror",
            "git push --branches origin",
            "git push --al origin",
            "git push --br",
            "git push --mirr",
            "git push --m",
            "git push origin 'refs/heads/*:refs/heads/*'",
            "git push origin :",
            "git push origin +:",
            "git push $(git remote) side",
            "git push `git remote` side",
            "git push \"$(git remote)\" side",
            "git push \"`git remote`\" side",
            "git push $(git remote)  side",
        ] {
            let out = s.decide(&s.repo, command);
            assert!(out.held(), "{command}: {out:?}");
            assert!(out.reason().contains("isn't the one checked out"), "{command}: {out:?}");
            assert_eq!(s.request(), None, "{command}");
        }
        // A glob isn't expanded against the files where the hook runs.
        let files = s.home.join("files");
        std::fs::create_dir_all(&files).unwrap();
        std::fs::write(files.join("a.txt"), "x").unwrap();
        let out = s.hook_with(&s.session, call(&s.repo, "git push origin '*'").as_bytes(), &[], &files);
        assert!(out.held() && out.reason().contains("isn't the one checked out"), "{out:?}");
    }

    #[test]
    fn gate_judges_a_refspec_by_the_commit_it_names() {
        let s = Scratch::new("refspecs");
        let side = s.side_branch();
        // Naming HEAD, or the branch that is checked out, is a push of HEAD.
        let current = git(&s.repo, &["rev-parse", "--abbrev-ref", "HEAD"]);
        for command in ["git push origin HEAD:refs/heads/x".to_string(), format!("git push origin {current}")] {
            assert!(s.decide(&s.repo, &command).held(), "{command}");
            assert_eq!(s.request(), Some((s.repo.clone(), s.sha.clone())), "{command}");
        }
        // A tag, a deletion and a branch whose commit is clear aren't held.
        git(&s.repo, &["tag", "v1", &side]);
        s.clear(&s.sha);
        for command in ["git push origin v1", "git push origin :side", "git push origin --delete side", "git push origin v1:refs/tags/v1", "git push --tags"] {
            assert!(s.decide(&s.repo, command).let_through(), "{command}");
        }
        // A tag's commit pushed to a branch is judged by its commit.
        for command in ["git push origin v1:refs/heads/x", "git push origin refs/tags/v1:refs/heads/x", "git push origin +v1:x"] {
            let out = s.decide(&s.repo, command);
            assert!(out.held() && out.reason().contains("isn't the one checked out"), "{command}: {out:?}");
            assert_eq!(s.request(), None, "{command}");
        }
        s.clear(&side);
        assert!(s.decide(&s.repo, "git push origin side").let_through());
        assert!(s.decide(&s.repo, "git push origin v1:refs/heads/x").let_through());
        // Any other way to name a commit is judged by it too.
        git(&s.repo, &["checkout", "-q", "side"]);
        s.unclear();
        s.clear(&s.sha);
        for command in ["git push origin HEAD:x".to_string(), format!("git push origin {side}:x"), format!("git push origin {}:x", &side[..10])] {
            assert!(s.decide(&s.repo, &command).held(), "{command}");
            assert_eq!(s.request(), Some((s.repo.clone(), side.clone())), "{command}");
        }
        git(&s.repo, &["commit", "-q", "--allow-empty", "-m", "third"]);
        // The commit before HEAD is `side`, which isn't clear: not HEAD's to ask for.
        let out = s.decide(&s.repo, "git push origin HEAD~1:x");
        assert!(out.held() && out.reason().contains("isn't the one checked out"), "{out:?}");
        assert_eq!(s.request(), None);
    }

    #[test]
    fn gate_lets_a_push_of_only_another_clear_branch_through() {
        let s = Scratch::new("otherclear");
        let first = git(&s.repo, &["rev-parse", "--abbrev-ref", "HEAD"]);
        let linked = s.home.join("linked");
        git(&s.repo, &["worktree", "add", "-q", "-b", "wt", linked.to_str().unwrap()]);
        git(&linked, &["commit", "-q", "--allow-empty", "-m", "on wt"]);
        // The first branch's commit is clear; the worktree's own HEAD is not.
        s.clear(&s.sha);
        assert!(s.decide(&linked, &format!("git push origin {first}")).let_through());
        assert_eq!(s.request(), None);
        // Naming HEAD as well asks for it.
        assert!(s.decide(&linked, &format!("git push origin {first} HEAD")).held());
        assert_eq!(s.request().map(|r| r.0), Some(linked.clone()));
        // A branch that isn't clear is held with no request.
        s.unclear();
        let out = s.decide(&linked, &format!("git push origin {first}"));
        assert!(out.held() && out.reason().contains("isn't the one checked out"), "{out:?}");
        assert_eq!(s.request(), None);
    }

    #[test]
    fn gate_reads_the_checked_out_branch_from_a_substitution_where_it_runs() {
        let s = Scratch::new("headsub");
        for command in [
            "git push -u origin \"$(git branch --show-current)\"",
            "git push origin $(git rev-parse --abbrev-ref HEAD)",
            "git push origin `git branch --show-current`",
            "git push origin \"HEAD:refs/heads/$(git branch --show-current)\"",
        ] {
            let out = s.decide(&s.repo, command);
            assert!(out.held() && out.reason().contains("has started"), "{command}: {out:?}");
            assert_eq!(s.request(), Some((s.repo.clone(), s.sha.clone())), "{command}");
        }
        s.clear(&s.sha);
        assert!(s.decide(&s.repo, "git push origin $(git branch --show-current)").let_through());
        // In the harness, on a branch of its own and clear, the substitution
        // runs in the repo (the call's directory), so it names the repo's
        // branch, which isn't the harness's checked out one.
        git(&s.harness, &["checkout", "-q", "-b", "other"]);
        git(&s.harness, &["commit", "-q", "--allow-empty", "-m", "other"]);
        s.clear(&git(&s.harness, &["rev-parse", "HEAD"]));
        let out = s.decide(&s.repo, &s.fill("git -C {harness} push origin $(git branch --show-current)"));
        assert!(out.held() && out.reason().contains("isn't the one checked out"), "{out:?}");
        assert!(s.decide(&s.harness, "git push origin $(git branch --show-current)").let_through());
        // Any other substitution in a refspec can't be judged.
        s.side_branch();
        for command in ["git push origin $(git rev-parse side):side", "git push origin `git rev-parse side`:side", "git push origin \"$(git rev-parse side):side\"", "git push -u origin \"$(echo main)\""] {
            let out = s.decide(&s.repo, command);
            assert!(out.held(), "{command}: {out:?}");
            assert!(out.reason().contains("command substitution") && out.reason().contains("explicit branch name"), "{command}: {out:?}");
            assert_eq!(s.request(), None, "{command}");
        }
    }

    #[test]
    fn gate_reads_options_bundled_with_o_as_git_does() {
        let s = Scratch::new("bundles");
        // `-o` takes the rest of the word, or the next word, as its value.
        for command in ["git push -uo --dry-run", "git push -fo --help", "git push -uo ci.skip", "git push -uoci.skip"] {
            assert!(s.decide(&s.repo, command).held(), "{command}");
            assert_eq!(s.request(), Some((s.repo.clone(), s.sha.clone())), "{command}");
        }
        s.clear(&s.sha);
        for command in ["git push -nuo x", "git push -n", "git push -nv", "git push -do x origin side", "git push -ho x"] {
            assert!(s.decide(&s.repo, command).let_through(), "{command}");
        }
        // The value of `-o` isn't the remote: with `origin/HEAD` naming a commit
        // that isn't clear, `origin` is still the remote, not a refspec.
        let side = s.side_branch();
        git(&s.repo, &["update-ref", "refs/remotes/origin/HEAD", &side]);
        assert!(s.decide(&s.repo, "git push -uo ci.skip origin HEAD").let_through());
    }

    #[test]
    fn gate_does_not_expand_a_glob_against_its_own_folder() {
        let s = Scratch::new("glob");
        s.clear(&s.sha);
        // `'*'` names every branch. Expanded against the files in the folder the
        // hook runs in, it would be a file's name.
        let files = s.home.join("files");
        std::fs::create_dir_all(&files).unwrap();
        std::fs::write(files.join("a.txt"), "x").unwrap();
        let out = s.hook_with(&s.session, call(&s.repo, "git push origin '*'").as_bytes(), &[], &files);
        assert!(out.held() && out.reason().contains("isn't the one checked out"), "{out:?}");
    }

    // A push it can't place

    #[test]
    fn gate_holds_a_push_it_cannot_place() {
        let s = Scratch::new("unknown");
        // Where the call runs isn't clear yet: that commit is reviewed.
        let out = s.decide(&s.harness, "git -C \"$PROJECT\" push");
        assert!(out.held() && out.reason().contains("couldn't tell which repository"), "{out:?}");
        assert_eq!(s.request(), Some((s.harness.clone(), s.harness_sha.clone())));
        // Once it is, the push is still held, with nothing to review.
        s.clear(&s.harness_sha);
        let out = s.decide(&s.harness, "git -C \"$PROJECT\" push");
        assert!(out.held() && out.reason().contains("plain git push"), "{out:?}");
        assert_eq!(s.request(), None);
        for command in [
            "git -C /nonexistent/folder push",
            "cd - && git push",
            "git --git-dir=.git push",
            "echo \"unclosed && git push",
            "cd $(git rev-parse --show-toplevel) && git push",
            "env -C \"$X\" git push",
            "cd dollar$x && git push",
            "git -C $(git rev-parse --show-toplevel) push",
            "git -C `git rev-parse --show-toplevel` push",
            "git -C $(pwd) push origin main",
            "git -C $(git rev-parse --show-toplevel)/../other push",
            "git -C \"$(pwd)\" push",
            "git -C \"`pwd`\" push",
            "git -C \"$(pwd)/../other\" push",
            "git -C $(dirname $(pwd)) push",
            "git -C \"$(dirname \"$(pwd)\")\" push",
            "git -C $(cd .. && pwd) push",
            "env -C $(pwd)/../other git push",
            "env -C `pwd`/../other git push",
            // The command word or git's subcommand is a substitution.
            "$(which git) push",
            "\"$(which git)\" push",
            "`which git` push",
            "git $(echo push)",
            "git `echo push` origin",
            // A git directory set for the commands after it.
            "export GIT_DIR={harness}/.git; git push",
            "export GIT_WORK_TREE={harness}; git push",
            "GIT_DIR={harness}/.git; git push",
            "declare -x GIT_DIR={harness}/.git; git push",
            "export GIT_DIR={harness}/.git && git push origin main",
        ] {
            let out = s.decide(&s.harness, &s.fill(command));
            assert!(out.held(), "{command}: {out:?}");
            assert!(out.reason().contains("couldn't tell which repository"), "{command}: {out:?}");
            assert_eq!(s.request(), None, "{command}");
        }
    }

    #[test]
    fn gate_reads_a_dollar_sign_in_single_quotes_or_escaped_as_part_of_a_name() {
        let s = Scratch::new("dollar");
        let (folder, sha) = make_repo(&s.home.join("dollar$x"));
        for command in ["cd 'dollar$x' && git push", "cd \"dollar\\$x\" && git push", "cd dollar\\$x && git push", "git -C 'dollar$x' push", "bash -c \"cd 'dollar\\$x' && git push\""] {
            let out = s.decide(&s.home, command);
            assert!(out.held() && out.reason().contains("has started"), "{command}: {out:?}");
            assert_eq!(s.request(), Some((folder.clone(), sha.clone())), "{command}");
        }
        // A call's cwd is taken literally, whatever characters its name has.
        for name in ["dollar$HOME", "tick`x`"] {
            let (folder, sha) = make_repo(&s.home.join(name));
            let out = s.decide(&folder, "git push");
            assert!(out.held() && out.reason().contains("has started"), "{name}: {out:?}");
            assert_eq!(s.request(), Some((folder.clone(), sha.clone())), "{name}");
            s.clear(&sha);
            assert!(s.decide(&folder, "git push").let_through(), "{name}");
        }
    }

    #[test]
    fn gate_holds_every_push_in_a_call_until_each_is_clear() {
        let s = Scratch::new("both");
        let both = s.fill("git -C \"{repo}\" push && git -C \"{harness}\" push");
        assert!(s.decide(&s.home, &both).held());
        assert_eq!(s.request(), Some((s.repo.clone(), s.sha.clone())));
        s.clear(&s.sha);
        assert!(s.decide(&s.home, &both).held());
        assert_eq!(s.request(), Some((s.harness.clone(), s.harness_sha.clone())));
        s.clear(&s.harness_sha);
        assert!(s.decide(&s.home, &both).let_through());
        // Each commit needs its own clearance.
        git(&s.repo, &["commit", "-q", "--allow-empty", "-m", "two"]);
        assert!(s.decide(&s.repo, "git push").held());
        assert_eq!(s.request().map(|r| r.1), Some(git(&s.repo, &["rev-parse", "HEAD"])));
    }

    // The request

    #[test]
    fn gate_does_not_write_a_request_for_a_folder_with_a_line_break() {
        let s = Scratch::new("linebreak");
        let (folder, _) = make_repo(&s.home.join("two\nlines"));
        let out = s.decide(&folder, "git push");
        assert!(out.held() && out.reason().contains("line break") && !out.reason().contains("has started"), "{out:?}");
        assert_eq!(s.request(), None);
        assert!(!requests_dir(&s.session).exists());
    }

    #[test]
    fn gate_does_not_leave_a_request_to_be_read_until_it_is_whole() {
        let s = Scratch::new("whole");
        assert!(s.decide(&s.repo, "git push").held());
        // Written under a name starting with a dot and moved to its own name:
        // none of the first is left, and the second is the token on its
        // first line.
        let names: Vec<String> = std::fs::read_dir(requests_dir(&s.session)).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        assert_eq!(names.len(), 1, "{names:?}");
        assert!(!names[0].starts_with('.'));
        assert_eq!(Some(&names[0]), pending_requests(&s.session).first().map(|r| &r.token));
    }

    #[test]
    fn gate_says_so_when_it_cannot_write_the_request() {
        let s = Scratch::new("unwritable");
        // A session folder inside a file can't be made, whoever runs this.
        let file = s.home.join("a-file");
        std::fs::write(&file, "x").unwrap();
        let out = s.hook_with(&file.join("session"), call(&s.repo, "git push").as_bytes(), &[], &s.home);
        assert!(out.held() && out.reason().contains("couldn't start") && !out.reason().contains("has started"), "{out:?}");
    }

    #[test]
    fn gate_holds_calls_at_the_same_moment_each_with_a_request_of_its_own() {
        let s = Scratch::new("concurrent");
        let hook = gate_hook(&s.session);
        let children: Vec<_> = (0..20)
            .map(|_| {
                let mut child = Command::new("/bin/sh")
                    .arg("-c")
                    .arg(&hook)
                    .env("HOME", &s.home)
                    .env("GIT_CONFIG_GLOBAL", "/dev/null")
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap();
                child.stdin.take().unwrap().write_all(call(&s.repo, "git push").as_bytes()).unwrap();
                child
            })
            .collect();
        let started = children
            .into_iter()
            .map(|c| c.wait_with_output().unwrap())
            .filter(|o| String::from_utf8_lossy(&o.stdout).contains("has started"))
            .count();
        assert_eq!(started, 20);
        // Each told it has started a round has a request of its own, whole,
        // and no file is left under a dot name.
        let found = pending_requests(&s.session);
        assert_eq!(found.len(), 20, "{found:?}");
        assert_eq!(found.iter().map(|r| &r.token).collect::<std::collections::HashSet<_>>().len(), 20);
        assert!(found.iter().all(|r| r.worktree == s.repo && r.sha == s.sha), "{found:?}");
        let names: Vec<String> = std::fs::read_dir(requests_dir(&s.session)).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        assert_eq!(names.len(), 20, "{names:?}");
        assert!(names.iter().all(|n| is_request_name(n)), "{names:?}");
        let gate: Vec<String> = std::fs::read_dir(gate_dir(&s.session)).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        assert_eq!(gate, ["requests"]);
    }

    /// A session folder of its own for a test of the requests, removed when
    /// dropped.
    struct Session(PathBuf);

    impl Session {
        fn new(name: &str) -> Session {
            let dir = std::env::temp_dir().join(format!("gannin-gate-test-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(requests_dir(&dir)).unwrap();
            Session(dir)
        }

        fn write(&self, name: &str, text: &str) {
            std::fs::write(requests_dir(&self.0).join(name), text).unwrap();
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(requests_dir(&self.0)).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
            names.sort();
            names
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn request(token: &str, worktree: &str, sha: &str) -> GateRequest {
        GateRequest { token: token.into(), worktree: worktree.into(), sha: sha.into() }
    }

    #[test]
    fn pending_requests_reads_every_whole_request_in_order() {
        let s = Session::new("pending");
        s.write("200-2", "200-2\n/work/b\nbbb\n");
        s.write("100-1", "100-1\n/work/a\naaa\n");
        // Still being written, not a request, a name the hook never makes.
        s.write(".300-3", "300-3\n/work/c\nccc\n");
        s.write("150-9", "/work/a\n");
        s.write("bad name", "bad name\n/work/d\nddd\n");
        assert_eq!(pending_requests(&s.0), vec![request("100-1", "/work/a", "aaa"), request("200-2", "/work/b", "bbb")]);
    }

    #[test]
    fn pending_requests_reads_the_older_single_request_too() {
        let s = Session::new("older");
        let file = gate_dir(&s.0).join("request");
        std::fs::write(&file, "123-4\n/work/tree\nabc123\n").unwrap();
        assert_eq!(pending_requests(&s.0), vec![request("123-4", "/work/tree", "abc123")]);
        // The two lines a hook from before the token wrote take the file's time.
        std::fs::write(&file, "/work/tree\nabc123\n").unwrap();
        let old = pending_requests(&s.0).pop().unwrap();
        assert_eq!((old.worktree, old.sha), (PathBuf::from("/work/tree"), "abc123".to_string()));
        assert!(!old.token.is_empty());
        std::fs::write(&file, "/work/tree\n").unwrap();
        assert_eq!(pending_requests(&s.0), vec![]);
    }

    #[test]
    fn remove_requests_removes_only_the_answered() {
        let s = Session::new("remove");
        s.write("100-1", "100-1\n/work/a\naaa\n");
        s.write("200-2", "200-2\n/work/b\nbbb\n");
        s.write(".300-3", "300-3\n/work/c\nccc\n");
        let old = gate_dir(&s.0).join("request");
        std::fs::write(&old, "9-9\n/work/d\nddd\n").unwrap();
        // A token that isn't a file's name removes nothing outside the folder.
        remove_requests(&s.0, &["100-1".into(), "../request".into(), ".300-3".into()], None);
        assert_eq!(s.names(), [".300-3", "200-2"]);
        assert!(old.exists());
        remove_requests(&s.0, &["9-9".into()], None);
        assert!(!old.exists());
        assert_eq!(s.names(), [".300-3", "200-2"]);
    }

    #[test]
    fn cleared_commits_reads_each_line() {
        let s = Session::new("cleared-list");
        assert!(cleared_commits(&s.0).is_empty());
        std::fs::write(gate_dir(&s.0).join("clear"), "aaa\r\n\n bbb \n").unwrap();
        assert_eq!(cleared_commits(&s.0), ["aaa".to_string(), "bbb".to_string()].into_iter().collect());
    }

    #[test]
    fn a_request_queue_takes_each_request_once() {
        let mut queue = RequestQueue::default();
        let none = std::collections::HashSet::new();
        queue.add([request("1", "/a", "aaa"), request("2", "/a", "bbb")]);
        // Read again while its file is still there: not taken up twice.
        queue.add([request("1", "/a", "aaa"), request("2", "/a", "bbb"), request("3", "/b", "aaa")]);
        assert_eq!(queue.next(None, &none), vec![RequestStep::Run(request("1", "/a", "aaa"))]);
        assert_eq!(queue.next(None, &none), vec![RequestStep::Run(request("2", "/a", "bbb"))]);
        // The same commit in another repository needs its own round.
        assert_eq!(queue.next(None, &none), vec![RequestStep::Run(request("3", "/b", "aaa"))]);
        assert_eq!(queue.next(None, &none), vec![]);
        queue.add([request("1", "/a", "aaa")]);
        assert_eq!(queue.next(None, &none), vec![]);
    }

    #[test]
    fn a_round_s_message_answers_requests_for_its_own_commit_and_repository() {
        let mut queue = RequestQueue::default();
        let none = std::collections::HashSet::new();
        // Read while the round on /a at aaa ran.
        queue.add([request("2", "/a", "aaa"), request("3", "/a", "aaa"), request("4", "/a", "bbb"), request("5", "/a", "aaa")]);
        assert_eq!(
            queue.next(Some((Path::new("/a"), "aaa")), &none),
            vec![RequestStep::Answered(request("2", "/a", "aaa")), RequestStep::Answered(request("3", "/a", "aaa")), RequestStep::Run(request("4", "/a", "bbb"))]
        );
        // The round on bbb ends: the one after it is for another commit.
        assert_eq!(queue.next(Some((Path::new("/a"), "bbb")), &none), vec![RequestStep::Run(request("5", "/a", "aaa"))]);
        // Another repository's request isn't answered by this one's round.
        queue.add([request("6", "/b", "aaa")]);
        assert_eq!(queue.next(Some((Path::new("/a"), "aaa")), &none), vec![RequestStep::Run(request("6", "/b", "aaa"))]);
    }

    #[test]
    fn a_request_for_a_cleared_commit_is_answered_without_a_round() {
        let mut queue = RequestQueue::default();
        let cleared: std::collections::HashSet<String> = ["aaa".to_string()].into_iter().collect();
        queue.add([request("1", "/a", "aaa"), request("2", "/b", "aaa"), request("3", "/a", "bbb")]);
        assert_eq!(
            queue.next(None, &cleared),
            vec![RequestStep::AlreadyClear(request("1", "/a", "aaa")), RequestStep::AlreadyClear(request("2", "/b", "aaa")), RequestStep::Run(request("3", "/a", "bbb"))]
        );
    }

    #[test]
    fn push_anyway_takes_the_requests_for_its_commit() {
        let mut queue = RequestQueue::default();
        let none = std::collections::HashSet::new();
        queue.add([request("1", "/a", "aaa"), request("2", "/a", "bbb"), request("3", "/b", "aaa")]);
        assert_eq!(queue.take_commit("aaa"), vec![request("1", "/a", "aaa"), request("3", "/b", "aaa")]);
        assert_eq!(queue.next(None, &none), vec![RequestStep::Run(request("2", "/a", "bbb"))]);
        assert_eq!(queue.next(None, &none), vec![]);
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

    // Reading the call

    #[test]
    fn gate_reads_the_call_s_own_command_and_its_escapes() {
        let s = Scratch::new("json");
        let r = s.repo.to_str().unwrap();
        // A `command` key before it, after it and inside a string, none of them the call's.
        let out = s.raw(&format!("{{\"x\":{{\"command\":\"ls\"}},\"tool_name\":\"Bash\",\"cwd\":\"{r}\",\"tool_input\":{{\"description\":\"a \\\"command\\\":\\\"ls\\\"\",\"command\":\"git push\"}},\"y\":{{\"command\":\"ls\"}}}}"));
        assert!(out.held(), "{out:?}");
        assert_eq!(s.request(), Some((s.repo.clone(), s.sha.clone())));
        // Written over several lines.
        let pretty: serde_json::Value = serde_json::from_str(&call(&s.repo, "git push")).unwrap();
        assert!(s.raw(&serde_json::to_string_pretty(&pretty).unwrap()).held());
        // A newline and the letters of `push` as \u escapes, as a JSON writer
        // that escapes more than Claude Code does would send them.
        for command in ["echo hi\\u000agit push", "git \\u0070\\u0075\\u0073\\u0068", "git push\\u0026\\u0026 ls", "git push\\u003b ls", "echo a\\ud83d b; git push"] {
            let out = s.raw(&raw_call(command, r));
            assert!(out.held(), "{command}: {out:?}");
            assert_eq!(s.request(), Some((s.repo.clone(), s.sha.clone())), "{command}");
        }
        assert!(s.raw(&raw_call("echo \\u0067it \\u0070ush", r)).let_through());
        // A folder with non-ASCII characters in its name, escaped: `é`, and an
        // emoji outside the basic plane, which JSON writes as a surrogate pair.
        let home = s.home.to_str().unwrap();
        for (name, escaped) in [("caf\u{e9}", "caf\\u00e9"), ("smile\u{1F600}", "smile\\ud83d\\ude00"), ("caf\u{e9}2", "caf\\u00E9\\u0032")] {
            let (folder, sha) = make_repo(&s.home.join(name));
            for (command, cwd) in [("git push".to_string(), format!("{home}/{escaped}")), (format!("cd {escaped} && git push"), home.to_string())] {
                let out = s.raw(&raw_call(&command, &cwd));
                assert!(out.held() && out.reason().contains("has started"), "{command} in {cwd}: {out:?}");
                assert_eq!(s.request(), Some((folder.clone(), sha.clone())), "{command} in {cwd}");
            }
        }
    }

    #[test]
    fn gate_reads_a_command_with_bytes_that_are_not_utf8() {
        let s = Scratch::new("bytes");
        let mut json = format!("{{\"tool_name\":\"Bash\",\"cwd\":\"{}\",\"tool_input\":{{\"command\":\"echo ", s.repo.display()).into_bytes();
        json.extend([0xFF, 0xFE]);
        json.extend(b" && git push\"}}");
        // In a UTF-8 locale, where the Mac's awk fails on a line that isn't
        // valid UTF-8: held with a round started, not blocked.
        let out = s.hook_with(&s.session, &json, &[("LC_ALL", "en_US.UTF-8"), ("LANG", "en_US.UTF-8")], &s.home);
        assert!(out.held() && out.reason().contains("has started"), "{out:?}");
        assert_eq!(s.request(), Some((s.repo.clone(), s.sha.clone())));
    }

    // Failing closed

    #[test]
    fn gate_blocks_a_call_it_cannot_read() {
        let s = Scratch::new("unreadable");
        for input in ["", "hello", "{", "{\"cwd\":\"/tmp\",\"tool_input\":{\"command\":\"git push\"}}", "{\"tool_name\":\"Bash\",\"cwd\":\"/tmp\",\"tool_input\":{}}"] {
            let out = s.raw(input);
            assert_eq!(out.status, Some(2), "{input}: {out:?}");
            assert!(out.stderr.contains("couldn't read"), "{input}: {out:?}");
            assert_eq!(s.request(), None);
        }
    }

    /// A folder of links to the tools the hook uses, as found on this box,
    /// and the given stand-ins, for a PATH with only those.
    fn tools(s: &Scratch, names: &[&str], stubs: &[(&str, &str)]) -> PathBuf {
        let bin = s.home.join(format!("bin-{}", stubs.len()));
        std::fs::create_dir_all(&bin).unwrap();
        for name in names {
            let found = Command::new("/bin/sh").args(["-c", &format!("command -v {name}")]).output().unwrap();
            let path = String::from_utf8_lossy(&found.stdout).trim().to_string();
            std::os::unix::fs::symlink(&path, bin.join(name)).unwrap();
        }
        for (name, script) in stubs {
            let stub = bin.join(name);
            std::fs::write(&stub, script).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        bin
    }

    #[test]
    fn gate_blocks_a_push_it_cannot_check_with_its_own_message() {
        let s = Scratch::new("tools");
        let push = call(&s.repo, "git push");
        let path = |bin: PathBuf| bin.to_str().unwrap().to_string();
        // No git: a push is blocked, and a call that can't push goes ahead.
        let no_git = path(tools(&s, &["awk", "mkdir", "mv", "rm", "date"], &[]));
        let out = s.hook_with(&s.session, push.as_bytes(), &[("PATH", &no_git)], &s.home);
        assert_eq!(out.status, Some(2), "{out:?}");
        assert!(out.stderr.contains("needs git") && !out.stderr.contains("couldn't run here"), "{out:?}");
        assert!(s.hook_with(&s.session, call(&s.repo, "ls").as_bytes(), &[("PATH", &no_git)], &s.home).let_through());
        // A git that fails.
        let bad_git = path(tools(&s, &["awk", "mkdir", "mv", "rm", "date"], &[("git", "#!/bin/sh\nexit 1\n")]));
        let out = s.hook_with(&s.session, push.as_bytes(), &[("PATH", &bad_git)], &s.home);
        assert_eq!(out.status, Some(2), "{out:?}");
        assert!(out.stderr.contains("couldn't run git") && !out.stderr.contains("couldn't run here"), "{out:?}");
        // No awk at all.
        let out = s.hook_with(&s.session, push.as_bytes(), &[("PATH", "/nonexistent")], &s.home);
        assert_eq!(out.status, Some(2), "{out:?}");
        assert!(out.stderr.contains("needs awk"), "{out:?}");
        // An awk that fails, or says nothing, blocks every call.
        for (n, stub) in ["#!/bin/sh\necho .\nexit 1\n", "#!/bin/sh\nexit 0\n"].iter().enumerate() {
            let bin = s.home.join(format!("awk-{n}"));
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join("awk"), stub).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(bin.join("awk"), std::fs::Permissions::from_mode(0o755)).unwrap();
            let out = s.hook_with(&s.session, call(&s.repo, "ls").as_bytes(), &[("PATH", bin.to_str().unwrap())], &s.home);
            assert_eq!(out.status, Some(2), "{stub}: {out:?}");
            assert!(out.stderr.contains("couldn't run here"), "{stub}: {out:?}");
        }
    }

    // Cost

    #[test]
    fn gate_holds_a_call_past_a_limit_quickly_and_says_which() {
        let s = Scratch::new("limits");
        let r = s.repo.clone();
        for (name, command, reason) in [
            ("pushes", "git push;".repeat(2_000), "more than 10 pushes"),
            ("$((", format!("echo {}\ngit push", "$(( ".repeat(8_000)), "more than 1000 command substitutions"),
            ("1001 substitutions", format!("echo {}; git push", "$(:)".repeat(1_001)), "more than 1000 command substitutions"),
            ("commands", format!("{}git push", "echo x; ".repeat(3_001)), "more than 3000 commands"),
            ("words", format!("echo {}; git push", "A ".repeat(4_100)), "too large or too tangled"),
            ("escapes", format!("echo {}; git push", "\\a".repeat(6_000)), "too large or too tangled"),
            ("refspecs", format!("git push origin {}", (0..21).map(|n| format!("b{n}")).collect::<Vec<_>>().join(" ")), "more than 20 branches"),
            ("nesting", format!("{}git push", "eval ".repeat(60)), "more than 50 deep"),
            ("bytes", format!("echo {}", "a".repeat(410_000)), "larger than"),
        ] {
            let started = Instant::now();
            let out = s.decide(&r, &command);
            assert!(out.held() && out.reason().contains(reason), "{name}: {out:?}");
            assert_eq!(s.request(), None, "{name}");
            // The hook has 60 seconds; the limits keep a call well inside them.
            assert!(started.elapsed().as_secs() < 20, "{name} took {:?}", started.elapsed());
        }
        // Just inside the limits, a call is read, whatever its shape.
        for (name, command) in [
            ("word", format!("echo {}; git push", "a".repeat(380_000))),
            ("escapes", format!("echo {}; git push", "\\a".repeat(4_900))),
            ("1000 substitutions", format!("echo {}; git push", "$(:)".repeat(1_000))),
            ("ten pushes", "git push;".repeat(10)),
            ("20 refspecs", format!("git push origin {}", (0..20).map(|n| format!("b{n}")).collect::<Vec<_>>().join(" "))),
            ("arithmetic", format!("echo {}{}; git push", "((".repeat(900), "0123456789".repeat(5_000))),
            ("nesting", format!("{}git push", "eval ".repeat(40))),
        ] {
            let out = s.decide(&r, &command);
            assert!(out.held() && out.reason().contains("has started"), "{name}: {out:?}");
        }
        // `é` as 60,000 JSON escapes: its bytes in the command are read as a word.
        let accents = raw_call(&format!("echo {}; git push", "\\u00e9".repeat(60_000)), r.to_str().unwrap());
        assert!(accents.len() > 360_000);
        let out = s.raw(&accents);
        assert!(out.held() && out.reason().contains("has started"), "{out:?}");
    }

    #[test]
    fn gate_reads_the_costliest_calls_far_inside_its_timeout() {
        let s = Scratch::new("cost");
        let line = "line of text number with some padding to make it longer\n";
        for (name, command) in [
            ("word", format!("echo {}; git push", "a".repeat(390_000))),
            ("words", format!("echo {}; git push", "A ".repeat(3_900))),
            ("<<- heredoc", format!("cat <<-EOF\n{}\tEOF\ngit push", "\tline $x\n".repeat(20_000))),
            ("heredoc substitutions", format!("cat <<EOF\n{}\nEOF\ngit push", (0..999).map(|n| format!("$(echo {n})")).collect::<Vec<_>>().join("\n"))),
            ("commits", format!("{} git push", (0..2_990).map(|n| format!("git -C /tmp/d{n} commit -qm x;")).collect::<Vec<_>>().join(" "))),
            ("heredoc", format!("cat > f <<EOF\n{}EOF\ngit push", line.repeat(6_000))),
            ("quoted", format!("echo '{}'; git push", "line of text with some padding  ".repeat(10_000))),
            ("lines of words", format!("echo {}\ngit push", "word ".repeat(3_900))),
        ] {
            let started = Instant::now();
            let out = s.decide(&s.repo, &command);
            assert!(out.held(), "{name}: {out:?}");
            assert!(started.elapsed().as_secs() < 30, "{name} took {:?}", started.elapsed());
        }
    }

    // A round's worktree

    /// A folder of its own for one test, removed when dropped, holding a
    /// repository whose commit has `tracked.txt` and a tracked
    /// `kept/.DS_Store`. `read_worktree` runs git with the developer's own
    /// config, so the repository's excludes file is set to none.
    struct RoundRepo {
        root: PathBuf,
        path: PathBuf,
        sha: String,
    }

    impl RoundRepo {
        fn new(name: &str) -> RoundRepo {
            let root = std::env::temp_dir().join(format!("gannin-round-test-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let (path, _) = make_repo(&root.join("repo"));
            git(&path, &["config", "core.excludesFile", "/dev/null"]);
            std::fs::write(path.join("tracked.txt"), "one\n").unwrap();
            std::fs::create_dir_all(path.join("kept")).unwrap();
            std::fs::write(path.join("kept/.DS_Store"), "x").unwrap();
            git(&path, &["add", "-f", "tracked.txt", "kept/.DS_Store"]);
            git(&path, &["commit", "-q", "-m", "files"]);
            let sha = git(&path, &["rev-parse", "HEAD"]);
            RoundRepo { root, path, sha }
        }
    }

    impl Drop for RoundRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn a_reading_needs_a_status_and_a_head() {
        let sha = "a".repeat(40);
        let ok = |s: &str| Ok::<Vec<u8>, String>(s.as_bytes().to_vec());
        assert_eq!(reading_from(ok(&format!("{sha}\n")), ok("")), WorktreeReading { head: Some(sha.clone()), changed: vec![], problem: None });
        // A status that failed is never an empty one.
        assert_eq!(reading_from(ok(&sha), Err(String::new())).problem.as_deref(), Some("git status failed"));
        assert_eq!(reading_from(ok(&sha), Err("fatal: index file corrupt".into())).problem.as_deref(), Some("git status failed: fatal: index file corrupt"));
        // A HEAD that failed, or that isn't a commit id.
        for head in [Err(String::new()), ok(""), ok("Last login: today\nabc")] {
            assert_eq!(reading_from(head, ok("")).problem.as_deref(), Some("HEAD couldn't be read"));
        }
        // The tools' files are left out before the list is counted.
        let tools = format!("{} M a.rs\n", "?? .DS_Store\n".repeat(600));
        assert_eq!(reading_from(ok(&sha), ok(&tools)).changed, vec![" M a.rs"]);
        let many: String = (0..501).map(|n| format!("?? f{n}\n")).collect();
        assert_eq!(reading_from(ok(&sha), ok(&many)).problem.as_deref(), Some("more than 500 files have changes"));
    }

    #[test]
    fn a_worktree_reads_clean_only_when_git_read_it() {
        let r = RoundRepo::new("read");
        let clean = read_worktree(&r.path, None);
        assert_eq!(clean, WorktreeReading { head: Some(r.sha.clone()), changed: vec![], problem: None });
        assert!(check_worktree(&r.sha, &clean, Some(&clean)).is_clean());
        // HEAD reads, but the status doesn't.
        std::fs::write(r.path.join(".git/index"), "not an index").unwrap();
        let broken = read_worktree(&r.path, None);
        assert_eq!(broken.head.as_deref(), Some(r.sha.as_str()));
        assert!(broken.problem.as_deref().is_some_and(|p| p.starts_with("git status failed")), "{broken:?}");
        let check = check_worktree(&r.sha, &clean, Some(&broken));
        assert!(check.unchecked.is_some() && !check.is_clean(), "{check:?}");
        // No folder, and a folder that isn't a repository.
        let plain = r.root.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        for dir in [r.root.join("missing"), plain] {
            let reading = read_worktree(&dir, None);
            assert!(reading.problem.is_some() && reading.head.is_none(), "{dir:?}: {reading:?}");
            assert!(check_worktree(&r.sha, &reading, None).unchecked.is_some(), "{dir:?}");
        }
    }

    #[test]
    fn a_round_is_held_when_head_moves() {
        let r = RoundRepo::new("moved");
        let start = read_worktree(&r.path, None);
        git(&r.path, &["commit", "-q", "--allow-empty", "-m", "during the round"]);
        let new = git(&r.path, &["rev-parse", "HEAD"]);
        let end = read_worktree(&r.path, None);
        // Moved while the round ran.
        assert_eq!(check_worktree(&r.sha, &start, Some(&end)).moved, Some(new.clone()));
        // Moved before it began, so nothing ran.
        assert_eq!(check_worktree(&r.sha, &end, None).moved, Some(new.clone()));
        // The commit asked about, in either case.
        assert_eq!(check_worktree(&new.to_uppercase(), &end, Some(&end)), WorktreeCheck::default());
    }

    #[test]
    fn changes_not_committed_hold_a_round() {
        let r = RoundRepo::new("dirty");
        let clean = read_worktree(&r.path, None);
        // The tools' untracked files, at the top or deeper, don't count.
        for file in [".DS_Store", "sub/.DS_Store", ".claude/settings.local.json", "sub/.claude/settings.local.json"] {
            let path = r.path.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        let tools = read_worktree(&r.path, None);
        assert_eq!(tools.changed, Vec::<String>::new(), "{tools:?}");
        assert!(check_worktree(&r.sha, &tools, Some(&tools)).is_clean());
        // An untracked file holds the round it was there at the start of.
        // Written during the round it isn't pushed, so it doesn't hold that one.
        std::fs::write(r.path.join("new.txt"), "x").unwrap();
        let untracked = read_worktree(&r.path, None);
        assert_eq!(check_worktree(&r.sha, &untracked, Some(&untracked)).dirty, vec!["?? new.txt"]);
        assert!(check_worktree(&r.sha, &clean, Some(&untracked)).is_clean());
        // A tracked file changed by the end holds it, a tracked `.DS_Store` too.
        std::fs::write(r.path.join("tracked.txt"), "two\n").unwrap();
        std::fs::write(r.path.join("kept/.DS_Store"), "changed").unwrap();
        let tracked = read_worktree(&r.path, None);
        assert_eq!(check_worktree(&r.sha, &clean, Some(&tracked)).dirty, vec![" M kept/.DS_Store", " M tracked.txt"]);
    }

    #[test]
    fn a_round_never_clears_a_worktree_that_moved_changed_or_went_unread() {
        let passed = StepResult { label: "true".into(), provider: "Command".into(), status: "done".into(), ..Default::default() };
        let major = StepResult {
            label: "Reviewer".into(),
            provider: "Claude Code".into(),
            status: "done".into(),
            findings: vec![Finding { severity: "major".into(), comment: "x".into(), ..Default::default() }],
            ..Default::default()
        };
        assert!(decide(&mut [passed.clone()], true, &WorktreeCheck::default()));
        // Out of rounds, a major no longer holds the push.
        assert!(decide(&mut [passed.clone(), major.clone()], false, &WorktreeCheck::default()));
        for check in [
            WorktreeCheck { moved: Some("b".repeat(40)), ..Default::default() },
            WorktreeCheck { dirty: vec![" M a.rs".into()], ..Default::default() },
            WorktreeCheck { unchecked: Some("git status failed".into()), ..Default::default() },
        ] {
            assert!(!decide(&mut [passed.clone()], true, &check), "{check:?}");
            let mut results = [passed.clone(), major.clone()];
            assert!(!decide(&mut results, false, &check), "{check:?}");
            assert_eq!(results[1].status, "holding", "{check:?}");
        }
    }

    /// A workflow whose local stage is one command.
    fn command_flow(command: &str) -> Workflow {
        Workflow {
            stages: vec![crate::workflows::Stage { when: Some("local".into()), steps: vec![Step { command: Some(command.into()), ..Default::default() }], ..Default::default() }],
            ..Default::default()
        }
    }

    #[test]
    fn a_round_clears_only_the_commit_it_read() {
        let r = RoundRepo::new("round");
        let round = |sha: &str, command: &str| local_round(&r.path, sha, &command_flow(command), &[], 1, &[], None);
        let clean = round(&r.sha, "true");
        assert!(clean.clear && clean.worktree.is_clean() && clean.reviewers_ran, "{clean:?}");
        // A commit made while the round runs.
        let commit = "git -c user.name=T -c user.email=t@example.com -c commit.gpgsign=false -c core.hooksPath=/dev/null commit -q --allow-empty -m during";
        let moved = round(&r.sha, commit);
        let new = git(&r.path, &["rev-parse", "HEAD"]);
        assert!(!moved.clear && moved.worktree.moved.as_deref() == Some(new.as_str()), "{moved:?}");
        let message = round_message(1, &r.sha, &moved);
        assert!(message.contains("holds the push") && message.contains(&format!("HEAD is {}", &new[..7])), "{message}");
        // HEAD isn't the commit when the round begins: nothing runs.
        let before = round(&r.sha, "touch ran");
        assert!(!before.clear && before.worktree.moved.is_some() && !before.reviewers_ran, "{before:?}");
        assert!(before.results[0].summary.starts_with("Not run"), "{before:?}");
        assert!(!r.path.join("ran").exists());
        // Changes not committed when it begins: the command runs, and the round holds.
        std::fs::write(r.path.join("new.txt"), "x").unwrap();
        let dirty = round(&new, "touch ran");
        assert!(r.path.join("ran").exists());
        assert!(!dirty.clear && dirty.worktree.dirty == vec!["?? new.txt"] && !dirty.reviewers_ran, "{dirty:?}");
        assert!(round_message(2, &new, &dirty).contains("- ?? new.txt"));
        // A command that rewrites a tracked file.
        std::fs::remove_file(r.path.join("new.txt")).unwrap();
        std::fs::remove_file(r.path.join("ran")).unwrap();
        let rewritten = round(&new, "echo two > tracked.txt");
        assert!(!rewritten.clear && rewritten.worktree.dirty == vec![" M tracked.txt"], "{rewritten:?}");
    }

    // Each repository's check

    /// A round's outcome: clear or not, its worktree clean or changed, with
    /// a reviewer that found `findings` majors when the reviewers ran.
    fn outcome(clear: bool, clean: bool, findings: usize) -> RoundOutcome {
        let finding = Finding { severity: "major".into(), path: "a.rs".into(), comment: "x".into(), ..Default::default() };
        RoundOutcome {
            results: vec![StepResult { label: "Reviewer".into(), provider: "Claude Code".into(), status: "done".into(), findings: vec![finding; findings], ..Default::default() }],
            clear,
            worktree: if clean { WorktreeCheck::default() } else { WorktreeCheck { dirty: vec!["?? new.txt".into()], ..Default::default() } },
            reviewers_ran: clean,
        }
    }

    #[test]
    fn each_repository_keeps_its_own_rounds_and_findings() {
        let (a, b) = (Path::new("/work/a"), Path::new("/work/b"));
        let mut run = LocalRun::default();
        assert_eq!(run.begin(a, "a1"), RoundStart { round: 1, reviewer_round: 1, earlier: vec![] });
        run.finish(a, &outcome(false, true, 1));
        let second = run.begin(a, "a1");
        assert_eq!((second.round, second.reviewer_round, second.earlier.len()), (2, 2, 1));
        run.finish(a, &outcome(false, true, 1));
        // B, between A's rounds, starts at its own first round with nothing
        // from A, so its reviewers' rounds aren't A's.
        assert_eq!(run.begin(b, "b1"), RoundStart { round: 1, reviewer_round: 1, earlier: vec![] });
        assert_eq!((run.round, run.worktree.as_str()), (1, "/work/b"));
        run.finish(b, &outcome(true, true, 0));
        let third = run.begin(a, "a1");
        assert_eq!((third.round, third.reviewer_round, third.earlier.len()), (3, 3, 1));
        run.finish(a, &outcome(false, true, 1));
        // B's commit was let through, so B starts a new check.
        assert_eq!(run.begin(b, "b2"), RoundStart { round: 1, reviewer_round: 1, earlier: vec![] });
    }

    #[test]
    fn a_round_held_by_its_worktree_uses_up_no_reviewer_round() {
        let a = Path::new("/work/a");
        let mut run = LocalRun::default();
        run.begin(a, "a1");
        run.finish(a, &outcome(false, true, 1));
        // Held at its start: the reviewers didn't run, and their findings stand.
        run.begin(a, "a1");
        run.finish(a, &outcome(false, false, 0));
        let next = run.begin(a, "a1");
        assert_eq!((next.round, next.reviewer_round, next.earlier.len()), (3, 2, 1));
    }

    #[test]
    fn push_anyway_ends_its_repository_check_alone() {
        let (a, b) = (Path::new("/work/a"), Path::new("/work/b"));
        let mut run = LocalRun::default();
        run.begin(b, "b1");
        run.finish(b, &outcome(false, true, 1));
        run.begin(a, "a1");
        run.finish(a, &outcome(false, true, 1));
        run.push_anyway();
        assert!(run.overridden && run.status == "clear");
        assert_eq!(run.begin(a, "a2").round, 1);
        // Pressed while a round runs, which then holds: still let through.
        run.push_anyway();
        run.finish(a, &outcome(false, true, 1));
        assert_eq!(run.begin(a, "a3").round, 1);
        // B's check goes on.
        assert_eq!(run.begin(b, "b1").round, 2);
    }

    #[test]
    fn a_run_file_from_before_each_repository_had_a_check_still_reads() {
        let dir = std::env::temp_dir().join(format!("gannin-old-run-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // As a build that kept one count wrote it.
        let old = r#"{
  "workflow": "Careful",
  "prepare": "done",
  "local": {
    "round": 2,
    "status": "holding",
    "sha": "0123456789abcdef0123456789abcdef01234567",
    "steps": [
      {
        "label": "Reviewer",
        "provider": "Claude Code",
        "status": "holding",
        "summary": "1 finding.",
        "findings": [{ "severity": "major", "path": "a.rs", "line": 3, "comment": "x", "reviewer": "Reviewer" }],
        "holds_all": false
      }
    ],
    "overridden": false
  }
}"#;
        std::fs::write(dir.join("workflow-run.json"), old).unwrap();
        let mut run = read_run(&dir).expect("the old file reads");
        assert_eq!((run.local.round, run.local.status.as_str(), run.local.steps.len()), (2, "holding", 1));
        assert!(run.local.checks.is_empty() && run.local.worktree.is_empty());
        // Its count says no repository, so none takes it up.
        run.local.push_anyway();
        assert_eq!(run.local.begin(Path::new("/work/a"), "a1"), RoundStart { round: 1, reviewer_round: 1, earlier: vec![] });
        write_run(&dir, &run);
        assert_eq!(read_run(&dir), Some(run));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
