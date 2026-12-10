---
type: plan
status: In progress
summary: Read which of a session's PRs need others merged first (stacked branches and written "Depends on" lines), list them in merge order, then review a stack of PRs in order from a confirmed tree.
issues: [andrew-waters/gannin#659]
domains: [sessions]
touches: [andrew-waters/gannin]
owner: andrew-waters
---

# PR dependencies and Review Stack

## Context

A piece of work often becomes several PRs that must merge in a set order. Gannin read only
`baseRef`, so the PRs pane showed no order and a stacked PR was reviewed alone.

## Decisions

- **Two signs only, nothing guessed:** a PR whose base branch is another PR's head branch in the
  same repo, and a "Depends on", "Blocked by" or "Needs" line (or a list under a "Dependencies"
  heading) in its description. A bare mention of a number is not a dependency.
- **A pure function** (`PullRequestDependencies`) reads and orders, with tests. A cycle is kept,
  ordered last in the order given and marked, never dropped or looped on.
- **Shipped as two PRs:** the first reads and shows dependencies; the second adds Review Stack.
- **Work sessions are briefed** to write the "Depends on" line (`SessionBrief.dependsOnNote`).

## Tasks

- [x] `PullRequestDependencies` with tests: stacked branches, each written form, cross-repo, a cycle, an unknown PR
- [x] `headRef` and `body` on `SessionPullRequest`, read by the session PR query
- [x] PRs pane in merge order with **Merge after**
- [x] Work-session brief line, docs and changelog
- [ ] Review Stack: walk up and down (merged and closed shown, not walked past; siblings left out)
- [ ] Confirmation sheet with untickable PRs, then each review briefed with the stack and findings above it
- [ ] Docs for Review Stack in `agents/reviews.md`
