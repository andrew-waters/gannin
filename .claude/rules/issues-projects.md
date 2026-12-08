---
paths:
  - "Gannin/Issues/**"
  - "Gannin/Projects/**"
  - "Gannin/FieldViews/**"
  - "Gannin/Planning/**"
---

# Issues, boards, views, planning

## Writes
- Every GitHub write (board, field, issue, bulk) must be confirmed by the user first, through `BulkWriteSheet`/`FieldWriteSheet` or the caller's sheet.
- Never save board view changes back to GitHub; they are local.
- Treat an empty response from `PlanningWrites.swift` mutations as a refusal (no write access).
- Board Fields: send each option back with its ID so issues keep their values; never write iterations (GitHub drops their identity) or multi-select values.
- New Issue create order: images, `createIssue`, `addSubIssue`, `addToBoard`, then each `setProjectField`.

## Issue history (`IssueStore`)
- Refetch open issues in full hourly or on Full Refresh only (`refetchOpen`): board moves don't touch `updatedAt`. Reading boards needs the `project` scope.
- Unreadable outside repos come from the workload snapshot (`unreadableRepos`), never a fresh GitHub call. Until it has loaded, treat readability as unknown and skip the repo that round (`outsideRepoPlan`), so nothing is pruned on a guess.
- Pages that let outside repos through use `repoExclusion`; Issue flow, Investments, Recap, Scorecards, Standup and the Weekly Digest call `excludesForIssueHistoryPages` so `outsideReposNotice` stays accurate. Keep new pages on the right side of that split.
- Each org's `IssueHistory` lives in its own `IssueHistoryBox`, outside observation, with `tracked` the only observed property. Edit it in place through the box (`change`, `rewriteFieldValues`) and assign a fetched or loaded history through `setHistory`: copying the history out and writing it back invalidates every reader of every org. Never swap in a new box for an org that has one, or views already reading it stop updating.
- `PullRequest.changedFiles` stays optional so old caches load (`lacksFileCounts`, `filledChangedFiles` backfill them).

## Images on issues
- GitHub has no attachment upload, so images are committed to `harness(covering:)` at `attachments/issues/<owner>/<name>/<date>-<id>/<file>` and linked `?raw=true`. Commit them before creating the issue, in one commit; the Create button naming them is the confirmation.
- Never recommit on a retry (`IssueImageSet`) unless the repo changed. With no harness, images can't be attached.
- Keep `skills/create-issue.md` in step with this flow.

## Project boards
- Never draw `BoardTableView`'s rows with `StatsTable`: it builds every row at once, which froze the app for seconds on a board of thousands of items. Rows stay in the one lazy stack, flattened by `BoardTableModel`. Its header, cell framing and row look are a copy of `StatsTable`'s, so change both when one changes.
- Keep `BoardTableView`'s rows and headers as their own `Equatable` views applied with `.equatable()`, with only plain values in `==` and the closures left out: a row drawn by a method in `body`, or compared through a closure, re-runs on every table change. Cells are concrete views, never `AnyView`.
- Read and write the board cache through `ProjectStore.loadCached` and `save` only: they decode and encode off the main actor, one write per board at a time. `clear` goes through `BoardCacheFiles.reset`, which stops a write started before it landing after it; a write still waiting is flushed at quit. The `BoardCache` types are `nonisolated` so they can encode there.

- Each board's `BoardCache` lives in its own `BoardCacheBox`, outside observation (`cachedBoards` is the only observed property), with the definition and the items as separate properties. The `record*` methods edit `itemsByID` in place; a fetch or load goes through `setCache`, never a new box for a key that has one. A view that shows only a board's fields or views reads `board(org:number:)`, not `cache(org:number:)`, which reads the items and redraws on every item edit.
- `save` hands a copy of the cache to the writer, and views can hold copies read earlier, so the first edit after either still copies the items once. Edits avoid the copy only where nothing else holds one.

## Markdown
- `MarkdownText` rewrites HTML tag names only, never inside code.

## Testing
- Covered: `BoardTableModelTests` (the table's flattening, grouping and sort), `BoardTableColumnTests` (the table's columns, their widths and sort keys), `IssueHistoryOutsideRepoTests`, `OutsideRepo*Tests`, `UnreadableReposTests`, `IssueImagesTests`, `PrioritySchemeTests`, `FieldViewFiltersTests` (how a view's filters combine), `IssueStoreObservationTests` and `ProjectStoreObservationTests` (what an edit invalidates).
- Not covered: the rest of FieldViews, board writes, `IssueWorkflow`; check by hand in the app.
