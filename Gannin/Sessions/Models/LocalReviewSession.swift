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
    /// The last `gate-request` token taken, so one read again after a
    /// relaunch isn't run twice.
    var requestToken: String?
}

extension CodeSession {
    /// The steps of the local review its workflow names; none without one.
    var localReviewSteps: [AgentStep] { (workflow?.local ?? []).flatMap(\.steps) }
}

/// A round in progress, kept so a stop can reach what it started.
struct LocalRoundInProgress {
    let task: Task<Void, Never>
    let entries: [LocalReviewRunner.Entry]
    let tag: String
}

extension SessionStore {
    /// Whether the session's pushes wait for its workflow's local review: an
    /// issue's own session whose workflow has a `local` stage, on this Mac
    /// outside a sandbox. The hook and the reviewers run here, so a session in
    /// a sandbox or on a server isn't gated.
    func gatesPushes(_ session: CodeSession) -> Bool {
        session.canPairReview && !session.isRemote && !session.isSandboxed && !session.localReviewSteps.isEmpty
    }

    /// The hook's `gate-request` file, read with the others: a round on the
    /// commit it names, unless that request was already taken or a round is
    /// running (its message answers this push too).
    func localReviewRequestRead(_ text: String, for id: UUID) {
        guard let session = sessions[id], gatesPushes(session), let request = LocalReviewGate.request(from: text),
              session.localReview?.requestToken != request.token, localRounds[id] == nil else { return }
        startLocalRound(id, request)
    }

    private func startLocalRound(_ id: UUID, _ request: LocalReviewGate.Request) {
        guard let session = sessions[id] else { return }
        var run = session.localReview ?? LocalReviewRun()
        // A commit let through ends the check; the next push starts another.
        if run.status == .clear {
            run.round = 0
            run.earlier = []
            run.overridden = false
        }
        let round = run.round + 1
        run.status = .running
        run.round = round
        run.sha = request.sha
        run.results = []
        run.requestToken = request.token
        update(id) { $0.localReview = run }

        let setup = session.harnessRepo.map { HarnessConfig(repo: $0) }
        let specialists = setup.map { self.specialists(org: session.org, setup: $0) } ?? [:]
        let entries = session.localReviewSteps.map { LocalReviewRunner.Entry(step: $0, participant: LocalReviewRunner.participant(for: $0, specialists: specialists)) }
        let tag = UUID().uuidString
        let earlier = run.earlier
        let runner = localReviewRunner
        let task = Task {
            let verdict = await LocalReviewRunner.round(worktree: URL(filePath: request.worktree), entries: entries, round: round, earlier: earlier, tagPrefix: tag, run: runner)
            finishLocalRound(id, request: request, round: round, verdict: verdict)
        }
        localRounds[id] = LocalRoundInProgress(task: task, entries: entries, tag: tag)
    }

    private func finishLocalRound(_ id: UUID, request: LocalReviewGate.Request, round: Int, verdict: LocalReview.Verdict) {
        // Stopped, or the session removed, while it ran.
        guard var run = sessions[id]?.localReview, run.status == .running, run.requestToken == request.token else { return }
        localRounds[id] = nil
        run.results = verdict.results
        run.earlier += verdict.results.flatMap(\.findings)
        run.status = verdict.isClear ? .clear : .holding
        var message = LocalReview.message(round: round, sha: request.sha, verdict: verdict)
        if verdict.isClear, let problem = allow(request.sha, for: id) {
            // The hook would go on holding the push, whatever the message says.
            run.status = .holding
            message += "\n\nGannin couldn't record that this commit is clear (\(problem)), so the push is still held."
        }
        update(id) { $0.localReview = run }
        deliver(message, to: id)
    }

    /// Lets `sha` through the gate: the hook reads it from `gate-clear` in the
    /// session's folder. Nil when it did, else why it couldn't.
    private func allow(_ sha: String, for id: UUID) -> String? {
        let directory = Self.directory(for: id)
        let file = directory.appending(path: LocalReviewGate.clearFile)
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            let held = (try? String(contentsOf: file, encoding: .utf8)) ?? ""
            try (held + sha + "\n").write(to: file, atomically: true, encoding: .utf8)
            return nil
        } catch {
            return error.localizedDescription
        }
    }

    /// Lets the commit the review last held through without waiting for it,
    /// and stops a round still running on it.
    func pushAnyway(_ id: UUID) {
        guard let session = sessions[id], gatesPushes(session), var run = session.localReview, let sha = run.sha else { return }
        cancelLocalReview(id)
        if let problem = allow(sha, for: id) {
            deliver("Gannin couldn't let \(sha.prefix(7)) through (\(problem)), so the push is still held.", to: id)
            return
        }
        run.status = .clear
        run.overridden = true
        update(id) { $0.localReview = run }
        deliver("Gannin is letting \(sha.prefix(7)) through without waiting for its local review: push when you're ready.", to: id)
    }

    /// Stops a round in progress, and the reviewers it started. The session's
    /// check is left idle, so the next push asks again.
    func cancelLocalReview(_ id: UUID) {
        guard let round = localRounds.removeValue(forKey: id) else { return }
        round.task.cancel()
        for script in LocalReviewRunner.cancelScripts(entries: round.entries, tagPrefix: round.tag) {
            Task.detached { _ = ScriptRunner.run(script, place: .local) }
        }
        if var run = sessions[id]?.localReview, run.status == .running {
            run.status = .idle
            update(id) { $0.localReview = run }
        }
    }
}
