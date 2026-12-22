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

    /// What one repository's check has to remember between its rounds. A
    /// harness session's issue folder can hold several repositories, each
    /// pushed on its own, so none of this is shared: a commit let through in
    /// one must not reset, or be counted against, another's check.
    struct RepositoryCheck: Codable, Hashable, Sendable {
        /// The round of the check in hand, from 1.
        var round = 0
        /// What the check's earlier rounds found, with the step that raised
        /// each, handed to the reviewers of the next one to check rather than
        /// raise again.
        var earlier: [LocalReview.Earlier] = []
        /// Who each reviewer step was resolved as (its label, persona, model
        /// and provider) in the check's first round that found its specialist,
        /// by step id. Kept for the rest of the check: looking a specialist up
        /// again could give a step another label or provider.
        var participants: [String: LocalReviewRunner.Participant] = [:]
        /// How many rounds each reviewer step has had in this check, by step id
        /// (`LocalReview.Verdict.charged`).
        var stepRounds: [String: Int] = [:]
        /// Whether a command has run or a reviewer has answered in this check
        /// (`LocalReview.Verdict.reviewed`). Without it no round clears.
        var reviewed = false
        /// The commit `reviewed` is about: a round on another commit starts
        /// it over, so what an earlier commit's round looked at doesn't let a
        /// later one clear that nothing has looked at.
        var reviewedSha: String?
        /// A commit of this check was let through, by the review or by Push
        /// Anyway: the next round starts a new check.
        var finished = false

        init() {}

        /// Every key is optional and a nested value that can't be read is
        /// dropped alone, so a build that changes one still reads the rest.
        nonisolated init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            round = (try? container.decodeIfPresent(Int.self, forKey: .round)) ?? 0
            earlier = container.lossyList(LocalReview.Earlier.self, forKey: .earlier)
            participants = (try? container.decodeIfPresent([String: LossyValue<LocalReviewRunner.Participant>].self, forKey: .participants))?
                .compactMapValues(\.value) ?? [:]
            stepRounds = (try? container.decodeIfPresent([String: Int].self, forKey: .stepRounds)) ?? [:]
            reviewed = (try? container.decodeIfPresent(Bool.self, forKey: .reviewed)) ?? false
            reviewedSha = (try? container.decodeIfPresent(String.self, forKey: .reviewedSha)) ?? nil
            finished = (try? container.decodeIfPresent(Bool.self, forKey: .finished)) ?? false
        }

        private enum CodingKeys: String, CodingKey {
            case round, earlier, participants, stepRounds, reviewed, reviewedSha, finished
        }
    }

    /// One thing the review owes the agent that hasn't been sent. Told apart by
    /// `id`, never by its text: other writers add to what is waiting for the
    /// agent, and matching on text would send one piece twice or keep a stale
    /// one.
    struct Owed: Codable, Hashable, Sendable, Identifiable {
        var id = UUID()
        var text: String
        /// The token of the request this piece answers, nil for one that
        /// answers none (a Push Anyway's note). A piece leaves `owed` by being
        /// sent, or when the round that owns it is stopped or ends in another
        /// way: never because another request's round started.
        var owner: String?
    }

    var status: Status = .idle
    /// The round in hand, from 1, in the repository of `directory`.
    var round = 0
    /// The commit last asked about.
    var sha: String?
    /// The repository top level the last round ran in.
    var directory: String?
    /// The last round's results, for the panel.
    var results: [LocalReview.StepResult] = []
    /// The last commit was let through by Push Anyway, not by the review.
    var overridden = false
    /// The token of the `gate-requests` file the round in hand was started for, so
    /// the same request read again isn't run twice. Cleared when a relaunch
    /// finds the round still running, so the request still on disk runs again.
    var requestToken: String?
    /// What the local review has said to the agent that hasn't been sent: it
    /// was waiting for a round's message, or told its round was stopped, and
    /// claude was busy, not running, or the app quit first. Kept here, not
    /// only in memory, so none of that is lost; each piece is removed once it
    /// is sent or taken back by its owner's stop (`Owed.owner`), and never by
    /// another request's round starting: what is owed may answer another push.
    var owed: [Owed] = []
    /// The tag the round in hand runs under, which names its folders in the
    /// temporary folder. Kept so a round whose scripts outlived a crash can
    /// be found and stopped at the next launch.
    var roundTag: String?
    /// Tags of rounds found interrupted at a launch, whose scripts may still be
    /// running. Kept until a recovery has stopped them, so a second crash
    /// before it finishes doesn't lose them.
    var pendingRecovery: [String] = []
    /// A push held that ran outside the session's worktree, which nothing was
    /// reviewed for. Push Anyway is the way out of it. Replaced by the next
    /// such request and cleared when it is let through; a round in the worktree
    /// doesn't clear it, because that round doesn't decide this push (a harness
    /// session's plan is pushed from the harness root, then its code from the
    /// worktree).
    var elsewhere: ElsewherePush?
    /// Each repository's check, by `key(for:)` of its top level.
    var checks: [String: RepositoryCheck] = [:]

    /// A push held in a directory that isn't the session's worktree.
    struct ElsewherePush: Codable, Hashable, Sendable {
        var directory: String
        var sha: String
    }

    /// What is owed, one piece after another, nil when nothing is.
    var owedMessage: String? { owed.isEmpty ? nil : owed.map(\.text).joined(separator: "\n\n") }

    /// A repository's key in `checks`: its path with symbolic links followed,
    /// as `SessionStore.isWithin` reads it, so one repository reached by two
    /// spellings (`/var` and `/private/var`) has one check.
    static func key(for path: String) -> String {
        URL(filePath: path).resolvingSymlinksInPath().standardizedFileURL.path
    }

    /// The check of the repository at `top`, as it stands (a new one if none).
    func check(for top: String) -> RepositoryCheck { checks[Self.key(for: top)] ?? RepositoryCheck() }
}

/// A value that decodes to nil instead of failing, so one list element or
/// dictionary value that can't be read doesn't lose the others.
nonisolated struct LossyValue<Value: Decodable>: Decodable {
    let value: Value?
    init(from decoder: Decoder) throws { value = try? Value(from: decoder) }
}

extension KeyedDecodingContainer {
    /// The list under `key`, without the elements that can't be read; empty if
    /// the key is missing or isn't a list.
    nonisolated func lossyList<Element: Decodable>(_ element: Element.Type, forKey key: Key) -> [Element] {
        ((try? decodeIfPresent([LossyValue<Element>].self, forKey: key)) ?? nil)?.compactMap(\.value) ?? []
    }
}

extension LocalReviewRun {
    /// Takes back a round that never finished (it was stopped, or the app
    /// quit): the check is idle, and the round isn't counted. Counting it
    /// would run the reviewers' rounds out sooner, and `LocalReview.assess`
    /// lets a reviewer with no round left stop holding, so a commit could be
    /// let through with its findings still open, or with no review at all.
    /// The round's tag is left, for whoever stops what its scripts started.
    mutating func interrupt() {
        status = .idle
        round = max(round - 1, 0)
        if let directory {
            let key = Self.key(for: directory)
            if var check = checks[key] {
                check.round = max(check.round - 1, 0)
                checks[key] = check
            }
        }
    }

    /// Every key is optional and what can't be read is dropped alone (a result,
    /// a check), so a build that adds or changes a field still reads what an
    /// older one saved, and what is owed the agent and the round's tag are
    /// never lost to a change in the shape of something else.
    nonisolated init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.init()
        status = (try? container.decodeIfPresent(Status.self, forKey: .status)) ?? .idle
        round = (try? container.decodeIfPresent(Int.self, forKey: .round)) ?? 0
        sha = try? container.decodeIfPresent(String.self, forKey: .sha)
        directory = try? container.decodeIfPresent(String.self, forKey: .directory)
        results = container.lossyList(LocalReview.StepResult.self, forKey: .results)
        overridden = (try? container.decodeIfPresent(Bool.self, forKey: .overridden)) ?? false
        requestToken = try? container.decodeIfPresent(String.self, forKey: .requestToken)
        owed = container.lossyList(Owed.self, forKey: .owed)
        // What an earlier build kept as one string.
        if owed.isEmpty, let text = (try? container.decodeIfPresent(String.self, forKey: .owedMessage)) ?? nil, !text.isEmpty {
            owed = [Owed(text: text)]
        }
        roundTag = try? container.decodeIfPresent(String.self, forKey: .roundTag)
        pendingRecovery = (try? container.decodeIfPresent([String].self, forKey: .pendingRecovery)) ?? []
        elsewhere = try? container.decodeIfPresent(ElsewherePush.self, forKey: .elsewhere)
        checks = (try? container.decodeIfPresent([String: LossyValue<RepositoryCheck>].self, forKey: .checks))?.compactMapValues(\.value) ?? [:]
    }

    private enum CodingKeys: String, CodingKey {
        case status, round, sha, directory, results, overridden, requestToken, owed, roundTag, pendingRecovery, elsewhere, checks
        /// Read, never written: what builds before `owed` called it.
        case owedMessage
    }

    nonisolated func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(status, forKey: .status)
        try container.encode(round, forKey: .round)
        try container.encodeIfPresent(sha, forKey: .sha)
        try container.encodeIfPresent(directory, forKey: .directory)
        try container.encode(results, forKey: .results)
        try container.encode(overridden, forKey: .overridden)
        try container.encodeIfPresent(requestToken, forKey: .requestToken)
        try container.encode(owed, forKey: .owed)
        try container.encodeIfPresent(roundTag, forKey: .roundTag)
        try container.encode(pendingRecovery, forKey: .pendingRecovery)
        try container.encodeIfPresent(elsewhere, forKey: .elsewhere)
        try container.encode(checks, forKey: .checks)
    }

    /// Where the check stands, in a line for the panel.
    var summary: String {
        let short = sha.map { String($0.prefix(7)) } ?? ""
        switch status {
        case .idle:
            // A stopped round isn't counted, so a round-1 stop is back at round 0:
            // what tells it from a check that hasn't begun is the commit asked about.
            if sha == nil {
                // An elsewhere push made this run: nothing of this session's own
                // has been asked about, and the row below says what is held.
                return elsewhere == nil ? "Waiting for the session to push" : "Nothing in this worktree has been pushed yet"
            }
            // A round a quit interrupted has forgotten its token, so the request
            // still on disk runs it again once the session's claude is running
            // (its hook files are read only then); a stop keeps it, and nothing
            // runs until the next push.
            return requestToken == nil ? "Interrupted when Gannin quit: \(short) is checked again once the session is running" : "Stopped: the next push is checked again"
        case .running:
            return "Round \(round): checking \(short)"
        case .holding:
            // Say what the session was told, not more: a failed command and a
            // reviewer's findings are different things, and a hold can be one
            // that couldn't be recorded or a finding nothing has re-checked.
            let command = results.contains { $0.kind == .command && $0.status == .failed }
            let findings = results.contains { !$0.findings.isEmpty }
            let why = switch (command, findings) {
            case (true, true): "a command failed and its findings are with the session"
            case (true, false): "a command failed"
            case (false, true): "its findings are with the session"
            case (false, false): "the session was told why"
            }
            return "Round \(round) held \(short): \(why)"
        case .clear:
            return overridden ? "\(short) let through without waiting for the review" : "\(short) is clear after \(round) round\(round == 1 ? "" : "s")"
        }
    }
}

extension CodeSession {
    /// The steps of the local review its workflow names; none without one.
    var localReviewSteps: [AgentStep] { (workflow?.local ?? []).flatMap(\.steps) }

    /// Whether any of them is a reviewer that can run, rather than a command:
    /// only a reviewer takes the place of the pair review's second agent. A step
    /// on a provider this build doesn't know fails every round and no agent
    /// reviews, so it doesn't count. Read from what was decided with the
    /// harness's specialists when the session started
    /// (`SessionWorkflow.localHasReviewer`), as the specialist's provider is
    /// the step's when it names none. A session saved before that was kept
    /// reads the steps' own providers.
    var localReviewHasReviewer: Bool {
        workflow?.localHasReviewer ?? localReviewSteps.contains { !$0.isCommand && $0.namesRunnableProvider }
    }

    /// Whether the session should have its pushes wait for its workflow's local
    /// review: an issue's own session (not a quick change or a scheduled run,
    /// which nobody is there to answer for) whose workflow, as it was when the
    /// session started, has a `local` stage, on this Mac outside a sandbox.
    /// The hook and the reviewers run here, so a session in a sandbox or on a
    /// server isn't gated. Never without the Push Anyway panel
    /// (`LocalReviewGate.pushAnywayAvailable`): the hook holds a push until
    /// Gannin clears it, and nothing else lets a held push out. It reads only
    /// the session, so it can be asked before the start script and settings
    /// are written.
    var wantsGate: Bool {
        LocalReviewGate.pushAnywayAvailable && canPairReview && !hasNoIssue && !isQuickChange && routineRun == nil
            && !isRemote && !isSandboxed && !localReviewSteps.isEmpty
    }

    /// Whether the gate's reviewers will take the place of pair review's
    /// second agent in this session, known from the start: the
    /// `ready-for-review` script isn't written for it, and its brief doesn't
    /// ask for it.
    var gateReplacesPairReview: Bool { wantsGate && localReviewHasReviewer }

    /// Whether its pushes wait for the local review now: it wants the gate and
    /// its claude was started with the hook. A session that started without it
    /// (a routine's, handed back to you while claude runs) isn't gated until
    /// claude is started again.
    var gatesPushes: Bool { gateInstalled == true && wantsGate }

    /// Whether the gate's reviewers stand in for pair review's second agent.
    /// A local stage of commands alone gates pushes but looks at nothing the
    /// way a reviewer does, so the session keeps its pair review.
    var replacesPairReview: Bool { gatesPushes && localReviewHasReviewer }

    /// What the Activity pane shows of the local review. The store, the pane,
    /// the pair review and the brief all read the gate from the properties
    /// above, so none of them can disagree about whether pushes are held.
    enum LocalReviewPane: Equatable {
        /// The session isn't one that wants the gate.
        case hidden
        /// It wants the gate but its claude wasn't started with the hook, so
        /// nothing holds its pushes (a routine's session handed back to you
        /// while claude runs, or one not started yet).
        case notGated
        /// Its pushes are held for the review.
        case gated
    }

    var localReviewPane: LocalReviewPane {
        guard wantsGate else { return .hidden }
        return gatesPushes ? .gated : .notGated
    }

    /// Whether the pane offers pair review: unless the gate's reviewers have
    /// taken its place, which needs the gate to be installed.
    var showsPairReviewSection: Bool { !replacesPairReview }
}

extension AgentStep {
    /// Whether the provider the step names is one Gannin runs (none named is
    /// Claude Code).
    var namesRunnableProvider: Bool {
        guard let named = provider?.trimmingCharacters(in: .whitespaces), !named.isEmpty else { return true }
        return ProviderID(name: named) != nil
    }
}

/// A round in progress, kept so a stop can reach what it started.
struct LocalRoundInProgress {
    let task: Task<Void, Never>
    let entries: [LocalReviewRunner.Entry]
    let tag: String
    /// The commit the round is for.
    var sha: String? = nil
    /// Whether the request's repository is still being looked up: no process
    /// has started and nothing is saved yet.
    var resolving = false
}

extension SessionStore {
    /// The `CodeSession` rules of the gate (`wantsGate`, `gatesPushes`,
    /// `replacesPairReview`), for callers that have the store at hand.
    func wantsGate(_ session: CodeSession) -> Bool { session.wantsGate }
    func gatesPushes(_ session: CodeSession) -> Bool { session.gatesPushes }
    func replacesPairReview(_ session: CodeSession) -> Bool { session.replacesPairReview }

    /// One file of the hook's `gate-requests` folder, read with the other hook
    /// files. Every request is answered once, by its own round, a message that
    /// it was held elsewhere, or the message of the round it was queued behind
    /// (`localReviewNext`). Its token is remembered at once, so the file read
    /// again (it is read on every hook-file change) isn't handled twice.
    ///
    /// A request read while a round runs, or while another's repository is
    /// being looked up, waits its turn: the agent was told a round started for
    /// it, whatever else is running, so dropping it would leave the agent
    /// waiting for a message nothing sends. State is kept by repository, but
    /// the rounds run one at a time per session, so the panel shows one.
    func localReviewRequestRead(_ text: String, for id: UUID) {
        guard let session = sessions[id], gatesPushes(session), let request = LocalReviewGate.request(from: text),
              session.localReview?.requestToken != request.token, !(localSeenTokens[id]?.contains(request.token) ?? false) else { return }
        localSeenTokens[id, default: []].insert(request.token)
        if localRounds[id] != nil {
            localQueued[id, default: []].append(request)
            return
        }
        resolveLocalRequest(id, request)
    }

    /// Looks up the request's repository off the main actor (`localReviewTop`,
    /// `repositoryTop`), with a round registered meanwhile so a stop can reach
    /// it and no other request starts beside it. A request is judged on its
    /// repository's top level, which is where the round runs: a push from a
    /// subdirectory is the repository's push, and a folder that isn't a
    /// repository is a push held for Push Anyway, since nothing says what it
    /// would clear. A repository that isn't the session's worktree or inside it
    /// isn't run: the round would review and clear another repository's commit.
    /// A request for a commit already in `gate-clear` is told so (Push Anyway,
    /// or a round whose save was lost, came first).
    private func resolveLocalRequest(_ id: UUID, _ request: LocalReviewGate.Request) {
        let placeholder = UUID().uuidString
        let lookup = localReviewTop
        let directory = Self.directory(for: id)
        // Runs only once this method has returned, so the registration below is in place first.
        let task = Task {
            async let top = lookup(request.worktree)
            async let cleared = Self.clearedCommits(in: directory)
            let resolved = (await top, await cleared)
            localReviewRequestResolved(id, request, top: resolved.0, cleared: resolved.1, placeholder: placeholder)
        }
        localRounds[id] = LocalRoundInProgress(task: task, entries: [], tag: placeholder, sha: request.sha, resolving: true)
        localResolving.insert(id)
    }

    /// Handles the requests that waited for a round that is over, one at a
    /// time, in order. One for the commit of the repository that round just
    /// decided (`finished`) is answered by its message, so it is dropped (its
    /// file removed); any other starts its own round, or is answered at once if
    /// it is held elsewhere, and the rest wait for that.
    private func localReviewNext(_ id: UUID, finished: (key: String, sha: String)? = nil) {
        while localRounds[id] == nil, var queue = localQueued[id], !queue.isEmpty {
            let request = queue.removeFirst()
            localQueued[id] = queue
            if let finished, finished.sha == request.sha, finished.key == LocalReviewRun.key(for: request.worktree) {
                Self.removeRequests(inBackground: Self.directory(for: id), tokens: [request.token])
                continue
            }
            resolveLocalRequest(id, request)
        }
    }

    /// A repository's top level, as git gives it.
    struct RepositoryTop: Equatable, Sendable {
        var path: String
        /// False when `path` is the folder asked about, which isn't in a
        /// repository, isn't there, or whose repository git didn't answer for
        /// in time.
        var isRepository: Bool
        /// The branch checked out there; nil on a detached HEAD, or when
        /// `isRepository` is false or git didn't say.
        var branch: String? = nil
    }

    /// How long git is given to name a repository's top level.
    nonisolated static let repositoryTopTimeout: TimeInterval = 20

    /// The top level of the repository `directory` is in (`git rev-parse
    /// --show-toplevel`), off the main actor. A folder that isn't in one, or
    /// where git didn't answer within `timeout` (it is stopped), answers with
    /// itself and `isRepository` false. `git` is the command to run, for a test.
    nonisolated static func repositoryTop(
        of directory: String, timeout: TimeInterval = repositoryTopTimeout, git: [String] = ["/usr/bin/env", "git"]
    ) async -> RepositoryTop {
        await Task.detached {
            let deadline = Date.now.addingTimeInterval(timeout)
            // git's output in `folder`, nil if it failed or didn't finish by
            // the shared deadline, so both calls together stay within `timeout`.
            func run(_ arguments: [String], in folder: String) -> String? {
                let remaining = deadline.timeIntervalSinceNow
                guard remaining > 0 else { return nil }
                let process = Process()
                process.executableURL = URL(filePath: git[0])
                process.arguments = Array(git.dropFirst()) + arguments
                process.currentDirectoryURL = URL(filePath: folder, directoryHint: .isDirectory)
                process.environment = ProcessInfo.processInfo.environment.merging(["GIT_OPTIONAL_LOCKS": "0"]) { $1 }
                let output = Pipe()
                process.standardOutput = output
                process.standardError = FileHandle.nullDevice
                do { try process.run() } catch { return nil }
                // Reading to the end blocks until git exits, so a git that hangs is stopped from here.
                let stopper = DispatchWorkItem { if process.isRunning { process.terminate() } }
                DispatchQueue.global().asyncAfter(deadline: .now() + remaining, execute: stopper)
                let data = output.fileHandleForReading.readDataToEndOfFile()
                process.waitUntilExit()
                stopper.cancel()
                guard process.terminationStatus == 0 else { return nil }
                return String(decoding: data, as: UTF8.self).trimmingCharacters(in: .newlines)
            }
            guard let top = run(["rev-parse", "--show-toplevel"], in: directory), !top.isEmpty else {
                return RepositoryTop(path: directory, isRepository: false)
            }
            // `symbolic-ref` fails on a detached HEAD, which has no branch to record.
            let branch = run(["symbolic-ref", "--short", "-q", "HEAD"], in: top).flatMap { $0.isEmpty ? nil : $0 }
            return RepositoryTop(path: top, isRepository: true, branch: branch)
        }.value
    }

    /// The commits in a session folder's `gate-clear`, read off the main actor;
    /// none if the file isn't there or can't be read.
    nonisolated static func clearedCommits(in directory: URL) async -> Set<String> {
        await Task.detached {
            let file = directory.appending(path: LocalReviewGate.clearFile)
            guard let text = try? String(contentsOf: file, encoding: .utf8) else { return [] }
            return Set(text.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespaces) })
        }.value
    }

    /// Decides a request once its repository is known: a round on it, a note
    /// that its commit is already clear, or a push held from elsewhere.
    /// `placeholder` is the tag the request registered itself under; the
    /// request is gone if a stop took it meanwhile.
    private func localReviewRequestResolved(_ id: UUID, _ request: LocalReviewGate.Request, top: RepositoryTop, cleared: Set<String>, placeholder: String) {
        guard localRounds[id]?.tag == placeholder else { return }
        localRounds[id] = nil
        localResolving.remove(id)
        guard let session = sessions[id], gatesPushes(session) else { return }
        let directory = Self.directory(for: id)
        // Already let through (Push Anyway came first, or a round's clear was
        // written but its save was lost in a crash): the agent is waiting for a
        // message about this push, so it is told.
        guard !cleared.contains(request.sha) else {
            Self.removeRequests(inBackground: directory, tokens: [request.token])
            queueLocalReview("Gannin's local review has already cleared \(request.sha.prefix(7)): push when you're ready.", for: id, owner: request.token)
            sendOwed(to: id)
            localReviewNext(id)
            return
        }
        let path = Self.worktreePath(for: session)
        defer { if localRounds[id] == nil { localReviewNext(id) } }
        guard top.isRepository else {
            holdElsewhere(
                id, directory: request.worktree, sha: request.sha, token: request.token,
                text: "Gannin couldn't tell which repository \(request.worktree) is in (git didn't answer in time, or it isn't a repository), so nothing was reviewed and the push is still held. If you can push from inside \(path) (cd into it, or use git -C with its path), do that. If you can't, don't push it again: the person running the session can let it through with Push Anyway in the Local review section of the session's Activity pane, and you'll be told when they have. Say in your reply that it is waiting."
            )
            return
        }
        guard let root = Self.worktree(for: session), Self.isWithin(top.path, root) else {
            holdElsewhere(
                id, directory: top.path, sha: request.sha, token: request.token,
                text: "Gannin's local review only covers this session's worktree, \(path). That push ran in \(top.path), so nothing was reviewed and it is still held. If you can push from inside \(path) (cd into it, or use git -C with its path), do that. If you can't (a plan pushed from the harness root, say), don't push it again: the person running the session can let it through with Push Anyway in the Local review section of the session's Activity pane, and you'll be told when they have. Say in your reply that it is waiting."
            )
            return
        }
        // A branch the agent made for itself isn't the session's, so its PR
        // wouldn't be found by the session's branch search.
        // Checked again inside the write, on the session as it is then, so two
        // requests resolved together can't both add it.
        if let pushed = top.branch, session.wouldRecord(pushedBranch: pushed) {
            update(id) { $0.notePushedBranch(pushed) }
        }
        startLocalRound(id, LocalReviewGate.Request(token: request.token, worktree: top.path, sha: request.sha))
    }

    /// Keeps a push that no round decides with the session, so the panel can
    /// offer Push Anyway for it, and tells the agent `text` (owed to the
    /// request's token). The request's file is removed: it asks for nothing more.
    private func holdElsewhere(_ id: UUID, directory: String, sha: String, token: String, text: String) {
        Self.removeRequests(inBackground: Self.directory(for: id), tokens: [token])
        let held = LocalReviewRun.ElsewherePush(directory: directory, sha: sha)
        let piece = LocalReviewRun.Owed(text: text, owner: token)
        update(id) { session in
            var run = session.localReview ?? LocalReviewRun()
            run.elsewhere = held
            run.owed.append(piece)
            session.localReview = run
        }
        sendOwed(to: id)
    }

    /// Says what is owed the agent (`LocalReviewRun.owed`) now, if claude is
    /// waiting for a prompt, and then it is no longer owed; else it stays owed
    /// until claude is next ready, which can be after a relaunch.
    func sendOwed(to id: UUID) {
        guard isRunning(id), state(id) == .idle, let owed = sessions[id]?.localReview?.owed, !owed.isEmpty else { return }
        update(id) { session in
            session.localReview?.owed.removeAll { piece in owed.contains { $0.id == piece.id } }
        }
        submit(owed.map(\.text).joined(separator: "\n\n"), to: id)
    }

    /// Says `text` to the agent now if claude is waiting for a prompt, else
    /// keeps it with the session (`LocalReviewRun.owed`) and sends it when
    /// claude is next ready, which can be after a relaunch.
    func tellLocalReview(_ text: String, to id: UUID) {
        if isRunning(id), state(id) == .idle {
            submit(text, to: id)
        } else {
            queueLocalReview(text, for: id)
        }
    }

    /// Keeps `text` for the agent's next prompt, with the session.
    func queueLocalReview(_ text: String, for id: UUID, owner: String? = nil) {
        let piece = LocalReviewRun.Owed(text: text, owner: owner)
        update(id) { session in
            var run = session.localReview ?? LocalReviewRun()
            run.owed.append(piece)
            session.localReview = run
        }
    }

    /// Whether the session's folder or terminal has something the review owes
    /// it, so a ready claude is told.
    func owesLocalReview(_ id: UUID) -> Bool { sessions[id]?.localReview?.owed.isEmpty == false }

    /// The prompt to send: what the local review `owed` the agent, in order,
    /// then `pending`. Nil when there is nothing to send.
    static func prompt(_ pending: String?, owing owed: [String]) -> String? {
        let parts = owed + [pending].compactMap { $0 }.filter { !$0.isEmpty }
        return parts.isEmpty ? nil : parts.joined(separator: "\n\n")
    }

    /// Whether `path` is `folder` or inside it, symbolic links followed (the
    /// hook reports the directory as the shell has it).
    static func isWithin(_ path: String, _ folder: URL) -> Bool {
        let base = folder.resolvingSymlinksInPath().standardizedFileURL.path
        let given = URL(filePath: path).resolvingSymlinksInPath().standardizedFileURL.path
        return given == base || given.hasPrefix(base + "/")
    }

    /// The harness a session's specialists are looked up in, as configured (with
    /// its branch: `HarnessStore.index(for:_:)` has an index only for the branch
    /// it was read from), else the repository on its default branch; nil for a
    /// session with no harness.
    func localReviewSetup(for session: CodeSession) -> HarnessConfig? {
        session.harnessRepo.map { harnessSetup(session.org, $0) ?? HarnessConfig(repo: $0) }
    }

    private func startLocalRound(_ id: UUID, _ request: LocalReviewGate.Request) {
        guard let session = sessions[id] else { return }
        var run = session.localReview ?? LocalReviewRun()
        let key = LocalReviewRun.key(for: request.worktree)
        var check = run.checks[key] ?? LocalReviewRun.RepositoryCheck()
        // A commit let through ends this repository's check; the next push starts another.
        if check.finished {
            check = LocalReviewRun.RepositoryCheck()
            run.overridden = false
        }
        // A different commit than the one `reviewed` is about starts it over.
        if check.reviewedSha != request.sha { check.reviewed = false }
        check.reviewedSha = request.sha
        let round = check.round + 1
        let tag = UUID().uuidString
        // Who each reviewer step is is settled the first time its specialist is
        // found and kept for the check (`RepositoryCheck.participants`). The
        // harness is read from the branch it is configured on: an index loaded
        // from another one isn't there to ask.
        let setup = localReviewSetup(for: session)
        let specialists = setup.map { self.specialists(org: session.org, setup: $0) } ?? [:]
        let entries = LocalReviewRunner.entries(stages: session.workflow?.local ?? [], specialists: specialists, known: check.participants)
        for entry in entries where !entry.step.isCommand && entry.participant.missingSpecialist == nil { check.participants[entry.step.id] = entry.participant }
        check.round = round
        run.checks[key] = check
        run.status = .running
        run.round = round
        run.sha = request.sha
        run.directory = request.worktree
        run.results = []
        run.requestToken = request.token
        run.roundTag = tag
        update(id) { $0.localReview = run }
        // Written now, not after the save delay, so the tag a recovery needs is
        // on disk before the round's scripts start (the write is still asynchronous).
        saveNow()

        let earlier = check.earlier
        let done = check.stepRounds
        let reviewed = check.reviewed
        let runner = localReviewRunner
        // What a crash left running from an earlier round must be gone before
        // this one starts, or its commands run beside the same commands here.
        let recovery = localRecovery
        let task = Task {
            await recovery?.value
            let verdict = await LocalReviewRunner.round(
                worktree: URL(filePath: request.worktree), sha: request.sha, entries: entries, round: round, done: done, earlier: earlier,
                tagPrefix: tag, reviewedBefore: reviewed, run: runner
            )
            await finishLocalRound(id, request: request, round: round, verdict: verdict, tag: tag)
        }
        localRounds[id] = LocalRoundInProgress(task: task, entries: entries, tag: tag, sha: request.sha)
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
        let key = LocalReviewRun.key(for: request.worktree)
        // The file is read and written off the main actor. The round stays
        // registered meanwhile, so a request arriving now is dropped, not run.
        let record = localReviewRecord
        // Marked, so a Stop or Push Anyway pressed meanwhile does nothing: the
        // commit is being let through, and either would send the agent a
        // second message that contradicts this round's.
        if verdict.isClear { localRecording[id] = request.sha }
        let problem = verdict.isClear ? await record(request.sha, directory) : nil
        if localRecording[id] == request.sha { localRecording[id] = nil }
        // A stop and a Push Anyway do nothing while the commit is being
        // recorded (`localRecording`), so only the session's removal ends the
        // round here.
        guard var run = current() else { return end() }
        var check = run.checks[key] ?? LocalReviewRun.RepositoryCheck()
        run.results = verdict.results
        // A step that answered replaces what it raised before with what it
        // raised now: a finding it left out is dealt with, and must not come
        // back as unconfirmed if it fails to answer in a later round.
        check.earlier.removeAll { verdict.answered.contains($0.stepID) }
        check.earlier += verdict.results.flatMap { result in result.findings.map { LocalReview.Earlier(stepID: result.stepID, finding: $0) } }
        check.stepRounds = verdict.charged
        check.reviewed = verdict.reviewed
        run.roundTag = nil
        run.status = verdict.isClear ? .clear : .holding
        var message = LocalReview.message(round: round, sha: request.sha, verdict: verdict)
        if let problem {
            // The hook would go on holding the push, whatever the message says.
            run.status = .holding
            message += "\n\nGannin couldn't record that this commit is clear (\(problem)), so the push is still held."
        }
        check.finished = run.status == .clear
        run.checks[key] = check
        // The commit is let through now, so a push of it held from elsewhere isn't held any more.
        if run.status == .clear, run.elsewhere?.sha == request.sha { run.elsewhere = nil }
        // Owed in the same update as the status: a quit before the message is
        // sent leaves the check saved with both, not a verdict the agent never
        // hears of.
        run.owed.append(LocalReviewRun.Owed(text: message, owner: request.token))
        update(id) { $0.localReview = run }
        // The clear is already in `gate-clear`, where the hook lets the push
        // through: saved now, not after the debounce, so a crash in between
        // doesn't leave the session saved as running with the agent waiting for
        // a verdict that was never sent.
        saveNow()
        // This round's request is answered by its message; so is any queued
        // one for the same commit of the same repository (`localReviewNext`).
        await Self.removeRequests(in: directory, tokens: [request.token])
        end()
        sendOwed(to: id)
        localReviewNext(id, finished: (key, request.sha))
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

    /// Removes request files from the session's `gate-requests` folder once
    /// the request is answered: those named by `tokens`, or every one there
    /// when `tokens` is nil (a stop, which answers every request waiting). A
    /// request left on disk would be read again after a relaunch and start a
    /// round nobody asked for. A request the hook writes while this runs has
    /// a name of its own and is left.
    nonisolated static func removeRequests(in directory: URL, tokens: Set<String>? = nil) async {
        await Task.detached { removeRequestsNow(in: directory, tokens: tokens) }.value
    }

    /// `removeRequests(in:tokens:)` without waiting for it.
    nonisolated static func removeRequests(inBackground directory: URL, tokens: Set<String>? = nil) {
        Task.detached { removeRequestsNow(in: directory, tokens: tokens) }
    }

    /// Removes the requests for `sha`, whatever their tokens, without waiting
    /// for it. Other commits' requests stay: each is another push.
    nonisolated static func removeRequests(inBackground directory: URL, forCommit sha: String) {
        Task.detached {
            let manager = FileManager.default
            let folder = directory.appending(path: LocalReviewGate.requestsFolder, directoryHint: .isDirectory)
            let names = ((try? manager.contentsOfDirectory(atPath: folder.path)) ?? []).filter { !$0.hasPrefix(".") }
            for name in names {
                let file = folder.appending(path: name)
                guard let text = try? String(contentsOf: file, encoding: .utf8), LocalReviewGate.request(from: text)?.sha == sha else { continue }
                try? manager.removeItem(at: file)
            }
        }
    }

    /// The synchronous part.
    nonisolated static func removeRequestsNow(in directory: URL, tokens: Set<String>? = nil) {
        let manager = FileManager.default
        let folder = directory.appending(path: LocalReviewGate.requestsFolder, directoryHint: .isDirectory)
        // A file the hook is still writing (a dot name) is not a request yet.
        let names = ((try? manager.contentsOfDirectory(atPath: folder.path)) ?? []).filter { !$0.hasPrefix(".") }
        for name in names where tokens?.contains(name) ?? true {
            try? manager.removeItem(at: folder.appending(path: name))
        }
    }

    /// Lets the commit the review last held through without waiting for it,
    /// and stops a round still running on it. The file is written off the
    /// main actor, so the check shows clear a moment later. Nothing happens for
    /// a commit already clear: the confirmation can outlast the round, and the
    /// commit the review cleared isn't one the user overrode. `shown` is the
    /// commit the confirmation named: if the session has moved on to another,
    /// that one isn't let through unseen. Nor does anything happen while a
    /// clear verdict for the commit is being written (the round's own, which
    /// lets it through) or a Push Anyway for it already is: a second write
    /// would add the commit to `gate-clear` again and tell the session twice.
    /// The section's Push Anyway button is what calls this. Returns whether the
    /// write was started, false when the guards above refused it.
    ///
    /// A round this stops, and the request it was for, are gone, so if the
    /// write then fails the agent is told to push again: nothing else will
    /// start a round for it. A request left in the file by a quit is removed
    /// only once the write has succeeded: if it fails, the check is still
    /// interrupted and the request is what runs it again.
    @discardableResult
    func pushAnyway(_ id: UUID, sha shown: String) -> Bool {
        guard let session = sessions[id], gatesPushes(session), let held = session.localReview, held.status != .clear, let sha = held.sha,
              shown == sha, localRecording[id] != sha, !(localOverriding[id]?.contains(sha) ?? false) else { return false }
        localOverriding[id, default: []].insert(sha)
        let stoppedARound = cancelLocalReview(id, notify: false, onlyFor: sha) != nil
        let record = localReviewRecord
        Task {
            let problem = await record(sha, Self.directory(for: id))
            localOverriding[id]?.remove(sha)
            // Gone while it wrote, or a round for a newer commit has started.
            guard sessions[id]?.localReview?.sha == sha else { return }
            if let problem {
                let next = stoppedARound
                    ? "Push again to have it checked, or the person running the session can try Push Anyway again."
                    : "The person running the session can try Push Anyway again."
                tellLocalReview("Gannin couldn't let \(sha.prefix(7)) through (\(problem)), so the push is still held. \(next)", to: id)
                return
            }
            // A request for this commit still in the file (a quit left it to
            // run again) is moot now.
            Self.removeRequests(inBackground: Self.directory(for: id), forCommit: sha)
            // The agent may have pushed this commit again while it wrote, and
            // a round have started on it: the commit is let through now, so
            // that round has nothing left to decide.
            cancelLocalReview(id, notify: false, onlyFor: sha)
            guard var run = sessions[id]?.localReview else { return }
            run.status = .clear
            run.overridden = true
            if let directory = run.directory { run.checks[LocalReviewRun.key(for: directory)]?.finished = true }
            if run.elsewhere?.sha == sha { run.elsewhere = nil }
            update(id) { $0.localReview = run }
            tellLocalReview("Gannin is letting \(sha.prefix(7)) through without waiting for its local review: push when you're ready.", to: id)
        }
        return true
    }

    /// Lets through a push that was held in a directory outside the session's
    /// worktree (`LocalReviewRun.elsewhere`), which no round reviewed. The
    /// hook reads `gate-clear` by commit, whichever directory it was run in,
    /// so the commit that directory's HEAD was at is written there. Does
    /// nothing if `sha` isn't the held push any more (a newer request
    /// replaced it).
    /// Returns whether the write was started.
    @discardableResult
    func pushAnywayElsewhere(_ id: UUID, sha: String) -> Bool {
        let key = "elsewhere-" + sha
        guard let session = sessions[id], gatesPushes(session), let held = session.localReview?.elsewhere, held.sha == sha,
              !(localOverriding[id]?.contains(key) ?? false) else { return false }
        localOverriding[id, default: []].insert(key)
        let record = localReviewRecord
        Task {
            let problem = await record(sha, Self.directory(for: id))
            localOverriding[id]?.remove(key)
            guard sessions[id]?.localReview?.elsewhere?.sha == sha else { return }
            if let problem {
                tellLocalReview("Gannin couldn't let \(sha.prefix(7)) through (\(problem)), so the push is still held.", to: id)
                return
            }
            update(id) { $0.localReview?.elsewhere = nil }
            tellLocalReview("Gannin is letting \(sha.prefix(7)), pushed from \(held.directory), through without a review: push when you're ready.", to: id)
        }
        return true
    }

    /// The Stop button: stops the round, which tells the session it was
    /// stopped (`cancelLocalReview`). Nothing happens when no round is
    /// running, or while a clear verdict is being written.
    func stopLocalReview(_ id: UUID) {
        cancelLocalReview(id)
    }

    /// Stops a round in progress, and the reviewers it started. The check is
    /// left idle with the round not counted (`LocalReviewRun.interrupt`), and
    /// the request files are removed, so a relaunch can't start a round on one
    /// left behind, and the requests queued behind it are answered by the stop's
    /// message. A request whose repository is still being looked
    /// up is stopped too: nothing has started and nothing is saved for it, but
    /// the agent is waiting on it all the same. The agent was told to wait for
    /// the round's message, so it is told the round was stopped (kept with the
    /// check, so a quit doesn't lose it), unless `notify` is false because the
    /// caller sends the agent a message of its own. A round whose clear verdict
    /// is being written (`localRecording`) isn't stopped: the commit goes
    /// through, and its message says so, where a stop would send a
    /// contradictory one first. Returns the commit the round was for, nil if
    /// none was stopped.
    ///
    /// With `commit`, only a round for that commit is stopped (Push Anyway for
    /// it): another commit's round is another push, and the requests queued
    /// for other commits stay queued and are handled once this round is gone.
    /// Those for `commit` itself are answered by the caller's message.
    @discardableResult
    func cancelLocalReview(_ id: UUID, notify: Bool = true, onlyFor commit: String? = nil) -> String? {
        guard localRecording[id] == nil else { return nil }
        if let commit, localRounds[id]?.sha != commit { return nil }
        guard let round = localRounds.removeValue(forKey: id) else { return nil }
        localResolving.remove(id)
        round.task.cancel()
        defer { if commit != nil { localReviewNext(id) } }
        // Requests waiting behind the round are told by the stop's message, as
        // the round's own request is, and their files go with it.
        if let commit {
            localQueued[id]?.removeAll { $0.sha == commit }
        } else {
            localQueued[id] = nil
        }
        func removeFiles() {
            if let commit {
                Self.removeRequests(inBackground: Self.directory(for: id), forCommit: commit)
            } else {
                Self.removeRequests(inBackground: Self.directory(for: id))
            }
        }
        if round.resolving {
            removeFiles()
            if notify, let sha = round.sha { queueLocalReview("Gannin stopped its local review of \(sha.prefix(7)). Push again to have it checked.", for: id) }
            sendOwed(to: id)
            return round.sha
        }
        let cancel = localReviewCancel
        let script = Self.combined(LocalReviewRunner.cancelScripts(entries: round.entries, tagPrefix: round.tag))
        Task.detached { cancel(script) }
        var sha: String?
        if var run = sessions[id]?.localReview, run.status == .running {
            sha = run.sha
            removeFiles()
            run.interrupt()
            // What it started has been told to stop (above).
            run.roundTag = nil
            if notify, let sha {
                run.owed.append(LocalReviewRun.Owed(text: "Gannin stopped its local review of \(sha.prefix(7)). Push again to have it checked.", owner: run.requestToken))
            }
            update(id) { $0.localReview = run }
            if notify { sendOwed(to: id) }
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
    /// left when Gannin crashed or was killed is not stopped by this: the next
    /// launch's recovery (`localRecovery`) stops it.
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
