import Foundation

/// A session's local review as kept with it: where its checks on the work
/// before a push stand. It is nil until the gate first holds a push.
nonisolated struct LocalReviewRun: Codable, Hashable, Sendable {
    enum Status: String, Codable, Sendable {
        /// No round is running: none yet, or one that was stopped.
        case idle
        case running
        /// The last round held the push: its findings, or a command that
        /// failed, are with the session.
        case holding
        /// The last commit it reviewed was let through, by the review or by
        /// Push Anyway.
        case clear

        /// A status a newer build wrote reads as idle: the next push asks again.
        nonisolated init(from decoder: Decoder) throws {
            self = Self(rawValue: try decoder.singleValueContainer().decode(String.self)) ?? .idle
        }
    }

    var status: Status = .idle
    /// The round of the check in hand, from 1. Counted again from 1 once a
    /// commit has been let through.
    var round = 0
    /// The commit last asked about.
    var sha: String?
    /// The last round's results, for the panel.
    var results: [LocalReview.StepResult] = []
    /// What the check's earlier rounds found, with the step that raised each,
    /// handed to the reviewers of the next one to check rather than raise again.
    var earlier: [LocalReview.Earlier] = []
    /// Who each reviewer step was resolved as (its label, persona, model and
    /// provider) in the check's first round that found its specialist, by step
    /// id. Kept for the rest of the check: looking a specialist up again could
    /// give a step another label or provider. Cleared once a commit has been
    /// let through, so the next check starts from the workflow as it is then.
    var participants: [String: LocalReviewRunner.Participant] = [:]
    /// The last commit was let through by Push Anyway, not by the review.
    var overridden = false
    /// The token of the `gate-request` the round in hand was started for, so
    /// the same request read again isn't run twice. Cleared when a relaunch
    /// finds the round still running, so the request still on disk runs again.
    var requestToken: String?
    /// What the local review has said to the agent that hasn't been sent: it
    /// was waiting for a round's message, or told its round was stopped, and
    /// claude was busy, not running, or the app quit first. Kept here, not
    /// only in memory (`SessionStore.pendingPrompts`), so none of that is
    /// lost; cleared once it is sent, and when a new round starts, whose
    /// message replaces it.
    var owedMessage: String?
    /// How many rounds each reviewer step has had in this check, by step id
    /// (`LocalReview.Verdict.charged`). Counted again from nothing once a
    /// commit has been let through.
    var stepRounds: [String: Int] = [:]
    /// The tag the round in hand runs under, which names its folders in the
    /// temporary folder. Kept so a round whose scripts outlived a crash can
    /// be found and stopped at the next launch.
    var roundTag: String?
    /// A push held that ran outside the session's worktree, which nothing was
    /// reviewed for. Push Anyway is the way out of it. Replaced by the next
    /// such request and cleared when it is let through; a round in the worktree
    /// doesn't clear it, because that round doesn't decide this push (a harness
    /// session's plan is pushed from the harness root, then its code from the
    /// worktree).
    var elsewhere: ElsewherePush?

    /// A push held in a directory that isn't the session's worktree.
    struct ElsewherePush: Codable, Hashable, Sendable {
        var directory: String
        var sha: String
    }
}

extension LocalReviewRun {
    /// Takes back a round that never finished (it was stopped, or the app
    /// quit): the check is idle, and the round isn't counted. Counting it
    /// would run the reviewers' rounds out sooner, and `LocalReview.assess`
    /// lets a reviewer with no round left stop holding, so a commit could be
    /// let through with its findings still open, or with no review at all.
    mutating func interrupt() {
        status = .idle
        round = max(round - 1, 0)
        roundTag = nil
    }

    /// Every key is optional, so a build that adds a field still reads what an
    /// older one saved instead of losing the whole review.
    nonisolated init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.init(
            status: try container.decodeIfPresent(Status.self, forKey: .status) ?? .idle,
            round: try container.decodeIfPresent(Int.self, forKey: .round) ?? 0,
            sha: try container.decodeIfPresent(String.self, forKey: .sha),
            results: try container.decodeIfPresent([LocalReview.StepResult].self, forKey: .results) ?? [],
            earlier: (try? container.decodeIfPresent([LocalReview.Earlier].self, forKey: .earlier)) ?? [],
            participants: (try? container.decodeIfPresent([String: LocalReviewRunner.Participant].self, forKey: .participants)) ?? [:],
            overridden: try container.decodeIfPresent(Bool.self, forKey: .overridden) ?? false,
            requestToken: try container.decodeIfPresent(String.self, forKey: .requestToken),
            owedMessage: try container.decodeIfPresent(String.self, forKey: .owedMessage),
            stepRounds: try container.decodeIfPresent([String: Int].self, forKey: .stepRounds) ?? [:],
            roundTag: try container.decodeIfPresent(String.self, forKey: .roundTag),
            elsewhere: try? container.decodeIfPresent(ElsewherePush.self, forKey: .elsewhere)
        )
    }

    private enum CodingKeys: String, CodingKey {
        case status, round, sha, results, earlier, participants, overridden, requestToken, owedMessage, stepRounds, roundTag, elsewhere
    }
}

extension CodeSession {
    /// The steps of the local review its workflow names; none without one.
    var localReviewSteps: [AgentStep] { (workflow?.local ?? []).flatMap(\.steps) }

    /// Whether any of them is a reviewer, rather than a command: only a
    /// reviewer takes the place of the pair review's second agent.
    var localReviewHasReviewer: Bool { localReviewSteps.contains { !$0.isCommand } }

    /// Whether the session should have its pushes wait for its workflow's local
    /// review: an issue's own session (not a quick change or a scheduled run,
    /// which nobody is there to answer for) whose workflow, as it was when the
    /// session started, has a `local` stage, on this Mac outside a sandbox.
    /// The hook and the reviewers run here, so a session in a sandbox or on a
    /// server isn't gated. It reads only the session, so it can be asked
    /// before the start script and settings are written.
    var wantsGate: Bool {
        canPairReview && !hasNoIssue && !isQuickChange && routineRun == nil
            && !isRemote && !isSandboxed && !localReviewSteps.isEmpty
    }

    /// Whether the gate's reviewers will take the place of pair review's
    /// second agent in this session, known from the start: the
    /// `ready-for-review` script isn't written for it, and its brief doesn't
    /// ask for it.
    var gateReplacesPairReview: Bool { wantsGate && localReviewHasReviewer }
}

/// A round in progress, kept so a stop can reach what it started.
struct LocalRoundInProgress {
    let task: Task<Void, Never>
    let entries: [LocalReviewRunner.Entry]
    let tag: String
}

extension SessionStore {
    /// Whether the session should have its pushes wait for its workflow's local
    /// review (`CodeSession.wantsGate`). This decides what goes in the
    /// settings claude is started with; `gatesPushes` is whether it was.
    func wantsGate(_ session: CodeSession) -> Bool { session.wantsGate }

    /// Whether the session's pushes wait for the local review now: it wants
    /// the gate and its claude was started with the hook. A session that
    /// started without it (a routine's, handed back to you while claude runs)
    /// isn't gated until claude is started again, and is told so by nothing.
    func gatesPushes(_ session: CodeSession) -> Bool {
        session.gateInstalled == true && wantsGate(session)
    }

    /// Whether the gate's reviewers stand in for pair review's second agent.
    /// A local stage of commands alone gates pushes but looks at nothing the
    /// way a reviewer does, so the session keeps its pair review.
    func replacesPairReview(_ session: CodeSession) -> Bool {
        gatesPushes(session) && session.localReviewHasReviewer
    }

    /// The hook's `gate-request` file, read with the others: a round on the
    /// commit it names, unless that request was already taken or a round is
    /// running. The agent was told to wait for the running round's message, so
    /// a request seen meanwhile is dropped for good: the file is rewritten by
    /// each push and read again on every hook-file change, so one left
    /// unnoticed would start a round on a commit the agent has since moved
    /// on from. The request's directory is taken to its repository's top
    /// level first (`repositoryTop`), which is where the round runs: a push
    /// from a subdirectory is the repository's push, and a folder that isn't a
    /// repository of its own (a harness issue's folder) is the enclosing
    /// repository's. A repository that isn't the session's worktree or inside
    /// it isn't run: the round would review and clear another repository's
    /// commit. That holds while a round runs too, and the push is recorded and
    /// answered like any other from elsewhere.
    func localReviewRequestRead(_ text: String, for id: UUID) {
        guard let session = sessions[id], gatesPushes(session), let request = LocalReviewGate.request(from: text),
              session.localReview?.requestToken != request.token, !(localDroppedTokens[id]?.contains(request.token) ?? false) else { return }
        // Seen from now on: the file is read again on every change while the
        // repository is looked up, and a request is never run twice.
        localDroppedTokens[id, default: []].insert(request.token)
        if let immediately = localReviewTopImmediately {
            localReviewRequestResolved(id, request, top: immediately(request.worktree))
            return
        }
        Task {
            let top = await Self.repositoryTop(of: request.worktree)
            localReviewRequestResolved(id, request, top: top)
        }
    }

    /// A repository's top level, as git gives it.
    struct RepositoryTop: Equatable, Sendable {
        var path: String
        /// False when `path` is the folder asked about, which isn't in a
        /// repository (or isn't there).
        var isRepository: Bool
    }

    /// The top level of the repository `directory` is in (`git rev-parse
    /// --show-toplevel`), off the main actor. A folder that isn't in one
    /// answers with itself.
    nonisolated static func repositoryTop(of directory: String) async -> RepositoryTop {
        await Task.detached {
            let process = Process()
            process.executableURL = URL(filePath: "/usr/bin/env")
            process.arguments = ["git", "rev-parse", "--show-toplevel"]
            process.currentDirectoryURL = URL(filePath: directory, directoryHint: .isDirectory)
            process.environment = ProcessInfo.processInfo.environment.merging(["GIT_OPTIONAL_LOCKS": "0"]) { $1 }
            let output = Pipe()
            process.standardOutput = output
            process.standardError = FileHandle.nullDevice
            do { try process.run() } catch { return RepositoryTop(path: directory, isRepository: false) }
            let data = output.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            let top = String(decoding: data, as: UTF8.self).trimmingCharacters(in: .newlines)
            guard process.terminationStatus == 0, !top.isEmpty else { return RepositoryTop(path: directory, isRepository: false) }
            return RepositoryTop(path: top, isRepository: true)
        }.value
    }

    /// Decides a request once its repository is known: a round on it, nothing
    /// if one is running (the agent was told to wait for its message), or a
    /// push held from elsewhere.
    private func localReviewRequestResolved(_ id: UUID, _ request: LocalReviewGate.Request, top: RepositoryTop) {
        guard let session = sessions[id], gatesPushes(session) else { return }
        guard let root = Self.worktree(for: session), Self.isWithin(top.path, root) else {
            Self.removeRequestFile(inBackground: Self.directory(for: id))
            // Kept with the session, so the panel can offer Push Anyway for it:
            // the agent may not be able to push from inside the worktree.
            let held = LocalReviewRun.ElsewherePush(directory: top.path, sha: request.sha)
            let path = Self.worktreePath(for: session)
            let text = "Gannin's local review only covers this session's worktree, \(path). That push ran in \(top.path), so nothing was reviewed and it is still held. If you can push from inside \(path) (cd into it, or use git -C with its path), do that. If you can't (a plan pushed from the harness root, say), wait: the person running the session can let it through with Push Anyway in the session's Local review panel. Don't push it again meanwhile."
            update(id) { session in
                var run = session.localReview ?? LocalReviewRun()
                run.elsewhere = held
                run.owedMessage = [run.owedMessage, text].compactMap { $0 }.joined(separator: "\n\n")
                session.localReview = run
            }
            sendOwed(text, to: id)
            return
        }
        if localRounds[id] != nil { return }
        startLocalRound(id, LocalReviewGate.Request(token: request.token, worktree: top.path, sha: request.sha))
    }

    /// Says `text` to the agent, which is already in the check's
    /// `owedMessage` (put there in the same update as whatever made it owed,
    /// so a quit between the two can't lose it): now if claude is waiting for
    /// a prompt, and then it is no longer owed; else when claude is next ready.
    func sendOwed(_ text: String, to id: UUID) {
        if isRunning(id), state(id) == .idle {
            update(id) { session in
                let owed = session.localReview?.owedMessage
                session.localReview?.owedMessage = Self.removing(text, from: owed)
            }
            submit(text, to: id)
        } else {
            pendingPrompts[id] = [pendingPrompts[id], text].compactMap { $0 }.joined(separator: "\n\n")
        }
    }

    /// `owed` without `text`, nil when nothing is left.
    private static func removing(_ text: String, from owed: String?) -> String? {
        guard let owed else { return nil }
        let rest = owed.replacingOccurrences(of: text, with: "").trimmingCharacters(in: .whitespacesAndNewlines)
        return rest.isEmpty ? nil : rest
    }

    /// Says `text` to the agent now if claude is waiting for a prompt, else
    /// keeps it with the session (`LocalReviewRun.owedMessage`) and sends it
    /// when claude is next ready, which can be after a relaunch.
    func tellLocalReview(_ text: String, to id: UUID) {
        if isRunning(id), state(id) == .idle {
            submit(text, to: id)
        } else {
            queueLocalReview(text, for: id)
        }
    }

    /// Keeps `text` for the agent's next prompt, in memory and with the session.
    func queueLocalReview(_ text: String, for id: UUID) {
        pendingPrompts[id] = [pendingPrompts[id], text].compactMap { $0 }.joined(separator: "\n\n")
        update(id) { session in
            var run = session.localReview ?? LocalReviewRun()
            run.owedMessage = [run.owedMessage, text].compactMap { $0 }.joined(separator: "\n\n")
            session.localReview = run
        }
    }

    /// Takes back what the review owes the agent but hasn't sent: a new round
    /// is about to say something that replaces it (the agent pushed again, so
    /// it is not waiting on what was queued).
    private func forgetOwedMessage(of id: UUID, in run: inout LocalReviewRun) {
        guard let owed = run.owedMessage else { return }
        run.owedMessage = nil
        guard let pending = pendingPrompts[id] else { return }
        let rest = pending.replacingOccurrences(of: owed, with: "").trimmingCharacters(in: .whitespacesAndNewlines)
        pendingPrompts[id] = rest.isEmpty ? nil : rest
    }

    /// Whether `path` is `folder` or inside it, symbolic links followed (the
    /// hook reports the directory as the shell has it).
    static func isWithin(_ path: String, _ folder: URL) -> Bool {
        let base = folder.resolvingSymlinksInPath().standardizedFileURL.path
        let given = URL(filePath: path).resolvingSymlinksInPath().standardizedFileURL.path
        return given == base || given.hasPrefix(base + "/")
    }

    private func startLocalRound(_ id: UUID, _ request: LocalReviewGate.Request) {
        guard let session = sessions[id] else { return }
        var run = session.localReview ?? LocalReviewRun()
        // A commit let through ends the check; the next push starts another.
        if run.status == .clear {
            run.round = 0
            run.earlier = []
            run.overridden = false
            run.stepRounds = [:]
            run.participants = [:]
        }
        let round = run.round + 1
        let tag = UUID().uuidString
        // Who each reviewer step is is settled the first time its specialist is
        // found and kept for the check (`LocalReviewRun.participants`).
        let setup = session.harnessRepo.map { HarnessConfig(repo: $0) }
        let specialists = setup.map { self.specialists(org: session.org, setup: $0) } ?? [:]
        let entries = LocalReviewRunner.entries(stages: session.workflow?.local ?? [], specialists: specialists, known: run.participants)
        for entry in entries where !entry.step.isCommand && entry.participant.missingSpecialist == nil { run.participants[entry.step.id] = entry.participant }
        run.status = .running
        run.round = round
        run.sha = request.sha
        run.results = []
        run.requestToken = request.token
        run.roundTag = tag
        // The agent pushed, so it isn't waiting on what was queued for it.
        forgetOwedMessage(of: id, in: &run)
        update(id) { $0.localReview = run }
        // Written now, not after the save delay, so the tag a recovery needs is
        // on disk before the round's scripts start (the write is still asynchronous).
        saveNow()

        let earlier = run.earlier
        let done = run.stepRounds
        let runner = localReviewRunner
        // What a crash left running from an earlier round must be gone before
        // this one starts, or its commands run beside the same commands here.
        let recovery = localRecovery
        let task = Task {
            await recovery?.value
            let verdict = await LocalReviewRunner.round(worktree: URL(filePath: request.worktree), entries: entries, round: round, done: done, earlier: earlier, tagPrefix: tag, run: runner)
            await finishLocalRound(id, request: request, round: round, verdict: verdict, tag: tag)
        }
        localRounds[id] = LocalRoundInProgress(task: task, entries: entries, tag: tag)
    }

    private func finishLocalRound(_ id: UUID, request: LocalReviewGate.Request, round: Int, verdict: LocalReview.Verdict, tag: String) async {
        // Whatever happens next, this round is over.
        func end() { if localRounds[id]?.tag == tag { localRounds[id] = nil } }
        // Stopped, or the session removed, while it ran.
        func current() -> LocalReviewRun? {
            guard let run = sessions[id]?.localReview, run.status == .running, run.requestToken == request.token else { return nil }
            return run
        }
        guard current() != nil else { return end() }
        let directory = Self.directory(for: id)
        // The file is read and written off the main actor. The round stays
        // registered meanwhile, so a request arriving now is dropped, not run.
        let record = localReviewRecord
        let problem = verdict.isClear ? await record(request.sha, directory) : nil
        guard var run = current() else {
            // Stopped while the commit was being recorded: the hook reads
            // `gate-clear` and already lets it through, so the check and the
            // agent are told that rather than that it was only stopped.
            if verdict.isClear, problem == nil, var stopped = sessions[id]?.localReview, stopped.status == .idle,
               stopped.requestToken == request.token, stopped.sha == request.sha {
                let text = "Gannin's local review had cleared \(request.sha.prefix(7)) when it was stopped, so the push goes through: push when you're ready."
                stopped.status = .clear
                stopped.round = round
                stopped.results = verdict.results
                // What the stop owed the agent, if it hasn't been sent, said it
                // was only stopped; this replaces it.
                forgetOwedMessage(of: id, in: &stopped)
                stopped.owedMessage = text
                update(id) { $0.localReview = stopped }
                sendOwed(text, to: id)
            }
            return end()
        }
        run.results = verdict.results
        run.earlier += verdict.results.flatMap { result in result.findings.map { LocalReview.Earlier(stepID: result.stepID, finding: $0) } }
        run.stepRounds = verdict.charged
        run.roundTag = nil
        run.status = verdict.isClear ? .clear : .holding
        var message = LocalReview.message(round: round, sha: request.sha, verdict: verdict)
        if let problem {
            // The hook would go on holding the push, whatever the message says.
            run.status = .holding
            message += "\n\nGannin couldn't record that this commit is clear (\(problem)), so the push is still held."
        }
        // The commit is let through now, so a push of it held from elsewhere isn't held any more.
        if run.status == .clear, run.elsewhere?.sha == request.sha { run.elsewhere = nil }
        // Owed in the same update as the status: a quit before the message is
        // sent leaves the check saved with both, not a verdict the agent never
        // hears of.
        run.owedMessage = [run.owedMessage, message].compactMap { $0 }.joined(separator: "\n\n")
        update(id) { $0.localReview = run }
        // Whatever request is in the file now was written while this round ran,
        // by an agent told to wait for this message: its next push will write
        // a new one. Removing it before the round is over means a read of it
        // still under way is dropped, not run.
        await Self.removeRequestFile(in: directory)
        end()
        sendOwed(message, to: id)
    }

    /// Lets `sha` through the gate: the hook reads it from `gate-clear` in the
    /// session's folder, one commit per line. Nil when it did, else why it
    /// couldn't. A file that can't be read is an error, not an empty list:
    /// rewriting it from nothing would take the earlier commits back out.
    nonisolated static func record(clear sha: String, in directory: URL) async -> String? {
        await Task.detached { writeClear(sha, in: directory) }.value
    }

    /// Appends `sha` to `gate-clear`. The session's folder isn't made here:
    /// the hook made it to write its request, and a session removed while this
    /// ran would have its deleted folder made again.
    nonisolated private static func writeClear(_ sha: String, in directory: URL) -> String? {
        let file = directory.appending(path: LocalReviewGate.clearFile)
        do {
            var held = ""
            do {
                held = try String(contentsOf: file, encoding: .utf8)
            } catch let error as CocoaError where error.code == .fileReadNoSuchFile || error.code == .fileNoSuchFile {
                // Nothing has been let through yet.
            }
            try (held + sha + "\n").write(to: file, atomically: true, encoding: .utf8)
            return nil
        } catch {
            return error.localizedDescription
        }
    }

    /// Removes the `gate-request` file, whatever request it holds, once the
    /// work it asked for is over (a round finished or was stopped, or the
    /// request was for somewhere else). The agent has been told what happened
    /// and its next push writes a new one, so a request still in the file is
    /// one nobody should run: it would start a round on a commit the agent has
    /// since moved on from, or that the user just stopped.
    nonisolated static func removeRequestFile(in directory: URL) async {
        await Task.detached { removeRequests(in: directory) }.value
    }

    /// `removeRequestFile(in:)` without waiting for it.
    nonisolated static func removeRequestFile(inBackground directory: URL) {
        Task.detached { removeRequests(in: directory) }
    }

    /// The synchronous part. The file is moved aside and then removed, so a
    /// request the hook writes meanwhile is a new file, not one removed by name
    /// without being seen.
    nonisolated static func removeRequests(in directory: URL) {
        let manager = FileManager.default
        let file = directory.appending(path: LocalReviewGate.requestFile)
        let aside = directory.appending(path: "\(LocalReviewGate.requestFile).taken-\(UUID().uuidString)")
        guard (try? manager.moveItem(at: file, to: aside)) != nil else { return }
        try? manager.removeItem(at: aside)
    }

    /// Lets the commit the review last held through without waiting for it,
    /// and stops a round still running on it. The file is written off the
    /// main actor, so the check shows clear a moment later. Nothing in the app
    /// calls this until the panel's Push Anyway button.
    func pushAnyway(_ id: UUID) {
        guard let session = sessions[id], gatesPushes(session), let held = session.localReview, let sha = held.sha else { return }
        cancelLocalReview(id, notify: false)
        let record = localReviewRecord
        Task {
            let problem = await record(sha, Self.directory(for: id))
            // Gone while it wrote, or a round for a newer commit has started.
            guard sessions[id]?.localReview?.sha == sha else { return }
            if let problem {
                tellLocalReview("Gannin couldn't let \(sha.prefix(7)) through (\(problem)), so the push is still held.", to: id)
                return
            }
            // The agent may have pushed this commit again while it wrote, and
            // a round have started on it: the commit is let through now, so
            // that round has nothing left to decide.
            cancelLocalReview(id, notify: false)
            guard var run = sessions[id]?.localReview else { return }
            run.status = .clear
            run.overridden = true
            if run.elsewhere?.sha == sha { run.elsewhere = nil }
            update(id) { $0.localReview = run }
            tellLocalReview("Gannin is letting \(sha.prefix(7)) through without waiting for its local review: push when you're ready.", to: id)
        }
    }

    /// Lets through a push that was held in a directory outside the session's
    /// worktree (`LocalReviewRun.elsewhere`), which no round reviewed. The
    /// hook reads `gate-clear` by commit, whichever directory it was run in,
    /// so the commit that directory's HEAD was at is written there. Does
    /// nothing if `sha` isn't the held push any more (a newer request
    /// replaced it).
    func pushAnywayElsewhere(_ id: UUID, sha: String) {
        guard let session = sessions[id], gatesPushes(session), let held = session.localReview?.elsewhere, held.sha == sha else { return }
        let record = localReviewRecord
        Task {
            let problem = await record(sha, Self.directory(for: id))
            guard sessions[id]?.localReview?.elsewhere?.sha == sha else { return }
            if let problem {
                tellLocalReview("Gannin couldn't let \(sha.prefix(7)) through (\(problem)), so the push is still held.", to: id)
                return
            }
            update(id) { $0.localReview?.elsewhere = nil }
            tellLocalReview("Gannin is letting \(sha.prefix(7)), pushed from \(held.directory), through without a review: push when you're ready.", to: id)
        }
    }

    /// Stops a round in progress, and the reviewers it started. The check is
    /// left idle with the round not counted (`LocalReviewRun.interrupt`), and
    /// the `gate-request` file is removed, so a relaunch can't start a round on
    /// a request left in it. The agent was told to wait for the round's
    /// message, so it is told the round was stopped (kept with the check, so a
    /// quit doesn't lose it), unless `notify` is false because the caller
    /// sends the agent a message of its own. Returns the commit the round was
    /// for, nil if none was running.
    @discardableResult
    func cancelLocalReview(_ id: UUID, notify: Bool = true) -> String? {
        guard let round = localRounds.removeValue(forKey: id) else { return nil }
        round.task.cancel()
        let cancel = localReviewCancel
        let script = Self.combined(LocalReviewRunner.cancelScripts(entries: round.entries, tagPrefix: round.tag))
        Task.detached { cancel(script) }
        var sha: String?
        if var run = sessions[id]?.localReview, run.status == .running {
            sha = run.sha
            Self.removeRequestFile(inBackground: Self.directory(for: id))
            run.interrupt()
            var told: String?
            if notify, let sha {
                let text = "Gannin stopped its local review of \(sha.prefix(7)). Push again to have it checked."
                run.owedMessage = [run.owedMessage, text].compactMap { $0 }.joined(separator: "\n\n")
                told = text
            }
            update(id) { $0.localReview = run }
            if let told { sendOwed(told, to: id) }
        }
        return sha
    }

    /// Kills the processes of every round under way, as the app quits, with
    /// one script (so one shell is started, not one a step: the shell is a
    /// login one, which is slow, and quitting waits for it). Each command and
    /// reviewer runs in a process group of its own (`GroupedRun`), which
    /// quitting doesn't end: left alone they would run on until their time
    /// limit, beside the round that runs again at the next launch. The rounds
    /// stay `running`, as saved, so that launch runs them again. A process
    /// left when Gannin crashed or was killed is not stopped by this, and runs
    /// to its time limit.
    func stopLocalRoundsForQuit() {
        let scripts = localRounds.values.flatMap { LocalReviewRunner.cancelScripts(entries: $0.entries, tagPrefix: $0.tag) }
        guard !scripts.isEmpty else { return }
        localReviewCancel(Self.combined(scripts))
    }

    /// Scripts that each end in `exit` as one script: each runs in a subshell,
    /// so its `exit` ends it alone and its variables stay its own.
    nonisolated static func combined(_ scripts: [String]) -> String {
        scripts.map { "(\n\($0))\n" }.joined()
    }
}
