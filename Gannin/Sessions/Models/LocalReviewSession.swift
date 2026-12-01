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
    /// What the check's earlier rounds found, handed to the reviewers of the
    /// next one to check rather than raise again.
    var earlier: [SessionTranscript.Finding] = []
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
            earlier: try container.decodeIfPresent([SessionTranscript.Finding].self, forKey: .earlier) ?? [],
            overridden: try container.decodeIfPresent(Bool.self, forKey: .overridden) ?? false,
            requestToken: try container.decodeIfPresent(String.self, forKey: .requestToken),
            owedMessage: try container.decodeIfPresent(String.self, forKey: .owedMessage),
            stepRounds: try container.decodeIfPresent([String: Int].self, forKey: .stepRounds) ?? [:],
            roundTag: try container.decodeIfPresent(String.self, forKey: .roundTag),
            elsewhere: try? container.decodeIfPresent(ElsewherePush.self, forKey: .elsewhere)
        )
    }

    private enum CodingKeys: String, CodingKey {
        case status, round, sha, results, earlier, overridden, requestToken, owedMessage, stepRounds, roundTag, elsewhere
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
    /// on from. A request for a directory outside the session's worktree isn't
    /// run either: the round would review and clear another repository's
    /// commit.
    func localReviewRequestRead(_ text: String, for id: UUID) {
        guard let session = sessions[id], gatesPushes(session), let request = LocalReviewGate.request(from: text),
              session.localReview?.requestToken != request.token, !(localDroppedTokens[id]?.contains(request.token) ?? false) else { return }
        if localRounds[id] != nil {
            localDroppedTokens[id, default: []].insert(request.token)
            return
        }
        guard let root = Self.worktree(for: session), Self.isWithin(request.worktree, root) else {
            localDroppedTokens[id, default: []].insert(request.token)
            Self.removeRequestFile(inBackground: Self.directory(for: id))
            // Kept with the session, so the panel can offer Push Anyway for it:
            // the agent may not be able to push from inside the worktree.
            var run = session.localReview ?? LocalReviewRun()
            run.elsewhere = LocalReviewRun.ElsewherePush(directory: request.worktree, sha: request.sha)
            update(id) { $0.localReview = run }
            let path = Self.worktreePath(for: session)
            tellLocalReview("Gannin's local review only covers this session's worktree, \(path). That push ran in \(request.worktree), so nothing was reviewed and it is still held. Push from inside \(path) (cd into it, or use git -C with its path).", to: id)
            return
        }
        startLocalRound(id, request)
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
        }
        let round = run.round + 1
        let tag = UUID().uuidString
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

        let setup = session.harnessRepo.map { HarnessConfig(repo: $0) }
        let specialists = setup.map { self.specialists(org: session.org, setup: $0) } ?? [:]
        let entries = LocalReviewRunner.entries(stages: session.workflow?.local ?? [], specialists: specialists)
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
                stopped.status = .clear
                stopped.round = round
                stopped.results = verdict.results
                update(id) { $0.localReview = stopped }
                tellLocalReview("Gannin's local review had cleared \(request.sha.prefix(7)) when it was stopped, so the push goes through: push when you're ready.", to: id)
            }
            return end()
        }
        run.results = verdict.results
        run.earlier += verdict.results.flatMap(\.findings)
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
        update(id) { $0.localReview = run }
        // Whatever request is in the file now was written while this round ran,
        // by an agent told to wait for this message: its next push will write
        // a new one. Removing it before the round is over means a read of it
        // still under way is dropped, not run.
        await Self.removeRequestFile(in: directory)
        end()
        tellLocalReview(message, to: id)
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
        cancelLocalReview(id)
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
            cancelLocalReview(id)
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
    /// a request left in it. Returns the commit the round was for, nil if none
    /// was running.
    @discardableResult
    func cancelLocalReview(_ id: UUID) -> String? {
        guard let round = localRounds.removeValue(forKey: id) else { return nil }
        round.task.cancel()
        let cancel = localReviewCancel
        for script in LocalReviewRunner.cancelScripts(entries: round.entries, tagPrefix: round.tag) {
            Task.detached { cancel(script) }
        }
        var sha: String?
        if var run = sessions[id]?.localReview, run.status == .running {
            sha = run.sha
            Self.removeRequestFile(inBackground: Self.directory(for: id))
            run.interrupt()
            update(id) { $0.localReview = run }
        }
        return sha
    }

    /// Kills the processes of every round under way, as the app quits. Each
    /// command and reviewer runs in a process group of its own (`GroupedRun`),
    /// which quitting doesn't end: left alone they would run on until their
    /// time limit, beside the round that runs again at the next launch. The
    /// rounds stay `running`, as saved, so that launch runs them again. A
    /// process left when Gannin crashed or was killed is not stopped by this,
    /// and runs to its time limit.
    func stopLocalRoundsForQuit() {
        let cancel = localReviewCancel
        for round in localRounds.values {
            for script in LocalReviewRunner.cancelScripts(entries: round.entries, tagPrefix: round.tag) { cancel(script) }
        }
    }
}
