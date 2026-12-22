import Foundation

/// The decisions of a workflow's local review: the checks on a session's
/// work, in the worktree on this Mac, that run before a push or a pull
/// request leaves it. The steps are those of the workflow's `local` stages
/// (`AgentWorkflow.StageTiming.local`): reviewers, which answer once with a
/// list of findings, and commands, which must pass. A round runs every step
/// still owed a round; the gate is clear once the commands pass and nothing
/// that holds the push is open, or once no reviewer has a round left (its
/// findings still go to the session).
///
/// This is the logic alone, with no process or hook in it, so it can be
/// tested: the round's steps are run elsewhere and handed back as results.
nonisolated enum LocalReview {
    /// The severities that don't hold a push, unless a reviewer's step says
    /// every finding does (`AgentStep.holds` of `all`). Any other severity
    /// holds it: the reviewers are asked for `blocker`, `major`, `minor` or
    /// `nit`, and a finding rated in a word that isn't one of those (`critical`,
    /// say) is not to be quietly treated as a suggestion.
    static let nonBlockingSeverities: Set<String> = ["minor", "nit", "nitpick", "low", "info", "suggestion", "style"]

    /// A step's outcome in one round.
    struct StepResult: Codable, Hashable, Sendable {
        enum Kind: String, Codable, Sendable {
            case command
            case reviewer

            /// A kind a newer build wrote reads as a reviewer, so the result
            /// (and the check it is in) is still read.
            nonisolated init(from decoder: Decoder) throws {
                self = Self(rawValue: try decoder.singleValueContainer().decode(String.self)) ?? .reviewer
            }
        }

        enum Status: String, Codable, Sendable {
            case done
            /// A command that didn't pass, or a reviewer that didn't answer
            /// (it couldn't run, timed out or gave no list of findings). Such
            /// a reviewer has no findings, so it doesn't hold the push, and
            /// `message` says its review didn't happen.
            case failed
            /// A reviewer with a finding that holds the push.
            case holding

            /// A status a newer build wrote reads as failed, the one that
            /// claims nothing about the work.
            nonisolated init(from decoder: Decoder) throws {
                self = Self(rawValue: try decoder.singleValueContainer().decode(String.self)) ?? .failed
            }
        }

        var stepID: String
        /// The command as written, or who the reviewer is.
        var label: String
        var kind: Kind
        /// "Command", or the reviewer's provider.
        var provider: String
        var status: Status
        var summary: String
        var findings: [SessionTranscript.Finding] = []
        /// Every finding of this reviewer's holds the push, not only
        /// blockers and majors.
        var holdsAll = false

        private enum CodingKeys: String, CodingKey {
            case stepID, label, kind, provider, status, summary, findings, holdsAll
        }
    }

    /// A finding of an earlier round with the reviewer step that raised it.
    /// Kept by step, not by the reviewer's label: personal specialists all
    /// share one label, unnamed steps another, and two steps can name the
    /// same specialist.
    struct Earlier: Codable, Hashable, Sendable {
        var stepID: String
        var finding: SessionTranscript.Finding
    }

    /// A round's results as the gate reads them.
    struct Verdict: Hashable, Sendable {
        /// The results, a reviewer with a finding that still holds the push
        /// marked `holding`.
        var results: [StepResult]
        var isClear: Bool
        /// Findings from earlier rounds that hold the push and whose reviewer
        /// step gave no answer this round, so nothing has said they are dealt
        /// with. They keep the push held while a reviewer has a round left;
        /// when the round clears anyway (every reviewer's rounds are used up)
        /// they are still listed, as open.
        var unconfirmed: [SessionTranscript.Finding] = []
        /// Reviewers whose rounds are used up: they didn't look at this round.
        var sitOut: [String] = []
        /// The files with changes that aren't committed, when there are any
        /// (the first few, as `git status --porcelain` shows them). A round
        /// reads the worktree as it stands but a push sends what is
        /// committed, so the commit isn't cleared: what was reviewed isn't
        /// what it holds.
        var dirty: [String] = []
        /// Why the worktree's changes couldn't be read (`git status` failed or
        /// the folder wasn't there), when that is so. Nothing is cleared on a
        /// worktree that couldn't be checked.
        var unchecked: String?
        /// The commit the worktree's HEAD was at when it wasn't the one asked
        /// about, at the start of the round or at its end. The commands and
        /// reviewers read the worktree as it is, so what they judged isn't the
        /// commit the hook is holding, and nothing is cleared or counted.
        var moved: String?
        /// Whether the round was held because nothing in this check has been
        /// reviewed: no command ran and no reviewer answered (they couldn't run,
        /// gave no answer, or have used up their rounds without one). Clearing
        /// then would let a commit through that no check ever looked at.
        var unreviewed = false
        /// Whether the reviewers were left unrun because the round was held
        /// before they started (changes not committed, a worktree that couldn't
        /// be checked, a commit that moved). The commands still ran, unless the
        /// commit had moved.
        var reviewersSkipped = false
        /// Whether something in this round, or an earlier one of the check,
        /// was looked at: a command ran, or a reviewer answered. Kept with the
        /// check (`LocalReviewRun.RepositoryCheck.reviewed`).
        var reviewed = false
        /// How many rounds each reviewer step has had once this round is
        /// counted, by step id. Only a round a reviewer ran in, that wasn't
        /// held by a failing command or uncommitted changes, counts: those are
        /// held before the reviewers' work can be dealt with, and counting
        /// them would run a reviewer's rounds out on code that was then
        /// changed, so the new code goes unreviewed.
        var charged: [String: Int] = [:]
        /// The reviewer steps that gave an answer this round (not one that
        /// failed, sat out or was left unrun), by step id. What each raised in
        /// earlier rounds is replaced by what it raised now.
        var answered: Set<String> = []
    }

    // MARK: Steps

    /// The steps of the workflow's `local` stages, in order.
    static func steps(of workflow: AgentWorkflow) -> [AgentStep] {
        workflow.stages(running: .local).flatMap(\.steps)
    }

    /// The rounds a local reviewer gets when its step sets none: the same as
    /// pair review's loop (`PairReview.maxRounds`). `AgentStep.roundCount`
    /// defaults to one, which is right for a review workflow's passes over a
    /// diff but would leave a local reviewer unable to hold the push at all:
    /// a reviewer holds only while it has a round left after the current one.
    /// A step that sets `rounds` to 1 gets one round, so its reviewer sends
    /// its findings but never holds the push; an editor that offers `rounds`
    /// for a local step must save the 1 and not leave it unset, which means
    /// three.
    static let defaultRounds = 3

    /// How many rounds a reviewer step gets: its `rounds` (at least one, at
    /// most `AgentStep.maxRounds`), else `defaultRounds`.
    static func rounds(of step: AgentStep) -> Int {
        min(max(step.rounds ?? defaultRounds, 1), AgentStep.maxRounds)
    }

    /// Whether a reviewer step is owed round `round` (counted from 1): it
    /// runs for its rounds (`rounds(of:)`), then sits out the later ones.
    /// Commands run every round.
    static func isOwedRound(_ step: AgentStep, round: Int) -> Bool {
        isOwed(step, done: round - 1)
    }

    /// Whether a reviewer step is owed another round when it has had `done`:
    /// it is until it has had its `rounds(of:)`. Commands always are.
    static func isOwed(_ step: AgentStep, done: Int) -> Bool {
        step.isCommand || done < rounds(of: step)
    }

    /// What a reviewer that has had all its rounds shows for this one.
    static func sittingOut(_ step: AgentStep, label: String, provider: String) -> StepResult {
        let rounds = LocalReview.rounds(of: step)
        return StepResult(
            stepID: step.id, label: label, kind: .reviewer, provider: provider, status: .done,
            summary: "Its \(rounds) round\(rounds == 1 ? " is" : "s are") done.", holdsAll: step.holds == "all"
        )
    }

    // MARK: Findings

    /// The findings in the fenced JSON list a reviewer ends its reply with
    /// (the last one), each credited to `reviewer`; nil when the reply has no
    /// list, so "found nothing" (`[]`) isn't taken for "didn't answer". A
    /// finding with no comment is left out, a missing severity is "minor",
    /// a missing path is empty, and a line is kept only if it is a whole
    /// number.
    ///
    /// The list ends at the first closing fence that starts a line, so a
    /// comment quoting a fenced snippet (three backticks inside a JSON string,
    /// which can't hold a real newline) doesn't cut it short. A reply that
    /// closes the fence on the same line as the list is read too.
    static func findings(in reply: String, reviewer: String) -> [SessionTranscript.Finding]? {
        guard let start = reply.range(of: "```json", options: .backwards) else { return nil }
        let rest = reply[start.upperBound...]
        guard let end = rest.range(of: "\n```") ?? rest.range(of: "```", options: .backwards),
              let list = (try? JSONSerialization.jsonObject(with: Data(rest[..<end.lowerBound].utf8))) as? [Any] else { return nil }
        return list.compactMap { item in
            guard let object = item as? [String: Any], let comment = object["comment"] as? String else { return nil }
            return SessionTranscript.Finding(
                path: object["path"] as? String ?? "",
                line: lineNumber(object["line"]),
                comment: comment,
                severity: (object["severity"] as? String ?? "minor").lowercased(),
                reviewer: reviewer
            )
        }
    }

    /// A JSON number that is a whole number, not a boolean (which Foundation
    /// also reads as a number) or a fraction.
    private static func lineNumber(_ value: Any?) -> Int? {
        guard let number = value as? NSNumber, CFGetTypeID(number as CFTypeRef) != CFBooleanGetTypeID(),
              number.doubleValue == number.doubleValue.rounded() else { return nil }
        return number.intValue
    }

    /// A finding's severity as written, read whatever its case and the
    /// whitespace around it; nil or empty is "minor". Findings don't all come
    /// through `findings(in:reviewer:)`, which lowercases it.
    static func severity(of finding: SessionTranscript.Finding) -> String {
        let written = (finding.severity ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return written.isEmpty ? "minor" : written
    }

    /// Whether a finding holds the push: any severity but a non-blocking one
    /// (`nonBlockingSeverities`), or any finding at all when the reviewer's
    /// step holds on every finding.
    static func holds(_ finding: SessionTranscript.Finding, holdsAll: Bool) -> Bool {
        holdsAll || !nonBlockingSeverities.contains(severity(of: finding))
    }

    // MARK: A round

    /// Decides a round from its results. The gate is clear when every command
    /// passed and either nothing that holds the push is open or no reviewer
    /// has a round left after this one (`roundsLeft` asks it of every step,
    /// not each reviewer): a reviewer out of rounds can't be asked to look
    /// again, so its findings stop holding the push. Junie counts as a
    /// reviewer here, as Gannin runs it.
    ///
    /// A reviewer is marked `holding` only while its findings are what holds
    /// the push, which they are only while a round is left. When a failed
    /// command alone holds it, the findings are still sent, but a reviewer
    /// that won't look again isn't marked as holding.
    ///
    /// `earlier` are the findings of the rounds before. One that holds the
    /// push, from a reviewer that gave no answer this round, is still open:
    /// that reviewer was asked to check whether it is dealt with and didn't,
    /// so the push stays held rather than clear on a review that didn't
    /// happen. A reviewer that never answered has no such findings, and
    /// doesn't hold the push (`StepResult.Status.failed`).
    ///
    /// `done` is how many rounds each reviewer step has had before this one,
    /// by step id (none for a step not in it). Left out, every reviewer is
    /// taken to have had the rounds before `round`, which is right while no
    /// round has been held without them. A non-empty `dirty` (changes not
    /// committed), an `unchecked` worktree or a `moved` HEAD keeps the round
    /// from clearing, and from being counted for the reviewers. A step that
    /// failed to run (one whose provider this build doesn't know, or whose
    /// specialist wasn't found, included) is counted a round like any other
    /// failed reviewer, so its rounds run out and it stops holding the push.
    /// Running out of rounds never clears a commit nothing has looked at,
    /// though: `reviewedBefore` is whether an earlier round of the check ran a
    /// command or had a reviewer answer, and without it, or a command or answer
    /// in this round, the round is `unreviewed`. A caller that tracks no
    /// history passes `true`, which leaves this rule to the round's own results.
    static func assess(
        _ results: [StepResult], steps: [AgentStep], round: Int, earlier: [Earlier] = [],
        done: [String: Int]? = nil, dirty: [String] = [], unchecked: String? = nil, moved: String? = nil,
        reviewersSkipped: Bool = false, reviewedBefore: Bool = true
    ) -> Verdict {
        func doneBefore(_ step: AgentStep) -> Int { done.map { $0[step.id] ?? 0 } ?? round - 1 }
        let commandsPass = results.filter { $0.kind == .command }.allSatisfy { $0.status == .done }
        let failedOpen = results.filter { $0.kind == .reviewer && $0.status == .failed }.flatMap { result in
            earlier.filter { $0.stepID == result.stepID && holds($0.finding, holdsAll: result.holdsAll) }.map(\.finding)
        }
        let anyHolding = !failedOpen.isEmpty || results.contains { result in result.findings.contains { holds($0, holdsAll: result.holdsAll) } }
        let roundsLeft = steps.contains { !$0.isCommand && doneBefore($0) + 1 < rounds(of: $0) }
        let checked = dirty.isEmpty && unchecked == nil && moved == nil
        // A reviewer that answered this round: not one that failed, sat out its
        // used-up rounds or was left unrun.
        let answered = !reviewersSkipped && results.contains { result in
            result.kind == .reviewer && result.status != .failed
                && steps.first { $0.id == result.stepID }.map { isOwed($0, done: doneBefore($0)) } == true
        }
        let reviewed = reviewedBefore || answered || results.contains { $0.kind == .command }
        let isClear = commandsPass && checked && reviewed && (!anyHolding || !roundsLeft)
        let sitOutResults = results.filter { result in
            result.kind == .reviewer && steps.first { $0.id == result.stepID }.map { !isOwed($0, done: doneBefore($0)) } == true
        }
        let sitOut = sitOutResults.map(\.label)
        // A reviewer that sat out can't look again, so its earlier findings stay
        // as they were. They don't hold the push, but a round that clears with
        // them still open lists them, as for a reviewer that didn't answer.
        var unconfirmed = failedOpen
        if isClear {
            unconfirmed += sitOutResults.flatMap { result in
                earlier.filter { $0.stepID == result.stepID && holds($0.finding, holdsAll: result.holdsAll) }.map(\.finding)
            }
        }
        let answeredSteps = Set(results.filter { result in
            !reviewersSkipped && result.kind == .reviewer && result.status != .failed
                && steps.first { $0.id == result.stepID }.map { isOwed($0, done: doneBefore($0)) } == true
        }.map(\.stepID))
        var results = results
        if !isClear && roundsLeft {
            for index in results.indices where results[index].kind == .reviewer
                && results[index].findings.contains(where: { holds($0, holdsAll: results[index].holdsAll) }) {
                results[index].status = .holding
            }
        }
        // A round held by a failing command or uncommitted changes doesn't use
        // up a reviewer's round (see `Verdict.charged`).
        var charged: [String: Int] = [:]
        for step in steps where !step.isCommand { charged[step.id] = doneBefore(step) }
        if commandsPass && checked {
            for step in steps where !step.isCommand && isOwed(step, done: doneBefore(step)) {
                charged[step.id] = doneBefore(step) + 1
            }
        }
        return Verdict(
            results: results, isClear: isClear, unconfirmed: unconfirmed, sitOut: sitOut, dirty: dirty, unchecked: unchecked,
            moved: moved, unreviewed: commandsPass && checked && !reviewed, reviewersSkipped: reviewersSkipped, reviewed: reviewed, charged: charged, answered: answeredSteps
        )
    }

    // MARK: What the reviewers and the session are told

    /// What a reviewer is asked: to review everything the change has done
    /// since it left `base`, committed or not, without changing anything, and
    /// to end with the JSON list of findings. `persona` goes first, set off by
    /// a blank line (who the reviewer is and its focus; empty when it has
    /// none). Findings from earlier rounds are passed on to be checked, not
    /// raised again.
    static func reviewPrompt(persona: String, base: String, earlier: [SessionTranscript.Finding]) -> String {
        var earlierText = ""
        if !earlier.isEmpty {
            earlierText = "\n\nEarlier rounds found these; check whether each is now dealt with (fixed, or answered in the commits) and leave those out:\n"
                + earlier.map { "- [\($0.severity ?? "minor")] \(place($0)) \($0.comment)" }.joined(separator: "\n")
        }
        let intro = persona.trimmingCharacters(in: .whitespacesAndNewlines)
        return (intro.isEmpty ? "" : intro + "\n\n") + """
            Review the change in this git worktree before it's pushed: everything since it left \(base) (`git diff $(git merge-base HEAD \(base))`), committed or not. Don't change anything. Look for bugs, missed cases, security problems and code that doesn't fit the repo; comment only on what the change touches.\(earlierText)

            End your reply with one fenced ```json block: a list of findings, most important first, each {"path": "<file>", "line": <line in the new file>, "severity": "blocker" | "major" | "minor" | "nit", "comment": "<what's wrong and what to do>"}. Give [] when there's nothing.
            """
    }

    /// What the session is told after a round: whether the push is clear or
    /// held, the commands that failed, any changes not committed, the
    /// reviewers that didn't answer (their
    /// review didn't happen; they hold the push only for findings of theirs
    /// from earlier rounds that nothing has re-checked), the reviewers whose
    /// rounds were used up, the findings that hold it and the rest as
    /// suggestions that need no further round.
    static func message(round: Int, sha: String, verdict: Verdict) -> String {
        let short = String(sha.prefix(7))
        let silent = verdict.results.filter { $0.kind == .reviewer && $0.status == .failed }
        var out = verdict.isClear
            ? "Gannin's local review is clear for \(short) (round \(round))\(silent.isEmpty ? "" : ", though a reviewer didn't answer (below)"): push when you're ready."
            : "Gannin's local review, round \(round), on \(short), holds the push."
        let failed = verdict.results.filter { $0.kind == .command && $0.status == .failed }
            .map { "- `\($0.label)`: \($0.summary)" }
        if !failed.isEmpty {
            out += "\n\nCommands that failed (make them pass):\n" + failed.joined(separator: "\n")
        }
        if let head = verdict.moved {
            out += "\n\nThe worktree's HEAD is \(head.prefix(7)), not \(short), so what was checked isn't the commit you pushed and nothing was cleared or counted. Push again from where HEAD is now."
        }
        if let why = verdict.unchecked {
            out += "\n\nGannin couldn't check whether the worktree has changes that aren't committed (\(why)), so nothing was cleared. Make sure the worktree is there and `git status` works in it, then push again; if it can't, the person running the session can let the push through with Push Anyway."
        }
        if verdict.unreviewed {
            out += "\n\nNothing has checked this commit: no command ran and no reviewer could answer (see below), so it isn't cleared, whatever rounds the reviewers have left. The person running the session can let the push through with Push Anyway."
        }
        if !verdict.dirty.isEmpty {
            out += "\n\nThe worktree has changes that aren't committed:\n" + verdict.dirty.map { "- \($0)" }.joined(separator: "\n")
                + "\nA push sends only what's committed, so nothing was cleared"
                + (verdict.reviewersSkipped ? ", and the reviewers weren't run" : "")
                + ". Commit them, or stash or remove them if they don't belong, then push again. A file a command generated: remove it, or add it to git's local exclude (`.git/info/exclude`; `git rev-parse --git-path info/exclude` names the file in a linked worktree), not to .gitignore, which would put the change in the push. A command that rewrites a tracked file (a formatter, a generator) holds every round: commit what it writes, or the person running the session can let the push through with Push Anyway. An untracked `.DS_Store` or `.claude/settings.local.json`, and `.gannin/`, aren't counted, but one of them that git tracks and that changed is listed above like any other file. Don't commit `.claude/settings.local.json`: Claude Code writes permission rules to it."
        }
        if !silent.isEmpty {
            out += "\n\nReviewers that didn't answer, so their review didn't happen:\n" + silent.map { "- \($0.label): \($0.summary)" }.joined(separator: "\n")
        }
        if !verdict.unconfirmed.isEmpty {
            out += verdict.isClear
                ? "\n\nStill open from an earlier round: the reviewer never answered again to say they are dealt with, and its rounds are used up, so they no longer hold the push; still deal with them:\n"
                : "\n\nStill open from an earlier round, as the reviewer didn't answer this time to say they are dealt with (push again to have it look again):\n"
            out += verdict.unconfirmed.map(line).joined(separator: "\n")
        }
        if !verdict.sitOut.isEmpty {
            out += "\n\nReviewers whose rounds are used up, so none of them looked at this round: " + verdict.sitOut.joined(separator: ", ") + "."
        }
        let findings = verdict.results.flatMap { result in
            result.findings.map { (finding: $0, holds: holds($0, holdsAll: result.holdsAll)) }
        }
        let holding = findings.filter(\.holds).map { line($0.finding) }
        let suggestions = findings.filter { !$0.holds }.map { line($0.finding) }
        if !holding.isEmpty {
            let everyFinding = verdict.results.contains { $0.holdsAll && !$0.findings.isEmpty }
            // Held by a reviewer that will look again, or sent for the last time.
            let heading = verdict.results.contains { $0.status == .holding }
                ? "\(everyFinding ? "Findings that hold the push" : "Blockers and majors") (fix them or say why not, commit, then push again)"
                : "\(everyFinding ? "Findings" : "Blockers and majors") from its last round (its rounds are done, so these no longer hold the push; still deal with them)"
            out += "\n\n\(heading):\n" + holding.joined(separator: "\n")
        }
        if !suggestions.isEmpty {
            out += "\n\nSuggestions (minors and nits; take them or leave them, no need for another round):\n" + suggestions.joined(separator: "\n")
        }
        return out
    }

    /// `path:line`, or the path alone when the finding has no line.
    private static func place(_ finding: SessionTranscript.Finding) -> String {
        finding.line.map { "\(finding.path):\($0)" } ?? finding.path
    }

    private static func line(_ finding: SessionTranscript.Finding) -> String {
        let by = finding.reviewer.map { " (\($0))" } ?? ""
        return "- [\(finding.severity ?? "minor")] \(place(finding)): \(finding.comment)\(by)"
    }
}

extension LocalReview.StepResult {
    /// A result is saved with its session, so a field a build leaves out is read
    /// as its default (done, with no findings), and a kind or status this build
    /// doesn't know as the cautious one (`Kind` and `Status` read an unknown
    /// value as a reviewer and as failed), and neither loses the whole saved
    /// check, which decoding it strictly would.
    nonisolated init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        stepID = try container.decode(String.self, forKey: .stepID)
        label = try container.decode(String.self, forKey: .label)
        kind = (try? container.decode(Kind.self, forKey: .kind)) ?? .reviewer
        provider = try container.decodeIfPresent(String.self, forKey: .provider) ?? ""
        status = (try? container.decode(Status.self, forKey: .status)) ?? .done
        summary = try container.decodeIfPresent(String.self, forKey: .summary) ?? ""
        findings = (try? container.decodeIfPresent([SessionTranscript.Finding].self, forKey: .findings)) ?? []
        holdsAll = try container.decodeIfPresent(Bool.self, forKey: .holdsAll) ?? false
    }
}
