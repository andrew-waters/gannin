---
type: plan
status: in-progress
summary: "OrgStore.updatePullRequest and recordAssignees copy the org's open-PR array and write the whole snapshots dictionary, which invalidates every view reading any snapshot. Issue andrew-waters/gannin#630 asks for in-place edits and finer-grained observation."
issues: [andrew-waters/gannin#630, andrew-waters/gannin#644, andrew-waters/gannin#645]
touches: [andrew-waters/gannin]
owner: dwrss
agreed_by: [dwrss]
agreed_at: 2026-12-06
requirement: requirements/orgstore-updatepullrequest-copies-the.md
---

# Make OrgStore PR edits cost one PR and invalidate only the views that show it

OrgStore.updatePullRequest and recordAssignees copy the org's open-PR array and write the whole snapshots dictionary, which invalidates every view reading any snapshot. Issue andrew-waters/gannin#630 asks for in-place edits and finer-grained observation.

## Requirement

In full in [requirements/orgstore-updatepullrequest-copies-the.md](../requirements/orgstore-updatepullrequest-copies-the.md).

**Problem:** Each updatePullRequest/recordAssignees call (after every submitted review and every reviewer change) copies the org's whole [PullRequest] array and writes the single @Observable `snapshots` dictionary, so every view reading any org's snapshot is invalidated. Someone triaging several PRs in a row sees this as lag after reviews. The exact cost is not yet measured (a heap census showed 747 [PullRequest] arrays alive, about 30 MB, which is consistent with copies but not proof).

**Goal:** An edit to one PR costs one PR and re-renders only the views that show it.

**Who it's for:** People triaging PRs in Gannin who submit reviews or change reviewers in quick succession.

**Scope:**

1. OrgStore.updatePullRequest and OrgStore.recordAssignees mutate in place without copying the open-PR array
2. Observation finer than the whole `snapshots` dictionary; shape left to the implementer, guided by a profile
3. A sync refresh still updates every view showing the refreshed org
4. Check MetricsStore.histories for the same pattern; fix or note as fine
5. Apply the same in-place edit and finer observation to IssueStore.change (histories[org]) and the ProjectStore.record* methods (caches[key]), added by the room beyond #630
6. A CHANGELOG line; no docs-site page

**Out of scope:**

- Changing OrgSnapshotCache.update save behaviour (saved once a burst ends)
- #629 (MainView rebuilding OrgMetrics and Workload on every read) and #628 (avatars)

**Acceptance criteria:**

- **R1** When updatePullRequest or recordAssignees runs, the system shall not copy the org's open-PR array.
- **R2** When a review is submitted or reviewers change on one PR, the system shall not invalidate views of other orgs or views that read a single other PR, and shall invalidate the edited org's list views once, through the Workload rebuild, checked by an automated test that counts invalidations.
- **R2b** When the change is ready for review, the pull request shall note a manual profile of a session that submits several reviews in a row, showing the lag is gone.
- **R3** When a sync refresh completes for an org, the system shall update every view that shows that org.
- **R4** The system shall have MetricsStore.histories checked for the same copy-and-invalidate pattern, and fixed or recorded as fine.
- **R5** When PR edits arrive in a burst, the shared PR store (OrgSnapshotCache.update) shall save once the burst ends, as it does today.
- **R5b** When an issue's labels, assignees, status, board fields or board membership change from the app, IssueStore.change and the ProjectStore.record* methods shall edit the held value in place without copying the whole history or board cache, and shall invalidate only views reading that org's history or that board, keeping each store's revision bump and the board save coalescing as they are.
- **R6** When the change ships, CHANGELOG.md shall have a line under [Unreleased] saying reviews and reviewer changes no longer lag, and no docs-site page shall change.

**Decisions:**

- How is this felt today? **As visible lag after submitting reviews, so a before/after measurement matters, not just a code cleanup.**
- What is the smallest version worth shipping? **The full change as in #630 (in-place edits plus finer-grained observation), with no profile taken first as a gate.**
- How is 'editing one PR doesn't re-render other views' proven? **An automated test that counts invalidations or body evaluations for a one-PR edit, plus one manual profile of a multi-review session whose result is noted in the PR.**
- Which user-docs pages change? **None in docs-site, but add a CHANGELOG.md line under [Unreleased] because people will notice the lag is gone.**
- Are the requirements right? **Yes; move to design.**

## Design

DRAFT, pending the room's answer on granularity.

**Today.** `OrgStore.snapshots` is one `@Observable` dictionary `[String: OrgSnapshot]` (`Gannin/Workload/OrgStore.swift:14`). `updatePullRequest` (`:181`) and `recordAssignees` (`:192`) take `guard var snapshot = snapshots[login]`, edit it and assign it back. Because the dictionary still holds the original, the edit copies the whole `openPullRequests` or `issues` array, and the assignment invalidates every reader of any org's snapshot. About 40 call sites read through `snapshot(for:)`.

**Proposed.** Hold each org's snapshot in its own small `@Observable` class, kept in a dictionary that is `@ObservationIgnored`. Only adding or removing an org changes an observed property (the set of loaded orgs). Then:
- `snapshot(for:)` reads the org's box, so a view depends only on the orgs it asks about.
- `updatePullRequest` and `recordAssignees` mutate `box.snapshot.openPullRequests[index]` in place, with no local copy, so only readers of that org are invalidated.
- A sync refresh replaces `box.snapshot` wholesale, so every view of that org updates (R3).
- `revision` becomes per org (bumped in a `didSet` on the box's snapshot, as `.claude/rules/app-shell.md` requires), and `MainView.built` puts the selected org's revision in `WindowModel.Inputs` instead of the global one.
- `cache.update(...)` is called exactly as now, so the shared PR store's delayed save is untouched (R5).

**Granularity: per-PR (agreed, with R2 narrowed to what the code allows).** Each open PR sits in its own small `@Observable` cell, and the org's box holds the ordered cells. Editing a PR changes one cell's value and never touches the array. `snapshot(for:)` assembles the whole snapshot (reading every cell, for whole-org consumers), and a new `pullRequest(id:org:)` reads one cell, for views that show one PR.

**Finding that limits the gain.** Almost every list view does not read the snapshot itself. `MainView.built` builds a `Workload` from it, and the rows get PRs from `workload.openPullRequests`. That `Workload` must be rebuilt after any edit to the selected org, because the inbox, approval counts and stale lists depend on review state and requested reviewers. So per-PR cells spare views of other orgs and views that read a single PR (`PullRequestWindow`), but the selected org's list views still refresh once per edit unless rows are changed to read cells and `Workload` is patched incrementally. That second step overlaps #629 and is much larger.

**MetricsStore.histories.** Written only by sync and cache load, not by a user action, so it has no per-edit cost. Likely 'fine, noted' for R4 once confirmed.

**IssueStore and ProjectStore (added by the room).** `IssueStore.change` (`Gannin/Issues/IssueStore.swift:338`) copies `histories[org]` and the record, edits them and writes both back, which invalidates every reader of `histories`. `ProjectStore.recordLabels`, `recordAssignees` and `recordClosed` (`Gannin/Projects/ProjectStore.swift:79-148`) copy each matching `BoardCache` out of `caches`, edit `itemsByID` and write it back; `recordFieldValue` and `recordRemoved` already edit in place through the dictionary but still write the observed `caches` property. `IssueEdits.swift:26-28` calls all three stores together after one edit, so one issue edit invalidates three whole-dictionary properties. The plan applies the same shape to each: hold the per-org history and per-board cache in their own observable boxes, edit in place, and keep each store's save path (`ProjectStore.save`'s coalesced writes, `IssueStore`'s `issueStore.update`) and `revision` bump as they are. Each store's readers are to be listed first during implementation, as was done here for OrgStore.

**As built for #645.** `IssueStore` and `ProjectStore` have no `revision` (only `OrgStore` and `MetricsStore` do), so there is no bump to keep. `IssueStore` holds an `IssueHistoryBox` per org; `ProjectStore` holds a `BoardCacheBox` per board key, with the board definition and the items as separate observed properties. Both keep their boxes in an `@ObservationIgnored` dictionary and publish only the set of orgs or boards that have one (`tracked`, `cachedBoards`). A fetch or load assigns the value onto an existing box, never a new box. `ProjectStore.board(org:number:)` reads only the definition, and the views that show a board's fields or views use it, so an item edit doesn't redraw them. `ProjectStore` takes a `directory:` so its tests don't touch the real caches. `save` keeps the cache it hands the writer until the write finishes, and that copy shares the items' storage, so while a write is pending each board edit still copies the items dictionary once. The change removes the invalidation of unrelated views and the extra copy of the whole cache struct, not that copy; avoiding it would mean keeping the in-memory cache apart from the save snapshot, which is left out here.

**Check.** An automated test with a view-free observation probe (`withObservationTracking` over `snapshot(for:)` for two orgs and two PRs) asserts that an edit fires only the right tracker; the existing `StoreRevisionTests` keep covering `revision`.

**Areas it touches:**

- `andrew-waters/gannin` `Gannin/Workload/OrgStore.swift#L14-L19`: `snapshots` is a single @Observable dictionary with a `didSet` that bumps `revision`. Any write invalidates every reader of any org.
- `andrew-waters/gannin` `Gannin/Workload/OrgStore.swift#L178-L197`: `updatePullRequest` and `recordAssignees` copy the snapshot out of the dictionary, mutate the copy (which copies the array) and write it back. `updatePullRequest` then calls `cache.update` for the delayed save.
- `andrew-waters/gannin` `Gannin/Workload/OrgSnapshotCache.swift#L72-L76`: `update` merges one PR into the shared PullRequestStore with `delayed: true`. Not observable, so it needs no change (R5).
- `andrew-waters/gannin` `Gannin/Views/Navigation.swift#L137`: Iterates `orgs.snapshots` directly, so it would need the box API (or a read of the loaded-org set) after the change.
- `andrew-waters/gannin` `Gannin/Issues/IssueStore.swift#L338-L348`: `change(...)` copies `histories[org]` and the record, edits them and writes both back, then updates the shared IssueStore. In scope by the room's decision.
- `andrew-waters/gannin` `Gannin/Projects/ProjectStore.swift#L79-L148`: recordClosed, recordLabels and recordAssignees copy each matching BoardCache out of `caches`, edit it and write it back, then `save` (coalesced writes per board). In scope by the room's decision.
- `andrew-waters/gannin` `Gannin/Issues/IssueEdits.swift#L26-L28`: One issue edit calls IssueStore, OrgStore and ProjectStore record methods in turn, so it currently invalidates three whole-dictionary properties.
- `andrew-waters/gannin` `Gannin/Metrics/MetricsStore.swift#L12-L17`: `histories` is one observed dictionary with a revision `didSet`, but it is written by sync and cache load, not by user edits. Likely fine for R4.

**Patterns to follow:**

- `andrew-waters/gannin` `Gannin/Views/MainView.swift#L605-L625`: `WindowModel.Inputs` carries `orgs.revision` and `metricsStore.revision`; Workload and OrgMetrics are rebuilt only when it changes. A per-org revision must still reach this key, or derived numbers go stale with no failing test (app-shell rule).
- `andrew-waters/gannin` `GanninTests/StoreRevisionTests.swift`: Existing tests pin that `revision` moves on every change to snapshots, including recordAssignees. They are the model for the new invalidation test and must keep passing.

**Risks:**

- `andrew-waters/gannin` `Gannin/Workload/Workload.swift#L47-L114`: Workload copies and filters snapshot.openPullRequests into its own array. Views such as OverviewLayouts, InboxView, PullRequestsView, MetricColumns and MainView read workload.openPullRequests, not the snapshot, so they depend on the rebuild, not on any per-PR cell. Only PullRequestWindow (PullRequestWindow.swift:44) and Navigation.swift:138 read a single PR from the snapshot.
- `andrew-waters/gannin` `Gannin/Views/MainView.swift#L631`: Derived values (Workload, OrgMetrics held in WindowModel.Built) may retain the open-PR array, so an in-place edit can still trigger one copy-on-write while they hold it. R1 should be tested as 'the edit makes no avoidable copy', not 'never allocates'.

**Decisions:**

- Is the design right? **Yes; move to tasks.**
- Include IssueStore.change and ProjectStore.record* (same copy-and-write-back shape)? **Yes, include both IssueStore and ProjectStore, beyond what #630 names. Added as R5b.**
- How fine should the observation be? **Per-PR observation, with R2 narrowed: other orgs and single-PR views are untouched, and the edited org's list views refresh once through the Workload rebuild. Making list views finer is left to #629.**

## Tasks

1. [andrew-waters/gannin#644](https://github.com/andrew-waters/gannin/issues/644) Edit OrgStore PRs in place and observe per org and per PR (satisfies R1, R2, R2b, R3, R4, R5, R6)
2. [andrew-waters/gannin#645](https://github.com/andrew-waters/gannin/issues/645) Edit IssueStore histories and ProjectStore board caches in place (satisfies R5b)

**Decisions:**

- Are the tasks right? **Yes, two tasks in andrew-waters/gannin (OrgStore; IssueStore and ProjectStore); the plan is ready.**
