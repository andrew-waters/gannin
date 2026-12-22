import Foundation
import Testing
@testable import Gannin

/// The workflow editor's operations (andrew-waters/gannin#494): stages and
/// steps added, moved and removed, and an interactive activity's one
/// session step kept.
struct WorkflowEditingTests {
    private func ids(_ workflow: AgentWorkflow) -> [[String]] {
        workflow.stages.map { $0.steps.map(\.id) }
    }

    @Test func stagesAndParallelStepsAreAddedMovedAndRemoved() throws {
        var workflow = AgentWorkflow.new(.review, name: "Review")
        let first = try #require(workflow.steps.first?.id)
        let second = workflow.addStage(at: 1)
        let added = workflow.addStep(toStage: 1, activity: .review)
        let beside = try #require(added)
        #expect(ids(workflow) == [[first], [second, beside]])
        #expect(workflow.interactiveStep == nil)

        workflow.moveStage(1, by: -1)
        #expect(ids(workflow) == [[second, beside], [first]])
        // One of two moves into the next stage, beside what's there.
        workflow.moveStep(beside, by: 1, activity: .review)
        #expect(ids(workflow) == [[second], [first, beside]])
        // Alone in its stage, a step takes the stage with it.
        workflow.moveStep(second, by: 1, activity: .review)
        #expect(ids(workflow) == [[first, beside], [second]])

        workflow.removeStep(second, activity: .review)
        #expect(ids(workflow) == [[first, beside]])
        workflow.removeStep(beside, activity: .review)
        workflow.removeStep(first, activity: .review)
        #expect(workflow.stages.isEmpty)
    }

    @Test func anInteractiveWorkflowKeepsOneSessionAloneInItsStage() throws {
        var workflow = AgentWorkflow.new(.work, name: "Work")
        let session = try #require(workflow.interactiveStep?.id)
        // Nothing goes beside the session: a step "beside" it gets a stage after.
        let added = workflow.addStep(toStage: 0, activity: .work)
        let after = try #require(added)
        #expect(ids(workflow) == [[session], [after]])
        let before = workflow.addStage(at: 0)
        #expect(workflow.stepsBefore.map(\.id) == [before])
        #expect(workflow.stepsAfter.map(\.id) == [after])

        // The session can't be removed; another step can be made it.
        workflow.removeStep(session, activity: .work)
        #expect(workflow.interactiveStep?.id == session)
        workflow.makeInteractive(after)
        #expect(workflow.steps.filter(\.isInteractive).map(\.id) == [after])

        // A step moved into the session's stage gets one of its own.
        workflow.moveStep(before, by: 1, activity: .work)
        #expect(workflow.stages.allSatisfy { stage in !stage.steps.contains(where: \.isInteractive) || stage.steps.count == 1 })
        #expect(workflow.steps.filter(\.isInteractive).count == 1)
    }

    @Test func normalisingMendsAHandWrittenWorkflow() {
        var workflow = AgentWorkflow(name: "Hand made", stages: [
            AgentStage(steps: []),
            AgentStage(steps: [AgentStep(id: "a", interactive: true), AgentStep(id: "b", interactive: true)]),
        ])
        workflow.normalise(for: .ask)
        #expect(ids(workflow) == [["a"], ["b"]])
        #expect(workflow.interactiveStep?.id == "a")
        #expect(workflow.steps.filter(\.isInteractive).count == 1)
        workflow.normalise(for: .review)
        #expect(workflow.interactiveStep == nil)
    }

    @Test func savingRemovingAndDefaults() {
        var file = AgentWorkflows()
        #expect(file.fileText == nil)
        let made = AgentWorkflow.new(.review, name: "Security first")
        file.save(made, for: .review)
        file.setDefault(made.id, for: .review)
        file[.review].rules = [RoutingRule(workflow: made.id, paths: ["auth/"])]
        #expect(file.defaultWorkflow(for: .review).id == made.id)
        #expect(file.fileText != nil)
        // The built-in one is never written, and making it the default is no default.
        file.save(.builtIn(.review), for: .review)
        #expect(file[.review].workflows.map(\.id) == [made.id])
        file.setDefault(AgentWorkflow.builtInID, for: .review)
        #expect(file[.review].defaultWorkflow == nil)
        file.setDefault(made.id, for: .review)
        file.remove(made.id, for: .review)
        #expect(file[.review].workflows.isEmpty && file[.review].defaultWorkflow == nil && (file[.review].rules ?? []).isEmpty)
        #expect(file.fileText == nil)
    }

    /// A coding workflow: a prepare stage, the session (whose stage claims
    /// `local`, which the session's stage never is), a local stage of a
    /// reviewer and a command, a `pr` stage, and an unnamed stage after the
    /// session, which is placed on the PR.
    private func codingWorkflow() -> AgentWorkflow {
        AgentWorkflow(name: "Coding", stages: [
            AgentStage(when: "prepare", steps: [AgentStep(id: "prepare")]),
            AgentStage(when: "local", steps: [AgentStep(id: "session", interactive: true)]),
            AgentStage(when: "local", steps: [AgentStep(id: "reviewer"), AgentStep(id: "command", command: "make test")]),
            AgentStage(when: "pr", steps: [AgentStep(id: "pr")]),
            AgentStage(steps: [AgentStep(id: "unnamed")]),
        ])
    }

    @Test func onlyALocalReviewerIsOfferedLocalRounds() {
        let workflow = codingWorkflow()
        #expect(workflow.isInLocalStage("reviewer"))
        #expect(workflow.roundsSetting(ofStep: "reviewer", activity: .work) == .local)
        // A command runs every round, and the session's stage is the session.
        #expect(workflow.roundsSetting(ofStep: "command", activity: .work) == nil)
        #expect(!workflow.isInLocalStage("session"))
        #expect(workflow.roundsSetting(ofStep: "session", activity: .work) == nil)
        for id in ["prepare", "pr", "unnamed", "missing"] {
            #expect(!workflow.isInLocalStage(id), "\(id)")
            #expect(workflow.roundsSetting(ofStep: id, activity: .work) == nil, "\(id)")
        }
        // A review workflow offers every step its review rounds.
        let review = AgentWorkflow(name: "Review", stages: [AgentStage(when: "local", steps: [AgentStep(id: "a")])])
        #expect(review.roundsSetting(ofStep: "a", activity: .review) == .review)
    }

    @Test func aLocalStepSavesEveryCountAndAReviewStepLeavesOneUnset() {
        // Unset is three for a local reviewer, so one is saved as one.
        #expect(StepRoundsSetting.local.saved(1) == 1)
        #expect(StepRoundsSetting.local.saved(3) == 3)
        #expect(StepRoundsSetting.local.count(of: AgentStep()) == 3)
        #expect(StepRoundsSetting.local.count(of: AgentStep(rounds: 1)) == 1)
        #expect(StepRoundsSetting.review.saved(1) == nil)
        #expect(StepRoundsSetting.review.saved(3) == 3)
        #expect(StepRoundsSetting.review.count(of: AgentStep()) == 1)

        // Saved through the workflow, one stays one rather than becoming three.
        var workflow = codingWorkflow()
        workflow.update("reviewer") { $0.rounds = StepRoundsSetting.local.saved(1) }
        #expect(workflow.step("reviewer").map(LocalReview.rounds(of:)) == 1)
    }

    @Test func theRoundsPillShowsALocalReviewersRoundsAlways() {
        #expect(StepRoundsSetting.local.pill(for: AgentStep()) == "3 rounds")
        #expect(StepRoundsSetting.local.pill(for: AgentStep(rounds: 1)) == "1 round")
        #expect(StepRoundsSetting.review.pill(for: AgentStep()) == nil)
        #expect(StepRoundsSetting.review.pill(for: AgentStep(rounds: 3)) == "3 rounds")
    }

    @Test func aStageIsOfferedTheTimingsItsActivitySupports() {
        let workflow = codingWorkflow()
        // The session's stage (index 1) is always the session.
        #expect(workflow.timingChoices(forStageAt: 1, activity: .work).isEmpty)
        #expect(workflow.timingChoices(forStageAt: 0, activity: .work) == [.prepare, .local, .pr])
        // Only Work on This is gated on push.
        #expect(workflow.timingChoices(forStageAt: 0, activity: .quickChange) == [.prepare, .pr])
        // A review has no session, so nothing is offered.
        #expect(workflow.timingChoices(forStageAt: 0, activity: .review).isEmpty)
        #expect(workflow.timingChoices(forStageAt: 99, activity: .work).isEmpty)
    }

    @Test func settingAndClearingWhenMovesAStageBetweenTimings() {
        var workflow = AgentWorkflow(name: "W", stages: [
            AgentStage(id: "a", steps: [AgentStep(id: "before")]),
            AgentStage(id: "b", steps: [AgentStep(id: "session", interactive: true)]),
            AgentStage(id: "c", steps: [AgentStep(id: "after")]),
        ])
        #expect(workflow.defaultTiming(ofStageAt: 0) == .prepare)
        #expect(workflow.defaultTiming(ofStageAt: 2) == .pr)
        #expect(workflow.defaultTiming(ofStageAt: 1) == nil)
        #expect(workflow.timing(ofStageAt: 2) == .pr)

        workflow.setTiming(.local, ofStageAt: 2, activity: .work)
        #expect(workflow.stages[2].when == "local")
        #expect(workflow.timing(ofStageAt: 2) == .local)

        workflow.setTiming(nil, ofStageAt: 2, activity: .work)
        #expect(workflow.stages[2].when == nil)
        #expect(workflow.timing(ofStageAt: 2) == .pr)

        // Refused: not offered for Quick Change, nor for the session's stage.
        workflow.setTiming(.local, ofStageAt: 2, activity: .quickChange)
        workflow.setTiming(.pr, ofStageAt: 1, activity: .work)
        #expect(workflow.stages[2].when == nil)
        #expect(workflow.stages[1].when == nil)
    }

    @Test func aStagesWhenSurvivesSavingAndReadingTheFile() throws {
        var workflow = AgentWorkflow(name: "W", stages: [
            AgentStage(id: "a", steps: [AgentStep(id: "session", interactive: true)]),
            AgentStage(id: "b", steps: [AgentStep(id: "reviewer")]),
        ])
        workflow.setTiming(.local, ofStageAt: 1, activity: .work)
        var workflows = AgentWorkflows()
        workflows.save(workflow, for: .work)
        let text = try #require(workflows.fileText)
        let read = try #require(TeamCoding.decode(AgentWorkflows.self, text))
        #expect(read[.work].workflows.first?.stages[1].when == "local")
    }

    @Test func aDuplicateHasItsOwnIDs() {
        let original = AgentWorkflow.new(.review, name: "A")
        let copy = original.duplicated(name: "B")
        #expect(copy.id != original.id)
        #expect(Set(copy.steps.map(\.id)).isDisjoint(with: original.steps.map(\.id)))
        #expect(copy.name == "B")
    }
}
