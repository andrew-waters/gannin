# andrew-waters/gannin#651: Workflow editor has no control for when a stage runs

https://github.com/andrew-waters/gannin/issues/651

- State: open
- Labels: enhancement
- Opened by: @dwrss, 7 Dec 2026

## Description

## Problem

A stage in an interactive workflow (Work on This, Quick Change and so on) has a `when` (`prepare`, `session`, `local`, `pr`) that says when it runs, but the workflow editor has no control to set it. `AgentStage.when` is only copied when a workflow is duplicated (`WorkflowEditing.swift`); nothing writes it.

So the editor can only produce two timings: a stage above the session stage runs before the session starts (`prepare`), and a stage below it runs once the session opens a PR (`pr`), per `AgentWorkflow.timing(ofStageAt:)`. `local`, which runs a stage as a review gate on `git push`, can only be set by editing `.gannin/agent-workflows.json` by hand.

This catches people out. In the ctrl-hub harness, a Work on This workflow with `duplication-reviewer` and a default step in the stage after the session does nothing when the session starts, because that stage defaults to `pr`. Nothing in the editor says so, and there is no way to choose another timing.

## Proposal

Add a "When" control to a stage in the workflow editor for stages other than the session stage, offering the timings that stage can have (before the session, on each push, after the PR opens), with a short description of each. Show the timing a stage has by default, so the effect of its position is visible without a control being touched.

## Acceptance criteria

- [ ] The editor shows and sets `when` on a stage that isn't the session stage, and saving writes it to `.gannin/agent-workflows.json`
- [ ] A stage with no `when` shows the timing `timing(ofStageAt:)` gives it
- [ ] The offered timings match what the activity supports (for example, none for reviews, which have no session)
- [ ] Changing a stage's timing round-trips through save, commit and a second harness copy
- [ ] Tests: setting and clearing `when` in the editor model
- [ ] Docs: `agents/workflows.md` (drop the note that the editor has no `when` control and describe the control); CHANGELOG `[Unreleased]`

## Context

- Timing logic: `AgentWorkflow.timing(ofStageAt:)` in `Gannin/Agents/AgentWorkflows.swift`; editor in `Gannin/Agents/WorkflowEditing.swift` and `WorkflowEditorViews.swift`.
- Original editor: #494.
- Found while working out why the "Default + Duplicates" Work on This workflow in ctrl-hub/harness `.gannin/agent-workflows.json` did nothing at session start.

## Working here

- You're in the team's harness, andrew-waters/gannin, checked out at `~/Projects/gannin`. Its CLAUDE.md lists the projects and how work goes here.
- The code repos are shared clones under `projects/<name>` (some a folder further down, as `projects/<group>/<name>`), kept on their default branch. Don't work in them. This issue's folder is `.worktrees/651-workflow-editor-has-no-control-for-when/`: give each repo it touches a worktree there, on the branch `651-workflow-editor-has-no-control-for-when`, from the harness root:

  ```bash
  git -C projects/<name> fetch origin
  git -C projects/<name> worktree add "$PWD/.worktrees/651-workflow-editor-has-no-control-for-when/<name>" -b 651-workflow-editor-has-no-control-for-when origin/HEAD
  ```

  If the branch already exists, leave out `-b` and `origin/HEAD`. If a repo isn't under `projects/` yet, clone it there first with `gh repo clone <owner>/<name> projects/<name>`.
- If the harness has no `projects/` folder, it's the code repo too: the code is andrew-waters/gannin itself. Don't work in its checkout; give it one worktree in the issue's folder the same way, with `git -C . fetch origin` and `git -C . worktree add "$PWD/.worktrees/651-workflow-editor-has-no-control-for-when/gannin" -b 651-workflow-editor-has-no-control-for-when origin/HEAD`, and do everything there, the plan included.
- Required for every change, however small: when the change is ready for review (committed, built and checked; before a pull request is opened as ready for review, though a draft is fine), run `.worktrees/651-workflow-editor-has-no-control-for-when/.gannin/ready-for-review "<what changed and where to look>"` and end your turn. It's a script in that folder, not a skill, and it only hands your note to Gannin: it doesn't touch GitHub or CI, trigger a review bot or post a comment, so do any such steps the work needs yourself. Run it before CI is run, not after: don't wait for CI to pass, or ask for it to be run, first. Don't open the pull request as ready for review, or report the work done, without having run it. Gannin may have a second agent review it; it can't edit, and its findings come back to you as a message. Fix those you agree with, say why not for the rest, commit, and run the script again. Gannin says when the review has settled, or to carry on without one.
- Commit in each worktree, and open a pull request per repo with `gh pr create`, putting "Closes andrew-waters/gannin#651" in its body so it links to the issue. Before opening it as ready for review, and before CI is run on it, run `.worktrees/651-workflow-editor-has-no-control-for-when/.gannin/ready-for-review "<what changed and where to look>"` and wait for its outcome (opening it as a draft first is fine).
- A plan for this issue goes in the harness as `plans/YYYY-MM-DD-<slug>.md` from `plans/_template.md` (older harnesses keep plans in `requirements/<module>/plans/`), with `issues: [andrew-waters/gannin#651]` and a summary in its front matter as `~/Projects/gannin/STANDARDS.md` sets out, if the harness has one (don't look for it anywhere else), so Gannin links it to the issue. Commit and push it in the harness, and tick its checkboxes off as tasks land. When the harness is the code repo, the plan goes in its worktree and ships in the same pull request, and only if the repo keeps a `plans/` folder.
- `.worktrees/651-workflow-editor-has-no-control-for-when/.gannin/` is Gannin's (this brief and the session's hooks). `.worktrees/` and `projects/` are kept out of the harness's git.
