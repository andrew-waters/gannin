---
paths:
  - "Gannin/Sessions/**/SessionStore*"
  - "Gannin/Sessions/**/SessionScript*"
  - "Gannin/Sessions/**/SessionLaunch*"
  - "Gannin/Sessions/**/WrapUp*"
  - "Gannin/Sessions/**/QuitGuard*"
  - "Gannin/Sessions/**/ScriptRunner*"
---

# SessionStore, scripts, wrap-up, quit, ScriptRunner

## Start and recording
- Record the session in the harness (`sessions/<issue repo>-<number>/brief.md` and `session.json`, one commit) before the terminal starts, so the harness pull brings them; a server session reads its brief from there. Layer a PR claude reports onto the harness's `session.json`.
- `start.sh` pulls the harness with `git pull --ff-only` and must warn, not fail, when that can't happen. It keeps `projects/` and `.worktrees/` in `info/exclude`, copies brief and settings to `.worktrees/<branch>/.gannin/`, then runs `claude --session-id` (`--resume` once it has had a prompt) in the harness root.
- Strip inherited `CLAUDE_CODE_*` variables when starting claude.
- Find a harness checkout by its origin's whole repo name, so `gannin` never matches a clone of `gannin-legacy`. The setting is `sessionsHarnessPath.<org>`, keyed per harness by `SessionStore.harnessPathKey`.
- Hooks run with no terminal, so `HookFileWatcher` (with `SessionStore.poll` as its safety net) and `readRemote` over ssh read the files they write; don't depend on OSC 7777 arriving.
- A server session packs script, brief and settings into one command (`SessionScript.remoteCommand`).
- Never handle claude's login; it runs as the user.
- Keep team prompts, if picked, in `CodeSession.instructions` appended to the first prompt (`SessionScript.firstPrompt`). A review keeps its JSON ending.
- Goals in the brief are guidance claude may set aside if it says why in the PR's Why (`SessionBrief.goalsSection`).

## Tabs
- Insert a tab only through `insertionIndex` and walk them through `displayedTabs`, never `tabs` directly: `tabs` is the one stored order, and the groups (work, then reviews) are derived from it by `tabGroups`, so a writer that skips the helper leaves reviews among work. `SessionTabBar` likewise renders from `tabGroups`, with the group divider only when both groups are non-empty.

## Per-session state
- Keep a value that changes while a session works in a `PerSession` (`@ObservationIgnored let`), not a `[UUID: Value]` property: `@Observable` tracks the property, not the key, so one session's change re-runs every view that read any session's. `sessions` (the records, a `SessionRecords`), `transcripts`, `states`, `attention`, `pullRequestInfo`, `pullRequestErrors`, `optimisticApprovals`, `changeCounts` and the store's indexes by helper, issue and PR are; `reviewDrafts`, `modes` and the store's other `[UUID: Value]` properties are still each one observed property for every session.
- Never iterate or filter a `PerSession`: it has no whole-collection read. Walk `sessions` and read each by ID.
- In a view that shows some sessions, never read `sessions.values`, or filter or sort it: it reads every record, so any session's change re-runs the view. Start from `activeIDs`, `archivedIDs`, `helperIDs(of:)` or the tabs and read each by ID, and find one by issue or PR with `session(forIssue:)`, `planningSession(forIssue:)` or `review(of:)`.
- Write a record only through `put(_:for:)` (`update` and `amend` do): it keeps the ID indexes in step, and a write that skips it leaves a session out of its lists or tab group.

## Wrap-up on close (`WrapUp.swift`)
- Measure unpushed commits against the upstream, else `origin/<branch>`: a sandbox records no upstream. Read it with its own `SessionChanges`, whatever mode the pane is in (`WorktreeChanges.notPushed`).
- Ask only for an issue's own session or a quick change's, and only while `isClaudeRunning` (claude or a helper, not its leftover shell). Never ask on Close Other Tabs.
- Tick `- [ ]` items only in plans and requirements about the issue (not mere mentions), matched by their words, outside front matter and code. Commit one commit per file at the head; the button naming the harness is the confirmation.
- Keep Running stays the default. Finish and Clean Up is offered only once every PR is merged or closed (a closed one never merges, so waiting on it would block Finish for good), and is confirmed.

## Feedback sent to claude
- New PR feedback is pasted now if claude awaits a prompt, else queued in `pendingFeedback` until its turn ends. Mark it sent only once pasted, and drop it if claude exits first; never mark it sent early.

## Saving
- Never write `Sessions.json` or delete a session's folder on the main actor: the folder of a sandboxed session holds its claude home and transcripts, and removing it froze the app. Both go through `AsyncFileWriter`, which keeps them in order, so the folder goes only after the save without its session has landed. Never wait on it from the main actor except through `flushSave`, which blocks for its task at quit, for a few seconds at most.

## Quit
- Sandboxes stop only after the quit question is answered (`stopSandboxesForQuit`).
- Call `flushSave` on every way out (`applicationWillTerminate` and the SIGTERM handler): `saveNow` only hands the file to the writer, and `flushSave` is what waits for it.

## One-off questions
- `ClaudeCodeProvider.ask` runs `claude -p` locally if installed, else on the Connect with server with only the tools given; follow-ups use `--resume` in the same folder. `ScriptRunner` runs the script on its box and strips inherited `CLAUDE_CODE_*` variables.

## Testing
- `SessionTabGroupsTests.swift`, `SessionSidebarGroupsTests.swift` (the sidebar's grouping, `SessionSidebarGroups`), `WrapUpTests.swift`, `SessionBriefGoalsTests.swift`, `SessionModeTests.swift`, `SessionRulesTests.swift`. `SandboxLaunchTests.swift` covers script generation for sandboxes. Nothing covers `SessionStore.record` or the quit guard.
