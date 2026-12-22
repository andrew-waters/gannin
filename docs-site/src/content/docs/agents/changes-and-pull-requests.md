---
title: Changes and pull requests
description: Review a session's edits, comment on lines, and handle its PRs' checks and feedback.
sidebar:
  order: 3
---

A session's side panel has Changes and PRs next to Issue and Activity. (An Ask session has no Changes, and PRs appears once it has one.)

## Changes

Changes diffs every worktree in the issue's folder, new files included. A switch at the top picks the mode:

- **Branch**: everything since the branch left the default branch, committed or not.
- **Uncommitted**: what isn't committed yet. Here you can Stage and Unstage files, Discard a file or a single hunk, Commit, and Push. Each worktree says what isn't pushed.

A file's diff colours its code by language, as a review's does (see [Reviews](/docs/agents/reviews/)). Other files, and files too large to colour without slowing the pane, show as a plain diff.

Commit opens a sheet with a message, or Ask Claude to Commit. Files and lines open in your chosen editor (Open in …, and Copy Path).

The pane updates when Claude edits files or runs commands, and otherwise every 10 seconds (30 over ssh).

### Comments on lines

Click a line's number, or use Comment on This Line, to write a comment. Comments collect in a bar under the list showing their count. Send to Claude pastes them together into Claude's prompt (if it's working, it reads them when done); Discard drops them. Nothing is posted to GitHub.

## PRs

The PRs pane lists the session's pull requests: those Claude opened from the session's branch, or any you open from it. It also lists the PRs of any other branch Claude made (the newest four, never `main` or `master`), once a push of that branch has reached a workflow's [local review](/docs/agents/workflows/) (a session with no local review finds such a branch's PR only when Claude opened it with `gh pr create`). A session with four or more PRs searches GitHub for more of them at a time, so none drops out of a long list. Each shows its state, review, conflicts and checks. Gannin looks every two minutes (every minute while checks run), set in Settings › Sync.

- PRs are listed in merge order, and an open PR that has to wait shows **Merge after** with what it needs merged first. Gannin reads that from two things only: an open PR in the same repo that this PR's base branch is the branch of (a fork's PR doesn't count), and a line in the PR's description that starts "Depends on", "Blocked by" or "Needs" followed straight away by `#12`, `repo#12`, `owner/repo#12` or a PR's URL, several joined by commas, `&` or "and" (or a list under a "Dependencies" heading). Text in an HTML comment or a code block is ignored. A description that only mentions a PR number, such as "Needs more tests, follow-up to #12", depends on nothing. A merged PR is no longer waited for, and one named but not in this session is listed by its number. PRs that wait for each other are kept in the list, with a note that there's no order to merge them in. Sessions are told to write the "Depends on" line when one PR needs another.
- **Send Failures to Claude** pastes the failed checks, with how to read their logs, into Claude's prompt. **Re-run Failed Checks** asks GitHub to run them again.
- Open review threads and reviews with words in them are listed with ticks. **Send N to Claude** pastes the ticked ones as one prompt.

### New feedback

Gannin notifies you of new failing checks, new review comments from other people, and a PR that starts to conflict with its base branch. It doesn't flag conversation comments or approvals. A conflict is flagged once each time it starts, and again if it comes back after being resolved; GitHub can take a few minutes to report one on a PR just opened.

Turn on **Send new feedback to Claude** on the pane to paste new failures, feedback and conflicts into the session automatically: straight away if Claude is waiting for you, otherwise when its turn ends. If Claude exits first, it's dropped. The prompt also asks Claude to post a short reply on each review thread it fixed, saying what it changed; threads it disagrees with are left for you. Settings › General › Agent › Ask Claude to reply to review threads turns that off. The default for new sessions is Settings › General › Agent › Send new PR feedback to Claude (off).
