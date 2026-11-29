---
paths:
  - "Gannin/Agents/LocalReview*"
  - "Gannin/Agents/ClaudeCodeReviewer*"
  - "Gannin/Sessions/Models/LocalReviewSession*"
---
# Local review gate

- A session is gated (`gatesPushes`) only if it is an issue's own session on this Mac outside a sandbox, with a `local` stage in its workflow. The hook and the reviewers run here, and a session in a sandbox or on a server would otherwise be held by a hook nothing answers.
- The hook fails closed and holds any commit not listed in `gate-clear`. Never leave a held push with no round running and no way out: a stopped or abandoned round leaves the check `idle`, so the session's next push writes a new request, and Push Anyway writes the commit to `gate-clear` itself.
- Write a commit to `gate-clear` before telling the session it is clear (`finishLocalRound`), or the session pushes and the hook still holds it. If the write fails, say so and keep the check `holding`.
- Take a request's token (`requestToken`) only when its round starts. A request seen while a round runs is not taken: the agent was told to wait for that round's message, and its next push, after the message, writes a new token.
- The hook's files are flat in the session's folder, because `HookFileWatcher` watches only its direct children.
- Reviewers can't edit: a Claude Code reviewer by its tools (`ClaudeCodeProvider.reviewTools` and `reviewDisallowedTools`), a Junie reviewer by running in a throwaway copy (`ExtraReviewer`). A failed reviewer has no findings and never holds the push, so say so in the message (`LocalReview.message`), or a round nobody reviewed reads as clear.
- A reviewer holds only while it has a round left after the current one (`LocalReview.assess`), and an unset `rounds` is three (`LocalReview.defaultRounds`, pinned to `PairReview.maxRounds`), not `AgentStep.roundCount`'s one: with one round a reviewer could never hold.
- The round's results stay on this Mac, in the session (`CodeSession.localReview`). Don't put them in a harness record: a personal specialist's title is in them (see `harness.md`).

## Testing
`LocalReviewTests` covers the decisions, `LocalReviewRunnerTests` the round and the Claude script (in real bash against a fake `claude`), `LocalReviewGateTests` the hook in real bash against real repositories, and `LocalReviewSessionTests` the store's handling of a request, Push Anyway and a stop. Nothing runs a real `claude` or `junie` as a local reviewer; check by hand with a workflow that has a `local` stage.
