import Foundation

/// Runs one round of a workflow's local review (`LocalReview`) on this Mac,
/// in the session's worktree: every step still owed a round at once, then the
/// round's verdict.
///
/// - A command runs in the worktree and passes on exit status 0.
/// - A Claude Code reviewer is `claude -p` run in the worktree itself with
///   read-only tools and the editing tools disallowed, given the review prompt
///   on standard input. Its reply ends with the findings as a fenced JSON list.
/// - A Junie reviewer is run by `ExtraReviewer.junie`, in a throwaway copy of
///   the worktree as pair review's extra reviewers are.
///
/// Nothing here knows about sessions: the worktree, the steps and the way a
/// script is run are passed in, so a test can answer for them. A round is
/// asked for by whatever holds the push (a later change).
enum LocalReviewRunner {
    typealias Runner = ExtraReviewer.Runner

    /// Runs a script on this Mac, as pair review's extra reviewers do.
    static let onThisMac: Runner = { script in
        await Task.detached { ScriptRunner.run(script, place: .local) }.value
    }

    /// Who a reviewer step is: its name in a message, what it is told about
    /// itself, and how it runs.
    struct Participant: Sendable, Equatable {
        var label: String
        /// Who the reviewer is and its focus, ending in a blank line; empty
        /// when it has neither.
        var persona: String
        var model: String?
        var provider: ProviderID
    }

    /// A step with who runs it.
    struct Entry: Sendable {
        var step: AgentStep
        var participant: Participant
    }

    /// The step as a reviewer: its specialist (the team's or the person's)
    /// from `specialists`, by lower-cased name, else just what the step says.
    /// A step names its own provider, model and focus before its
    /// specialist's.
    static func participant(for step: AgentStep, specialists: [String: HarnessSpecialist]) -> Participant {
        let specialist = step.specialist.flatMap { specialists[$0.lowercased()] }
        let provider = ProviderID(name: step.provider ?? specialist?.provider) ?? .claudeCode
        let persona: String
        if let specialist {
            persona = specialist.instructions(focus: step.focus) + "\n\n"
        } else if let focus = HarnessSpecialist.focus(step: step.focus, specialist: nil) {
            persona = "Your focus: \(focus)\n\n"
        } else {
            persona = ""
        }
        return Participant(
            label: specialist?.title ?? step.specialist ?? (provider == .junie ? provider.title : "Gannin's reviewer"),
            persona: persona,
            model: (step.model ?? specialist?.model).flatMap { $0.isEmpty ? nil : $0 },
            provider: provider
        )
    }

    // MARK: A round

    /// Runs round `round` (counted from 1) of the entries' steps on `worktree`
    /// and decides it. `earlier` are the findings of the rounds before, which
    /// each reviewer is asked to check rather than raise again. `tagPrefix`
    /// names the runs so `cancelScripts` can stop them.
    static func round(worktree: URL, entries: [Entry], round: Int, earlier: [SessionTranscript.Finding], tagPrefix: String, run: @escaping Runner = LocalReviewRunner.onThisMac) async -> LocalReview.Verdict {
        let base = await baseBranch(of: worktree, run: run)
        var results: [Int: LocalReview.StepResult] = [:]
        await withTaskGroup(of: (Int, LocalReview.StepResult).self) { group in
            for (index, entry) in entries.enumerated() {
                group.addTask {
                    let result = await runStep(entry, worktree: worktree, base: base, round: round, earlier: earlier, tag: "\(tagPrefix)-\(index)", run: run)
                    return (index, result)
                }
            }
            for await (index, result) in group { results[index] = result }
        }
        return LocalReview.assess(entries.indices.compactMap { results[$0] }, steps: entries.map(\.step), round: round)
    }

    /// Scripts that stop the runs `round` started, the reviewers and
    /// everything they started. A command is left to finish.
    static func cancelScripts(entries: [Entry], tagPrefix: String) -> [String] {
        entries.enumerated().compactMap { index, entry in
            guard !entry.step.isCommand else { return nil }
            let tag = "\(tagPrefix)-\(index)"
            switch entry.participant.provider {
            case .junie: return ExtraReviewer.junie.cancelScript(tag: tag)
            case .claudeCode: return ClaudeCodeProvider.reviewCancelScript(tag: tag)
            }
        }
    }

    /// What the change is measured from: the default branch of `origin`, else
    /// `origin/main`.
    static func baseBranch(of worktree: URL, run: Runner) async -> String {
        let result = await run("git -C \(SessionScript.quoted(worktree.path)) symbolic-ref --short refs/remotes/origin/HEAD 2>/dev/null\n")
        let name = result.output.trimmingCharacters(in: .whitespacesAndNewlines)
        return result.status == 0 && !name.isEmpty ? name : "origin/main"
    }

    private static func runStep(_ entry: Entry, worktree: URL, base: String, round: Int, earlier: [SessionTranscript.Finding], tag: String, run: @escaping Runner) async -> LocalReview.StepResult {
        let step = entry.step, participant = entry.participant
        if let command = step.command, step.isCommand {
            return await runCommand(step, command: command, worktree: worktree, run: run)
        }
        guard LocalReview.isOwedRound(step, round: round) else {
            return LocalReview.sittingOut(step, label: participant.label, provider: participant.provider.title)
        }
        let prompt = LocalReview.reviewPrompt(persona: participant.persona, base: base, earlier: earlier)
        switch participant.provider {
        case .junie:
            switch await ExtraReviewer.junie.review(folder: worktree, prompt: prompt, tag: tag, run: run) {
            case .findings(let findings):
                return reviewed(step, participant, findings: findings.map { finding in
                    var credited = finding
                    credited.reviewer = participant.label
                    return credited
                })
            case .failed(let why, _):
                return failed(step, participant, why)
            }
        case .claudeCode:
            let result = await run(ClaudeCodeProvider.reviewScript(folder: worktree, prompt: prompt, model: participant.model, tag: tag))
            switch result.status {
            case 0:
                guard let findings = LocalReview.findings(in: result.output, reviewer: participant.label) else {
                    return failed(step, participant, "Gave no list of findings.")
                }
                return reviewed(step, participant, findings: findings)
            case 127:
                return failed(step, participant, result.error.isEmpty ? "Claude Code isn't installed on this Mac." : result.error)
            case ExtraReviewer.timedOut:
                return failed(step, participant, "Took too long, so it was stopped.")
            case ClaudeCodeProvider.reviewStopped:
                return failed(step, participant, "Stopped.")
            default:
                let why = result.error.trimmingCharacters(in: .whitespacesAndNewlines)
                return failed(step, participant, why.isEmpty ? "Claude failed (exit \(result.status))." : why)
            }
        }
    }

    private static func runCommand(_ step: AgentStep, command: String, worktree: URL, run: Runner) async -> LocalReview.StepResult {
        let started = Date.now
        let result = await run(commandScript(command, in: worktree))
        let seconds = Int(Date.now.timeIntervalSince(started))
        let passed = result.status == 0
        let tail = (result.output.isEmpty ? result.error : result.output)
            .split(separator: "\n", omittingEmptySubsequences: false)
            .suffix(25).joined(separator: "\n")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return LocalReview.StepResult(
            stepID: step.id, label: command, kind: .command, provider: "Command", status: passed ? .done : .failed,
            summary: passed ? "Passed in \(seconds)s." : (tail.isEmpty ? "Failed after \(seconds)s." : "Failed after \(seconds)s:\n\(tail)")
        )
    }

    private static func reviewed(_ step: AgentStep, _ participant: Participant, findings: [SessionTranscript.Finding]) -> LocalReview.StepResult {
        LocalReview.StepResult(
            stepID: step.id, label: participant.label, kind: .reviewer, provider: participant.provider.title, status: .done,
            summary: findings.isEmpty ? "Found nothing." : "\(findings.count) finding\(findings.count == 1 ? "" : "s").",
            findings: findings, holdsAll: step.holds == "all"
        )
    }

    private static func failed(_ step: AgentStep, _ participant: Participant, _ why: String) -> LocalReview.StepResult {
        LocalReview.StepResult(
            stepID: step.id, label: participant.label, kind: .reviewer, provider: participant.provider.title, status: .failed,
            summary: why, holdsAll: step.holds == "all"
        )
    }

    // MARK: Scripts

    /// A bash script that runs `command` in `folder`, its error output joined
    /// to its output, and ends with the command's exit status. The command
    /// is on lines of its own, so a comment in it can't swallow the rest.
    static func commandScript(_ command: String, in folder: URL) -> String {
        [
            "cd \(SessionScript.quoted(folder.path)) || { echo \"The worktree isn't there\" >&2; exit 1; }",
            "(",
            command,
            ") 2>&1",
        ].joined(separator: "\n") + "\n"
    }

}
