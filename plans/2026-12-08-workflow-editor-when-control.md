---
type: plan
status: In progress
summary: The workflow editor gets a When control for a stage, so a stage can run before the session, on each push or after the PR opens, and shows the timing a stage has by default.
issues: [andrew-waters/gannin#651]
domains: [sessions]
touches: [andrew-waters/gannin]
owner: andrew-waters
---

# Workflow editor: when a stage runs

## Context

`AgentStage.when` (`prepare`, `session`, `local`, `pr`) says when a stage runs, but the editor
never wrote it. A stage below the session always ran after the PR opened, and `local` could only
be set by hand in `.gannin/agent-workflows.json`.

## Decisions

- **The control is in the step inspector**, labelled as applying to the whole stage, since stages
  have no card of their own.
- **Offered timings** (`AgentWorkflow.timingChoices`): none for the session's stage or for
  reviews; before the session and after the PR opens for the other interactive activities; on
  each push too for Work on This, the only activity whose session is gated.
- **The first option is the default** (`defaultTiming(ofStageAt:)`, from where the stage sits)
  and clears `when`.

## Tasks

- [x] `timingChoices`, `setTiming`, `defaultTiming` and the timing titles
- [x] "When" section in `AgentStepInspector`
- [x] Tests in `WorkflowEditingTests`
- [x] `agents/workflows.md` and CHANGELOG
