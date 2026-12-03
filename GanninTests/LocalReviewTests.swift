import Foundation
import Testing
@testable import Gannin

/// The decisions of a workflow's local review: which steps, reading a
/// reviewer's findings, when the gate is clear, and what the session is told.
struct LocalReviewTests {
    private func finding(_ path: String, _ line: Int?, _ severity: String?, _ comment: String, by reviewer: String? = "Sec") -> SessionTranscript.Finding {
        SessionTranscript.Finding(path: path, line: line, comment: comment, severity: severity, reviewer: reviewer)
    }

    private func reviewer(_ id: String, _ findings: [SessionTranscript.Finding] = [], holdsAll: Bool = false) -> LocalReview.StepResult {
        LocalReview.StepResult(stepID: id, label: "Sec", kind: .reviewer, provider: "Claude Code", status: .done, summary: "", findings: findings, holdsAll: holdsAll)
    }

    private func command(_ label: String, passed: Bool = true) -> LocalReview.StepResult {
        LocalReview.StepResult(
            stepID: label, label: label, kind: .command, provider: "Command", status: passed ? .done : .failed,
            summary: passed ? "Passed in 1s." : "Failed after 3s:\nboom"
        )
    }

    private func reviewStep(_ id: String = "r", rounds: Int = 1, provider: String? = nil, holds: String? = nil) -> AgentStep {
        AgentStep(id: id, specialist: "sec", provider: provider, rounds: rounds, holds: holds)
    }

    // MARK: Steps

    @Test func theStepsAreThoseOfTheLocalStagesOnly() {
        let workflow = AgentWorkflow(name: "W", stages: [
            AgentStage(id: "p", when: "prepare", steps: [AgentStep(id: "scout", specialist: "scout")]),
            AgentStage(id: "s", steps: [AgentStep(id: "me", interactive: true)]),
            AgentStage(id: "l", when: "local", steps: [AgentStep(id: "t", command: "npm test"), reviewStep("r")]),
            AgentStage(id: "e", when: "pr", steps: [AgentStep(id: "after", specialist: "docs")]),
        ])
        #expect(LocalReview.steps(of: workflow).map(\.id) == ["t", "r"])
    }

    @Test func aReviewersRoundsAreCappedAtFive() {
        let step = reviewStep(rounds: 99)
        #expect(LocalReview.isOwedRound(step, round: 5))
        #expect(!LocalReview.isOwedRound(step, round: 6))
    }

    @Test func aReviewerWithNoRoundsSetGetsAsManyAsPairReview() {
        let step = AgentStep(id: "r", specialist: "sec")
        #expect(LocalReview.defaultRounds == PairReview.maxRounds)
        #expect(LocalReview.rounds(of: step) == 3)
        #expect((1...3).allSatisfy { LocalReview.isOwedRound(step, round: $0) })
        #expect(!LocalReview.isOwedRound(step, round: 4))
        #expect(LocalReview.sittingOut(step, label: "Sec", provider: "Claude Code").summary == "Its 3 rounds are done.")
        // Set rounds win, within one to five.
        #expect(LocalReview.rounds(of: AgentStep(id: "r", rounds: 1)) == 1)
        #expect(LocalReview.rounds(of: AgentStep(id: "r", rounds: 0)) == 1)
        #expect(LocalReview.rounds(of: AgentStep(id: "r", rounds: 99)) == 5)
    }

    @Test func aDefaultReviewersMajorHoldsUntilItsLastRound() {
        let steps = [AgentStep(id: "r", specialist: "sec")]
        let results = [reviewer("r", [finding("a.swift", 3, "major", "Off by one")])]
        #expect(!LocalReview.assess(results, steps: steps, round: 1).isClear)
        #expect(!LocalReview.assess(results, steps: steps, round: 2).isClear)
        #expect(LocalReview.assess(results, steps: steps, round: 3).isClear)
    }

    @Test func aReviewerSittingOutIsADoneResultWithNothingToHold() {
        let result = LocalReview.sittingOut(reviewStep(rounds: 1), label: "Sec", provider: "Claude Code")
        #expect(result.kind == .reviewer && result.status == .done && result.findings.isEmpty)
        #expect(result.label == "Sec" && result.provider == "Claude Code")
        // With no findings it can't hold the push, whatever its step says.
        let all = LocalReview.sittingOut(reviewStep(rounds: 1, holds: "all"), label: "Sec", provider: "Claude Code")
        #expect(LocalReview.assess([all], steps: [reviewStep(rounds: 1, holds: "all")], round: 2).isClear)
    }

    @Test func aReviewerSitsOutOnceItsRoundsAreDone() {
        let step = reviewStep(rounds: 2)
        #expect(LocalReview.isOwedRound(step, round: 1))
        #expect(LocalReview.isOwedRound(step, round: 2))
        #expect(!LocalReview.isOwedRound(step, round: 3))
        #expect(LocalReview.isOwedRound(AgentStep(id: "t", command: "npm test"), round: 9))
        #expect(LocalReview.sittingOut(reviewStep(rounds: 1), label: "Sec", provider: "Claude Code").summary == "Its 1 round is done.")
        #expect(LocalReview.sittingOut(reviewStep(rounds: 3), label: "Sec", provider: "Claude Code").summary == "Its 3 rounds are done.")
    }

    // MARK: Rounds are counted per review

    @Test func aRoundHeldByAFailingCommandDoesntUseUpTheReviewersRound() {
        let steps = [AgentStep(id: "c", command: "make test"), reviewStep("r", rounds: 2)]
        // The reviewer has had no round yet, though this is the third push.
        let held = LocalReview.assess([command("make test", passed: false), reviewer("r")], steps: steps, round: 3, done: ["r": 0])
        #expect(!held.isClear)
        #expect(held.charged["r"] == 0)
        #expect(held.sitOut.isEmpty)
        // Once the commands pass the round counts, and the reviewer is still owed its second.
        let passing = LocalReview.assess([command("make test"), reviewer("r")], steps: steps, round: 4, done: ["r": 0])
        #expect(passing.isClear && passing.charged["r"] == 1)
        let second = LocalReview.assess([command("make test"), reviewer("r", [finding("a.swift", 3, "major", "Off by one")])], steps: steps, round: 5, done: ["r": 1])
        #expect(second.charged["r"] == 2)
        // A major in the reviewer's last round no longer holds.
        #expect(second.isClear)
    }

    @Test func aReviewerWithItsRoundsUsedSitsOutAndKeepsItsCount() {
        let steps = [reviewStep("r", rounds: 1)]
        let verdict = LocalReview.assess([LocalReview.sittingOut(steps[0], label: "Sec", provider: "Claude Code")], steps: steps, round: 4, done: ["r": 1])
        #expect(verdict.sitOut == ["Sec"])
        #expect(verdict.charged["r"] == 1)
    }

    @Test func aReviewerThatDidntRunBecauseItsProviderIsUnknownIsCountedARoundSoItsRoundsRunOut() {
        let steps = [reviewStep("r", rounds: 3)]
        let failed = LocalReview.StepResult(stepID: "r", label: "codex", kind: .reviewer, provider: "codex", status: .failed, summary: "It didn't run.")
        #expect(LocalReview.assess([failed], steps: steps, round: 1, done: ["r": 0]).charged["r"] == 1)
        // Left uncounted it would have a round left for ever, and a major another reviewer found would hold the push for good.
        let other = [reviewStep("claude", rounds: 1), steps[0]]
        let major = reviewer("claude", [finding("a.swift", 3, "major", "Off by one")])
        #expect(!LocalReview.assess([major, failed], steps: other, round: 1, done: ["claude": 0, "r": 0]).isClear)
        #expect(LocalReview.assess([major, failed], steps: other, round: 3, done: ["claude": 0, "r": 2]).isClear)
    }

    @Test func onlyAReviewerThatAnsweredIsMarkedAnswered() {
        let steps = [reviewStep("a", rounds: 1), reviewStep("b", rounds: 3), reviewStep("c", rounds: 3)]
        let failed = LocalReview.StepResult(stepID: "c", label: "Sec", kind: .reviewer, provider: "Claude Code", status: .failed, summary: "No answer.")
        let verdict = LocalReview.assess(
            [LocalReview.sittingOut(steps[0], label: "Sec", provider: "Claude Code"), reviewer("b"), failed], steps: steps, round: 2, done: ["a": 1, "b": 1, "c": 1]
        )
        // Neither the one that sat out nor the one that failed re-checked what it found before.
        #expect(verdict.answered == ["b"])
        // Not one that was left unrun either.
        let skipped = LocalReview.assess([reviewer("b")], steps: steps, round: 2, done: ["b": 1], reviewersSkipped: true)
        #expect(skipped.answered.isEmpty)
    }

    @Test func aMajorFromAReviewerThatSatOutIsListedWhenTheRoundClears() {
        let steps = [reviewStep("a", rounds: 1), reviewStep("b", rounds: 3)]
        let earlier = [LocalReview.Earlier(stepID: "a", finding: finding("a.swift", 3, "major", "Off by one"))]
        let results = [LocalReview.sittingOut(steps[0], label: "Sec", provider: "Claude Code"), reviewer("b")]
        // The other reviewer has rounds left: the round holds on nothing (a can't look again).
        let clear = LocalReview.assess(results, steps: steps, round: 3, earlier: earlier, done: ["a": 1, "b": 2])
        #expect(clear.isClear)
        #expect(clear.unconfirmed.map(\.comment) == ["Off by one"])
        #expect(LocalReview.message(round: 3, sha: "abcdef123456", verdict: clear).contains("Off by one"))
        // Held for another reason, it isn't listed yet.
        let held = LocalReview.assess(results, steps: steps, round: 3, earlier: earlier, done: ["a": 1, "b": 2], dirty: ["a.swift"])
        #expect(!held.isClear && held.unconfirmed.isEmpty)
    }

    @Test func aWorktreeThatCouldntBeCheckedKeepsARoundFromClearingOrCounting() {
        let steps = [reviewStep("r", rounds: 1)]
        let unchecked = LocalReview.assess([reviewer("r")], steps: steps, round: 1, done: ["r": 0], unchecked: "git status failed")
        #expect(!unchecked.isClear && unchecked.charged["r"] == 0)
        #expect(LocalReview.message(round: 1, sha: "abcdef123456", verdict: unchecked).contains("couldn't check whether the worktree has changes"))
    }

    @Test func aHeadThatIsNotTheRequestedCommitKeepsARoundFromClearingOrCounting() {
        let steps = [reviewStep("r", rounds: 1)]
        let moved = LocalReview.assess([reviewer("r")], steps: steps, round: 1, done: ["r": 0], moved: "1234567890abcdef")
        #expect(!moved.isClear && moved.charged["r"] == 0 && moved.moved == "1234567890abcdef")
        let message = LocalReview.message(round: 1, sha: "abcdef123456", verdict: moved)
        #expect(message.contains("HEAD is 1234567, not abcdef1") && message.contains("Push again"))
    }

    // MARK: A commit nothing has looked at is never cleared

    @Test func aStageWhoseEveryReviewerFailedAndRanNoCommandHoldsInsteadOfClearing() {
        let steps = [reviewStep("r", rounds: 3)]
        let failed = LocalReview.StepResult(stepID: "r", label: "Sec", kind: .reviewer, provider: "Claude Code", status: .failed, summary: "Claude Code isn't installed on this Mac.")
        let verdict = LocalReview.assess([failed], steps: steps, round: 1, done: ["r": 0], reviewedBefore: false)
        #expect(!verdict.isClear && verdict.unreviewed && !verdict.reviewed)
        // It is counted a round, like any reviewer that failed.
        #expect(verdict.charged["r"] == 1)
        let message = LocalReview.message(round: 1, sha: "abcdef123456", verdict: verdict)
        #expect(message.contains("Nothing has checked this commit") && message.contains("Push Anyway"))
    }

    @Test func runningOutOfRoundsDoesntClearACommitNoReviewerEverAnswered() {
        let steps = [reviewStep("r", rounds: 3)]
        let failed = LocalReview.StepResult(stepID: "r", label: "Sec", kind: .reviewer, provider: "Claude Code", status: .failed, summary: "No answer.")
        // The last round it is owed, and then the rounds after it, when it sits out.
        #expect(!LocalReview.assess([failed], steps: steps, round: 3, done: ["r": 2], reviewedBefore: false).isClear)
        let sitting = LocalReview.sittingOut(steps[0], label: "Sec", provider: "Claude Code")
        let later = LocalReview.assess([sitting], steps: steps, round: 4, done: ["r": 3], reviewedBefore: false)
        #expect(!later.isClear && later.unreviewed && later.sitOut == ["Sec"])
        // A reviewer that did answer once, though, is a review that happened.
        let answered = LocalReview.assess([reviewer("r")], steps: steps, round: 1, done: ["r": 0], reviewedBefore: false)
        #expect(answered.isClear && answered.reviewed)
        #expect(LocalReview.assess([sitting], steps: steps, round: 4, done: ["r": 3], reviewedBefore: answered.reviewed).isClear)
    }

    @Test func aCommandThatRanIsACheckSoACommandsOnlyStageClearsAsBefore() {
        let steps = [AgentStep(id: "c", command: "make test")]
        let verdict = LocalReview.assess([command("make test")], steps: steps, round: 1, reviewedBefore: false)
        #expect(verdict.isClear && verdict.reviewed && !verdict.unreviewed)
    }

    @Test func aReviewerLeftUnrunBecauseTheRoundWasHeldDidntAnswer() {
        let steps = [reviewStep("r", rounds: 3)]
        // "Not run: the worktree has changes" is done, not failed, but it isn't a review.
        let skipped = LocalReview.assess([reviewer("r")], steps: steps, round: 1, done: ["r": 0], dirty: ["M a"], reviewersSkipped: true, reviewedBefore: false)
        #expect(!skipped.reviewed && !skipped.isClear)
    }

    @Test func changesNotCommittedKeepARoundFromClearingOrCounting() {
        let steps = [reviewStep("r", rounds: 1)]
        let verdict = LocalReview.assess([reviewer("r")], steps: steps, round: 1, done: ["r": 0], dirty: ["M a.swift", "?? b.swift"])
        #expect(!verdict.isClear)
        #expect(verdict.dirty == ["M a.swift", "?? b.swift"])
        #expect(verdict.charged["r"] == 0)
        // Even a reviewer on its last round, whose findings no longer hold.
        let major = reviewer("r", [finding("a.swift", 3, "major", "Off by one")])
        #expect(!LocalReview.assess([major], steps: steps, round: 1, done: ["r": 0], dirty: ["M a.swift"]).isClear)
        #expect(LocalReview.assess([major], steps: steps, round: 1, done: ["r": 0]).isClear)
    }

    @Test func theMessageSaysWhatIsntCommittedAndWhatToDo() {
        let steps = [reviewStep("r", rounds: 3)]
        let verdict = LocalReview.assess([reviewer("r")], steps: steps, round: 1, done: ["r": 0], dirty: ["M a.swift", "?? b.swift"])
        let message = LocalReview.message(round: 1, sha: "abc1234567", verdict: verdict)
        #expect(message.contains("holds the push"))
        #expect(message.contains("- M a.swift") && message.contains("- ?? b.swift"))
        #expect(message.contains("Commit them"))
    }

    // MARK: Findings

    @Test func findingsAreReadLeniently() throws {
        let reply = """
            Looks mostly fine.

            ```json
            [{"path": "a.swift", "line": 3, "severity": "MAJOR", "comment": "Off by one"},
             {"comment": "No path or severity"},
             {"path": "b.swift"}]
            ```
            """
        let found = try #require(LocalReview.findings(in: reply, reviewer: "Sec"))
        // Required, not expected: the lines below index into it.
        try #require(found.count == 2)
        #expect(found[0].path == "a.swift" && found[0].line == 3 && found[0].severity == "major" && found[0].reviewer == "Sec")
        #expect(found[1].path == "" && found[1].line == nil && found[1].severity == "minor")
    }

    @Test func noListIsNotAnEmptyList() throws {
        #expect(LocalReview.findings(in: "All good, nothing to raise.", reviewer: "Sec") == nil)
        #expect(LocalReview.findings(in: "```json\nnot json\n```", reviewer: "Sec") == nil)
        #expect(try #require(LocalReview.findings(in: "Nothing.\n```json\n[]\n```", reviewer: "Sec")).isEmpty)
    }

    @Test func aMalformedListIsNotAnAnswer() throws {
        // No closing fence, and a top-level object instead of a list.
        #expect(LocalReview.findings(in: "```json\n[{\"comment\": \"x\"}]", reviewer: "Sec") == nil)
        #expect(LocalReview.findings(in: "```json\n{\"comment\": \"x\"}\n```", reviewer: "Sec") == nil)
        // An entry that isn't an object is left out, the rest kept.
        let found = try #require(LocalReview.findings(in: "```json\n[\"x\", 3, {\"comment\": \"kept\"}]\n```", reviewer: "Sec"))
        #expect(found.map(\.comment) == ["kept"])
    }

    @Test func theLastListIsTheAnswer() throws {
        let reply = "```json\n[{\"comment\": \"old\"}]\n```\nOn reflection:\n```json\n[{\"comment\": \"new\"}]\n```"
        #expect(try #require(LocalReview.findings(in: reply, reviewer: "Sec")).map(\.comment) == ["new"])
    }

    @Test func blockersAndMajorsHoldAndAHoldAllReviewersEveryFindingDoes() {
        #expect(LocalReview.holds(finding("a", 1, "blocker", "x"), holdsAll: false))
        #expect(LocalReview.holds(finding("a", 1, "major", "x"), holdsAll: false))
        #expect(!LocalReview.holds(finding("a", 1, "minor", "x"), holdsAll: false))
        #expect(!LocalReview.holds(finding("a", 1, "nit", "x"), holdsAll: false))
        #expect(!LocalReview.holds(finding("a", 1, nil, "x"), holdsAll: false))
        #expect(LocalReview.holds(finding("a", 1, "nit", "x"), holdsAll: true))
    }

    @Test func aCommentQuotingAFencedSnippetDoesntCutTheListShort() throws {
        let reply = "Looks wrong.\n```json\n[{\"path\": \"a.swift\", \"line\": 3, \"severity\": \"major\", \"comment\": \"Use ```swift\\nlet x = 1``` here\"}, {\"comment\": \"Second\"}]\n```"
        let found = try #require(LocalReview.findings(in: reply, reviewer: "Sec"))
        try #require(found.count == 2)
        #expect(found[0].comment.contains("```swift") && found[0].severity == "major")
        #expect(found[1].comment == "Second")
    }

    @Test func aListWhoseFenceClosesOnTheSameLineIsStillRead() throws {
        let found = try #require(LocalReview.findings(in: "Done. ```json [{\"comment\": \"x\"}] ```", reviewer: "Sec"))
        #expect(found.map(\.comment) == ["x"])
    }

    @Test func aLineIsKeptOnlyIfItIsAWholeNumber() throws {
        let reply = "```json\n[{\"comment\": \"a\", \"line\": 12}, {\"comment\": \"b\", \"line\": true}, {\"comment\": \"c\", \"line\": 3.7}, {\"comment\": \"d\", \"line\": 3.0}, {\"comment\": \"e\", \"line\": null}]\n```"
        let found = try #require(LocalReview.findings(in: reply, reviewer: "Sec"))
        #expect(found.map(\.line) == [12, nil, nil, 3, nil])
    }

    @Test func aSeverityTheReviewersWereNotAskedForHoldsUnlessItIsKnownToBeMinor() {
        for severity in ["critical", "high", "error", "severe", "blocker", "major", "Major", " BLOCKER\n"] {
            #expect(LocalReview.holds(finding("a", 1, severity, "x"), holdsAll: false), "\(severity)")
        }
        for severity in ["minor", "nit", "low", "info", "suggestion", "style", "Minor", "", "  ", nil] {
            #expect(!LocalReview.holds(finding("a", 1, severity, "x"), holdsAll: false), "\(severity ?? "nil")")
        }
    }

    @Test func aSavedResultWithMissingOrUnknownFieldsStillDecodes() throws {
        let result = LocalReview.StepResult(
            stepID: "r", label: "Sec", kind: .reviewer, provider: "Claude Code", status: .holding, summary: "1 finding.",
            findings: [finding("a.swift", 3, "major", "Off by one")], holdsAll: true
        )
        #expect(try JSONDecoder().decode(LocalReview.StepResult.self, from: JSONEncoder().encode(result)) == result)
        let sparse = #"{"stepID": "t", "label": "npm test", "kind": "command"}"#
        let read = try JSONDecoder().decode(LocalReview.StepResult.self, from: Data(sparse.utf8))
        #expect(read.kind == .command && read.status == .done && read.findings.isEmpty && !read.holdsAll && read.summary.isEmpty)
        let futureStatus = #"{"stepID": "t", "label": "npm test", "kind": "command", "status": "future-status"}"#
        #expect(try JSONDecoder().decode(LocalReview.StepResult.self, from: Data(futureStatus.utf8)).status == .failed)
        let unknownKind = #"{"stepID": "t", "label": "x", "kind": "something-new", "status": "failed", "findings": "not a list"}"#
        let other = try JSONDecoder().decode(LocalReview.StepResult.self, from: Data(unknownKind.utf8))
        #expect(other.kind == .reviewer && other.status == .failed && other.findings.isEmpty)
    }

    @Test func aSeverityIsReadWhateverItsCase() {
        #expect(LocalReview.holds(finding("a", 1, "Major", "x"), holdsAll: false))
        #expect(LocalReview.holds(finding("a", 1, " BLOCKER ", "x"), holdsAll: false))
        #expect(!LocalReview.holds(finding("a", 1, "Minor", "x"), holdsAll: false))
    }

    // MARK: A round

    @Test func nothingFoundAndCommandsPassingIsClear() {
        let verdict = LocalReview.assess([command("npm test"), reviewer("r")], steps: [reviewStep()], round: 1)
        #expect(verdict.isClear)
    }

    @Test func aMajorHoldsWhileTheReviewerHasRoundsLeft() {
        let results = [reviewer("r", [finding("a.swift", 3, "major", "Off by one")])]
        let verdict = LocalReview.assess(results, steps: [reviewStep(rounds: 2)], round: 1)
        #expect(!verdict.isClear)
        #expect(verdict.results[0].status == .holding)
    }

    @Test func aMajorStopsHoldingOnceTheReviewersRoundsAreDone() {
        let results = [reviewer("r", [finding("a.swift", 3, "major", "Off by one")])]
        let verdict = LocalReview.assess(results, steps: [reviewStep(rounds: 2)], round: 2)
        #expect(verdict.isClear)
        #expect(verdict.results[0].status == .done)
    }

    @Test func minorsAndNitsNeverHold() {
        let results = [reviewer("r", [finding("a.swift", 3, "minor", "Rename"), finding("b.swift", nil, "nit", "Spacing")])]
        #expect(LocalReview.assess(results, steps: [reviewStep(rounds: 3)], round: 1).isClear)
    }

    @Test func aReviewerThatHoldsOnEveryFindingHoldsOnAMinor() {
        // `assess` reads `holdsAll` from the result, which whoever ran the step
        // sets from its `holds` (`sittingOut` does, and is tested above).
        let results = [reviewer("r", [finding("a.swift", 3, "minor", "Rename")], holdsAll: true)]
        let verdict = LocalReview.assess(results, steps: [reviewStep(rounds: 2)], round: 1)
        #expect(!verdict.isClear)
        #expect(verdict.results[0].status == .holding)
        // The same finding from a reviewer that doesn't hold on every finding.
        let plain = [reviewer("r", [finding("a.swift", 3, "minor", "Rename")])]
        #expect(LocalReview.assess(plain, steps: [reviewStep(rounds: 2)], round: 1).isClear)
    }

    @Test func aFailedCommandHoldsEvenWithNoRoundsLeft() {
        let verdict = LocalReview.assess([command("npm test", passed: false), reviewer("r")], steps: [reviewStep(rounds: 1)], round: 5)
        #expect(!verdict.isClear)
        // The command's result is as it was given; a reviewer with nothing to say isn't marked holding.
        #expect(verdict.results.map(\.status) == [.failed, .done])
    }

    @Test func aReviewerThatGaveNoListDoesNotHold() {
        var silent = reviewer("r")
        silent.status = .failed
        silent.summary = "Gave no list of findings."
        #expect(LocalReview.assess([silent], steps: [reviewStep(rounds: 2)], round: 1).isClear)
    }

    @Test func anotherReviewerWithRoundsLeftKeepsAMajorHolding() {
        // Junie counts as a reviewer here, as Gannin runs it.
        let steps = [reviewStep("claude", rounds: 1), reviewStep("junie", rounds: 3, provider: "junie")]
        let results = [reviewer("claude", [finding("a.swift", 3, "major", "Off by one")])]
        #expect(!LocalReview.assess(results, steps: steps, round: 1).isClear)
        #expect(LocalReview.assess(results, steps: steps, round: 3).isClear)
    }

    @Test func aReviewerThatGaveNoAnswerKeepsItsEarlierMajorHoldingWhileItHasRoundsLeft() {
        var silent = reviewer("r")
        silent.status = .failed
        silent.summary = "Gave no list of findings."
        let open = finding("a.swift", 3, "major", "Off by one")
        let earlier = [LocalReview.Earlier(stepID: "r", finding: open)]
        let steps = [reviewStep(rounds: 3)]
        let verdict = LocalReview.assess([silent], steps: steps, round: 2, earlier: earlier)
        #expect(!verdict.isClear)
        #expect(verdict.unconfirmed == [open])
        // Its answer in the result stays failed: it didn't answer, and says so.
        #expect(verdict.results.map(\.status) == [.failed])
        let message = LocalReview.message(round: 2, sha: "abcdef123456", verdict: verdict)
        #expect(message.contains("holds the push"))
        #expect(message.contains("Still open from an earlier round"))
        #expect(message.contains("- [major] a.swift:3: Off by one (Sec)"))

        // Its rounds run out as any reviewer's do.
        let last = LocalReview.assess([silent], steps: steps, round: 3, earlier: earlier)
        #expect(last.isClear)
        let lastMessage = LocalReview.message(round: 3, sha: "abcdef123456", verdict: last)
        #expect(lastMessage.hasPrefix("Gannin's local review is clear for abcdef1 (round 3), though a reviewer didn't answer (below): push when you're ready."))
        // The major it never re-confirmed is still said to be open.
        #expect(last.unconfirmed == [open])
        #expect(lastMessage.contains("Still open from an earlier round: the reviewer never answered again"))
        #expect(lastMessage.contains("- [major] a.swift:3: Off by one (Sec)"))
    }

    @Test func aFailingReviewerOnlyBringsBackItsOwnEarlierMajorsEvenWhenReviewersShareALabel() {
        // Personal specialists and unnamed steps all share a label, so a finding is tied to its step.
        var failing = reviewer("a")
        failing.status = .failed
        let mineOpen = finding("a.swift", 3, "major", "Mine")
        let theirsFixed = finding("b.swift", 4, "major", "Theirs, fixed since")
        let earlier = [LocalReview.Earlier(stepID: "a", finding: mineOpen), LocalReview.Earlier(stepID: "b", finding: theirsFixed)]
        let verdict = LocalReview.assess([failing, reviewer("b")], steps: [reviewStep("a", rounds: 3), reviewStep("b", rounds: 3)], round: 2, earlier: earlier)
        #expect(verdict.unconfirmed == [mineOpen])
    }

    @Test func aMinorFromAnEarlierRoundOrAnotherReviewersMajorDoesNotHoldASilentReviewer() {
        var silent = reviewer("r")
        silent.status = .failed
        // A minor doesn't hold, and a finding of another reviewer's isn't this one's to confirm.
        let earlier = [
            LocalReview.Earlier(stepID: "r", finding: finding("a.swift", 3, "minor", "Rename")),
            LocalReview.Earlier(stepID: "other", finding: finding("b.swift", 4, "major", "Leak", by: "Other")),
        ]
        let verdict = LocalReview.assess([silent], steps: [reviewStep(rounds: 3)], round: 2, earlier: earlier)
        #expect(verdict.isClear && verdict.unconfirmed.isEmpty)
        // A holds-all reviewer's minor does.
        var strict = silent
        strict.holdsAll = true
        let held = LocalReview.assess([strict], steps: [reviewStep(rounds: 3, holds: "all")], round: 2, earlier: earlier)
        #expect(!held.isClear && held.unconfirmed.map(\.comment) == ["Rename"])
        #expect(held.unconfirmed.count == 1)
    }

    @Test func aReviewerWhoseRoundsAreUsedUpIsNamedInTheMessage() {
        // Three pushes held by a failing command used its one round; the fourth is clear without it.
        let verdict = LocalReview.assess(
            [command("npm test"), LocalReview.sittingOut(reviewStep(rounds: 1), label: "Sec", provider: "Claude Code")],
            steps: [AgentStep(id: "t", command: "npm test"), reviewStep(rounds: 1)], round: 4
        )
        #expect(verdict.isClear)
        #expect(verdict.sitOut == ["Sec"])
        #expect(LocalReview.message(round: 4, sha: "abcdef123456", verdict: verdict).contains("Reviewers whose rounds are used up, so none of them looked at this round: Sec."))
    }

    @Test func aResultKindOrStatusFromANewerBuildIsReadAsTheCautiousOne() throws {
        let json = #"{"stepID": "a", "label": "x", "kind": "robot", "provider": "p", "status": "mystery", "summary": "", "findings": [], "holdsAll": false}"#
        let result = try JSONDecoder().decode(LocalReview.StepResult.self, from: Data(json.utf8))
        #expect(result.kind == .reviewer && result.status == .failed)
    }

    // MARK: What the session is told

    @Test func aClearRoundSaysSo() {
        let verdict = LocalReview.assess([command("npm test"), reviewer("r")], steps: [reviewStep()], round: 1)
        #expect(LocalReview.message(round: 1, sha: "abcdef123456", verdict: verdict) == "Gannin's local review is clear for abcdef1 (round 1): push when you're ready.")
    }

    @Test func aHeldRoundListsFailedCommandsThenWhatHoldsThenSuggestions() {
        let results = [
            command("npm test", passed: false),
            reviewer("r", [finding("a.swift", 3, "major", "Off by one"), finding("b.swift", nil, "minor", "Rename")]),
        ]
        let verdict = LocalReview.assess(results, steps: [AgentStep(id: "t", command: "npm test"), reviewStep(rounds: 2)], round: 1)
        #expect(LocalReview.message(round: 1, sha: "abcdef123456", verdict: verdict) == """
            Gannin's local review, round 1, on abcdef1, holds the push.

            Commands that failed (make them pass):
            - `npm test`: Failed after 3s:
            boom

            Blockers and majors (fix them or say why not, commit, then push again):
            - [major] a.swift:3: Off by one (Sec)

            Suggestions (minors and nits; take them or leave them, no need for another round):
            - [minor] b.swift: Rename (Sec)
            """)
    }

    @Test func findingsLeftOverWhenTheRoundsRunOutAreStillSent() {
        let results = [reviewer("r", [finding("a.swift", 3, "major", "Off by one")])]
        let verdict = LocalReview.assess(results, steps: [reviewStep(rounds: 2)], round: 2)
        let message = LocalReview.message(round: 2, sha: "abcdef123456", verdict: verdict)
        #expect(message.hasPrefix("Gannin's local review is clear for abcdef1 (round 2)"))
        #expect(message.contains("Blockers and majors from its last round (its rounds are done, so these no longer hold the push; still deal with them):\n- [major] a.swift:3: Off by one (Sec)"))
    }

    @Test func aHoldAllReviewersMinorsAreSentAsWhatHoldsNotAsSuggestions() {
        let results = [reviewer("r", [finding("a.swift", 3, "minor", "Rename")], holdsAll: true)]
        // `assess` reads `holdsAll` from the result, not from the step.
        let verdict = LocalReview.assess(results, steps: [reviewStep(rounds: 2)], round: 1)
        let message = LocalReview.message(round: 1, sha: "abcdef123456", verdict: verdict)
        #expect(message.contains("Findings that hold the push (fix them or say why not, commit, then push again):\n- [minor] a.swift:3: Rename (Sec)"))
        #expect(!message.contains("Suggestions"))
    }

    @Test func aHoldAllReviewersFindingsSentForTheLastTimeDontSayTheyHold() {
        let results = [reviewer("r", [finding("a.swift", 3, "minor", "Rename")], holdsAll: true)]
        let verdict = LocalReview.assess(results, steps: [reviewStep(rounds: 1)], round: 1)
        #expect(verdict.isClear)
        let message = LocalReview.message(round: 1, sha: "abcdef123456", verdict: verdict)
        #expect(message.contains("Findings from its last round (its rounds are done, so these no longer hold the push; still deal with them):\n- [minor] a.swift:3: Rename (Sec)"))
        #expect(!message.contains("Findings that hold the push"))
    }

    @Test func aFailedCommandAloneHoldingTheGateDoesntMarkAReviewerThatWontLookAgain() {
        let results = [command("npm test", passed: false), reviewer("r", [finding("a.swift", 3, "major", "Off by one")])]
        let verdict = LocalReview.assess(results, steps: [reviewStep(rounds: 1)], round: 1)
        #expect(!verdict.isClear)
        #expect(verdict.results.map(\.status) == [.failed, .done])
        let message = LocalReview.message(round: 1, sha: "abcdef123456", verdict: verdict)
        #expect(message.contains("Blockers and majors from its last round (its rounds are done, so these no longer hold the push; still deal with them):"))
        // With a round left the reviewer is marked, and told to fix it.
        let again = LocalReview.assess(results, steps: [reviewStep(rounds: 2)], round: 1)
        #expect(again.results.map(\.status) == [.failed, .holding])
        #expect(LocalReview.message(round: 1, sha: "abcdef123456", verdict: again).contains("Blockers and majors (fix them or say why not, commit, then push again):"))
    }

    @Test func aReviewerWithOnlyMinorsStaysDoneWhileAnotherHoldsTheGate() {
        let results = [
            reviewer("a", [finding("a.swift", 3, "major", "Off by one")]),
            reviewer("b", [finding("b.swift", nil, "minor", "Rename")]),
        ]
        let verdict = LocalReview.assess(results, steps: [reviewStep("a", rounds: 2), reviewStep("b", rounds: 2)], round: 1)
        #expect(!verdict.isClear)
        #expect(verdict.results.map(\.status) == [.holding, .done])
    }

    @Test func aReviewerThatDidntAnswerIsSaidSoEvenWhenTheGateIsClear() {
        var silent = reviewer("r")
        silent.status = .failed
        silent.summary = "Gave no list of findings."
        let verdict = LocalReview.assess([silent], steps: [reviewStep(rounds: 2)], round: 1)
        #expect(verdict.isClear)
        #expect(LocalReview.message(round: 1, sha: "abcdef123456", verdict: verdict) == """
            Gannin's local review is clear for abcdef1 (round 1), though a reviewer didn't answer (below): push when you're ready.

            Reviewers that didn't answer, so their review didn't happen:
            - Sec: Gave no list of findings.
            """)
    }

    @Test func aFindingWithNoReviewerNamedIsListedWithoutOne() {
        let results = [reviewer("r", [finding("a.swift", 3, "major", "Off by one", by: nil)])]
        let verdict = LocalReview.assess(results, steps: [reviewStep(rounds: 2)], round: 1)
        let message = LocalReview.message(round: 1, sha: "abcdef123456", verdict: verdict)
        #expect(message.hasSuffix("\n- [major] a.swift:3: Off by one"))
    }

    @Test func thePersonaIsSetOffByABlankLineWhateverItEndsWith() {
        let base = "Review the change in this git worktree before it's pushed"
        #expect(LocalReview.reviewPrompt(persona: "Be strict.", base: "origin/main", earlier: []).hasPrefix("Be strict.\n\n\(base)"))
        #expect(LocalReview.reviewPrompt(persona: "Be strict.\n\n", base: "origin/main", earlier: []).hasPrefix("Be strict.\n\n\(base)"))
        #expect(LocalReview.reviewPrompt(persona: "  \n", base: "origin/main", earlier: []).hasPrefix(base))
        #expect(LocalReview.reviewPrompt(persona: "", base: "origin/main", earlier: []).hasPrefix(base))
    }

    @Test func theReviewPromptNamesTheBaseAndPassesOnEarlierFindings() {
        let first = LocalReview.reviewPrompt(persona: "Be strict.\n\n", base: "origin/main", earlier: [])
        #expect(first.hasPrefix("Be strict.\n\nReview the change in this git worktree before it's pushed"))
        #expect(first.contains("since it left origin/main (`git diff $(git merge-base HEAD origin/main)`)"))
        #expect(first.contains("Don't change anything."))
        #expect(first.hasSuffix("Give [] when there's nothing."))
        #expect(!first.contains("Earlier rounds"))

        let next = LocalReview.reviewPrompt(persona: "", base: "origin/main", earlier: [finding("a.swift", 3, "major", "Off by one"), finding("b.swift", nil, nil, "Rename")])
        #expect(next.contains("Earlier rounds found these; check whether each is now dealt with (fixed, or answered in the commits) and leave those out:\n- [major] a.swift:3 Off by one\n- [minor] b.swift Rename"))
    }
}
