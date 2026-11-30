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
    /// The token of the `gate-request` the round in hand was started for, so
    /// the same request read again isn't run twice. Cleared when a relaunch
    /// finds the round still running, so the request still on disk runs again.
    var requestToken: String?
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
            requestToken: try container.decodeIfPresent(String.self, forKey: .requestToken)
        )
    }

    private enum CodingKeys: String, CodingKey {
        case status, round, sha, results, earlier, overridden, requestToken
    }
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
    /// issue's own session (not a quick change or a scheduled run, which
    /// nobody is there to answer for) whose workflow, as it was when the
    /// session started, has a `local` stage, on this Mac outside a sandbox.
    /// The hook and the reviewers run here, so a session in a sandbox or on a
    /// server isn't gated.
    func gatesPushes(_ session: CodeSession) -> Bool {
        session.canPairReview && !session.hasNoIssue && !session.isQuickChange && session.routineRun == nil
            && !session.isRemote && !session.isSandboxed && !session.localReviewSteps.isEmpty
    }

    /// The hook's `gate-request` file, read with the others: a round on the
    /// commit it names, unless that request was already taken or a round is
    /// running. The agent was told to wait for the running round's message, so
    /// a request seen meanwhile is dropped for good: the file is rewritten by
    /// each push and read again on every hook-file change, so one left
    /// unnoticed would start a round on a commit the agent has since moved
    /// on from.
    func localReviewRequestRead(_ text: String, for id: UUID) {
        guard let session = sessions[id], gatesPushes(session), let request = LocalReviewGate.request(from: text),
              session.localReview?.requestToken != request.token, !(localDroppedTokens[id]?.contains(request.token) ?? false) else { return }
        if localRounds[id] != nil {
            localDroppedTokens[id, default: []].insert(request.token)
            return
        }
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
        let entries = LocalReviewRunner.entries(stages: session.workflow?.local ?? [], specialists: specialists)
        let tag = UUID().uuidString
        let earlier = run.earlier
        let runner = localReviewRunner
        let task = Task {
            let verdict = await LocalReviewRunner.round(worktree: URL(filePath: request.worktree), entries: entries, round: round, earlier: earlier, tagPrefix: tag, run: runner)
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
        // The file is read and written off the main actor. The round stays
        // registered meanwhile, so a request arriving now is dropped, not run.
        let problem = verdict.isClear ? await Self.record(clear: request.sha, in: Self.directory(for: id)) : nil
        guard var run = current() else { return end() }
        run.results = verdict.results
        run.earlier += verdict.results.flatMap(\.findings)
        run.status = verdict.isClear ? .clear : .holding
        var message = LocalReview.message(round: round, sha: request.sha, verdict: verdict)
        if let problem {
            // The hook would go on holding the push, whatever the message says.
            run.status = .holding
            message += "\n\nGannin couldn't record that this commit is clear (\(problem)), so the push is still held."
        }
        update(id) { $0.localReview = run }
        end()
        Self.remove(requests: (localDroppedTokens[id] ?? []).union([request.token]), in: Self.directory(for: id))
        deliver(message, to: id)
    }

    /// Lets `sha` through the gate: the hook reads it from `gate-clear` in the
    /// session's folder, one commit per line. Nil when it did, else why it
    /// couldn't. A file that can't be read is an error, not an empty list:
    /// rewriting it from nothing would take the earlier commits back out.
    nonisolated private static func record(clear sha: String, in directory: URL) async -> String? {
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

    /// Removes the `gate-request` file if it holds one of `tokens`, the
    /// requests a finished round took or dropped, so reading the file again
    /// can't start a round on them. A request written since is left.
    nonisolated private static func remove(requests tokens: Set<String>, in directory: URL) {
        Task.detached { removeRequests(tokens, in: directory) }
    }

    /// The synchronous part of `remove(requests:in:)`. The file is moved
    /// aside before it is read: reading it and then removing it by name could
    /// remove a request the hook wrote in between, which nobody would run.
    nonisolated static func removeRequests(_ tokens: Set<String>, in directory: URL) {
        let manager = FileManager.default
        let file = directory.appending(path: LocalReviewGate.requestFile)
        let aside = directory.appending(path: "\(LocalReviewGate.requestFile).taken-\(UUID().uuidString)")
        guard (try? manager.moveItem(at: file, to: aside)) != nil else { return }
        defer { try? manager.removeItem(at: aside) }
        guard let text = try? String(contentsOf: aside, encoding: .utf8), let token = LocalReviewGate.request(from: text)?.token, !tokens.contains(token) else { return }
        // Not one of these: put it back. Moving fails when the hook has written
        // a newer request meanwhile, which then stands.
        try? manager.moveItem(at: aside, to: file)
    }

    /// Lets the commit the review last held through without waiting for it,
    /// and stops a round still running on it. The file is written off the
    /// main actor, so the check shows clear a moment later.
    func pushAnyway(_ id: UUID) {
        guard let session = sessions[id], gatesPushes(session), let held = session.localReview, let sha = held.sha else { return }
        cancelLocalReview(id)
        Task {
            let problem = await Self.record(clear: sha, in: Self.directory(for: id))
            // Gone while it wrote, or a round for a newer commit has started.
            guard var run = sessions[id]?.localReview, run.sha == sha else { return }
            if let problem {
                deliver("Gannin couldn't let \(sha.prefix(7)) through (\(problem)), so the push is still held.", to: id)
                return
            }
            run.status = .clear
            run.overridden = true
            update(id) { $0.localReview = run }
            deliver("Gannin is letting \(sha.prefix(7)) through without waiting for its local review: push when you're ready.", to: id)
        }
    }

    /// Stops a round in progress, and the reviewers it started. The check is
    /// left idle with the round not counted (`LocalReviewRun.interrupt`), and
    /// the requests the round took or dropped are removed from `gate-request`,
    /// so a relaunch can't start a round on one of them. Returns the commit
    /// the round was for, nil if none was running.
    @discardableResult
    func cancelLocalReview(_ id: UUID) -> String? {
        guard let round = localRounds.removeValue(forKey: id) else { return nil }
        round.task.cancel()
        for script in LocalReviewRunner.cancelScripts(entries: round.entries, tagPrefix: round.tag) {
            Task.detached { _ = ScriptRunner.run(script, place: .local) }
        }
        var sha: String?
        if var run = sessions[id]?.localReview, run.status == .running {
            sha = run.sha
            var tokens = localDroppedTokens[id] ?? []
            if let token = run.requestToken { tokens.insert(token) }
            Self.remove(requests: tokens, in: Self.directory(for: id))
            run.interrupt()
            update(id) { $0.localReview = run }
        }
        return sha
    }
}
