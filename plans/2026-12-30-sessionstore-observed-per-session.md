---
type: plan
status: in-progress
summary: "A change to any session's record re-ran every view that read SessionStore.sessions. Observe each record on its own, and have the sessions window read only the records it shows."
issues: [andrew-waters/gannin#691]
touches: [andrew-waters/gannin]
owner: dwrss
agreed_by: [dwrss]
agreed_at: 2026-12-30
---

# Observe each session's record on its own

`SessionStore.sessions` was one observed dictionary, so a rename, a new PR or a `lastActiveAt` stamp in one session re-ran the window, the tab bar and the Overview.

No body runs are counted, before or after, so the issue's counting criterion stays unmet.

## Storage

- [x] `SessionRecords`: by ID watches one record, `keys` watches add and remove, `values` watches everything
- [x] Every write goes through `put`, including the five that changed a record in place
- [x] Indexes of helpers and reviews beside `activeIDs`, so tabs and grouping don't read every record
- [x] Indexes by issue ID and PR ID, so finding one session by either reads only that record

## Views

- [x] The window reads one record by ID, never `values.first`
- [x] Each tab does its own store reads, so the tab bar reads no record
- [x] The Overview and the + popover start from the active, non-helper IDs

The Overview shows every active session, so any of their changes still re-runs it. Org-wide lists (Inbox, Agents, metrics, palette) still read every record they list.

## Checks

- [x] Tests for what re-runs, and for the indexes
- [x] `.claude/rules/sessions-store.md`
