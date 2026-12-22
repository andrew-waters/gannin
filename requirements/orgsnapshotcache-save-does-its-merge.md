---
type: requirement
status: in-progress
summary: "A workload refresh's save no longer holds the main actor for the merge, compare, prune and write; only a short apply step does, with behaviour unchanged."
issues: [andrew-waters/gannin#649]
plans: [plans/2026-12-08-orgsnapshotcache-save-does-its-merge.md]
---

# Move OrgSnapshotCache.save's merge, compare and write off the main actor

## Problem

OrgStore.refresh calls cache.save(snapshot) on the main actor. save maps every PR and issue to a stored value, merges and compares them against the held ones, prunes the org's stores, and encodes and writes the snapshot file, all synchronously. Cost scales with the org's PR and issue counts and is unmeasured (issue #649 is from code reading only). The room experiences Gannin as generally slow; this is one suspected contributor, not a confirmed stall.

## Goal

A workload refresh's save no longer holds the main actor for the merge, compare, prune and write; only a short apply step does, with behaviour unchanged.

## Who it's for

People using Gannin on orgs with many PRs and issues, who see it as generally slow around refreshes (sync interval, opening a stale org, the Refresh button).

## Requirements

1. Move building stored values, PR merge/prune, issue merge/prune and the snapshot write off the main actor; apply the result on it in one short step.
2. Keep existing save semantics: store before snapshot file, optimistic edits survive, clear() isn't undone.
3. Record main-thread time for a refresh's save before and after, on the largest org.

## Out of scope

- Passing merge only the PRs a refresh fetched (the PR-side filter the issue path already has): a separate follow-up.
- Changing the merge or prune rules themselves, or the snapshot file format.
- Fixing other sources of slowness (#629, #635).

## Acceptance criteria

- **R1** When a refresh's snapshot is saved, the system shall run the stored-value building, PR and issue merge, compare and prune, and snapshot encode and write off the main actor, with only applying the result running on it.
- **R2** When the save finishes, the system shall have written the PR and issue stores before the snapshot file that lists their IDs, so a snapshot never lists PRs the store doesn't hold.
- **R3** When an optimistic edit (OrgStore.updatePullRequest, saved via OrgSnapshotCache.update) is made after a refresh was fetched but before its save is applied, the system shall keep the edit rather than overwrite it with the older fetch, while a fetch at the held updatedAt still replaces the slot.
- **R4** When clear() is called while a save is running, the system shall not restore the cleared data once that save completes.
- **R5** When the existing OrgSnapshotCacheTests run with save now async and awaited, they shall pass with their assertions unchanged, including that a label edit isn't undone by a carried-over issue and that PRs and issues leaving the snapshot lose only the workload's part.
- **R6** When the change is done, the main-thread time a refresh's save takes on the largest org shall be recorded before and after, with the profile attached or summarised.
- **R7** When the change ships, no user docs page shall need to change (Docs: none).

## Open questions

- STANDARDS.md and plans/_template.md could not be read in this session (harness path blocked by sandbox); check the plan against them.

Planned in [plans/2026-12-08-orgsnapshotcache-save-does-its-merge.md](../plans/2026-12-08-orgsnapshotcache-save-does-its-merge.md).
