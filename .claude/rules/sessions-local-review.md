---
paths:
  - "Gannin/Agents/LocalReview*"
  - "Gannin/Agents/ClaudeCodeReviewer*"
  - "Gannin/Sessions/Models/LocalReviewSession*"
---
# Local review gate

- A session is gated (`gatesPushes`) only if it is an issue's own session (not a quick change or a scheduled run, where nobody answers for the hold) on this Mac outside a sandbox, with a `local` stage in the workflow it started with. The hook and the reviewers run here, and a session in a sandbox or on a server would otherwise be held by a hook nothing answers. The stages are a snapshot taken when the session started (`applyWorkflow`), so editing the workflow doesn't ungate a session already going.
- The hook fails closed and holds any commit not listed in `gate-clear`. Never leave a held push with no round running and no way out: a stopped round leaves the check `idle`, and Push Anyway writes the commit to `gate-clear` itself. A round left running by a quit forgets its token on load, so the request still on disk runs again, because the agent is waiting on the round's message and won't push again.
- Never count a round that didn't finish (`LocalReviewRun.interrupt`, used by a stop and by a load): the rerun would be the next round, and `LocalReview.assess` lets a reviewer with no round left stop holding, so a commit could clear with a major still open, or with a one-round reviewer never having run.
- A stop removes the requests its round took or dropped from `gate-request` (`removeRequests`): the dropped tokens are only in memory, so after a relaunch a request left in the file would start a round nobody asked for. A quit differs on purpose: its request stays, and runs again. Ending the session (`end`) queues a note for the agent's next start, since it was told to wait for the round's message.
- Write a commit to `gate-clear` before telling the session it is clear (`finishLocalRound`), or the session pushes and the hook still holds it. If the write fails, say so and keep the check `holding`. Read the file's missing as empty and any other failed read as an error: rewriting from an empty list would drop the commits already let through.
- Take a request's token (`requestToken`) only when its round starts. A request seen while a round runs is dropped for good (`localDroppedTokens`), and the file is removed when the round ends: the hook doesn't remove it, `HookFiles.read` reads it again on every file change, and a request left behind would start a round on a commit the agent has since changed. The agent's next push, after the message, writes a new token.
- The hook's files are flat in the session's folder, because `HookFileWatcher` watches only its direct children.
- Reviewers can't edit because they run in a throwaway copy of the worktree (`WorktreeCopy`), not because of their tools. A failed reviewer has no findings and never holds the push, so say so in the message (`LocalReview.message`), or a round nobody reviewed reads as clear.
- Commands run in the worktree itself, and reviewers see it as it stands, committed or not, so a round can clear a commit that lacks a file the worktree has. Never describe a round as checking "that commit".
- Name a personal specialist "Reviewer" in a round's labels (`LocalReviewRunner.participant`): the label is in the message sent to the session's agent, which writes PR text.
- A reviewer holds only while it has a round left after the current one (`LocalReview.assess`), and an unset `rounds` is three (`LocalReview.defaultRounds`, pinned to `PairReview.maxRounds`), not `AgentStep.roundCount`'s one: with one round a reviewer could never hold.
- The round's results stay on this Mac, in the session (`CodeSession.localReview`). Don't put them in a harness record (see `harness.md`).

## Testing
`LocalReviewTests` covers the decisions, `LocalReviewRunnerTests` the round and the Claude script (in real bash against a fake `claude`), `LocalReviewGateTests` the hook in real bash against real repositories, and `LocalReviewSessionTests` the store's handling of a request, Push Anyway and a stop. Nothing runs a real `claude` or `junie` as a local reviewer; check by hand with a workflow that has a `local` stage.
