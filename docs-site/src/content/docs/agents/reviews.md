---
title: Review with Claude
description: Have Claude review a pull request, go through its findings, and post one review to GitHub yourself.
sidebar:
  order: 10
---

Review with Claude starts a review session for a pull request. It's on a PR's drawer and window. The reviewer runs in your project's [harness](/docs/concepts/projects-and-harnesses/), can't edit anything, and reads the PR with `gh`. Its tab is a review page, not a terminal.

If you have team prompts or skills for reviews, a sheet first lets you tick which to add, and a note. Starts with no sheet (notifications, the menu bar) use the defaults.

## Review Stack

**Review Stack** (next to Review with Claude on a PR's drawer, window and right-click menu, and beside Explain in an open review's buttons) reviews a PR together with the PRs it's stacked with, in the order they merge. It looks both ways from the PR: up through what it needs merged first (the PR its base branch belongs to, and PRs its description names with "Depends on", "Blocked by" or "Needs"), and down through what needs it (PRs whose base branch is its branch, and PRs whose description names it). See [Changes and pull requests](/docs/agents/changes-and-pull-requests/#prs) for what counts as a dependency. A sibling that only branches off an ancestor isn't included, a merged or closed PR is shown but not followed further, and a stack stops at 25 PRs. Finding the PRs that name this one uses GitHub's search, which can lag for a PR opened or edited a moment ago and only reads the newest 150 results of each search; when it had more, the sheet says the results may be incomplete.

A sheet lists the stack in merge order. Untick any PR to leave it out; merged and closed ones can't be reviewed, and neither can one in a repo no harness of your project covers (each PR is reviewed in the harness covering its own repo). **Review N PRs** starts a review for each ticked PR, in that order, and opens the first. Each review starts once the one before it has a result (waiting up to 30 minutes), and its prompt names the stack and lists the findings the earlier reviews gave, so it reviews the PR as the next step on them and doesn't repeat what they raised. A PR that already has a review open keeps it as it is. Nothing is posted to GitHub: each review is posted from its own tab, as usual.

## Review workflows

A review runs through the project's review [workflow](/docs/agents/workflows/). With none set up, it's Gannin's own single reviewer, as described on this page. A workflow can instead run several [specialists](/docs/concepts/specialists-and-workflows/), one after another or side by side, each for one or more rounds:

- The review's tab is the first specialist's. The others open as tabs beside it while they work. Each is a reviewer that can't edit anything.
- A specialist in a later stage is told what earlier stages found, so it doesn't raise the same points. Specialists side by side don't see each other's findings.
- A step with more than one round looks again after each round for what it missed, and stops early when a round finds nothing new.
- A step on a one-shot CLI, such as Junie, runs on this Mac in a throwaway copy of the PR. Where it isn't installed or signed in, or the review runs on a server, it's skipped and the review's summary says so. The other steps still run.
- When every step has finished, their findings become one review: findings on the same line are joined, each says which specialist raised it (one of your own [Just me](/docs/agents/workflows/#specialists) specialists is called "Reviewer", so its name isn't posted), the summary has a paragraph from each, and the verdict is the strictest any step gave. Post Review, approvals and automatic posting work on that one review as usual.

Which workflow a PR gets is set by routing rules (by repo, author, labels or changed paths), your own first, then the project's, else your default. Review with Claude shows the workflow it will use and lets you pick another for this review, with the most passes it can make. Review Again and Look Again ask the review's first specialist only.

## Overview

The review opens on its Overview:

- **The headline**, and whether the PR can merge, in one sentence (also in the tab's header). It weighs conflicts, draft state, the review decision, checks, open threads and findings you haven't dismissed.
- **Effort and Risk**, beside the headline sentence. Effort is how much work reading the PR by hand is, 1 to 5. Risk is Low, Medium or High: what the change could break if it's wrong, not how big it is. A review with more than one step shows the highest either gave.
- **Needs attention**, in tiers: Blocking the merge, Fix before merging, Waiting on and Not blocking. Empty tiers are hidden. Each item opens its file, its checks or its thread.
- The walkthrough, the description, and a rail of the PR's own comments and reviews. Ask the reviewer there pastes your question to it and opens the conversation.

When the PR has new commits the review hasn't seen, the Overview says "New commits since this review". Review Again looks at them now. It's available while Claude is waiting for you, and when Claude isn't running in the review (it's resumed to look again); not while Claude is working or waiting on a prompt. To see whether anything changed first, without asking Claude to review again, choose Check for Changes: it fetches the PR again and, if Watch for changes is on, notes any new commits and comments straight away instead of waiting for the next check, and says what it found next to the button, such as "New commits, checked 3 minutes ago". The same line shows the result of Gannin's own background checks of a watched review, so it tells you when the PR was last looked at however that happened, and Review Again clears it until the next check. It also refreshes the PR's checks on the review's card in the sessions grid. It also looks on GitHub for a review of yours that says what this one does (whether or not Watch for changes is on), so one you posted from another Mac or on GitHub shows as posted here; the result then ends "review found on GitHub". It never starts a review itself, and without Watch for changes it otherwise only refreshes the diff.

The header shows what was posted (Approved, Commented or Changes requested, with when), or "Not posted" while nothing has been.

In the sidebar, a review that's still open sits under Reviews until it's posted. Once you've posted its latest result, as comments, requested changes or an approval, it moves to Awaiting author, where it waits for the PR's author. A new round's result that isn't posted yet puts it back in Reviews. Finished reviews stay in Reviews as the history.

To look through the history and clear out old reviews, right-click the Reviews heading, or a finished review, and choose Review History…. It covers PR reviews only: a finished issue session is forgotten when you finish it, and Ask and planning sessions are removed from their own lists. The sheet lists finished reviews, newest first, and its search box narrows them by title, repo or PR. Drag the sheet's edges to resize it. Double-click a review, or right-click it and choose Open Pull Request, to open its pull request in a window of its own. Select one or more (Select All picks everything shown) and choose Remove Selected…. Gannin forgets those reviews. Their findings already committed to a harness stay there for Agents › Metrics, and the pull requests aren't touched. Right-clicking one finished review and choosing Remove from History does the same for just that review.

## Files and findings

The file list has Comments on this PR and the files grouped by the walkthrough's areas. A filter narrows findings by severity or category. Files with learnings are marked (see [Learnings](/docs/agents/learnings/)).

Code in a file's diff is coloured by its language, chosen from the file name: Swift, TypeScript and JavaScript, Go, PHP, Python, JSON, YAML, Markdown, shell (including Dockerfiles) and Vue single-file components, each section in its own language: the template as HTML, `<script>` as JavaScript or TypeScript (`lang="ts"`) and `<style>` as CSS, SCSS or Less (`lang`). A hunk that starts inside a script or style block, without its opening tag, is coloured as JavaScript or CSS when it ends with the closing tag. A hunk with no `<script>` or `<style>` tag at all is coloured as HTML, JavaScript or CSS by a guess from its lines, so a short edit in the middle of a block can be coloured as the wrong one. Added and removed lines are marked by the `+` or `-` in a tinted gutter and a lighter tint across the row, so they stay clear in light and dark appearance. Other files, and files too large to colour without slowing the page, show as a plain diff with the whole row tinted.

On each file's diff, findings sit on their lines. For each you can Keep, Edit or Dismiss it. You can also leave comments of your own on any line (click its number), and write the summary and verdict. The comment box has Add, which drafts a comment for the review, and Ask Claude (⌥⌘↩), which sends what you typed to the reviewer instead, with the file, the line and the five lines of diff either side of it, and opens the conversation for the answer. Ask Claude is available while the review's Claude is running. The conversation with the reviewer is beneath. The reviewer runs Claude Code's Concise output style, so its replies state the result first and skip preamble and recap. That style needs Claude Code 2.1.237 or later; with an older version the reviewer stays verbose. The reviewer doesn't connect to Claude Code's Remote Control, even if you've turned on Enable Remote Control for all sessions in Claude Code.

## Post Review

Post Review sends one review to GitHub as you:

- **Approve**, **Comment** or **Request Changes**. On your own PR only Comment is offered, as GitHub allows nothing else.
- Kept findings and your comments go inline on lines the diff shows. A suggestion becomes a GitHub suggestion block. Anything else goes in the body.
- If the reviewer says threads of yours are now dealt with, Post Review offers them ticked and resolves them after posting. Only unresolved threads you started are resolved.
- If Watch for changes has seen new commits or comments on the PR since the review ran, or Claude is still working in the review's session (as it is during Review Again), the Post Review sheet says so in orange, and the first press of Post to GitHub sends nothing: press it again to post the review anyway. If something else changes after that warning, the next press stops again.
- When you press Post to GitHub, Gannin first checks the PR for comments and reviews added since the review was drafted. A finding is left out, and listed under "left out", when the PR already says much the same about its file (case, punctuation and suggestion blocks are ignored; the wording has to be nearly the same): a comment on the new side of the diff within three lines of it (anywhere in the file for a finding with no line), or an earlier review, anyone's, that has it in its body for the same file. So a follow-up review doesn't repeat what an earlier one posted. Someone else's comment that a later push has made outdated doesn't count, so a point raised again after the code changed is posted; an outdated comment of your own does, wherever it was, since you've already said it. A comment in a resolved thread still counts. Each left-out finding is shown with its own text above the comment that covers it. If the findings left out change at that point, nothing is posted yet, and the review's text is updated to match unless you've edited it (then the sheet says so): look over the list and post again. A finding wrongly left out can't be put back from the sheet, so add it as a comment of your own, which is never left out. If the check fails, the error is shown and pressing Post again sends the review without it. A finding the PR already says is also left out of the review tab (its file list, counts and diff) as soon as the PR is fetched, and the PR is fetched again when the Post sheet closes, so what you just posted shows as a comment on its line without Check for Changes.
- Gannin also checks GitHub for a review of yours with the same kind (Approve, Comment or Request Changes), body and latest commit. If there is one, nothing is sent: the sheet says you've already posted it, and the header shows it as posted. If that check fails, the review is posted anyway.
- Record it in the harness saves a record of the review (see [Automatic reviews](/docs/agents/auto-review/)).

Nothing is posted until you press it, unless you've turned on Post automatic reviews. Gannin never approves a PR by itself.

## Finish and Resume

Finish (or ⇧⌘F) asks first, then ends the reviewer and any specialists of its workflow still running, and removes its checkout, but keeps the review. A workflow finished before every step is done stops there: the steps left aren't started. It then shows under Agents › Reviews after the active ones, opens read-only, and Resume brings it back. PRs that have a review show a badge in the Pull Requests table and the Inbox, which opens its tab.

## Metrics

Agents › Metrics reads the reviews recorded in your project's harnesses, plus any on this Mac not recorded yet. It shows tiles (reviews, Reviewers, findings posted, Acted on, dismissed before posting, effort and Posted to merge), findings by severity and category, reviews a week by reviewer, and Reviewers and Reviews tables, over a range and a reviewer.
