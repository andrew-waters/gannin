---
type: requirement
status: in-progress
summary: "An edit to one PR costs one PR and re-renders only the views that show it."
issues: [andrew-waters/gannin#630]
plans: [plans/2026-12-06-orgstore-updatepullrequest-copies-the.md]
---

# Make OrgStore PR edits cost one PR and invalidate only the views that show it

## Problem

Each updatePullRequest/recordAssignees call (after every submitted review and every reviewer change) copies the org's whole [PullRequest] array and writes the single @Observable `snapshots` dictionary, so every view reading any org's snapshot is invalidated. Someone triaging several PRs in a row sees this as lag after reviews. The exact cost is not yet measured (a heap census showed 747 [PullRequest] arrays alive, about 30 MB, which is consistent with copies but not proof).

## Goal

An edit to one PR costs one PR and re-renders only the views that show it.

## Who it's for

People triaging PRs in Gannin who submit reviews or change reviewers in quick succession.

## Requirements

1. OrgStore.updatePullRequest and OrgStore.recordAssignees mutate in place without copying the open-PR array
2. Observation finer than the whole `snapshots` dictionary; shape left to the implementer, guided by a profile
3. A sync refresh still updates every view showing the refreshed org
4. Check MetricsStore.histories for the same pattern; fix or note as fine
5. Apply the same in-place edit and finer observation to IssueStore.change (histories[org]) and the ProjectStore.record* methods (caches[key]), added by the room beyond #630
6. A CHANGELOG line; no docs-site page

## Out of scope

- Changing OrgSnapshotCache.update save behaviour (saved once a burst ends)
- #629 (MainView rebuilding OrgMetrics and Workload on every read) and #628 (avatars)

## Acceptance criteria

- **R1** When updatePullRequest or recordAssignees runs, the system shall not copy the org's open-PR array.
- **R2** When a review is submitted or reviewers change on one PR, the system shall not invalidate views of other orgs or views that read a single other PR, and shall invalidate the edited org's list views once, through the Workload rebuild, checked by an automated test that counts invalidations.
- **R2b** When the change is ready for review, the pull request shall note a manual profile of a session that submits several reviews in a row, showing the lag is gone.
- **R3** When a sync refresh completes for an org, the system shall update every view that shows that org.
- **R4** The system shall have MetricsStore.histories checked for the same copy-and-invalidate pattern, and fixed or recorded as fine.
- **R5** When PR edits arrive in a burst, the shared PR store (OrgSnapshotCache.update) shall save once the burst ends, as it does today.
- **R5b** When an issue's labels, assignees, status, board fields or board membership change from the app, IssueStore.change and the ProjectStore.record* methods shall edit the held value in place without copying the whole history or board cache, and shall invalidate only views reading that org's history or that board, keeping each store's revision bump and the board save coalescing as they are.
- **R6** When the change ships, CHANGELOG.md shall have a line under [Unreleased] saying reviews and reviewer changes no longer lag, and no docs-site page shall change.

Planned in [plans/2026-12-06-orgstore-updatepullrequest-copies-the.md](../plans/2026-12-06-orgstore-updatepullrequest-copies-the.md).
