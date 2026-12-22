---
type: plan
status: in-progress
summary: "MainView rebuilds OrgMetrics and Workload on every read, so Gannin holds many copies of the PR history and reaches about 1.4 GB. Build each once per set of inputs and make each build hold less, with metric values unchanged."
issues: [andrew-waters/gannin#629, andrew-waters/gannin#635, andrew-waters/gannin#636]
touches: [andrew-waters/gannin]
owner: dwrss
agreed_by: [dwrss]
agreed_at: 2026-12-05
requirement: requirements/mainview-rebuilds-orgmetrics-and.md
---

# Build OrgMetrics and Workload once per set of inputs

MainView rebuilds OrgMetrics and Workload on every read, so Gannin holds many copies of the PR history and reaches about 1.4 GB. Build each once per set of inputs and make each build hold less, with metric values unchanged.

## Requirement

In full in [requirements/mainview-rebuilds-orgmetrics-and.md](../requirements/mainview-rebuilds-orgmetrics-and.md).

**Problem:** Gannin feels slow and its footprint reached 1480 MB (peak 1799 MB) after about 26 hours. A heap census shows hundreds of live copies of the PR history ([MetricPullRequest] x350, [PullRequest] x747, [ReviewRequestOutcome] x22). The likely cause, from code reading and not yet confirmed by a profile, is that MainView.metrics and MainView.workload are computed properties that build a new OrgMetrics or Workload on every read.

**Goal:** OrgMetrics and Workload are built once per set of inputs (history, window, team, hidden items, config, open PRs) and each build holds less duplicated PR data, with metric values unchanged.

**Who it's for:** Anyone using the Dashboard or metrics pages with a sizeable org.

**Scope:**

1. Build OrgMetrics and Workload only when their inputs change, not when selection, drawers or hover change
2. Keep one OrgMetrics per window alive at a time
3. Reduce duplicate PR copies inside OrgMetrics (ReviewRequestOutcome embedding a whole MetricPullRequest, overlapping merged/coverage/byID/mergedWithoutReview lists)
4. Capture a time profile of the Dashboard alongside the fix, and record before and after footprint and heap -s on the same org

**Out of scope:**

- Avatar image loading (already done in PR #628)
- Changing any metric definition, the metrics glossary or what a page shows
- Changing how GitHub data is fetched, synced or stored
- A fixed memory target: numbers are recorded, not gated

**Acceptance criteria:**

- **R1** When selection changes, a drawer opens or the pointer hovers, the system shall not rebuild OrgMetrics or Workload.
- **R2** When the history, window, team, hidden items, config or open PRs change, the system shall rebuild OrgMetrics and Workload so no stale values show.
- **R3** While a window is open, the system shall keep one OrgMetrics per window alive, so a heap census after browsing several pages shows one set of [MetricPullRequest] arrays, not hundreds.
- **R4** The system shall not keep a full PR copy in each ReviewRequestOutcome or duplicate PR lists in OrgMetrics, or the plan shall show the duplicates don't matter.
- **R5** When run on the same data, the system shall give the same metric values as before, including excluded authors, teams and hidden PRs.
- **R6** The change shall record a time profile of the Dashboard and footprint and heap -s numbers before and after, on the same org.
- **R7** The change shall need no user docs changes; if a visible behaviour changes, the pull request shall update the matching docs-site page.

**Decisions:**

- How should the plan treat the unconfirmed cause (no sample or Instruments trace yet)? **Capture a time profile of the slow Dashboard alongside the fix, and compare before and after.**
- What is the smallest version worth shipping? **Both in one change: build OrgMetrics and Workload once per set of inputs, and slim each build (no full PR copies in ReviewRequestOutcome, no duplicate PR lists).**
- What is the pass bar for memory? **Record footprint and heap -s before and after on the same org, with no fixed target. A heap census after browsing several pages must show one set of [MetricPullRequest] arrays.**
- Which user docs pages change? **None.**

## Design

**Where the rebuild happens.** `MainView.workload` (`MainView.swift:604`) and `MainView.metrics` (`:627`) are computed properties, and `metrics` reads `workload` again inside itself. `body`, `titles`, `OrgSidebar`, `PageStack` and the page views all read them, so one state change can build each several times.

**Proposed approach (one repo, `andrew-waters/gannin`):**

1. **Hold the two values once per window.** Add a small `@Observable` class owned by `MainView` as `@State`, which returns `workload` and `metrics` from a memo. The memo is an `@ObservationIgnored` stored result keyed on an `Equatable` inputs value: org, team ID, `windowDays`, `showHidden`, `excludeDrafts`, `hidden.keys`, the merged `OrgConfig` (including the old per-person Hide logins), and a revision for the history and for the snapshot. A read with the same inputs returns the stored value; a read with different inputs rebuilds and replaces it, so only one `OrgMetrics` is alive per window (R1 to R3). `metrics` takes `openPullRequests` from the memoised `workload`, not a second build.
2. **Make staleness impossible by construction.** `MetricsHistory` and `OrgSnapshot` aren't `Equatable` and are large, so add a revision counter to `MetricsStore` and `OrgStore`, bumped in a `didSet` on `histories` and `snapshots`. That also catches in-place changes such as a PR edited after a write to GitHub (R2). Keying on inputs, not on `onChange` handlers, means a forgotten input can't leave stale numbers.
3. **Time.** `OrgMetrics` takes `now` from `.now`, so a memo would freeze the window's end. Include the current hour in the memo key, so the numbers move on by themselves at most an hour late. `Workload.isStale` is a static function the views call at read time and `Workload` doesn't store its result, so it isn't frozen by the memo.
4. **Slim the build (R4).** In `OrgMetrics.init`: (a) only copy a PR's `reviews` and `reviewRequests` when an excluded login is actually in them, because `removeAll` on a shared array forces a copy even when nothing is removed; (b) make `ReviewRequestOutcome` hold the PR's ID and the few fields it uses (`reviewableAt`, repo, number, title, URL), and resolve the rest through `OrgMetrics.pullRequest(id:)`; (c) keep `coverage` as the one PR list with `byID`, and make `merged` and `mergedWithoutReview` derive from it or hold IDs, where the views allow. Check each view that reads `reviewOutcomes`, `merged` or `mergedWithoutReview` (`OverviewView`, `MetricColumns`, `DeliveryInsights`, `AskOrg`).
5. **Prove it (R5, R6).** Capture a `sample` or Instruments time profile of the Dashboard, and `footprint` plus `heap -s`, on the same org before and after. Compare metric values before and after against `metrics-glossary.md` for an org with excluded authors, a team selected and hidden PRs. There are no tests on `OrgMetrics`, so add Swift Testing cases for `OrgMetrics` on a fixed history (excluded reviewers, team filter, hidden PRs) and for the memo (same inputs return the same value, each input change rebuilds).

**Pattern followed.** Stores here are `@Observable` classes with `@ObservationIgnored` internals (`MetricsStore`, `HiddenStore`, `OrgStore`), and `CommandPalette` builds its derived `byID` once on change, not per read. The rule in `.claude/rules/metrics.md` says never cache values derived from `MetricPullRequest.reviews`, so the memo is of the whole `OrgMetrics` keyed on config, which that rule allows.

**Out of this change.** `AskSession` and `DeliveryInsights` each build their own `OrgMetrics` once per action, not per read; they stay as they are.

**Docs.** None (R7): no setting, page or default changes.

**Areas it touches:**

- `andrew-waters/gannin` `Gannin/Views/MainView.swift#L604-L640`: `workload` and `metrics` are computed properties; `metrics` rebuilds `workload` for `openPullRequests`. Inputs: selectedOrg, teamID, windowDays (SceneStorage), showHidden and excludeDrafts (AppStorage), hidden.keys, merged config. `titles`, `OrgSidebar` and `PageStack` also read both.
- `andrew-waters/gannin` `Gannin/Metrics/OrgMetrics.swift#L345-L478`: `init` copies every PR in range, calls `removeAll` on each PR's `reviews` and `reviewRequests` (forces a copy even when nothing is removed), then keeps `merged`, `coverage`, `byID` and `mergedWithoutReview`; each `ReviewRequestOutcome` embeds a `MetricPullRequest`.
- `andrew-waters/gannin` `Gannin/Workload/Workload.swift#L66-L123`: `init` filters the snapshot's open, merged and issue lists into new arrays and builds two ID dictionaries; `isStale` reads `.now`.

**Patterns to follow:**

- `andrew-waters/gannin` `Gannin/Palette/CommandPalette.swift#L599-L606`: Derived lookup (`byID`) is built once when its sources change and held in `@State`, not recomputed per read.
- `andrew-waters/gannin` `Gannin/Workload/HiddenStore.swift`: Stores are `@Observable` with `@ObservationIgnored` internals and an `if loaded != keys` guard so equal data doesn't invalidate observers; a revision counter in `didSet` fits this style.

**Risks:**

- `andrew-waters/gannin` `.claude/rules/metrics.md`: Never cache values derived from `MetricPullRequest.reviews`; excluded authors lose their reviews, so first review and approval depend on the current `OrgConfig`. The memo must cover the whole `OrgMetrics` and be keyed on config.
- `andrew-waters/gannin` `Gannin/Metrics/OrgMetrics.swift#L355`: `now` defaults to `.now`, so rebuilding on every read currently keeps the window's end moving. A memo freezes it unless the current hour is in the key.
- `andrew-waters/gannin` `Gannin/Metrics/OrgMetrics.swift`: No tests cover `OrgMetrics` (rules file), so unchanged values (R5) need new tests plus a by-hand check against the glossary.
- `andrew-waters/gannin` `Gannin/Sessions/AskSession.swift#L36`: `AskSession` and `DeliveryInsights` (line 558) construct their own `OrgMetrics`; they run once per action, so they are left alone.

**Decisions:**

- How should the built OrgMetrics and Workload be refreshed when an input changes? **A memo keyed on inputs, including a revision counter on MetricsStore and OrgStore, so a forgotten input can't leave stale numbers.**
- How often should OrgMetrics move on by itself, since it reads the current time? **Hourly: the current hour is part of the memo key.**
- Is the design right? **Yes: per-window memo keyed on inputs and revision counters, a slimmer OrgMetrics, new tests, before/after measurements, AskSession and DeliveryInsights unchanged, no docs.**

## Tasks

1. [andrew-waters/gannin#635](https://github.com/andrew-waters/gannin/issues/635) Hold one Workload and OrgMetrics per window, rebuilt only when their inputs change (satisfies R1, R2, R3, R6, R7)
2. [andrew-waters/gannin#636](https://github.com/andrew-waters/gannin/issues/636) Make OrgMetrics hold less: no per-outcome PR copies and fewer duplicate lists (satisfies R4, R5, R6, R7)

**Decisions:**

- Are the tasks right? **Yes: two tasks in andrew-waters/gannin, the memo first and the OrgMetrics slimming second, so each can ship and be reviewed on its own.**
