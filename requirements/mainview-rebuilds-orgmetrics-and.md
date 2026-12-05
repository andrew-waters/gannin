---
type: requirement
status: in-progress
summary: "OrgMetrics and Workload are built once per set of inputs (history, window, team, hidden items, config, open PRs) and each build holds less duplicated PR data, with metric values unchanged."
issues: [andrew-waters/gannin#629]
plans: [plans/2026-12-05-mainview-rebuilds-orgmetrics-and.md]
---

# Build OrgMetrics and Workload once per set of inputs

## Problem

Gannin feels slow and its footprint reached 1480 MB (peak 1799 MB) after about 26 hours. A heap census shows hundreds of live copies of the PR history ([MetricPullRequest] x350, [PullRequest] x747, [ReviewRequestOutcome] x22). The likely cause, from code reading and not yet confirmed by a profile, is that MainView.metrics and MainView.workload are computed properties that build a new OrgMetrics or Workload on every read.

## Goal

OrgMetrics and Workload are built once per set of inputs (history, window, team, hidden items, config, open PRs) and each build holds less duplicated PR data, with metric values unchanged.

## Who it's for

Anyone using the Dashboard or metrics pages with a sizeable org.

## Requirements

1. Build OrgMetrics and Workload only when their inputs change, not when selection, drawers or hover change
2. Keep one OrgMetrics per window alive at a time
3. Reduce duplicate PR copies inside OrgMetrics (ReviewRequestOutcome embedding a whole MetricPullRequest, overlapping merged/coverage/byID/mergedWithoutReview lists)
4. Capture a time profile of the Dashboard alongside the fix, and record before and after footprint and heap -s on the same org

## Out of scope

- Avatar image loading (already done in PR #628)
- Changing any metric definition, the metrics glossary or what a page shows
- Changing how GitHub data is fetched, synced or stored
- A fixed memory target: numbers are recorded, not gated

## Acceptance criteria

- **R1** When selection changes, a drawer opens or the pointer hovers, the system shall not rebuild OrgMetrics or Workload.
- **R2** When the history, window, team, hidden items, config or open PRs change, the system shall rebuild OrgMetrics and Workload so no stale values show.
- **R3** While a window is open, the system shall keep one OrgMetrics per window alive, so a heap census after browsing several pages shows one set of [MetricPullRequest] arrays, not hundreds.
- **R4** The system shall not keep a full PR copy in each ReviewRequestOutcome or duplicate PR lists in OrgMetrics, or the plan shall show the duplicates don't matter.
- **R5** When run on the same data, the system shall give the same metric values as before, including excluded authors, teams and hidden PRs.
- **R6** The change shall record a time profile of the Dashboard and footprint and heap -s numbers before and after, on the same org.
- **R7** The change shall need no user docs changes; if a visible behaviour changes, the pull request shall update the matching docs-site page.

Planned in [plans/2026-12-05-mainview-rebuilds-orgmetrics-and.md](../plans/2026-12-05-mainview-rebuilds-orgmetrics-and.md).
