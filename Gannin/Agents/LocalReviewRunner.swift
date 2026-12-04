import Foundation

/// Runs one round of a workflow's local review (`LocalReview`) on this Mac,
/// on the session's worktree, and decides it. The round's stages run one
/// after another and the steps of a stage side by side, as `AgentStage`
/// says; a reviewer with no round left sits it out.
///
/// - A command runs in the worktree and passes on exit status 0. It runs as
///   a process group, stopped whole when it runs past `Limits.command` or
///   the round is stopped.
/// - A Claude Code reviewer is `claude -p` run in a throwaway copy of the
///   worktree (`ClaudeCodeProvider.reviewScript`), so whatever it changes is
///   discarded. Its reply ends with the findings as a fenced JSON list.
/// - A Junie reviewer is run by `ExtraReviewer.junie`, in a throwaway copy
///   too, as pair review's extra reviewers are.
///
/// Nothing here knows about sessions: the worktree, the steps and the way a
/// script is run are passed in, so a test can answer for them.
enum LocalReviewRunner {
    typealias Runner = ExtraReviewer.Runner

    /// Runs a script on this Mac, as pair review's extra reviewers do.
    static let onThisMac: Runner = { script in
        await Task.detached { ScriptRunner.run(script, place: .local) }.value
    }

    /// How long a command step may run before it is stopped.
    static let commandTimeout: TimeInterval = 15 * 60

    /// How long each kind of step may run. A step's script stops its own
    /// run at its limit; `grace` is how much longer the round waits for the
    /// script after that before giving up on it, so a hung one can't hold
    /// the round. Junie keeps its own (`ExtraReviewer.review`).
    struct Limits: Sendable {
        var command: TimeInterval = LocalReviewRunner.commandTimeout
        var reviewer: TimeInterval = ClaudeCodeProvider.reviewTimeout
        var grace: TimeInterval = ExtraReviewer.grace
        /// How long the scripts that read the worktree's state (`prepareScript`,
        /// `statusScript`) may take before the round gives up on them. A round
        /// whose check timed out reads as unchecked, so nothing is cleared.
        var check: TimeInterval = 60
    }

    /// Who a reviewer step is: its name in a message (never a personal
    /// specialist's title, see `participant`), what it is told about
    /// itself, and how it runs.
    nonisolated struct Participant: Codable, Sendable, Hashable {
        var label: String
        /// Who the reviewer is and its focus, ending in a blank line; empty
        /// when it has neither.
        var persona: String
        var model: String?
        var provider: ProviderID
        /// The provider the step names, when this build doesn't know it (a
        /// newer Gannin's). Such a step doesn't run.
        var unknownProvider: String? = nil
        /// The specialist the step names, when none by that name was found:
        /// the name has changed or been removed, or the harness isn't loaded.
        /// Resolved as it is, the step would run without the specialist's
        /// persona, and as a different provider if the specialist set one, so
        /// such a step doesn't run: it is a failed reviewer, counted a round
        /// like any other, so a specialist that never turns up can't hold
        /// every push for good.
        var missingSpecialist: String? = nil
    }

    /// Whether `step` is a reviewer that can run: not a command, and on a
    /// provider this build knows, the step's own or else its specialist's.
    /// This is the one answer to "is there a reviewer" that the session's
    /// brief, start script, settings and Activity pane use, and it resolves the
    /// provider as a round does (`participant`). A specialist that isn't found
    /// leaves the step's own provider (Claude Code if it names none): the round
    /// then fails it and counts it, so it still stands in for the second agent.
    static func canRun(_ step: AgentStep, specialists: [String: HarnessSpecialist]) -> Bool {
        !step.isCommand && participant(for: step, specialists: specialists).unknownProvider == nil
    }

    /// A step with who runs it.
    struct Entry: Sendable {
        var step: AgentStep
        var participant: Participant
        /// Which of the workflow's local stages it is in, counted from 0.
        var stage: Int
    }

    /// The steps of `stages` (a workflow's local stages, in order) with who
    /// runs each, as `round` takes them. A step in `known` (by step id) is who
    /// it was resolved as in an earlier round of the same check, and is kept:
    /// looking the specialist up again could give another label or provider
    /// (the specialist was renamed, or the harness's index isn't loaded yet).
    static func entries(
        stages: [AgentStage], specialists: [String: HarnessSpecialist], known: [String: Participant] = [:], settingsModel: String? = SessionStore.model
    ) -> [Entry] {
        stages.enumerated().flatMap { index, stage in
            stage.steps.map { step in
                Entry(step: step, participant: known[step.id] ?? participant(for: step, specialists: specialists, settingsModel: settingsModel), stage: index)
            }
        }
    }

    /// The step as a reviewer: its specialist (the team's or the person's)
    /// from `specialists`, by lower-cased name, else just what the step says.
    /// A step names its own provider, model and focus before its
    /// specialist's; an empty model is no model. A Claude Code reviewer
    /// with no model from either takes `settingsModel`, the one picked in
    /// Settings › General.
    static func participant(for step: AgentStep, specialists: [String: HarnessSpecialist], settingsModel: String? = SessionStore.model) -> Participant {
        let specialist = step.specialist.flatMap { specialists[$0.lowercased()] }
        let named = (step.provider ?? specialist?.provider).flatMap { $0.trimmingCharacters(in: .whitespaces).isEmpty ? nil : $0 }
        let known = ProviderID(name: named)
        let provider = known ?? .claudeCode
        let persona: String
        if let specialist {
            persona = specialist.instructions(focus: step.focus) + "\n\n"
        } else if let focus = HarnessSpecialist.focus(step: step.focus, specialist: nil) {
            persona = "Your focus: \(focus)\n\n"
        } else {
            persona = ""
        }
        let model = [step.model, specialist?.model].lazy.compactMap { $0?.trimmingCharacters(in: .whitespaces) }.first { !$0.isEmpty }
        // The label is in the message sent to the session's agent, which
        // writes PR text, so a personal specialist is never named in it.
        let personal = step.namesPersonalSpecialist || specialist?.isPersonal == true
        let wanted = step.specialist?.trimmingCharacters(in: .whitespaces)
        return Participant(
            label: personal ? "Reviewer" : specialist?.title ?? step.specialist ?? (known == nil ? named : nil) ?? (provider == .junie ? provider.title : "Gannin's reviewer"),
            persona: persona,
            model: model ?? (provider == .claudeCode ? settingsModel : nil),
            provider: provider,
            unknownProvider: known == nil ? named : nil,
            missingSpecialist: specialist == nil && !step.isCommand && !(wanted ?? "").isEmpty ? wanted : nil
        )
    }

    // MARK: A round

    /// Runs round `round` (counted from 1) of the entries' steps on
    /// `worktree` and decides it. `earlier` are the findings of the rounds
    /// before, which each reviewer is asked to check rather than raise
    /// again. `tagPrefix` names the runs so `cancelScripts` can stop them.
    ///
    /// The stages run in order. A stage still runs after a command in an
    /// earlier one failed: the round reports every step, and the failed
    /// command holds the push whatever comes after it. Once the task is
    /// cancelled, steps not yet started are reported as stopped, not run.
    ///
    /// `done` is how many rounds each reviewer step has had before this one,
    /// by step id (`LocalReview.assess`); left out, every reviewer is taken to
    /// have had the rounds before `round`. Stopping the task stops what the
    /// steps started (their cancel scripts run), so the round returns soon
    /// after and its steps read "Stopped.".
    ///
    /// `sha` is the commit the hook asked about. The round judges the
    /// worktree as it stands, so it is held, counting nothing, if HEAD isn't
    /// `sha` when the round begins (then nothing is run at all) or when it
    /// ends (`LocalReview.Verdict.moved`): the agent or the user committed,
    /// amended or reset meanwhile, or a request left by an earlier launch
    /// outlived its commit.
    ///
    /// A worktree with changes that aren't committed when the round began (any
    /// changed file, or an untracked one git doesn't ignore, bar the files the
    /// tools write: `isToolFile`), or tracked files changed by the time it
    /// ends, keeps the round from clearing (`LocalReview.Verdict.dirty`): the
    /// commit asked about is what a push sends. A round that begins that way
    /// doesn't run its reviewers (they can take a long time, on a worktree
    /// that will hold the push whatever they say) and adds no
    /// findings; its commands still run. So does a round whose worktree
    /// couldn't be checked (`Verdict.unchecked`): `git status` failed, the
    /// script printed no all-clear marker (it never ran, or its shell ended
    /// early), or it ran past `Limits.check`.
    ///
    /// `reviewedBefore` is whether an earlier round of the check ran a command
    /// or had a reviewer answer (`LocalReview.assess`).
    static func round(
        worktree: URL, sha: String, entries: [Entry], round: Int, done: [String: Int]? = nil, earlier: [LocalReview.Earlier], tagPrefix: String,
        reviewedBefore: Bool = true, limits: Limits = Limits(), run: @escaping Runner = LocalReviewRunner.onThisMac
    ) async -> LocalReview.Verdict {
        let prepared = await ExtraReviewer.run(prepareScript(worktree: worktree, tagPrefix: tagPrefix), limit: limits.check, with: run)
        let base = base(in: prepared?.output ?? "")
        let stop = stopFile(tagPrefix: tagPrefix)
        let startChanges = changed(in: prepared?.output ?? "")
        var startUnchecked = problem(in: prepared)
        let startHead = head(in: prepared?.output ?? "")
        if startUnchecked == nil, startHead == nil { startUnchecked = "HEAD couldn't be read" }
        func doneBefore(_ step: AgentStep) -> Int { done.map { $0[step.id] ?? 0 } ?? round - 1 }
        if let startHead, !same(startHead, sha) {
            _ = await run(#"rm -rf \#(roundFolder(tagPrefix: tagPrefix))"# + "\n")
            return LocalReview.assess(
                [], steps: entries.map(\.step), round: round, earlier: earlier,
                done: done ?? Dictionary(uniqueKeysWithValues: entries.map { ($0.step.id, round - 1) }), moved: startHead, reviewersSkipped: true,
                reviewedBefore: reviewedBefore
            )
        }
        let skipReason: String? = !startChanges.isEmpty ? "the worktree has changes that aren't committed"
            : startUnchecked != nil ? "the worktree couldn't be checked" : nil
        var results: [Int: LocalReview.StepResult] = [:]
        for stage in Set(entries.map(\.stage)).sorted() {
            let indices = entries.indices.filter { entries[$0].stage == stage }
            if Task.isCancelled {
                for index in indices { results[index] = stopped(entries[index]) }
                continue
            }
            await withTaskGroup(of: (Int, LocalReview.StepResult).self) { group in
                for index in indices {
                    let entry = entries[index]
                    let cancel = cancelScript(entry: entry, index: index, tagPrefix: tagPrefix)
                    let stepDone = doneBefore(entry.step)
                    group.addTask {
                        if Task.isCancelled { return (index, await stopped(entry)) }
                        // Stopping the round stops the process the step started,
                        // not only the wait for it.
                        let result = await withTaskCancellationHandler {
                            await runStep(entry, worktree: worktree, base: base, done: stepDone, earlier: earlier.map(\.finding), skipReason: skipReason, tag: "\(tagPrefix)-\(index)", stopFile: stop, limits: limits, run: run)
                        } onCancel: {
                            if let cancel { Task.detached { _ = await run(cancel) } }
                        }
                        return (index, result)
                    }
                }
                for await (index, result) in group { results[index] = result }
            }
        }
        let finished = await ExtraReviewer.run(statusScript(worktree: worktree), limit: limits.check, with: run)
        _ = await run(#"rm -rf \#(roundFolder(tagPrefix: tagPrefix))"# + "\n")
        var dirty = startChanges
        // At the end only tracked files count: a command that rewrote one means
        // the commit isn't what passed. An untracked file it wrote isn't
        // pushed, so this round can clear; the next round's start holds on it
        // until it is committed or excluded (the message says so).
        for path in changed(in: finished?.output ?? "") where !path.hasPrefix("??") && !dirty.contains(path) { dirty.append(path) }
        var endUnchecked = problem(in: finished)
        let endHead = head(in: finished?.output ?? "")
        if endUnchecked == nil, endHead == nil { endUnchecked = "HEAD couldn't be read" }
        return LocalReview.assess(
            entries.indices.compactMap { results[$0] }, steps: entries.map(\.step), round: round, earlier: earlier,
            done: done ?? Dictionary(uniqueKeysWithValues: entries.map { ($0.step.id, round - 1) }), dirty: Array(dirty.prefix(maxChanged)),
            unchecked: startUnchecked ?? endUnchecked, moved: endHead.flatMap { same($0, sha) ? nil : $0 }, reviewersSkipped: skipReason != nil,
            reviewedBefore: reviewedBefore
        )
    }

    /// Whether two commit ids are the same, whatever the case.
    private static func same(_ a: String, _ b: String) -> Bool {
        a.trimmingCharacters(in: .whitespaces).lowercased() == b.trimmingCharacters(in: .whitespaces).lowercased()
    }

    /// Scripts that stop the runs `round` started, the commands and the
    /// reviewers and everything they started, and keep any step that
    /// hasn't started yet from starting.
    static func cancelScripts(entries: [Entry], tagPrefix: String) -> [String] {
        entries.enumerated().compactMap { index, entry in cancelScript(entry: entry, index: index, tagPrefix: tagPrefix) }
    }

    /// The script that stops one step's run, nil for a step that never runs.
    /// It marks the round stopped, so the order the scripts run in doesn't
    /// matter; only while the round runs, so a stop that comes after it leaves
    /// nothing behind.
    private static func cancelScript(entry: Entry, index: Int, tagPrefix: String) -> String? {
        let mark = "[ -d \(roundFolder(tagPrefix: tagPrefix)) ] && touch \(stopFile(tagPrefix: tagPrefix))\n"
        let tag = "\(tagPrefix)-\(index)"
        if entry.step.isCommand { return mark + commandCancelScript(tag: tag) }
        guard entry.participant.unknownProvider == nil else { return nil }
        switch entry.participant.provider {
        case .junie: return mark + ExtraReviewer.junie.cancelScript(tag: tag)
        case .claudeCode: return mark + ClaudeCodeProvider.reviewCancelScript(tag: tag)
        }
    }

    /// A script that stops what a round `tagPrefix` started and left running
    /// when Gannin died, and removes its folders (`GroupedRun.recoveryScript`).
    static func recoveryScript(tagPrefix: String) -> String {
        GroupedRun.recoveryScript(tagPrefix: tagPrefix)
    }

    // MARK: The base branch

    /// Marks the line `prepareScript` prints the base branch on, so nothing
    /// else the login shell prints can be taken for it.
    nonisolated static let baseMarker = "gannin-base: "

    /// A bash script that makes the round's folder (where a stop is marked,
    /// `stopFile`), prints the commit HEAD is at and the worktree's changes
    /// (`headLines`, `changedLines`) and then, after `baseMarker`, what the
    /// change is measured from: the default branch of `origin`, else
    /// `origin/main`, else `origin/master`, whichever exists first.
    static func prepareScript(worktree: URL, tagPrefix: String) -> String {
        [
            "r=\(roundFolder(tagPrefix: tagPrefix))",
            // A stop left by a round that died with the app.
            #"rm -rf "$r""#,
            #"mkdir -m 700 "$r""#,
            "cd \(SessionScript.quoted(worktree.path)) || { printf '\\n%s%s\\n' \(SessionScript.quoted(uncheckedMarker)) \"the worktree isn't there\"; exit 0; }",
            headLines,
            changedLines,
            "head=$(git symbolic-ref --quiet --short refs/remotes/origin/HEAD 2>/dev/null)",
            "for b in $head origin/main origin/master; do",
            #"  if git rev-parse --verify --quiet "$b^{commit}" >/dev/null 2>&1; then printf '\n%s%s\n' \#(SessionScript.quoted(baseMarker)) "$b"; exit 0; fi"#,
            "done",
        ].joined(separator: "\n") + "\n"
    }

    /// Marks the lines that list the changes in the worktree that aren't
    /// committed (`git status --porcelain`: changed tracked files and
    /// untracked ones that aren't ignored).
    nonisolated static let changedMarker = "gannin-changed: "

    /// Marks the line that says the worktree's changes couldn't be read.
    nonisolated static let uncheckedMarker = "gannin-unchecked: "

    /// Marks the line that says `git status` was read and its changes (none, or
    /// those listed after `changedMarker`) are all of them. Only this line
    /// says a worktree is clean: a script that printed nothing (it never ran,
    /// or its shell ended early) must not read as one.
    nonisolated static let statusMarker = "gannin-status: "

    /// Marks the line that prints the commit HEAD was at when the script ran.
    nonisolated static let headMarker = "gannin-head: "

    /// How many changes are kept, to say which they are.
    nonisolated static let maxChanged = 20

    /// How many changes the script lists at most, once the files the tools
    /// write are left out. More than that and the worktree reads as unchecked:
    /// a cut-off list could leave out the file that matters.
    private static let maxStatusLines = 500

    /// Shell lines that print the commit HEAD is at after `headMarker`, or
    /// `uncheckedMarker` if it can't be read.
    private static var headLines: String {
        [
            #"if h=$(git rev-parse --verify --quiet HEAD 2>/dev/null) && [ -n "$h" ]; then"#,
            #"  printf '\n%s%s\n' \#(SessionScript.quoted(headMarker)) "$h""#,
            "else",
            #"  printf '\n%s%s\n' \#(SessionScript.quoted(uncheckedMarker)) "HEAD couldn't be read""#,
            "fi",
        ].joined(separator: "\n")
    }

    /// Shell lines that print the changes `git status` reports, each after
    /// `changedMarker`, and then `statusMarker`, or `uncheckedMarker` and why
    /// if it can't tell: a status that failed must not read as a clean
    /// worktree. Untracked files are listed one by one (a folder holding only
    /// a file a tool wrote would otherwise show as the folder), and a
    /// submodule's own uncommitted or untracked content is left out
    /// (`--ignore-submodules=dirty`): it can't be committed from here, so it
    /// would hold every push for good, while a submodule at a new commit is
    /// still shown. `--no-optional-locks` keeps it from taking the index lock
    /// while the agent runs git. The untracked files the tools write
    /// (`isToolFile`) are dropped before the list is counted, so a great many
    /// `.DS_Store` files can't push a real change past the limit.
    private static var changedLines: String {
        let tools = #"^\?\? "?(.*/)?(\.DS_Store|\.claude/settings\.local\.json)"?$"#
        return [
            #"if out=$(git --no-optional-locks status --porcelain --untracked-files=all --ignore-submodules=dirty 2>/dev/null); then"#,
            #"  out=$(printf '%s\n' "$out" | grep -v -E '\#(tools)')"#,
            #"  n=$(printf '%s\n' "$out" | grep -c .)"#,
            #"  if [ "$n" -gt \#(maxStatusLines) ]; then"#,
            #"    printf '\n%s%s\n' \#(SessionScript.quoted(uncheckedMarker)) "more than \#(maxStatusLines) files have changes""#,
            "  else",
            #"    printf '%s\n' "$out" | while IFS= read -r l; do [ -n "$l" ] && printf '\n%s%s\n' \#(SessionScript.quoted(changedMarker)) "$l"; done"#,
            #"    printf '\n%s%s\n' \#(SessionScript.quoted(statusMarker)) ok"#,
            "  fi",
            "else",
            #"  printf '\n%s%s\n' \#(SessionScript.quoted(uncheckedMarker)) "git status failed""#,
            "fi",
        ].joined(separator: "\n")
    }

    /// A bash script that prints the commit HEAD is at and the worktree's
    /// uncommitted changes as `prepareScript` does, once the round's steps are
    /// over: the steps could have changed them.
    static func statusScript(worktree: URL) -> String {
        "cd \(SessionScript.quoted(worktree.path)) 2>/dev/null || { printf '\\n%s%s\\n' \(SessionScript.quoted(uncheckedMarker)) \"the worktree isn't there\"; exit 0; }\n" + headLines + "\n" + changedLines + "\n"
    }

    /// Whether a change as `git status --porcelain` writes it is a file the
    /// tools write on their own, which nobody means to commit: an untracked
    /// `.DS_Store` (the Finder writes them, and a repository seldom ignores
    /// it) or `.claude/settings.local.json` (Claude Code writes it when a
    /// permission is allowed for good, which would put a permission rule in
    /// the push if the agent committed it). A tracked one that changed is a
    /// change like any other. Gannin's own `.gannin/` is kept out by
    /// `info/exclude`, so it never shows.
    static func isToolFile(_ change: String) -> Bool {
        guard change.hasPrefix("?? ") else { return false }
        let path = change.dropFirst(3).trimmingCharacters(in: CharacterSet(charactersIn: "\" "))
        return path == ".DS_Store" || path.hasSuffix("/.DS_Store") || path == ".claude/settings.local.json" || path.hasSuffix("/.claude/settings.local.json")
    }

    /// The changes listed in what `prepareScript` or `statusScript` printed,
    /// as `git status --porcelain` wrote them (such as `M a.swift`, `?? b`),
    /// without the marker and without the files the tools write
    /// (`isToolFile`).
    static func changed(in output: String) -> [String] {
        output.split(whereSeparator: \.isNewline).filter { $0.hasPrefix(changedMarker) }
            .map { $0.dropFirst(changedMarker.count).trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty && !isToolFile($0) }
    }

    /// Why the worktree couldn't be checked, when what `prepareScript` or
    /// `statusScript` printed says so.
    static func unchecked(in output: String) -> String? {
        output.split(whereSeparator: \.isNewline).first { $0.hasPrefix(uncheckedMarker) }
            .map { $0.dropFirst(uncheckedMarker.count).trimmingCharacters(in: .whitespaces) }
    }

    /// Why a run of `prepareScript` or `statusScript` didn't read the worktree,
    /// nil when it did (it printed `statusMarker`): the script's own reason,
    /// that it timed out (`result` is nil), or that it printed no all-clear
    /// (the runner couldn't start it, or its shell ended early).
    static func problem(in result: ExtraReviewer.Result?) -> String? {
        guard let result else { return "git didn't answer in time" }
        if let why = unchecked(in: result.output) { return why }
        if result.output.split(whereSeparator: \.isNewline).contains(where: { $0.hasPrefix(statusMarker + "ok") }) { return nil }
        let error = result.error.trimmingCharacters(in: .whitespacesAndNewlines)
        return error.isEmpty ? "the check printed nothing" : error
    }

    /// The commit HEAD was at, in what `prepareScript` or `statusScript`
    /// printed (its last `headMarker` line), nil if it printed none.
    static func head(in output: String) -> String? {
        output.split(whereSeparator: \.isNewline).last { $0.hasPrefix(headMarker) }
            .map { $0.dropFirst(headMarker.count).trimmingCharacters(in: .whitespaces) }
            .flatMap { $0.isEmpty ? nil : $0 }
    }

    /// The base branch in what `prepareScript` printed: its last
    /// `baseMarker` line, else `origin/main`.
    static func base(in output: String) -> String {
        let named = output.split(whereSeparator: \.isNewline).last { $0.hasPrefix(baseMarker) }
            .map { $0.dropFirst(baseMarker.count).trimmingCharacters(in: .whitespaces) }
        guard let named, !named.isEmpty, !named.contains(where: \.isWhitespace) else { return "origin/main" }
        return named
    }

    // MARK: A step

    private static func runStep(
        _ entry: Entry, worktree: URL, base: String, done: Int, earlier: [SessionTranscript.Finding], skipReason: String?, tag: String, stopFile: String,
        limits: Limits, run: @escaping Runner
    ) async -> LocalReview.StepResult {
        let step = entry.step, participant = entry.participant
        if let command = step.command, step.isCommand {
            return await runCommand(step, command: command, worktree: worktree, tag: tag, stopFile: stopFile, limits: limits, run: run)
        }
        // Not run, and not a failure either: it has no findings to confirm.
        if let skipReason {
            return LocalReview.StepResult(
                stepID: step.id, label: participant.label, kind: .reviewer, provider: participant.unknownProvider ?? participant.provider.title,
                status: .done, summary: "Not run: \(skipReason).", holdsAll: step.holds == "all"
            )
        }
        if let name = participant.unknownProvider {
            return failed(step, participant, "\(name) isn't a provider this Gannin knows, so it didn't run.")
        }
        if let name = participant.missingSpecialist {
            return failed(step, participant, "No specialist named \(name) was found in the team's harness (it may have been renamed or removed, or the harness isn't loaded), so this reviewer didn't run.")
        }
        guard LocalReview.isOwed(step, done: done) else {
            return LocalReview.sittingOut(step, label: participant.label, provider: participant.provider.title)
        }
        let prompt = LocalReview.reviewPrompt(persona: participant.persona, base: base, earlier: earlier)
        switch participant.provider {
        case .junie:
            // Junie's script can't see the round's stop, so it's checked first.
            let guarded: Runner = { script in await run("[ -e \(stopFile) ] && exit \(GroupedRun.stoppedStatus)\n" + script) }
            switch await ExtraReviewer.junie.review(folder: worktree, prompt: prompt, tag: tag, run: guarded) {
            case .findings(let findings):
                return reviewed(step, participant, findings: findings.map { finding in
                    var credited = finding
                    credited.reviewer = participant.label
                    return credited
                })
            case .failed(let why, _):
                return failed(step, participant, Task.isCancelled ? "Stopped." : why)
            }
        case .claudeCode:
            let script = ClaudeCodeProvider.reviewScript(folder: worktree, prompt: prompt, model: participant.model, tag: tag, timeout: limits.reviewer, stopFile: stopFile)
            let limit = limits.reviewer + TimeInterval(GroupedRun.killGrace) + limits.grace
            guard let result = await ExtraReviewer.run(script, limit: limit, with: run) else {
                // The script didn't stop it: stop it from outside.
                Task { _ = await run(ClaudeCodeProvider.reviewCancelScript(tag: tag)) }
                return failed(step, participant, "Took too long, so it was stopped.")
            }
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

    private static func runCommand(_ step: AgentStep, command: String, worktree: URL, tag: String, stopFile: String, limits: Limits, run: @escaping Runner) async -> LocalReview.StepResult {
        let started = Date.now
        let script = commandScript(command, in: worktree, tag: tag, timeout: limits.command, stopFile: stopFile)
        let result = await ExtraReviewer.run(script, limit: limits.command + TimeInterval(GroupedRun.killGrace) + limits.grace, with: run)
        let seconds = Int(Date.now.timeIntervalSince(started))
        func outcome(_ status: LocalReview.StepResult.Status, _ summary: String) -> LocalReview.StepResult {
            LocalReview.StepResult(stepID: step.id, label: command, kind: .command, provider: "Command", status: status, summary: summary)
        }
        guard let result else {
            // The script didn't stop it: stop it from outside.
            Task { _ = await run(commandCancelScript(tag: tag)) }
            return outcome(.failed, "Timed out after \(duration(limits.command)).")
        }
        let tail = (result.output.isEmpty ? result.error : result.output)
            .split(separator: "\n", omittingEmptySubsequences: false)
            .suffix(25).joined(separator: "\n")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        // The command's own error output is in its output, so what the
        // script wrote to standard error is the script's.
        if result.status == ExtraReviewer.timedOut && result.error.contains("timed out") {
            return outcome(.failed, "Timed out after \(duration(limits.command))" + (tail.isEmpty ? "." : ":\n\(tail)"))
        }
        if result.status == GroupedRun.stoppedStatus && result.error.contains("stopped") {
            return outcome(.failed, "Stopped.")
        }
        if result.status == 0 { return outcome(.done, "Passed in \(seconds)s.") }
        return outcome(.failed, tail.isEmpty ? "Failed after \(seconds)s." : "Failed after \(seconds)s:\n\(tail)")
    }

    private static func stopped(_ entry: Entry) -> LocalReview.StepResult {
        if let command = entry.step.command, entry.step.isCommand {
            return LocalReview.StepResult(stepID: entry.step.id, label: command, kind: .command, provider: "Command", status: .failed, summary: "Stopped.")
        }
        return failed(entry.step, entry.participant, "Stopped.")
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
            stepID: step.id, label: participant.label, kind: .reviewer, provider: participant.unknownProvider ?? participant.provider.title, status: .failed,
            summary: why, holdsAll: step.holds == "all"
        )
    }

    /// "15 minutes", or "1 second" for a limit that isn't whole minutes.
    static func duration(_ seconds: TimeInterval) -> String {
        let whole = Int(seconds)
        if whole >= 60, whole % 60 == 0 { return "\(whole / 60) minute\(whole == 60 ? "" : "s")" }
        return "\(whole) second\(whole == 1 ? "" : "s")"
    }

    // MARK: Scripts

    /// A bash script that runs `command` with bash in `folder`, its error
    /// output joined to its output, and ends with the command's exit status
    /// and the last lines of its output. The command runs as a process
    /// group (`GroupedRun`), stopped after `timeout` seconds (exit
    /// `ExtraReviewer.timedOut`, "timed out" on standard error) or by
    /// `commandCancelScript` or `stopFile` (exit `GroupedRun.stoppedStatus`,
    /// "stopped"). Its output goes to a file, so a child it leaves running
    /// can't hold the script's output open.
    static func commandScript(_ command: String, in folder: URL, tag: String, timeout: TimeInterval = LocalReviewRunner.commandTimeout, stopFile: String? = nil) -> String {
        let lines: [String] = GroupedRun.opening(folder: commandFolder(tag: tag), stopFile: stopFile) + [
            "cd \(SessionScript.quoted(folder.path)) || { echo \"The worktree isn't there\" >&2; exit 1; }",
            // In a file, so nothing in it can change the rest of the script.
            "printf %s \(Data(command.utf8).base64EncodedString()) | base64 -d > \"$d/command\"",
        ] + GroupedRun.running(#"bash "$d/command" </dev/null >"$d/out" 2>&1"#, timeout: timeout) + [
            #"tail -n 25 "$d/out""#,
            "stopped && { echo stopped >&2; exit \(GroupedRun.stoppedStatus); }",
            #"[ -e "$d/timedout" ] && { echo 'timed out' >&2; exit \#(ExtraReviewer.timedOut); }"#,
            "exit $status",
        ]
        return lines.joined(separator: "\n") + "\n"
    }

    /// A bash script that stops the command `commandScript(tag:)` runs, and
    /// everything it started. It does nothing once the command has ended.
    static func commandCancelScript(tag: String) -> String {
        GroupedRun.cancelScript(folder: commandFolder(tag: tag))
    }

    private static func commandFolder(tag: String) -> String {
        GroupedRun.folder("command", tag: tag)
    }

    /// The round's folder, which holds only the mark that it was stopped,
    /// as a shell word.
    private static func roundFolder(tagPrefix: String) -> String {
        GroupedRun.folder("local-review", tag: tagPrefix)
    }

    /// The file whose presence says the round was stopped, as a shell word.
    static func stopFile(tagPrefix: String) -> String {
        #""${TMPDIR:-/tmp}/gannin-local-review.\#(WorktreeCopy.safeName(tagPrefix))/stop""#
    }
}
