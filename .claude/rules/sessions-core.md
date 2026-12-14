---
paths:
  - "Gannin/Sessions/**"
  - "Gannin/Agents/**"
---
# Sessions: shared invariants

## Layout (`Gannin/Sessions/`)
- Put a file that is only views in `Views/` and one with no SwiftUI (the store, models, scripts, parsing) in `Models/`. Files that mix both stay at the root until split: a view in `Models/` or logic in `Views/` defeats the separation, and `docs-site/scripts/check-settings.mjs` finds settings views by path.

## Providers (`Gannin/Agents/`)
- Never run claude from a feature directly: start a session through `CodeSession.agent` (`InteractiveProvider`) and ask one-off questions through `AgentProviders.asking`, so another provider can take its place.
- The one exception is a reviewer of a worktree (a local review's Claude Code step), which runs through `ClaudeCodeProvider.reviewScript`: `ask` runs in a folder of its own, so it can't see the worktree, and neither it nor `oneShotCommand` has a copy, time limit or cancel. Never run that reviewer in the worktree itself. Its git allow rules let `git diff --output=` write files, so "can't edit" rests on the throwaway copy (`WorktreeCopy`), as it does for pair review's extras.
- The Claude provider's start scripts, settings and sandbox scripts are pinned byte for byte by `ProviderSnapshotTests` (`GanninTests/Snapshots/`). Change one only on purpose: delete its snapshot, run the test once to write it, and read the diff before committing.
- `CodeSession.provider` nil means Claude Code. Decode it with `try?`, so a provider a newer build knows doesn't lose the session.

## Talking to claude
- Never drive claude's menus to answer a question. `SessionStore.answer` sends Esc, then every answer as one message.
- Always send keys through `SessionTerminal.press`: Claude Code enables the kitty keyboard protocol, so Esc is `CSI 27 u` and Shift+Tab `CSI 9;2 u`. Raw bytes are ignored.
- Never trust hook escape codes (OSC 7777) to arrive: hooks run with no terminal. State comes from the files hooks write in the session folder, which `HookFileWatcher` reports changes to and `SessionStore.refreshLocal` reads.
- Never watch only the session folder: hooks write with `>`, which rewrites an existing file in place and raises no folder event. `HookFileWatcher` watches each file too.
- Never read hook files or scan the terminal screen on a timer on the main actor. Reads run detached; the screen is scanned only after it changes (`OutputReportingTerminalView`), once a second at most. `SessionStore.poll` stays as the safety net, and as the only reader of server sessions and of sandboxed ones, whose mounted folder isn't known to raise file events.
- Never record a PR from a tool call that merely mentions one: `ClaudeCodeProvider.pullRequestHookScript` reads only the result of `gh pr create`, a `gh api` POST to `/pulls` or a `create_pull_request` tool, or a session picks up every PR it views or lists. It runs as `pr-hook.sh` beside `settings.json` (`hookScripts`, written wherever the settings are, including a server's packed command). With `jq` it parses the JSON; without it, it falls back to `sed` and `grep`, which split at `tool_response` and so need `tool_name` and `tool_input` first. Never drop the fallback: a box without `jq` would stop recording PRs without saying so. `SessionPullRequestHookTests` runs every case both ways, so run it when changing hooks or upgrading Claude Code.
- Read the mode from the terminal footer (`ClaudeMode.fromFooter`) even for server sessions; that terminal is local.

## Trust boundaries
- Gannin's own writes to GitHub are confirmed first; a session's claude runs `gh` as the user and isn't. `SessionPrompts.feedback` asks it to reply on review threads it fixed (Settings › General › Agent, on by default), so keep that prompt to short replies on addressed threads, and the hourly comment limit in session rules counting `*/replies` writes.
- Never fall back to accept-edits or bypass mode when auto mode is unavailable. Disable Unattended and say why.
- Never read, store or pass on claude's login. It runs signed in as the user.
- Session rules match by split command words, not parsed commands, so encoded or scripted commands get round them. Never describe them as a security boundary.
- While any session rule is on, keep the rules guarding Gannin's preferences, Application Support, `.gannin/settings*` and Claude Code's settings, so a session can't switch its own rules off.
- Keep `SessionRules.hookCommand` self-contained (inline base64 bash using sed, awk, grep, date only), so no editable script exists on the box.

## Attachments (`SessionAttachments.swift`)
- Copy attachments only into `.gannin/attachments/` in the session's folder on its box: `.gannin/` is kept out of git in harness and plain worktrees alike, so they're never committed, and a sandbox mounts the issue's folder writable.
- Name them through `attachmentNames` with every name already in the folder: the issue session's, every helper's (they share it) and a quick change's screenshots. Names go into shell scripts and prompts, and a clash overwrites, or a Remove deletes, another's file.
- Never make the session's folder from the upload: the start script takes an existing folder for a checkout, and a harness clone needs an empty one. Retry on start instead (`retryAttachments`).
- Mark one sent only when `submit(_:withAttachmentsTo:)` has put a prompt naming it in the terminal.

## Pull request order
- Keep `SessionBrief.dependsOnNote` (the "Depends on" line sessions are told to write) matching what `PullRequestDependencies.written` reads: a session that writes a form the reader skips shows no order, with nothing to say why.
- Never infer a dependency from a mention of a PR number or from branch names across repos: the order is shown as fact and a guessed one would send people to merge in the wrong order.
- Never say in a list (the Inbox's stack icon, `stackNotes`) that a PR waits for one that isn't in the list: its state isn't known, and a "Depends on #12" for a PR that merged long ago would mark a PR as stacked for good. The session PRs pane shows it, as it holds its PRs' states.

- Start a stack's reviews one at a time, each after the one before has a result (`startStackReviews`): a review's brief carries the findings the earlier ones gave, and starting them together would brief every one with none. Walk a stack only up from the start and down from the start (`ReviewStack.walk`), never down from an ancestor, or siblings come in. Stack lookups are reads; Review Stack posts nothing.

## Testing
`ReviewStackTests` covers the walk and the brief. `PullRequestDependenciesTests` covers reading and ordering PR dependencies. `SessionModeTests` covers mode parsing, `TranscriptReader`'s permission mode and `TerminalKeys.encode`; `SessionRulesTests` covers session rules; `SessionAttachmentsTests` covers attachment names, paths, the upload script and the prompt. Nothing covers the copy to a box, `SessionTerminal.press` or the rest of transcript parsing (Activity, cost, questions, plans); check those by hand in a running session.
