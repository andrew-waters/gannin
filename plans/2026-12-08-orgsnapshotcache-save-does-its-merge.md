---
type: plan
status: in-progress
summary: "After every workload refresh, OrgSnapshotCache.save builds stored PRs/issues, merges, prunes and writes the snapshot file on the main actor while the UI waits. Issue #649 proposes doing that work off the main actor and applying only the result on it."
issues: [andrew-waters/gannin#649]
touches: [andrew-waters/gannin]
owner: dwrss
agreed_by: [dwrss]
agreed_at: 2026-12-08
requirement: requirements/orgsnapshotcache-save-does-its-merge.md
---

# Move OrgSnapshotCache.save's merge, compare and write off the main actor

After every workload refresh, OrgSnapshotCache.save builds stored PRs/issues, merges, prunes and writes the snapshot file on the main actor while the UI waits. Issue #649 proposes doing that work off the main actor and applying only the result on it.

## Requirement

In full in [requirements/orgsnapshotcache-save-does-its-merge.md](../requirements/orgsnapshotcache-save-does-its-merge.md).

**Problem:** OrgStore.refresh calls cache.save(snapshot) on the main actor. save maps every PR and issue to a stored value, merges and compares them against the held ones, prunes the org's stores, and encodes and writes the snapshot file, all synchronously. Cost scales with the org's PR and issue counts and is unmeasured (issue #649 is from code reading only). The room experiences Gannin as generally slow; this is one suspected contributor, not a confirmed stall.

**Goal:** A workload refresh's save no longer holds the main actor for the merge, compare, prune and write; only a short apply step does, with behaviour unchanged.

**Who it's for:** People using Gannin on orgs with many PRs and issues, who see it as generally slow around refreshes (sync interval, opening a stale org, the Refresh button).

**Scope:**

1. Move building stored values, PR merge/prune, issue merge/prune and the snapshot write off the main actor; apply the result on it in one short step.
2. Keep existing save semantics: store before snapshot file, optimistic edits survive, clear() isn't undone.
3. Record main-thread time for a refresh's save before and after, on the largest org.

**Out of scope:**

- Passing merge only the PRs a refresh fetched (the PR-side filter the issue path already has): a separate follow-up.
- Changing the merge or prune rules themselves, or the snapshot file format.
- Fixing other sources of slowness (#629, #635).

**Acceptance criteria:**

- **R1** When a refresh's snapshot is saved, the system shall run the stored-value building, PR and issue merge, compare and prune, and snapshot encode and write off the main actor, with only applying the result running on it.
- **R2** When the save finishes, the system shall have written the PR and issue stores before the snapshot file that lists their IDs, so a snapshot never lists PRs the store doesn't hold.
- **R3** When an optimistic edit (OrgStore.updatePullRequest, saved via OrgSnapshotCache.update) is made after a refresh was fetched but before its save is applied, the system shall keep the edit rather than overwrite it with the older fetch, while a fetch at the held updatedAt still replaces the slot.
- **R4** When clear() is called while a save is running, the system shall not restore the cleared data once that save completes.
- **R5** When the existing OrgSnapshotCacheTests run with save now async and awaited, they shall pass with their assertions unchanged, including that a label edit isn't undone by a carried-over issue and that PRs and issues leaving the snapshot lose only the workload's part.
- **R6** When the change is done, the main-thread time a refresh's save takes on the largest org shall be recorded before and after, with the profile attached or summarised.
- **R7** When the change ships, no user docs page shall need to change (Docs: none).

**Decisions:**

- What does the room see today on a big org after a refresh? **Part of general slowness: no confirmed stall, this is one suspected contributor among several (see #629, #635).**
- Profile first, or move the work off the main actor now? **Move it off now and profile alongside (before and after); the change doesn't wait on a profile.**
- Is the PR-side 'merge only fetched PRs' filter in this plan? **Out: a separate follow-up.**
- Do any user docs pages change? **None change.**
- Are requirements R1-R7 right? **Yes; move to design.**

## Design

**Draft, not yet agreed.**

**Today.** `OrgStore.refresh` calls `cache.save(snapshot)` on the main actor. `save` (`OrgSnapshotCache.swift:55`) maps every PR and issue to a stored value, calls `PullRequestStore.merge` and `prune` and `SharedIssueStore.merge` and `prune` (each loads the org's whole dictionary from `loaded[org]`, compares whole `StoredPullRequest` values, then queues the file save on the store's `AsyncFileWriter`), then `write(snapshot)` encodes the snapshot and does `Data.write(.atomic)` synchronously. The store files are already written off the main actor; the in-memory work and the snapshot file are not.

**Approach (three steps).**
1. *Capture (main, cheap):* take the org's held PR and issue dictionaries (copy-on-write, so this copies nothing), the store epochs, and the snapshot (a value).
2. *Compute (detached task, off main):* build the `StoredPullRequest`/`StoredIssue` values, run the existing merge/compare/prune logic as pure functions over the captured dictionaries, and produce the new dictionaries plus the set of changed IDs. Encode the snapshot with the stored ID lists.
3. *Apply (main, short):* if the store's epoch is unchanged (R4), install the new dictionaries into `loaded[org]` and queue the store saves; then queue the snapshot file on an `AsyncFileWriter` of its own (keyed by org, newest wins, `reset()` from `clear()`, drained by `flush()` in the quit path next to the PR and issue stores, which `QuitGuard` already calls). The compute returns a per-ID delta (base value, incoming value, result) rather than whole dictionaries. If a PR's held value no longer equals its base (an edit, or another store's merge landed in between, R3), that one PR is merged again with what's held, keeping the held core and workload part if they are what changed, so the edit wins and the full recompute never lands on the main actor. `clear(_:)` now bumps the epoch too, since after a clear every entry would look changed and merging again would undo it.

Merge and prune become `nonisolated` pure functions on the stored value types (or static helpers on the stores) so the same code is used by the existing synchronous path and the new off-main one. `prepare`'s `epoch` guard is the pattern for R4.

**Ordering (R2).** The in-memory stores are updated in the apply step before the snapshot file is queued. Note: today the store *file* is queued on its own writer and the snapshot file is written inline, so on-disk order between the two files is not guaranteed already; the guarantee is that a snapshot whose PRs the store lacks is dropped on load (`hydrated`).

**Measuring (R6).** Time Profiler or `sample Gannin` of a refresh on the largest org, before the change and after, attached to the PR.

**Areas it touches:**

- `andrew-waters/gannin` `Gannin/Workload/OrgSnapshotCache.swift#L55-L70`: save: the whole merge/compare/prune/write sequence, main actor, called from OrgStore.refresh after setSnapshot.
- `andrew-waters/gannin` `Gannin/Workload/OrgSnapshotCache.swift#L105-L113`: write(snapshot): the one remaining synchronous encode and Data.write(.atomic) on the main actor; uses its own encoder, not AsyncFileWriter.
- `andrew-waters/gannin` `Gannin/Sync/PullRequestStore.swift#L148-L179`: merge/prune load the org's dictionary, compare whole values and assign loaded[org]; loaded is main-actor state, so the diff must be computed against a copy and applied back.
- `andrew-waters/gannin` `Gannin/Sync/SharedIssueStore.swift#L189-L200`: prune on issues mirrors the PR store; merge has the carried-over-issue handling.

**Patterns to follow:**

- `andrew-waters/gannin` `Gannin/Sync/PullRequestStore.swift#L192-L204`: prepare: read detached, then guard epoch == started and loaded[org] == nil before installing. The shape to follow for compute-off-main, apply-on-main.
- `andrew-waters/gannin` `Gannin/Sync/AsyncFileWriter.swift#L122-L128`: save(key, encode:) takes a @Sendable encode closure that runs on the writer's task; reset() drops queued saves and flush() drains them at quit.
- `andrew-waters/gannin` `Gannin/Sync/OrgJSONCache.swift#L46-L52`: makeEncoder gives one coder per call because coders aren't shared between the main actor and the writer task.

**Risks:**

- `andrew-waters/gannin` `GanninTests/OrgSnapshotCacheTests.swift`: Tests call synchronous save(_:) and assert straight away. R5 (pass unchanged) conflicts with an async-only save, so a synchronous path likely has to stay.
- `andrew-waters/gannin` `Gannin/Workload/OrgStore.swift#L226-L228`: refresh does setSnapshot then cache.save; updatePullRequest (L241) can run during an awaited save, which today can't happen because save is synchronous. This is the new race (R3).
- `andrew-waters/gannin` `.claude/rules/fetching.md`: Storage rules: never set loaded[org] except from a file read or a merge that began from one; a fetch at the held updatedAt must replace the slot; writer's task must never wait on the main actor.

**Decisions:**

- How does an async save coexist with OrgSnapshotCacheTests, which call the synchronous save and assert right after? **Make save async, one code path; the tests await it, assertions unchanged (R5 reworded to match).**
- How should apply keep an optimistic edit made while a save computes off the main actor (R3)? **Per-ID delta: apply installs each PR's computed result only if the held value still equals the one captured, else merges that PR again with what's held, keeping the held core and workload if they changed. Replaces the earlier per-org revision, which missed other stores' merges, prunes and clears.**
- How is the snapshot file written off the main actor? **Through an AsyncFileWriter of its own, flushed at quit with the PR and issue stores.**
- Is the design right? **Yes; move to tasks.**

## Tasks

1. Run OrgSnapshotCache.save's merge, compare, prune and write off the main actor

**Decisions:**

- One task or split profiling out? **One task in andrew-waters/gannin covering R1 to R7, baseline profile first and after profile last in its checklist.**

## Open questions

- STANDARDS.md and plans/_template.md could not be read in this session (harness path blocked by sandbox); check the plan against them.
