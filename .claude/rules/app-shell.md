---
paths:
  - "Gannin/App/**"
  - "Gannin/Views/**"
  - "Gannin/Workload/**"
---

# App shell and workload

## Windows and navigation
- Keep per-window state (org, project `workspace`, section, metrics window) in `@SceneStorage`; only shared preferences use `@AppStorage`. Each window is independent.
- Never rename a `WorkloadTab` raw value; windows saved with the old one must still decode. Change `title` instead.
- Push pages through the `selection` binding or the `navigate` action, not by mutating the path directly. Issues, PRs and harness documents go to drawers, not the path.
- Open in New Window hands state over via `WindowRequest.pending`; anything a new window must restore has to be carried there.
- New Window and New Tab go through `WindowRequest.openBlank`, never a bare `openWindow(id: "main")`: that skips asking which org and project to open on, and the window falls back to the last org picked anywhere.
- Use `Platform.swift` styles; AppKit directly, no `#if os`.

## Personal accounts
- Personal logins differ from orgs in GitHub queries: use `GitHubAccounts` (`scope`, `ownerField`) rather than hard-coding `org:` or `organization(login:)`.

## Workload
- GitHub search is capped at 1000 results, so refreshes are incremental (`GitHubAPI.SnapshotPlan`); a full search is the fallback. Never assume a snapshot is complete.
- Hidden items and, with Exclude drafts, drafts are dropped in `Workload` before anything is derived, so every count follows. Do the same in new derivations.
- An assigned issue nobody has started is backlog, not load; an issue closed by the person's own PR counts once.
- Put every input to `Workload` or `OrgMetrics` in `WindowModel.Inputs`, and bump a store's `revision` on every change to what it holds (a `didSet` on the property, not on each writer): `MainView` rebuilds both only when the key changes, so an input left out serves stale numbers and no test fails. `OrgStore`'s revision is per org (`revision(for:)`, bumped by `OrgBox` and each `PRCell`'s `didSet`) and the key holds the selected org's.
- Read an org's snapshot through the narrowest `OrgStore` read that has what the view shows (`members(for:)`, `teams(for:)`, `pullRequest(id:org:)`). `snapshot(for:)` and `openPullRequests(for:)` read every open PR, so a view that only needs people would redraw on each review.
- Hidden keys are PR/issue node IDs; old `person:<login>` keys must keep working as org exclusions.

## Stats tables
- Give a `StatsTable` column `content:` (`StatsCellContent` values) rather than `cell:` (an `AnyView`) where you can: when every column does, rows are `StatsCellRow`s marked `.equatable()` and skip redrawing unless their values change. One `cell:` column puts the whole table back on the uncompared path.
- Never read state in a row's `onSelect`, context menu or a cell's values that isn't in the row's `StatsCellContent`, `striped` or `isSelected`: `StatsCellRow`'s `==` leaves the closures out, so a change to that state wouldn't redraw it.

## Drawers
- Drawers beneath the top one must stay disabled so their shortcuts don't fire.

## Testing
- No tests cover navigation or the workload; check by hand with `scripts/relaunch.sh`, then open items in a drawer, a new tab and a new window.
