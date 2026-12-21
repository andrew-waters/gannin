import Foundation
import Testing
@testable import Gannin

/// Runs a suite's tests as a build with the Push Anyway panel, which gating a
/// session needs (`LocalReviewGate.pushAnywayAvailable`).
nonisolated struct WithPushAnywayPanel: TestTrait, SuiteTrait, TestScoping, Sendable {
    let isRecursive = true

    func provideScope(for test: Test, testCase: Test.Case?, performing function: @Sendable () async throws -> Void) async throws {
        try await LocalReviewGate.$pushAnywayAvailable.withValue(true) { try await function() }
    }
}

/// A session whose workflow has a local review: the hook's request becomes a
/// round, its verdict clears the commit or holds it, and the session is told.
/// The round's scripts are answered by a fake.
@MainActor
@Suite(WithPushAnywayPanel())
struct LocalReviewSessionTests {
    private nonisolated final class Calls: @unchecked Sendable {
        private let lock = NSLock()
        private var scripts: [String] = []
        private var claude = 0
        func add(_ script: String) { lock.lock(); scripts.append(script); lock.unlock() }
        func nextClaude() -> Int { lock.lock(); defer { lock.unlock() }; claude += 1; return claude }
        var all: [String] { lock.lock(); defer { lock.unlock() }; return scripts }
        var claudeCount: Int { lock.lock(); defer { lock.unlock() }; return claude }
        /// Marks a reviewer's answer as given, for a test that waits for a late one.
        func answered() { lock.lock(); returned += 1; lock.unlock() }
        var reviewerReturned: Bool { lock.lock(); defer { lock.unlock() }; return returned > 0 }
        private var returned = 0
    }

    /// A value a test changes while a round's fake runner reads it.
    private nonisolated final class Switch: @unchecked Sendable {
        private let lock = NSLock()
        private var on: Bool
        init(_ on: Bool = false) { self.on = on }
        var value: Bool {
            get { lock.lock(); defer { lock.unlock() }; return on }
            set { lock.lock(); on = newValue; lock.unlock() }
        }
    }

    /// Where a fake worktree's HEAD is.
    private nonisolated final class Head: @unchecked Sendable {
        private let lock = NSLock()
        private var asked = "", other: String?
        /// The commit last asked about, unless HEAD was moved.
        var requested: String {
            get { lock.lock(); defer { lock.unlock() }; return asked }
            set { lock.lock(); asked = newValue; lock.unlock() }
        }
        /// Another commit HEAD is at, nil to follow the requests.
        var moved: String? {
            get { lock.lock(); defer { lock.unlock() }; return other }
            set { lock.lock(); other = newValue; lock.unlock() }
        }
        /// Where HEAD is for each round in turn, for a test whose rounds are for different commits
        /// and whose requests are all made before the first round runs.
        var perRound: [String] {
            get { lock.lock(); defer { lock.unlock() }; return rounds }
            set { lock.lock(); rounds = newValue; lock.unlock() }
        }
        /// Called as a round's first script runs, which moves `perRound` on.
        func roundBegan() { lock.lock(); began += 1; lock.unlock() }
        private var rounds: [String] = [], began = 0
        var value: String {
            lock.lock(); defer { lock.unlock() }
            if let other { return other }
            if !rounds.isEmpty { return rounds[min(max(began, 1), rounds.count) - 1] }
            return asked
        }
    }

    private let head = Head()
    private let empty = "```json\n[]\n```"
    private let major = "```json\n[{\"path\": \"a.swift\", \"line\": 3, \"severity\": \"major\", \"comment\": \"Off by one\"}]\n```"
    private let folder = FileManager.default.temporaryDirectory.appending(path: "LocalReviewSessionTests-\(UUID().uuidString)", directoryHint: .isDirectory)

    /// A store that takes each request's directory to be its repository's top
    /// level, as the hook reports it, without asking git (the test's worktree
    /// isn't a repository); `realStore()` asks git, as the app does.
    private func store() -> SessionStore {
        let made = realStore()
        made.localReviewTop = { SessionStore.RepositoryTop(path: $0, isRepository: true) }
        return made
    }

    private func realStore() -> SessionStore {
        SessionStore(harness: HarnessStore(auth: AuthStore()), directory: folder, saveDelay: .milliseconds(500))
    }

    /// A reviewer step naming no specialist, so nothing has to be found for it
    /// (a step naming one that isn't found keeps its round from running reviewers).
    private func session(steps: [AgentStep] = [AgentStep(id: "r")]) -> CodeSession {
        var made = CodeSession(
            id: UUID(), issue: IssueReference(org: "acme", id: "I_7", number: 7, title: "Tidy", repo: "acme/api", url: URL(string: "https://github.com/acme/api/issues/7")!),
            repo: "acme/api", branch: "7-tidy", createdAt: .now
        )
        made.workflow = SessionWorkflow(activity: "work", id: "w", name: "W", local: [AgentStage(id: "l", when: "local", steps: steps)])
        // Started with the hook in its settings.
        made.gateInstalled = true
        return made
    }

    /// Where such a session's worktree is, which a request must be inside.
    private var worktree: String { SessionStore.worktreePath(for: session()) }

    /// Records what a stop or a quit asks to be killed, in place of running it.
    private func recordCancels(_ sessions: SessionStore, _ cancels: Calls) {
        sessions.localReviewCancel = { cancels.add($0) }
    }

    /// What the review owes the agent and hasn't sent (`LocalReviewRun.owed`).
    /// Also checks that none of it is in `pendingPrompts`, which a quit loses:
    /// the review's pieces are kept on the run alone, so a piece that went to
    /// memory instead fails the test that reads it here.
    private func owedText(_ store: SessionStore, _ id: UUID, sourceLocation: SourceLocation = #_sourceLocation) -> String? {
        #expect((store.pendingPrompts[id] ?? "").isEmpty, "pendingPrompts holds \(store.pendingPrompts[id] ?? "")", sourceLocation: sourceLocation)
        return store.sessions[id]?.localReview?.owedMessage
    }

    /// Waits until a request's repository has been looked up and its round is
    /// running (the round stays registered, as one under way, from the moment
    /// the request is read).
    private func started(_ store: SessionStore, _ id: UUID) async -> LocalRoundInProgress? {
        for _ in 0..<200 {
            if let round = store.localRounds[id], !round.resolving { return round }
            try? await Task.sleep(for: .milliseconds(25))
        }
        return nil
    }

    /// Polls for `done`, as `wait` does for a run.
    private func eventually(_ done: () -> Bool) async -> Bool {
        for _ in 0..<200 {
            if done() { return true }
            try? await Task.sleep(for: .milliseconds(25))
        }
        return false
    }

    /// Answers each Claude reviewer call with the next of `replies` (the last
    /// again once they run out), after `delay`.
    /// `commandFails` makes every command fail while it is on, and `dirty` has
    /// the worktree report a change that isn't committed.
    /// The fake worktree's HEAD is the commit the test last made a request for
    /// (`request(_:_:in:)`), unless `self.head` is pinned to another.
    /// `until` keeps each reviewer waiting until the test sets it (or the round
    /// is stopped), for a test that needs the round to be running when it looks,
    /// in place of a `delay` that a slow machine could outlast.
    private func fake(_ calls: Calls, delay: Duration = .zero, until release: Switch? = nil, commandFails: Switch = Switch(), dirty: Switch = Switch(), startDirty: Switch = Switch(), replies: [String]) -> LocalReviewRunner.Runner {
        let head = self.head
        return { script in
            calls.add(script)
            // The start script is a round's first.
            if script.contains("symbolic-ref") { head.roundBegan() }
            // The state of the worktree, read as the scripts print it: HEAD and an all-clear status.
            let state = "\n\(LocalReviewRunner.headMarker)\(head.value)\n\n\(LocalReviewRunner.statusMarker)ok\n"
            // The start script: the base branch and, when asked for, a change that isn't committed.
            if script.contains("symbolic-ref") {
                return (0, state + (startDirty.value ? "\n\(LocalReviewRunner.changedMarker) M a.swift\n" : "") + "\n\(LocalReviewRunner.baseMarker)origin/main\n", "")
            }
            if script.contains("--allowedTools") {
                let n = calls.nextClaude()
                if delay > .zero { try? await Task.sleep(for: delay) }
                if let release { for _ in 0..<1000 where !release.value && !Task.isCancelled { try? await Task.sleep(for: .milliseconds(10)) } }
                calls.answered()
                return (0, replies[min(n, replies.count) - 1], "")
            }
            if script.contains("gannin-command.") { return commandFails.value ? (1, "boom", "") : (0, "ok", "") }
            if script.contains("status --porcelain") { return (0, state + (dirty.value ? "\n\(LocalReviewRunner.changedMarker) M a.swift\n" : ""), "") }
            return (0, "ok", "")
        }
    }

    /// What the scripts that read the worktree's state (HEAD and a clean status) print, for a
    /// runner of a test's own; nil for any other script.
    private nonisolated static func readState(_ script: String, head: String) -> ExtraReviewer.Result? {
        let state = "\n\(LocalReviewRunner.headMarker)\(head)\n\n\(LocalReviewRunner.statusMarker)ok\n"
        if script.contains("symbolic-ref") { return (0, state + "\n\(LocalReviewRunner.baseMarker)origin/main\n", "") }
        if script.contains("status --porcelain") { return (0, state, "") }
        return nil
    }

    /// A request for the session's worktree, or for `directory` when given.
    private func request(_ token: String, _ sha: String, in directory: String? = nil) -> String {
        head.requested = sha
        return "\(token)\n\(directory ?? worktree)\n\(sha)\n"
    }

    private func cleared(_ id: UUID) -> String? {
        try? String(contentsOf: SessionStore.directory(for: id).appending(path: LocalReviewGate.clearFile), encoding: .utf8)
    }

    /// Waits for `done` of the session's review, and for the round to be over:
    /// it stays registered (and drops a request read meanwhile) until the
    /// request file has been removed, after the status is set. The agent only
    /// pushes again once it has the round's message, which follows.
    private func wait(_ store: SessionStore, _ id: UUID, until done: (LocalReviewRun?) -> Bool) async -> Bool {
        for _ in 0..<200 {
            if done(store.sessions[id]?.localReview), store.localRounds[id] == nil { return true }
            try? await Task.sleep(for: .milliseconds(25))
        }
        return false
    }

    /// The session's folder, which the hook has made by the time it writes a
    /// request and Gannin writes `gate-clear`.
    @discardableResult
    private func prepare(_ id: UUID) -> URL {
        let directory = SessionStore.directory(for: id)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        return directory
    }

    /// The file the hook writes a request to, in the session's `gate-requests`
    /// folder (made here), named by its token.
    private func requestFile(_ directory: URL, _ token: String) -> URL {
        let folder = directory.appending(path: LocalReviewGate.requestsFolder, directoryHint: .isDirectory)
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder.appending(path: token)
    }

    private func clean(_ ids: UUID...) {
        try? FileManager.default.removeItem(at: folder)
        for id in ids { try? FileManager.default.removeItem(at: SessionStore.directory(for: id)) }
    }

    // MARK: Which sessions are gated

    @Test func onlyAnIssuesOwnSessionOnThisMacWithALocalStageIsGated() {
        let sessions = store()
        defer { clean() }
        #expect(sessions.gatesPushes(session()))
        var sandboxed = session()
        sandboxed.sandbox = "box"
        #expect(!sessions.gatesPushes(sandboxed))
        var remote = session()
        remote.connect = "me@server"
        #expect(!sessions.gatesPushes(remote))
        var helper = session()
        helper.parentID = UUID()
        #expect(!sessions.gatesPushes(helper))
        var none = session()
        none.workflow = nil
        #expect(!sessions.gatesPushes(none))
        // Nobody answers for a quick change's hold, with or without its issue.
        var quick = session()
        quick.quickChange = QuickChangeInfo(note: "Tweak", attachments: [], hasIssue: true)
        #expect(!sessions.gatesPushes(quick))
        quick.quickChange = QuickChangeInfo(note: "Tweak", attachments: [], hasIssue: false)
        #expect(!sessions.gatesPushes(quick))
        // Wanting the gate isn't being gated: claude has to have been started with the hook.
        var notStarted = session()
        notStarted.gateInstalled = nil
        #expect(sessions.wantsGate(notStarted) && !sessions.gatesPushes(notStarted))
        notStarted.gateInstalled = false
        #expect(!sessions.gatesPushes(notStarted))
    }

    @Test func aWorkflowWithoutALocalStageDoesNotWantTheGateWhateverItWasStartedWith() {
        let sessions = store()
        defer { clean() }
        var made = session()
        made.workflow = SessionWorkflow(activity: "work", id: "w", name: "W", local: nil)
        #expect(!sessions.wantsGate(made) && !sessions.gatesPushes(made))
        made.workflow = SessionWorkflow(activity: "work", id: "w", name: "W", local: [AgentStage(id: "l", when: "local", steps: [])])
        #expect(!sessions.wantsGate(made) && !sessions.gatesPushes(made))
    }

    @Test func onlyAReviewerInTheLocalStageTakesThePlaceOfPairReview() {
        let sessions = store()
        defer { clean() }
        let command = AgentStep(id: "c", command: "make lint")
        let reviewer = AgentStep(id: "r")
        #expect(sessions.replacesPairReview(session(steps: [reviewer])))
        #expect(sessions.replacesPairReview(session(steps: [command, reviewer])))
        // Commands alone gate the push, and look at nothing the way a second agent does.
        let commands = session(steps: [command])
        #expect(sessions.gatesPushes(commands) && !sessions.replacesPairReview(commands))
        var none = session()
        none.workflow = nil
        #expect(!sessions.replacesPairReview(none))
    }

    @Test func aSessionWithOnlyCommandsInItsLocalStageKeepsItsPairReviewRequest() {
        let sessions = store(), made = session(steps: [AgentStep(id: "c", command: "make lint")])
        defer { clean(made.id) }
        sessions.add(made)
        sessions.reviewRequested(made.id, note: "")
        // Pair review's answers go through `deliver`, to `pendingPrompts`, not to what the local review owes.
        #expect(sessions.pendingPrompts[made.id]?.contains("no separate pair review") != true)
        // With a reviewer in the stage it is replaced.
        let reviewed = session()
        defer { clean(reviewed.id) }
        sessions.add(reviewed)
        sessions.reviewRequested(reviewed.id, note: "")
        #expect(sessions.pendingPrompts[reviewed.id]?.contains("no separate pair review") == true)
    }

    @Test func theSettingsGetTheHookOnlyForASessionThatWantsTheGateAndKeepWhetherTheyDid() throws {
        let sessions = store()
        defer { clean() }
        func hooks(_ settings: String) throws -> [String] {
            let object = try #require(try JSONSerialization.jsonObject(with: Data(settings.utf8)) as? [String: Any])
            let groups = try #require((object["hooks"] as? [String: Any])?["PreToolUse"] as? [[String: Any]])
            return groups.filter { $0["matcher"] as? String == LocalReviewGate.matcher }
                .flatMap { ($0["hooks"] as? [[String: Any]]) ?? [] }.compactMap { $0["command"] as? String }
        }
        var wants = session()
        wants.gateInstalled = nil
        sessions.add(wants)
        let with = sessions.localSettings(for: wants, directory: "/tmp/s", rules: SessionRules.current)
        #expect(try hooks(with) == [LocalReviewGate.hookCommand(directory: "/tmp/s")])
        #expect(sessions.sessions[wants.id]?.gateInstalled == true)

        // No local stage: no hook, and the session keeps that it has none.
        var plain = session()
        plain.workflow = nil
        plain.gateInstalled = true
        sessions.add(plain)
        #expect(try hooks(sessions.localSettings(for: plain, directory: "/tmp/s", rules: SessionRules.current)).isEmpty)
        #expect(sessions.sessions[plain.id]?.gateInstalled == false)

        // A scheduled run's session: none, so handing it back later doesn't gate it.
        var routine = session()
        var scheduled = Routine.new(org: "acme", harnessRepo: "acme/harness", kind: .code, name: "Tidy dependencies")
        scheduled.limit = .draftPR
        routine.routineRun = RoutineRunInfo(routine: scheduled, run: UUID())
        routine.gateInstalled = nil
        sessions.add(routine)
        #expect(try hooks(sessions.localSettings(for: routine, directory: "/tmp/s", rules: SessionRules.current)).isEmpty)
        sessions.update(routine.id) { $0.routineRun = nil }
        #expect(sessions.wantsGate(sessions.sessions[routine.id]!) && !sessions.gatesPushes(sessions.sessions[routine.id]!))
    }

    @Test func aGatedSessionWithAReviewerIsNotGivenThePairReviewScriptOrLeaveToRunIt() throws {
        let sessions = store()
        defer { clean() }
        func allowed(_ made: CodeSession) throws -> [String] {
            let object = try #require(try JSONSerialization.jsonObject(with: Data(sessions.localSettings(for: made, directory: "/tmp/s", rules: SessionRules.current).utf8)) as? [String: Any])
            return ((object["permissions"] as? [String: Any])?["allow"] as? [String]) ?? []
        }
        func start(_ made: CodeSession) -> String { SessionScript.start(made, root: "~/Code/acme/api", directory: #""$HOME"/.gannin/sessions/x"#) }
        func brief(_ made: CodeSession) -> String { SessionBrief.make(session: made, record: nil, detail: nil, parent: nil, harness: nil) }

        // Decided from the session alone, before its settings are written (`gateInstalled` is nil).
        var gated = session()
        gated.gateInstalled = nil
        #expect(gated.gateReplacesPairReview)
        #expect(!start(gated).contains("ready-for-review"))
        #expect(!brief(gated).contains("ready-for-review"))
        #expect(try !allowed(gated).contains { $0.contains("ready-for-review") })

        // Commands alone look at nothing, so pair review stays.
        let commands = session(steps: [AgentStep(id: "c", command: "make test")])
        #expect(!commands.gateReplacesPairReview)
        #expect(start(commands).contains("ready-for-review"))
        #expect(brief(commands).contains("ready-for-review"))
        #expect(try allowed(commands).contains { $0.contains("ready-for-review") })

        // No local stage, or not gated at all.
        var plain = session()
        plain.workflow = nil
        #expect(start(plain).contains("ready-for-review"))
        #expect(try allowed(plain).contains { $0.contains("ready-for-review") })
        var sandboxed = session()
        sandboxed.sandbox = "box"
        #expect(!sandboxed.gateReplacesPairReview)
    }

    // MARK: Stopping a round for real

    /// A session whose worktree exists and whose one step is a command that
    /// records its pid in `pidFile` and then sleeps; run by the real scripts.
    private func sleepingSession(pidFile: URL) throws -> CodeSession {
        var made = session(steps: [AgentStep(id: "c", command: "echo $$ > '\(pidFile.path)'; exec sleep 300")])
        made.harnessPath = folder.appending(path: "harness").path
        try FileManager.default.createDirectory(at: URL(filePath: SessionStore.worktreePath(for: made)), withIntermediateDirectories: true)
        return made
    }

    private func waitForFile(_ url: URL) async -> Bool {
        for _ in 0..<400 where !FileManager.default.fileExists(atPath: url.path) { try? await Task.sleep(for: .milliseconds(25)) }
        return FileManager.default.fileExists(atPath: url.path)
    }

    private func isGone(_ pid: Int32) async -> Bool {
        for _ in 0..<100 where kill(pid, 0) == 0 { try? await Task.sleep(for: .milliseconds(50)) }
        return kill(pid, 0) != 0
    }

    /// Starts a round with the real scripts, waits for its command to be running, then calls `stop`.
    private func stopsARoundsRealCommand(endsRound: Bool = true, _ stop: (SessionStore, UUID) -> Void) async throws {
        defer { clean() }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let pidFile = folder.appending(path: "pid")
        let sessions = store(), made = try sleepingSession(pidFile: pidFile)
        defer { clean(made.id) }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111", in: SessionStore.worktreePath(for: made)), for: made.id)
        #expect(await waitForFile(pidFile))
        let pid = try #require(Int32(String(contentsOf: pidFile, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)))
        defer { kill(pid, SIGKILL) }
        #expect(kill(pid, 0) == 0)

        stop(sessions, made.id)

        // A quit leaves the round registered, as saved, so only the process is checked for every way.
        #expect(await isGone(pid))
        if endsRound { #expect(sessions.localRounds[made.id] == nil) }
    }

    @Test func stoppingARoundKillsItsCommandRunByTheRealScripts() async throws {
        try await stopsARoundsRealCommand { sessions, id in sessions.cancelLocalReview(id) }
    }

    @Test func endingASessionKillsTheCommandOfItsRoundRunByTheRealScripts() async throws {
        try await stopsARoundsRealCommand { sessions, id in sessions.end(id) }
    }

    @Test func removingASessionKillsTheCommandOfItsRoundRunByTheRealScripts() async throws {
        try await stopsARoundsRealCommand { sessions, id in sessions.remove(id) }
    }

    @Test func quittingKillsTheCommandOfARoundRunByTheRealScripts() async throws {
        try await stopsARoundsRealCommand(endsRound: false) { sessions, _ in sessions.stopLocalRoundsForQuit() }
    }

    // MARK: A round the app left behind

    @Test func removingASessionStopsItsRoundAndForgetsItWithTheFakeSeams() async throws {
        let sessions = store(), calls = Calls(), cancels = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, delay: .milliseconds(300), replies: [empty])
        recordCancels(sessions, cancels)
        sessions.add(made)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        let round = try #require(await started(sessions, made.id))
        sessions.remove(made.id)
        #expect(sessions.localRounds[made.id] == nil)
        #expect(sessions.sessions[made.id] == nil)
        #expect(await eventually { cancels.all == [SessionStore.combined(LocalReviewRunner.cancelScripts(entries: round.entries, tagPrefix: round.tag))] })
    }

    @Test func aCommandLeftRunningByACrashedAppIsKilledWhenTheSessionsAreLoaded() async throws {
        defer { clean() }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let pidFile = folder.appending(path: "pid"), tag = UUID().uuidString
        var made = session()
        made.localReview = LocalReviewRun(status: .running, round: 1, sha: "aaaaaaa1111", requestToken: "tok-1", roundTag: tag)
        defer { clean(made.id) }
        let first = store()
        first.add(made)
        first.flushSave()

        // The round's real script starts its command, then is killed with the app.
        let script = LocalReviewRunner.commandScript("echo $$ > '\(pidFile.path)'; exec sleep 300", in: folder, tag: "\(tag)-0", timeout: 300)
        let process = Process()
        process.executableURL = URL(filePath: "/bin/bash")
        process.arguments = ["-s"]
        let input = Pipe()
        process.standardInput = input
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        input.fileHandleForWriting.write(Data(script.utf8))
        try input.fileHandleForWriting.close()
        #expect(await waitForFile(pidFile))
        let pid = try #require(Int32(String(contentsOf: pidFile, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)))
        defer { kill(pid, SIGKILL) }
        kill(process.processIdentifier, SIGKILL)
        process.waitUntilExit()
        #expect(kill(pid, 0) == 0)

        // A process that leads a group of its own, whose pid a run folder of this round names but with
        // another start time: the pid has since been given to something unrelated, which recovery must leave alone.
        let bystander = Process()
        bystander.executableURL = URL(filePath: "/usr/bin/perl")
        bystander.arguments = ["-e", "setpgrp(0, 0); exec 'sleep', '300'"]
        try bystander.run()
        defer { bystander.terminate() }
        let reused = FileManager.default.temporaryDirectory.appending(path: "gannin-command.\(WorktreeCopy.safeName(tag))-1", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: reused, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: reused) }
        try "\(bystander.processIdentifier)\n".write(to: reused.appending(path: "pid"), atomically: true, encoding: .utf8)
        try "Mon Jan  1 00:00:00 2001\n".write(to: reused.appending(path: "started"), atomically: true, encoding: .utf8)
        // Let perl make itself a group leader before recovery looks.
        try await Task.sleep(for: .milliseconds(300))

        let again = store()
        #expect(again.sessions[made.id]?.localReview?.status == .idle)
        await again.localRecovery?.value
        #expect(await isGone(pid))
        #expect(bystander.isRunning)
        // Nothing of it was running, so its folder is gone.
        #expect(!FileManager.default.fileExists(atPath: reused.path))
    }

    @Test func aRoundWaitsForWhatTheLastOneLeftRunningToBeStopped() async throws {
        defer { clean() }
        var made = session()
        made.localReview = LocalReviewRun(status: .running, round: 1, sha: "aaaaaaa1111", requestToken: "tok-1", roundTag: "old-round")
        defer { clean(made.id) }
        let first = store()
        first.add(made)
        prepare(made.id)
        first.flushSave()

        let again = store(), order = Calls(), calls = Calls()
        let expected = LocalReviewRunner.recoveryScript(tagPrefix: "old-round")
        again.localReviewRecover = { script in
            order.add("recover")
            #expect(script == expected)
            try? await Task.sleep(for: .milliseconds(200))
            order.add("recovered")
        }
        let inner = fake(calls, replies: [empty])
        again.localReviewRunner = { script in
            if order.all.last != "round" { order.add("round") }
            return await inner(script)
        }
        again.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(again, made.id) { $0?.status == .clear })
        #expect(order.all == ["recover", "recovered", "round"])
    }

    @Test func aRoundWithNothingLeftBehindRunsNoRecovery() {
        defer { clean() }
        let made = session()
        defer { clean(made.id) }
        let first = store()
        first.add(made)
        first.flushSave()
        #expect(store().localRecovery == nil)
    }

    /// Reads a request for `made` and checks that it was ignored. A request a
    /// gated session takes is registered (`localRounds`) and its token
    /// remembered (`localSeenTokens`) before `localReviewRequestRead` returns,
    /// and its repository lookup and round only follow from that
    /// registration, so both being empty on return means no lookup was
    /// started and nothing will follow. The request's file is left: only an
    /// answered request's file is removed.
    private func expectIgnored(_ made: CodeSession, sourceLocation: SourceLocation = #_sourceLocation) throws {
        let sessions = store(), calls = Calls(), lookups = Calls()
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.localReviewTop = { directory in
            lookups.add(directory)
            return SessionStore.RepositoryTop(path: directory, isRepository: true)
        }
        sessions.add(made)
        let file = requestFile(prepare(made.id), "tok-1")
        try request("tok-1", "aaaaaaa1111").write(to: file, atomically: true, encoding: .utf8)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(sessions.localRounds[made.id] == nil, sourceLocation: sourceLocation)
        #expect(sessions.localSeenTokens[made.id] == nil, sourceLocation: sourceLocation)
        #expect(sessions.localQueued[made.id] == nil, sourceLocation: sourceLocation)
        #expect(sessions.sessions[made.id]?.localReview == nil, sourceLocation: sourceLocation)
        #expect(lookups.all.isEmpty && calls.all.isEmpty, sourceLocation: sourceLocation)
        #expect(FileManager.default.fileExists(atPath: file.path), sourceLocation: sourceLocation)
    }

    @Test func aRequestToGateAQuickChangeIsIgnored() throws {
        var made = session()
        made.quickChange = QuickChangeInfo(note: "Tweak", attachments: [], hasIssue: true)
        defer { clean(made.id) }
        try expectIgnored(made)
    }

    @Test func aPersonalSpecialistIsCalledReviewerInTheRound() {
        let personal = HarnessSpecialist(path: "personal/alex", name: "personal/alex", title: "Alex the Coach", summary: nil, provider: nil, model: nil, focus: nil, soul: "Be kind.")
        let participant = LocalReviewRunner.participant(for: AgentStep(id: "r", specialist: "personal/alex"), specialists: ["personal/alex": personal])
        #expect(participant.label == "Reviewer")
        #expect(participant.persona.contains("Be kind."))
        // Named but not found: still not named in a message.
        #expect(LocalReviewRunner.participant(for: AgentStep(id: "r", specialist: "personal/gone"), specialists: [:]).label == "Reviewer")
    }

    // MARK: A round

    @Test func aRequestRunsARoundAndAClearCommitIsLetThrough() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        prepare(made.id)

        sessions.localReviewRequestRead(request("tok-1", "abc1234567"), for: made.id)
        // Registered the moment it is read, while its repository is still being looked up.
        #expect(sessions.localRounds[made.id]?.sha == "abc1234567")
        #expect(await wait(sessions, made.id) { $0?.status == .clear })

        let run = sessions.sessions[made.id]?.localReview
        #expect(run?.round == 1 && run?.sha == "abc1234567" && run?.requestToken == "tok-1")
        #expect(run?.directory == worktree)
        #expect(run?.results.count == 1)
        #expect(cleared(made.id) == "abc1234567\n")
        #expect(owedText(sessions, made.id)?.contains("clear for abc1234 (round 1)") == true)
        // The round stays registered until the request file is removed.
        #expect(await eventually { sessions.localRounds[made.id] == nil })
    }

    @Test func aHeldRoundSendsItsFindingsAndTheNextOneChecksThemAgain() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [major, empty])
        sessions.add(made)
        prepare(made.id)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        #expect(cleared(made.id) == nil)
        #expect(owedText(sessions, made.id)?.contains("holds the push") == true)
        #expect(owedText(sessions, made.id)?.contains("- [major] a.swift:3: Off by one (Gannin's reviewer)") == true)
        let earlier = sessions.sessions[made.id]?.localReview?.check(for: worktree).earlier ?? []
        #expect(earlier.map(\.finding.comment) == ["Off by one"])
        #expect(earlier.map(\.stepID) == ["r"])

        // The agent fixes it, commits and pushes again: a new commit, a new request.
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(sessions.sessions[made.id]?.localReview?.round == 2)
        #expect(cleared(made.id) == "bbbbbbb2222\n")
        let prompt = LocalReview.reviewPrompt(persona: "", base: "origin/main", earlier: earlier.map(\.finding))
        let second = calls.all.filter { $0.contains("--allowedTools") }.last ?? ""
        #expect(second.contains(Data(prompt.utf8).base64EncodedString()))
    }

    @Test func aRequestAlreadyTakenIsNotRunAgainAndTheNextCheckStartsAtRoundOne() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        prepare(made.id)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(await eventually { sessions.localRounds[made.id] == nil })
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(sessions.localRounds[made.id] == nil)
        #expect(calls.claudeCount == 1)

        // A commit let through ends the check: the next starts over.
        sessions.localReviewRequestRead(request("tok-2", "ccccccc3333"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.sha == "ccccccc3333" && $0?.status == .clear })
        #expect(sessions.sessions[made.id]?.localReview?.round == 1)
        #expect(sessions.sessions[made.id]?.localReview?.check(for: worktree).earlier.isEmpty == true)
    }

    @Test func aSecondRequestForTheSameCommitWhileARoundRunsIsAnsweredByItsMessage() async throws {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, delay: .milliseconds(300), replies: [empty])
        sessions.add(made)
        let directory = prepare(made.id)
        let second = requestFile(directory, "tok-2")
        try request("tok-2", "aaaaaaa1111").write(to: second, atomically: true, encoding: .utf8)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        sessions.localReviewRequestRead(request("tok-2", "aaaaaaa1111"), for: made.id)
        #expect(sessions.localQueued[made.id]?.map(\.token) == ["tok-2"])
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        // Its message is the answer: no round of its own, and its file is gone.
        #expect(await eventually { sessions.localQueued[made.id]?.isEmpty ?? true && !FileManager.default.fileExists(atPath: second.path) })
        #expect(calls.claudeCount == 1)
        #expect(sessions.localRounds[made.id] == nil)
        #expect(cleared(made.id) == "aaaaaaa1111\n")
    }

    @Test func aRequestForAnotherCommitWhileARoundRunsGetsItsOwnRoundAfterIt() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, delay: .milliseconds(200), replies: [empty])
        sessions.add(made)
        prepare(made.id)

        head.perRound = ["aaaaaaa1111", "bbbbbbb2222"]
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        // Each is answered with a message of its own.
        #expect(await wait(sessions, made.id) { $0?.sha == "bbbbbbb2222" && $0?.status == .clear })
        #expect(calls.claudeCount == 2)
        #expect(cleared(made.id) == "aaaaaaa1111\nbbbbbbb2222\n")
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.contains("clear for aaaaaaa") && told.contains("clear for bbbbbbb"), "\(told)")
    }

    @Test func aRequestForAnotherRepositoryWhileARoundRunsGetsItsOwnRound() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, delay: .milliseconds(200), replies: [empty])
        sessions.add(made)
        prepare(made.id)
        // A harness session's issue folder holds several repositories: `web`
        // is pushed while `api`'s round runs, and the agent was told a round
        // started for it.
        head.perRound = ["aaaaaaa1111", "ccccccc3333"]
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111", in: worktree + "/api"), for: made.id)
        sessions.localReviewRequestRead(request("tok-2", "ccccccc3333", in: worktree + "/web"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.directory == worktree + "/web" && $0?.status == .clear })
        #expect(calls.claudeCount == 2)
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.contains("clear for aaaaaaa") && told.contains("clear for ccccccc"), "\(told)")
    }

    @Test func aRequestReadWhileAnotherIsBeingLookedUpIsNotLostWhenThatOneIsHeldElsewhere() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        prepare(made.id)
        // The first request is from outside the worktree; the second, read while
        // its repository is still being looked up, is from inside it.
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111", in: "/Users/someone/other-repo"), for: made.id)
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.sha == "bbbbbbb2222" && $0?.status == .clear })
        #expect(sessions.sessions[made.id]?.localReview?.elsewhere?.sha == "aaaaaaa1111")
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.contains("only covers this session's worktree") && told.contains("clear for bbbbbbb"), "\(told)")
    }

    @Test func theRequestFileIsRemovedOnceItsRoundIsOver() async throws {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        let directory = SessionStore.directory(for: made.id)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let file = requestFile(directory, "tok-1")
        try request("tok-1", "aaaaaaa1111").write(to: file, atomically: true, encoding: .utf8)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(await eventually { !FileManager.default.fileExists(atPath: file.path) })
    }

    @Test func aRequestNobodyHasSeenIsLeftWhenTheRoundIsOver() async throws {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        let directory = SessionStore.directory(for: made.id)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        // Another request's file, not yet read, is a request of its own: it
        // stands when this round ends, and is run when it is read.
        let other = requestFile(directory, "tok-9")
        try request("tok-9", "ddddddd4444").write(to: other, atomically: true, encoding: .utf8)
        let own = requestFile(directory, "tok-1")
        try request("tok-1", "aaaaaaa1111").write(to: own, atomically: true, encoding: .utf8)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(await eventually { !FileManager.default.fileExists(atPath: own.path) })
        #expect(FileManager.default.fileExists(atPath: other.path))
        #expect(owedText(sessions, made.id)?.contains("clear for aaaaaaa") == true)
    }

    @Test func onceARoundIsOverARequestIsANewPush() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(await eventually { sessions.localRounds[made.id] == nil })
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(sessions.localRounds[made.id] != nil)
    }

    @Test func aClearListThatCantBeReadIsNotRewrittenFromNothing() async throws {
        let sessions = store(), calls = Calls(), made = session()
        let directory = prepare(made.id)
        let file = directory.appending(path: LocalReviewGate.clearFile)
        defer {
            try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file.path)
            clean(made.id)
        }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        // A file this process can't read in a folder it can write: replacing
        // it would succeed, and drop the commit already let through.
        try "earlier0000\n".write(to: file, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o000], ofItemAtPath: file.path)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        #expect(owedText(sessions, made.id)?.contains("couldn't record") == true)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file.path)
        #expect(cleared(made.id) == "earlier0000\n")
    }

    @Test func endingASessionStopsItsRound() async throws {
        let sessions = store(), calls = Calls(), cancels = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, delay: .milliseconds(300), replies: [empty])
        recordCancels(sessions, cancels)
        sessions.add(made)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        let round = try #require(await started(sessions, made.id))
        sessions.end(made.id)
        #expect(sessions.localRounds[made.id] == nil)
        #expect(sessions.sessions[made.id]?.localReview?.status == .idle)
        // What the round started is killed, through the scripts its entries name.
        let wanted = LocalReviewRunner.cancelScripts(entries: round.entries, tagPrefix: round.tag)
        #expect(!wanted.isEmpty)
        #expect(await eventually { cancels.all == [SessionStore.combined(wanted)] })
        // The agent was told to wait for the round's message: it is told the
        // round was stopped when it next starts.
        #expect(owedText(sessions, made.id)?.contains("stopped its local review of aaaaaaa") == true)
    }

    @Test func theNoteForAnAgentWhoseSessionEndedSurvivesAQuitUntilItIsSent() async throws {
        defer { clean() }
        let first = store(), calls = Calls(), made = session()
        first.localReviewRunner = fake(calls, delay: .milliseconds(300), replies: [empty])
        recordCancels(first, Calls())
        first.add(made)
        first.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        first.end(made.id)
        let note = try #require(first.sessions[made.id]?.localReview?.owedMessage)
        #expect(note.contains("stopped its local review of aaaaaaa"))
        first.flushSave()

        // Quit before claude was started again: the note is read back and waits to be sent.
        let again = store()
        #expect(again.sessions[made.id]?.localReview?.owedMessage == note)
        // Kept with the session, not in memory: a ready claude is told it is owed.
        #expect(again.pendingPrompts[made.id] == nil && again.owesLocalReview(made.id))
        // Sent, it is cleared, so a later start doesn't send it again.
        var submitted: [String] = []
        again.pendingPromptSent = { _, text in submitted.append(text) }
        again.sendPendingPrompt(made.id)
        #expect(submitted == [note])
        #expect(again.sessions[made.id]?.localReview?.owedMessage == nil)
        #expect(again.pendingPrompts[made.id] == nil)
    }

    @Test func aRoundsMessageNotYetSentSurvivesAQuitAndIsSentOnce() async throws {
        defer { clean() }
        let first = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        first.localReviewRunner = fake(calls, replies: [empty])
        first.add(made)
        prepare(made.id)
        first.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(first, made.id) { $0?.status == .clear })
        // Claude wasn't ready for it, so it is kept with the session.
        let owed = try #require(first.sessions[made.id]?.localReview?.owedMessage)
        #expect(owed.contains("clear for aaaaaaa"))
        // Only with the session: the same text isn't also queued in memory to be matched against later.
        #expect(first.pendingPrompts[made.id] == nil)
        first.flushSave()

        let again = store()
        #expect(again.sessions[made.id]?.localReview?.owedMessage == owed)
        #expect(again.pendingPrompts[made.id] == nil)
        again.sendPendingPrompt(made.id)
        #expect(again.sessions[made.id]?.localReview?.owedMessage == nil)
        #expect(again.pendingPrompts[made.id] == nil)
        // Sending again sends nothing.
        again.sendPendingPrompt(made.id)
        #expect(again.pendingPrompts[made.id] == nil)
        again.flushSave()
        #expect(store().pendingPrompts[made.id] == nil)
    }

    @Test func whatIsOwedIsPutBeforeWhatIsQueuedAndTheTwoAreNeverMatchedByText() {
        #expect(SessionStore.prompt("findings", owing: ["result"]) == "result\n\nfindings")
        #expect(SessionStore.prompt("findings", owing: ["one", "two"]) == "one\n\ntwo\n\nfindings")
        // A queue that happens to contain the owed text is still a queue: both are sent.
        #expect(SessionStore.prompt("result\n\nfindings", owing: ["result"]) == "result\n\nresult\n\nfindings")
        #expect(SessionStore.prompt(nil, owing: ["result"]) == "result")
        #expect(SessionStore.prompt("findings", owing: []) == "findings")
        #expect(SessionStore.prompt(nil, owing: []) == nil)
    }

    @Test func aPieceOwedIsSentOnceWhateverIsAppendedBetweenItAndTheNext() {
        let sessions = store(), made = session()
        defer { clean(made.id) }
        sessions.add(made)
        sessions.queueLocalReview("verdict", for: made.id)
        // Pair review's text lands between two owed pieces, and its text happens to repeat one.
        sessions.deliver("verdict", to: made.id)
        sessions.queueLocalReview("note", for: made.id)
        var submitted: [String] = []
        sessions.pendingPromptSent = { _, text in submitted.append(text) }
        sessions.sendPendingPrompt(made.id)
        #expect(submitted == ["verdict\n\nnote\n\nverdict"])
        #expect(sessions.sessions[made.id]?.localReview?.owed.isEmpty == true && sessions.pendingPrompts[made.id] == nil)
    }

    @Test func aNewRoundKeepsWhatWasOwedAndWhatPairReviewQueued() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        prepare(made.id)
        sessions.queueLocalReview("an earlier verdict", for: made.id, owner: "tok-0")
        sessions.deliver("pair review findings", to: made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(sessions.pendingPrompts[made.id] == "pair review findings")
        let owed = sessions.sessions[made.id]?.localReview?.owed ?? []
        // Pieces leave by being sent, or by their own round's stop: not because another round began.
        #expect(owed.map(\.owner) == ["tok-0", "tok-1"])
        #expect(owed.first?.text == "an earlier verdict" && owed.last?.text.contains("clear for aaaaaaa") == true)
    }

    @Test func sendingAPromptThatReplacedTheQueuedResultClearsWhatWasOwedOnce() async throws {
        defer { clean() }
        let first = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        first.localReviewRunner = fake(calls, replies: [empty])
        first.add(made)
        prepare(made.id)
        first.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(first, made.id) { $0?.status == .clear })
        let owed = try #require(first.sessions[made.id]?.localReview?.owedMessage)
        // Pair review findings replace the queue outright.
        first.pendingPrompts[made.id] = "findings"
        var submitted: [String] = []
        first.pendingPromptSent = { _, text in submitted.append(text) }
        first.sendPendingPrompt(made.id)
        // What went to the agent is the verdict it was owed, then the findings, once.
        #expect(submitted == [owed + "\n\nfindings"])
        #expect(first.sessions[made.id]?.localReview?.owedMessage == nil)
        #expect(first.pendingPrompts[made.id] == nil)
        // Sent once, and not restored by a relaunch.
        first.flushSave()
        let again = store()
        #expect(again.pendingPrompts[made.id] == nil)
        #expect(!owed.isEmpty)
    }

    @Test func aNewRoundNeverTakesBackWhatTheLastOneStillOwedTheAgent() async throws {
        defer { clean() }
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, delay: .milliseconds(200), replies: [major, empty])
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        let held = try #require(sessions.sessions[made.id]?.localReview?.owedMessage)
        #expect(held.contains("holds the push"))

        // Another request's round starts: the first's verdict is still owed, as it may be
        // the answer to a push that is still waiting for it.
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(await started(sessions, made.id) != nil)
        #expect(sessions.sessions[made.id]?.localReview?.owedMessage == held)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        let owed = try #require(sessions.sessions[made.id]?.localReview?.owed)
        #expect(owed.map(\.owner) == ["tok-1", "tok-2"])
        #expect(owed[0].text.contains("holds the push") && owed[1].text.contains("clear for bbbbbbb"))
    }

    @Test func aRepositorysVerdictIsNotLostWhenAnotherRepositorysRequestArrives() async throws {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [major, empty])
        sessions.add(made)
        prepare(made.id)
        // `api`'s verdict (unsent) and an answer owed for a push from elsewhere, then
        // `web`'s request: neither is taken back by `web`'s round.
        sessions.localReviewRequestRead(request("tok-0", "ccccccc3333", in: "/Users/someone/other-repo"), for: made.id)
        #expect(await eventually { sessions.sessions[made.id]?.localReview?.elsewhere != nil && sessions.localRounds[made.id] == nil })
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111", in: worktree + "/api"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222", in: worktree + "/web"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.directory == worktree + "/web" && $0?.status != .running })
        let owed = try #require(sessions.sessions[made.id]?.localReview?.owed)
        #expect(owed.map(\.owner) == ["tok-0", "tok-1", "tok-2"])
    }

    @Test func aFixedMajorDoesNotComeBackWhenItsReviewerLaterFailsToAnswer() async throws {
        let sessions = store(), calls = Calls(), made = session(steps: [AgentStep(id: "c", command: "make"), AgentStep(id: "r")])
        defer { clean(made.id) }
        let failing = Switch()
        // Round 1 the reviewer raises a major; round 2 it answers [] (fixed) but the command
        // fails, so the reviewer isn't charged; round 3 it gives no answer.
        sessions.localReviewRunner = fake(calls, commandFails: failing, replies: [major, empty, "no list here"])
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        failing.value = true
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.sha == "bbbbbbb2222" && $0?.status == .holding })
        #expect(sessions.sessions[made.id]?.localReview?.check(for: worktree).earlier.isEmpty == true)
        failing.value = false
        sessions.localReviewRequestRead(request("tok-3", "ccccccc3333"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.sha == "ccccccc3333" && $0?.status != .running })
        #expect(sessions.sessions[made.id]?.localReview?.status == .clear)
        let told = sessions.sessions[made.id]?.localReview?.owed.last?.text ?? ""
        #expect(!told.contains("Still open"), "\(told)")
    }

    @Test func aRequestForACommitACrashedRoundAlreadyClearedIsAnsweredNotDropped() async throws {
        defer { clean() }
        let first = store(), made = session()
        defer { clean(made.id) }
        var running = made
        running.localReview = LocalReviewRun(status: .running, round: 1, sha: "aaaaaaa1111", requestToken: "tok-1")
        first.add(running)
        // The clear was written, and the save that would have said so was lost.
        let directory = prepare(made.id)
        try "aaaaaaa1111\n".write(to: directory.appending(path: LocalReviewGate.clearFile), atomically: true, encoding: .utf8)
        let file = requestFile(directory, "tok-1")
        try request("tok-1", "aaaaaaa1111").write(to: file, atomically: true, encoding: .utf8)
        first.flushSave()

        let again = store()
        again.localReviewRecover = { _ in }
        #expect(again.sessions[made.id]?.localReview?.status == .idle)
        again.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await eventually { again.sessions[made.id]?.localReview?.owed.isEmpty == false })
        #expect(again.sessions[made.id]?.localReview?.owedMessage?.contains("already cleared aaaaaaa") == true)
        #expect(again.localRounds[made.id] == nil)
        #expect(await eventually { !FileManager.default.fileExists(atPath: file.path) })
    }

    @Test func aQuitDuringARoundKeepsWhatWasOwedFromBeforeIt() async throws {
        defer { clean() }
        let first = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        first.localReviewRunner = fake(calls, delay: .milliseconds(500), replies: [major, empty])
        recordCancels(first, Calls())
        first.add(made)
        prepare(made.id)
        first.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(first, made.id) { $0?.status == .holding })
        first.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(await started(first, made.id) != nil)
        first.flushSave()

        // The held round's message is still owed: it may answer a push still waiting
        // for it, and is sent before the rerun's. Kept on the run, not in memory.
        let again = store()
        again.localReviewRecover = { _ in }
        #expect(again.sessions[made.id]?.localReview?.status == .idle)
        #expect(again.sessions[made.id]?.localReview?.owed.map(\.owner) == ["tok-1"])
        #expect(again.pendingPrompts[made.id] == nil)
    }

    /// What quitting asks to be killed names the run folders the round's own
    /// scripts make (`gannin-claude-review.<tag>-<step>`), whatever builds the
    /// cancel script; the real scripts are run in `quittingKillsTheCommandOfARoundRunByTheRealScripts`.
    @Test func quittingAsksForOneScriptThatNamesEveryRunTheRoundStartedAndLeavesTheRoundRunning() async throws {
        let sessions = store(), calls = Calls(), cancels = Calls(), made = session(steps: [AgentStep(id: "c", command: "make"), AgentStep(id: "r")])
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, delay: .milliseconds(300), replies: [empty])
        recordCancels(sessions, cancels)
        sessions.add(made)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        let round = try #require(await started(sessions, made.id))
        let name = WorktreeCopy.safeName(round.tag)
        sessions.stopLocalRoundsForQuit()
        // Killed there and then, not left to a task that may never run, with one script for both steps so quitting waits for one shell.
        #expect(cancels.all.count == 1)
        let script = cancels.all.first ?? ""
        #expect(script.contains("gannin-command.\(name)-0") && script.contains("gannin-claude-review.\(name)-1"))
        #expect(script.components(separatedBy: "kill -TERM").count > 2)
        // Still running, as saved, so the next launch runs it again.
        #expect(sessions.sessions[made.id]?.localReview?.status == .running)
    }

    @Test func endingASessionWithNoRoundSaysNothing() {
        let sessions = store(), made = session()
        defer { clean(made.id) }
        sessions.add(made)
        sessions.end(made.id)
        #expect(sessions.pendingPrompts[made.id] == nil)
    }

    @Test func aSessionThatIsntGatedIgnoresARequest() throws {
        var made = session()
        made.workflow = nil
        defer { clean(made.id) }
        try expectIgnored(made)
        // Wanting the gate isn't enough: claude wasn't started with the hook.
        var notStarted = session()
        notStarted.gateInstalled = false
        defer { clean(notStarted.id) }
        try expectIgnored(notStarted)
    }

    @Test func theSameRequestToAGatedSessionIsTakenAtOnce() async throws {
        // What `expectIgnored` checks for is there for a gated session as soon as the request is read.
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(sessions.localRounds[made.id]?.resolving == true)
        #expect(sessions.localSeenTokens[made.id] == ["tok-1"])
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
    }

    // MARK: Where a push runs

    @Test func aRequestForAnotherDirectoryIsNotRunAndTheSessionIsToldWhereToPush() async throws {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        let file = requestFile(prepare(made.id), "tok-1")
        let elsewhere = request("tok-1", "aaaaaaa1111", in: "/Users/someone/other-repo")
        try elsewhere.write(to: file, atomically: true, encoding: .utf8)

        sessions.localReviewRequestRead(elsewhere, for: made.id)
        #expect(await eventually { sessions.sessions[made.id]?.localReview?.elsewhere != nil && sessions.localRounds[made.id] == nil })
        // Kept, so the panel can let it through.
        #expect(sessions.sessions[made.id]?.localReview?.elsewhere == LocalReviewRun.ElsewherePush(directory: "/Users/someone/other-repo", sha: "aaaaaaa1111"))
        #expect(sessions.sessions[made.id]?.localReview?.status == .idle)
        #expect(calls.all.isEmpty)
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.contains(worktree) && told.contains("/Users/someone/other-repo") && told.contains("push from inside") && told.contains("Push Anyway"))
        #expect(await eventually { !FileManager.default.fileExists(atPath: file.path) })
        // Read again it isn't told again.
        let owedBefore = sessions.sessions[made.id]?.localReview?.owed.count
        sessions.localReviewRequestRead(elsewhere, for: made.id)
        try? await Task.sleep(for: .milliseconds(150))
        #expect(sessions.sessions[made.id]?.localReview?.owed.count == owedBefore)
    }

    /// Asks git for the repositories, as the app does: what is judged inside
    /// the worktree is the top level git names, with `..` and symbolic links
    /// (`/var` is `/private/var`) resolved, never the path the hook reported.
    @Test func aRepoFolderInsideTheWorktreeIsReviewedAndALookalikeOrADotDotPathIsNot() async throws {
        defer { clean() }
        let sessions = realStore(), calls = Calls()
        var (made, root, issue) = harnessSession()
        // A harness session's worktree holds one repository per repo; beside it, a
        // repository whose path starts with the worktree's, and one reached through `..`.
        let api = issue.appending(path: "api", directoryHint: .isDirectory)
        let lookalike = URL(filePath: issue.path + "-other", directoryHint: .isDirectory)
        let sibling = root.appending(path: ".worktrees/elsewhere", directoryHint: .isDirectory)
        for repository in [api, lookalike, sibling] { try makeRepository(at: repository) }
        defer { clean(made.id) }
        made.gateInstalled = true
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        prepare(made.id)
        func held() -> String? { sessions.sessions[made.id]?.localReview?.elsewhere.map { URL(filePath: $0.directory).resolvingSymlinksInPath().path } }

        sessions.localReviewRequestRead(request("tok-0", "aaaaaaa1111", in: lookalike.path), for: made.id)
        #expect(await eventually { held() == lookalike.resolvingSymlinksInPath().path && sessions.localRounds[made.id] == nil })
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111", in: issue.path + "/../elsewhere"), for: made.id)
        #expect(await eventually { held() == sibling.resolvingSymlinksInPath().path && sessions.localRounds[made.id] == nil })
        #expect(sessions.sessions[made.id]?.localReview?.status == .idle)
        #expect(calls.all.isEmpty && cleared(made.id) == nil)

        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222", in: api.path), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-2" && $0?.status == .clear })
        #expect(sessions.sessions[made.id]?.localReview?.sha == "bbbbbbb2222")
        // A `..` that comes back inside is inside.
        sessions.localReviewRequestRead(request("tok-3", "ccccccc3333", in: issue.path + "/api/../api"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-3" && $0?.status == .clear })
        #expect(cleared(made.id) == "bbbbbbb2222\nccccccc3333\n")
    }

    @Test func theGateRequestInTheHookFilesStartsARoundWhateverTheStateIs() async {
        for state in [nil, SessionState.needsYou.rawValue] {
            let sessions = store(), calls = Calls(), made = session()
            defer { clean(made.id) }
            sessions.localReviewRunner = fake(calls, replies: [empty])
            sessions.add(made)
            prepare(made.id)
            sessions.apply(HookFiles(state: state, gateRequests: [request("tok-1", "aaaaaaa1111")]), to: made)
            #expect(await eventually { sessions.localRounds[made.id] != nil }, "state \(state ?? "none")")
            #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-1" }, "state \(state ?? "none")")
        }
    }

    @Test func aPushFromElsewhereCanBeLetThroughByTheUser() async throws {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111", in: "/Users/someone/other-repo"), for: made.id)
        #expect(await eventually { sessions.sessions[made.id]?.localReview?.elsewhere != nil })
        sessions.pendingPrompts[made.id] = nil

        // A commit that isn't the held one is no business of this button's.
        sessions.pushAnywayElsewhere(made.id, sha: "zzzzzzz9999")
        try? await Task.sleep(for: .milliseconds(200))
        #expect(cleared(made.id) == nil)
        #expect(sessions.sessions[made.id]?.localReview?.elsewhere?.sha == "aaaaaaa1111")

        sessions.pushAnywayElsewhere(made.id, sha: "aaaaaaa1111")
        #expect(await eventually { sessions.sessions[made.id]?.localReview?.elsewhere == nil })
        #expect(cleared(made.id) == "aaaaaaa1111\n")
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.contains("aaaaaaa") && told.contains("/Users/someone/other-repo") && told.contains("without a review"))
        // Nothing was reviewed, so no round ran.
        #expect(calls.all.isEmpty)
    }

    @Test func aRoundInTheWorktreeLeavesAPushHeldFromElsewhereToBeLetThrough() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111", in: "/Users/someone/other-repo"), for: made.id)
        #expect(await eventually { sessions.sessions[made.id]?.localReview?.elsewhere != nil && sessions.localRounds[made.id] == nil })
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        // That round reviewed another commit: the held push is still held, and can still be let through.
        #expect(sessions.sessions[made.id]?.localReview?.elsewhere?.sha == "aaaaaaa1111")
        // Once the same commit is let through by a round in the worktree, it isn't held any more.
        sessions.localReviewRequestRead(request("tok-2b", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-2b" && $0?.status == .clear })
        #expect(sessions.sessions[made.id]?.localReview?.elsewhere == nil)
        // A newer push from elsewhere replaces it.
        sessions.localReviewRequestRead(request("tok-3", "ccccccc3333", in: "/Users/someone/third"), for: made.id)
        #expect(await eventually { sessions.sessions[made.id]?.localReview?.elsewhere == LocalReviewRun.ElsewherePush(directory: "/Users/someone/third", sha: "ccccccc3333") })
    }

    @Test func theHeldPushAndTheOwedMessageAreKeptWithTheSession() throws {
        var check = LocalReviewRun.RepositoryCheck()
        check.round = 2
        check.stepRounds = ["r": 1, "c": 0]
        check.reviewed = true
        let run = LocalReviewRun(
            status: .holding, round: 2, sha: "aaaaaaa1111", requestToken: "tok-1", owed: [LocalReviewRun.Owed(text: "Fix it.")], roundTag: "tag-1",
            pendingRecovery: ["old-tag"], elsewhere: LocalReviewRun.ElsewherePush(directory: "/elsewhere", sha: "bbbbbbb2222"), checks: ["/repo": check]
        )
        let again = try JSONDecoder().decode(LocalReviewRun.self, from: JSONEncoder().encode(run))
        #expect(again == run)
        // Older or newer data still reads: every key is optional, and the earlier name of the owed message is simply unknown.
        let old = try JSONDecoder().decode(LocalReviewRun.self, from: Data(#"{"status": "holding", "round": 2, "stoppedNote": "Old."}"#.utf8))
        #expect(old.status == .holding && old.round == 2 && old.owedMessage == nil && old.checks.isEmpty && old.roundTag == nil && old.elsewhere == nil)
        let odd = try JSONDecoder().decode(LocalReviewRun.self, from: Data(#"{"elsewhere": {"directory": 3}, "checks": {"/r": {"stepRounds": {"r": 2}}}}"#.utf8))
        #expect(odd.elsewhere == nil && odd.checks["/r"]?.stepRounds == ["r": 2])
        // What an earlier build kept as one string is still owed.
        let before = try JSONDecoder().decode(LocalReviewRun.self, from: Data(#"{"owedMessage": "Wait for it."}"#.utf8))
        #expect(before.owedMessage == "Wait for it.")
    }

    @Test func aChangeOfShapeInsideTheResultsLosesOnlyWhatChangedNotWhatIsOwedOrTheRoundsTag() throws {
        let json = #"""
        {"status": "holding", "round": 2, "sha": "aaaaaaa1111", "roundTag": "tag-9", "pendingRecovery": ["t"],
         "owed": [{"id": "6F9619FF-8B86-D011-B42D-00C04FC964FF", "text": "Fix it."}, {"id": 4}],
         "results": [
           {"stepID": "ok", "label": "L", "kind": "command", "provider": "Command", "status": "done", "summary": "Passed", "findings": [], "holdsAll": false},
           {"stepID": "newer", "label": "L", "kind": "reviewer", "provider": "x", "status": "done", "summary": "s", "findings": {"changed": "shape"}, "holdsAll": false},
           {"stepID": "also-ok", "label": "M", "kind": "reviewer", "provider": "x", "status": "holding", "summary": "s", "holdsAll": false,
            "findings": [{"path": "a", "comment": "c"}]}
         ],
         "checks": {"/r": {"round": 1, "earlier": [{"stepID": "a", "finding": {"nested": 1}}], "participants": {"x": {"label": 1}}, "stepRounds": {"r": 1}}}}
        """#
        let run = try JSONDecoder().decode(LocalReviewRun.self, from: Data(json.utf8))
        #expect(run.owedMessage == "Fix it." && run.roundTag == "tag-9" && run.pendingRecovery == ["t"])
        #expect(run.status == .holding && run.sha == "aaaaaaa1111")
        // A result whose findings changed shape is kept without them; the others are read whole.
        #expect(run.results.map(\.stepID) == ["ok", "newer", "also-ok"])
        #expect(run.results[1].findings.isEmpty)
        #expect(run.results.last?.findings.count == 1)
        #expect(run.checks["/r"]?.stepRounds == ["r": 1] && run.checks["/r"]?.earlier.isEmpty == true && run.checks["/r"]?.participants.isEmpty == true)
    }

    // MARK: Rounds are counted per review

    @Test func aReviewersRoundsAreNotUsedUpByPushesAFailingCommandHeld() async {
        let sessions = store(), calls = Calls()
        let made = session(steps: [AgentStep(id: "c", command: "make test"), AgentStep(id: "r", rounds: 2)])
        defer { clean(made.id) }
        let failing = Switch(true)
        sessions.localReviewRunner = fake(calls, commandFails: failing, replies: [major])
        sessions.add(made)
        prepare(made.id)

        // Three pushes held by the failing command: the reviewer reads each, and isn't charged for them.
        for n in 1...3 {
            sessions.localReviewRequestRead(request("tok-\(n)", "aaaaaaa000\(n)"), for: made.id)
            #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-\(n)" && $0?.status == .holding })
        }
        #expect(calls.claudeCount == 3)
        #expect(sessions.sessions[made.id]?.localReview?.check(for: worktree).stepRounds["r"] == 0)

        // The command is fixed, in code the reviewer hasn't seen: it has both its rounds left.
        failing.value = false
        sessions.localReviewRequestRead(request("tok-4", "bbbbbbb0004"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-4" && $0?.status == .holding })
        #expect(calls.claudeCount == 4)
        #expect(sessions.sessions[made.id]?.localReview?.check(for: worktree).stepRounds["r"] == 1)
        #expect(cleared(made.id) == nil)

        sessions.localReviewRequestRead(request("tok-5", "ccccccc0005"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-5" && $0?.status == .clear })
        #expect(calls.claudeCount == 5)
        #expect(sessions.sessions[made.id]?.localReview?.check(for: worktree).stepRounds["r"] == 2)
        #expect(cleared(made.id) == "ccccccc0005\n")

        // A commit let through ends the check: the counts start over.
        sessions.localReviewRequestRead(request("tok-6", "ddddddd0006"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-6" && $0?.status != .running })
        #expect(sessions.sessions[made.id]?.localReview?.check(for: worktree).stepRounds["r"] == 1)
    }

    // MARK: Changes that aren't committed

    @Test func aCommitIsNotClearedWhileTheWorktreeHasChangesNotCommitted() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        let dirty = Switch(true)
        sessions.localReviewRunner = fake(calls, dirty: dirty, replies: [empty])
        sessions.add(made)
        prepare(made.id)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        #expect(cleared(made.id) == nil)
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.contains("holds the push") && told.contains("- M a.swift") && told.contains("Commit them"))
        // The reviewer read it, but wasn't charged: the code it read isn't what is pushed.
        #expect(sessions.sessions[made.id]?.localReview?.check(for: worktree).stepRounds["r"] == 0)

        dirty.value = false
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-2" && $0?.status == .clear })
        #expect(cleared(made.id) == "bbbbbbb2222\n")
        #expect(sessions.sessions[made.id]?.localReview?.check(for: worktree).stepRounds["r"] == 1)
    }

    // MARK: What a crash left running

    @Test func aRoundLeftRunningByAQuitIsRecoveredBeforeTheNextRoundStarts() async throws {
        defer { clean() }
        let first = store(), made = session()
        defer { clean(made.id) }
        first.add(made)
        prepare(made.id)
        first.update(made.id) { $0.localReview = LocalReviewRun(status: .running, round: 1, sha: "aaaaaaa1111", requestToken: "tok-1", roundTag: "tag-old") }
        first.flushSave()

        let again = store(), order = Calls()
        again.localReviewRecover = { script in
            order.add("recover-start " + (script.contains("gannin-local-review.tag-old") && script.contains("gannin-*.tag-old-*") ? "right" : "wrong"))
            try? await Task.sleep(for: .milliseconds(300))
            order.add("recover-end")
        }
        let inner = fake(order, replies: [empty])
        again.localReviewRunner = { script in
            if script.contains("symbolic-ref") { order.add("round-start") }
            return await inner(script)
        }
        // Its round is interrupted, not counted, and its request runs again.
        #expect(again.sessions[made.id]?.localReview?.status == .idle)
        #expect(again.sessions[made.id]?.localReview?.roundTag == nil)
        again.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(again, made.id) { $0?.status == .clear })

        let events = order.all.filter { $0.hasPrefix("recover") || $0 == "round-start" }
        #expect(events == ["recover-start right", "recover-end", "round-start"])
    }

    @Test func nothingIsRecoveredWhenNoRoundWasRunning() async throws {
        defer { clean() }
        let first = store(), made = session()
        first.add(made)
        first.update(made.id) { $0.localReview = LocalReviewRun(status: .holding, round: 1, sha: "aaaaaaa1111", roundTag: nil) }
        first.flushSave()
        let again = store(), recovered = Calls()
        again.localReviewRecover = { recovered.add($0) }
        try? await Task.sleep(for: .milliseconds(200))
        #expect(recovered.all.isEmpty)
        #expect(again.localRecovery == nil)
    }

    // MARK: Stopping, with the real scripts

    private nonisolated static func bashNow(_ script: String, environment: [String: String]) -> (status: Int32, output: String, error: String) {
        let process = Process()
        process.executableURL = URL(filePath: "/bin/bash")
        process.arguments = ["-s"]
        process.environment = environment
        let input = Pipe(), output = Pipe(), errors = Pipe()
        process.standardInput = input
        process.standardOutput = output
        process.standardError = errors
        do { try process.run() } catch { return (-1, "", error.localizedDescription) }
        input.fileHandleForWriting.write(Data(script.utf8))
        try? input.fileHandleForWriting.close()
        let out = output.fileHandleForReading.readDataToEndOfFile()
        let err = errors.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return (process.terminationStatus, String(decoding: out, as: UTF8.self), String(decoding: err, as: UTF8.self))
    }

    @Test func endingASessionKillsItsRoundsCommandThroughTheRealScripts() async throws {
        defer { clean() }
        let root = FileManager.default.temporaryDirectory.appending(path: "LocalReviewSessionTests-real-\(UUID().uuidString)", directoryHint: .isDirectory)
        let tmp = root.appending(path: "tmp"), probe = root.appending(path: "probe")
        var made = session(steps: [AgentStep(id: "c", command: "echo $$ > '\(probe.appending(path: "pid").path)'; exec sleep 300")])
        made.harnessPath = root.path
        let checkout = root.appending(path: ".worktrees/\(made.branch)")
        defer {
            try? FileManager.default.removeItem(at: root)
            clean(made.id)
        }
        for folder in [tmp, probe, checkout] { try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true) }
        let environment = ["PATH": "/usr/bin:/bin", "TMPDIR": tmp.path, "HOME": root.path]

        let sessions = store()
        sessions.localReviewRunner = { script in await Task.detached { Self.bashNow(script, environment: environment) }.value }
        sessions.localReviewCancel = { _ = Self.bashNow($0, environment: environment) }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111", in: checkout.path), for: made.id)

        let pidFile = probe.appending(path: "pid")
        #expect(await eventually { FileManager.default.fileExists(atPath: pidFile.path) })
        let command = try #require(Int32(String(contentsOf: pidFile, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)))
        defer { kill(command, SIGKILL) }
        #expect(kill(command, 0) == 0)

        let ended = Date.now
        sessions.end(made.id)
        #expect(await eventually { kill(command, 0) != 0 })
        #expect(Date.now.timeIntervalSince(ended) < 10)
        #expect(sessions.sessions[made.id]?.localReview?.status == .idle)
        // The round's folders go with it.
        #expect(await eventually { ((try? FileManager.default.contentsOfDirectory(atPath: tmp.path)) ?? ["?"]).isEmpty })
    }

    @Test func quittingStopsEverySessionsRoundWithOneScriptAndLeavesThemRunning() async throws {
        defer { clean() }
        let root = FileManager.default.temporaryDirectory.appending(path: "LocalReviewSessionTests-quit-\(UUID().uuidString)", directoryHint: .isDirectory)
        let tmp = root.appending(path: "tmp"), probe = root.appending(path: "probe")
        for folder in [tmp, probe] { try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true) }
        // Plain bash, not the login shell the app runs scripts in.
        let environment = ["PATH": "/usr/bin:/bin", "TMPDIR": tmp.path, "HOME": root.path]
        let sessions = store(), cancels = Calls()
        sessions.localReviewRunner = { script in await Task.detached { Self.bashNow(script, environment: environment) }.value }
        sessions.localReviewCancel = { script in
            cancels.add(script)
            _ = Self.bashNow(script, environment: environment)
        }
        var pids: [Int32] = [], ids: [UUID] = []
        defer {
            for pid in pids { kill(pid, SIGKILL) }
            try? FileManager.default.removeItem(at: root)
            for id in ids { clean(id) }
        }
        // Two sessions, each with a round whose command is running.
        for (index, branch) in ["7-tidy", "8-other"].enumerated() {
            let pidFile = probe.appending(path: "pid-\(index)")
            var made = session(steps: [AgentStep(id: "c", command: "echo $$ > '\(pidFile.path)'; exec sleep 300")])
            made.branch = branch
            made.harnessPath = root.path
            let checkout = root.appending(path: ".worktrees/\(branch)")
            try FileManager.default.createDirectory(at: checkout, withIntermediateDirectories: true)
            ids.append(made.id)
            sessions.add(made)
            prepare(made.id)
            sessions.localReviewRequestRead(request("tok-\(index)", "aaaaaaa111\(index)", in: checkout.path), for: made.id)
            #expect(await eventually { FileManager.default.fileExists(atPath: pidFile.path) })
            pids.append(try #require(Int32(String(contentsOf: pidFile, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines))))
        }
        #expect(pids.allSatisfy { kill($0, 0) == 0 })

        sessions.stopLocalRoundsForQuit()
        // One script for both, run before it returns, and both rounds still saved as running for the next launch.
        #expect(cancels.all.count == 1)
        for id in ids { #expect(sessions.sessions[id]?.localReview?.status == .running) }
        for pid in pids { #expect(await isGone(pid)) }
    }

    @Test func quittingWithNoRoundStartedRunsNoScript() async {
        let sessions = store(), cancels = Calls(), calls = Calls(), open = Switch(false), made = session()
        defer { clean(made.id) }
        recordCancels(sessions, cancels)
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.stopLocalRoundsForQuit()
        #expect(cancels.all.isEmpty)
        // A request whose repository is still being looked up has started nothing to stop.
        sessions.localReviewTop = { directory in
            for _ in 0..<400 where !open.value { try? await Task.sleep(for: .milliseconds(10)) }
            return SessionStore.RepositoryTop(path: directory, isRepository: true)
        }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(sessions.localRounds[made.id]?.resolving == true)
        sessions.stopLocalRoundsForQuit()
        #expect(cancels.all.isEmpty)
        open.value = true
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
    }

    // MARK: Where a round runs, and a worktree that can't be trusted to be clean

    private func git(_ arguments: [String], in directory: URL) throws {
        let process = Process()
        process.executableURL = URL(filePath: "/usr/bin/git")
        process.arguments = ["-c", "user.email=t@example.com", "-c", "user.name=T"] + arguments
        process.currentDirectoryURL = directory
        process.environment = ProcessInfo.processInfo.environment.merging(["GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_SYSTEM": "/dev/null"]) { $1 }
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitUntilExit()
    }

    /// What `git <arguments>` prints in `directory`, without its trailing newline.
    private func gitOutput(_ arguments: [String], in directory: URL) throws -> String {
        let process = Process()
        process.executableURL = URL(filePath: "/usr/bin/git")
        process.arguments = arguments
        process.currentDirectoryURL = directory
        process.environment = ProcessInfo.processInfo.environment.merging(["GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_SYSTEM": "/dev/null"]) { $1 }
        let output = Pipe()
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        try process.run()
        let data = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// A repository with a commit at `directory`, made if it isn't there.
    private func makeRepository(at directory: URL) throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try git(["init", "-q"], in: directory)
        try git(["commit", "--allow-empty", "-q", "-m", "first"], in: directory)
    }

    /// A harness session whose worktree (its issue's folder) is `<folder>/harness/.worktrees/7-tidy`.
    private func harnessSession() -> (CodeSession, root: URL, issue: URL) {
        var made = session()
        made.harnessPath = folder.appending(path: "harness").path
        return (made, URL(filePath: made.harnessPath!), URL(filePath: SessionStore.worktreePath(for: made), directoryHint: .isDirectory))
    }

    @Test func aPushFromASubdirectoryRunsItsRoundAtTheRepositoryTopLevel() async throws {
        defer { clean() }
        let sessions = realStore(), calls = Calls()
        var (made, _, issue) = harnessSession()
        // In a harness session the worktree is the issue's folder, holding a repository per repo.
        let repo = issue.appending(path: "api", directoryHint: .isDirectory)
        try makeRepository(at: repo)
        let sub = repo.appending(path: "docs-site/src", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: sub, withIntermediateDirectories: true)
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        made.gateInstalled = true
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111", in: sub.path), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        // Commands and the reviewer's copy are made at the top level, never in the subdirectory.
        let prepare = try #require(calls.all.first { $0.contains("symbolic-ref") })
        #expect(prepare.contains("/harness/.worktrees/7-tidy/api' ||"))
        #expect(!calls.all.contains { $0.contains("docs-site") })
    }

    @Test func aPushFromAnIssueFolderThatIsNotARepositoryIsHeldFromElsewhereNotRunAgainstTheHarness() async throws {
        defer { clean() }
        let sessions = realStore(), calls = Calls()
        var (made, root, issue) = harnessSession()
        // The harness is a repository; its issue's folder is not, so git finds the harness around it.
        try makeRepository(at: root)
        try FileManager.default.createDirectory(at: issue, withIntermediateDirectories: true)
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        made.gateInstalled = true
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111", in: issue.path), for: made.id)
        #expect(await eventually { sessions.sessions[made.id]?.localReview?.elsewhere != nil })
        // Git names it with symbolic links resolved (/private/var for /var).
        let held = try #require(sessions.sessions[made.id]?.localReview?.elsewhere?.directory)
        #expect(URL(filePath: held).resolvingSymlinksInPath().path == root.resolvingSymlinksInPath().path)
        #expect(sessions.localRounds[made.id] == nil)
        #expect(calls.all.isEmpty)
        #expect(cleared(made.id) == nil)
    }

    @Test func aPushFromElsewhereWhileARoundRunsIsRecordedAndAnswered() async throws {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        head.moved = "aaaaaaa1111"
        sessions.localReviewRunner = fake(calls, delay: .milliseconds(400), replies: [empty])
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(sessions.localRounds[made.id] != nil)
        // The agent pushes the harness plan meanwhile.
        sessions.localReviewRequestRead(request("tok-2", "ccccccc3333", in: "/Users/someone/harness"), for: made.id)
        #expect(await eventually { sessions.sessions[made.id]?.localReview?.elsewhere == LocalReviewRun.ElsewherePush(directory: "/Users/someone/harness", sha: "ccccccc3333") })
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.contains("/Users/someone/harness") && told.contains("Push Anyway"))
        // The round it ran beside is unaffected.
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(cleared(made.id) == "aaaaaaa1111\n")
    }

    @Test func aWorktreeWhoseStatusCantBeReadHoldsTheRoundAndRunsNoReviewer() async {
        let sessions = store(), made = session(), calls = Calls()
        defer { clean(made.id) }
        sessions.localReviewRunner = { script in
            calls.add(script)
            if script.contains("symbolic-ref") { return (0, "\n\(LocalReviewRunner.uncheckedMarker)git status failed\n", "") }
            if script.contains("--allowedTools") { _ = calls.nextClaude() }
            return (0, "ok", "")
        }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        #expect(cleared(made.id) == nil)
        #expect(calls.claudeCount == 0)
        #expect(owedText(sessions, made.id)?.contains("couldn't check whether the worktree has changes") == true)
        #expect(sessions.sessions[made.id]?.localReview?.check(for: worktree).stepRounds["r"] == 0)
    }

    @Test func aRoundHeldAtItsStartForUncommittedChangesRunsNoReviewerAndAddsNoFindings() async {
        let sessions = store(), made = session(), calls = Calls(), startDirty = Switch(true)
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, startDirty: startDirty, replies: [major])
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        // The start script reported the change, not the end one: the reviewer never ran.
        #expect(calls.claudeCount == 0)
        let run = sessions.sessions[made.id]?.localReview
        #expect(run?.check(for: worktree).earlier.isEmpty == true)
        #expect(run?.check(for: worktree).stepRounds["r"] == 0)
        #expect(run?.results.first?.summary.hasPrefix("Not run") == true)
        #expect(owedText(sessions, made.id)?.contains("the reviewers weren't run") == true)

        // Committed, the next round reviews it, and the earlier hold cost the reviewer nothing.
        startDirty.value = false
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-2" && $0?.status == .holding })
        #expect(calls.claudeCount == 1)
        #expect(sessions.sessions[made.id]?.localReview?.check(for: worktree).stepRounds["r"] == 1)
    }

    @Test func aRoundsMessageIsOwedInTheSameUpdateAsItsStatus() async {
        let sessions = store(), made = session(), calls = Calls()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        prepare(made.id)
        // Every change to the session, as it is made: a quit lands between any two of them, so
        // the status that says the round is over must never be saved without the message.
        var finishedWithoutMessage = 0, finished = 0
        sessions.sessionChanged = { id, session in
            guard id == made.id, let run = session.localReview, run.status == .clear || run.status == .holding else { return }
            finished += 1
            if run.owedMessage == nil { finishedWithoutMessage += 1 }
        }
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(finished > 0 && finishedWithoutMessage == 0)
    }

    @Test func aClearRoundIsOnDiskWithItsMessageWithoutWaitingForTheSaveDelay() async throws {
        defer { clean() }
        // A save delay no test waits out: only a save made at once reaches the disk.
        let sessions = SessionStore(harness: HarnessStore(auth: AuthStore()), directory: folder, saveDelay: .seconds(3600))
        sessions.localReviewTop = { SessionStore.RepositoryTop(path: $0, isRepository: true) }
        let calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(cleared(made.id) == "aaaaaaa1111\n")
        // `gate-clear` already lets the push through, so the session file says so too, with the message owed.
        let file = folder.appending(path: "Sessions.json")
        func saved() -> LocalReviewRun? {
            guard let data = try? Data(contentsOf: file), let all = try? JSONDecoder().decode([CodeSession].self, from: data) else { return nil }
            return all.first { $0.id == made.id }?.localReview
        }
        #expect(await eventually { saved()?.status == .clear })
        let run = try #require(saved())
        #expect(run.owed.map(\.owner) == ["tok-1"])
        #expect(run.owedMessage?.contains("clear for aaaaaaa") == true)
    }

    @Test func stoppingARoundTellsTheAgentUnlessTheCallerSendsItsOwnMessage() async {
        let sessions = store(), made = session(), calls = Calls()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, delay: .milliseconds(500), replies: [empty])
        sessions.localReviewCancel = { _ in }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(sessions.cancelLocalReview(made.id) == "aaaaaaa1111")
        #expect(owedText(sessions, made.id)?.contains("stopped its local review of aaaaaaa") == true)
        #expect(sessions.sessions[made.id]?.localReview?.owedMessage?.contains("stopped its local review") == true)

        sessions.pendingPrompts[made.id] = nil
        sessions.update(made.id) { $0.localReview?.owed = [] }
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(sessions.cancelLocalReview(made.id, notify: false) == "bbbbbbb2222")
        #expect(sessions.pendingPrompts[made.id] == nil && sessions.sessions[made.id]?.localReview?.owed.isEmpty == true)
    }

    // MARK: When a reviewer gives no answer

    @Test func aReviewerThatGivesNoAnswerInALaterRoundKeepsItsEarlierMajorHolding() async {
        // A command that passes, so each commit counts as looked at whether or not the reviewer answers.
        let sessions = store(), calls = Calls(), made = session(steps: [AgentStep(id: "c", command: "make"), AgentStep(id: "r")])
        defer { clean(made.id) }
        // Round 1 finds a major; round 2's reviewer answers with no list of findings.
        sessions.localReviewRunner = fake(calls, replies: [major, "I couldn't make up my mind."])
        sessions.add(made)
        prepare(made.id)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-2" && $0?.status == .holding })
        // Nothing has said the major is dealt with: it isn't let through.
        #expect(cleared(made.id) == nil)
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.contains("Still open from an earlier round"))
        #expect(told.contains("- [major] a.swift:3: Off by one (Gannin's reviewer)"))
        #expect(told.contains("Reviewers that didn't answer"))

        // Its rounds run out, as they do for any reviewer: the third clears, and says it didn't answer.
        sessions.localReviewRequestRead(request("tok-3", "ccccccc3333"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-3" && $0?.status == .clear })
        #expect(cleared(made.id) == "ccccccc3333\n")
        #expect(owedText(sessions, made.id)?.contains("though a reviewer didn't answer") == true)
        // And the major it never re-confirmed is listed as open, not dropped.
        #expect(owedText(sessions, made.id)?.contains("Still open from an earlier round: the reviewer never answered again") == true)
        #expect(owedText(sessions, made.id)?.contains("- [major] a.swift:3: Off by one") == true)
    }

    @Test func twoStepsThatShareALabelDontBringBackEachOthersFixedMajors() async {
        let sessions = store(), calls = Calls()
        var made = session()
        // Two stages, so the steps run one after the other and the fake's replies go to them in order.
        made.workflow = SessionWorkflow(activity: "work", id: "w", name: "W", local: [
            AgentStage(id: "l1", when: "local", steps: [AgentStep(id: "a")]),
            AgentStage(id: "l2", when: "local", steps: [AgentStep(id: "b")]),
        ])
        defer { clean(made.id) }
        // Round 1: step a finds a major and step b finds nothing. Round 2: a is fixed and says so; b gives no answer.
        let replies = [major, empty, empty, "no list"]
        let head = self.head
        sessions.localReviewRunner = { script in
            calls.add(script)
            if let state = Self.readState(script, head: head.value) { return state }
            if script.contains("--allowedTools") { return (0, replies[min(calls.nextClaude(), replies.count) - 1], "") }
            return (0, "ok", "")
        }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        #expect(sessions.sessions[made.id]?.localReview?.check(for: worktree).earlier.map(\.stepID) == ["a"])
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-2" && $0?.status == .clear })
        // Both steps are labelled "Gannin's reviewer". b's silence must not bring back the major a found and has since confirmed fixed.
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.contains("though a reviewer didn't answer"))
        #expect(!told.contains("Still open from an earlier round"), "\(told)")
        #expect(cleared(made.id) == "bbbbbbb2222\n")
    }

    @Test func aSpecialistFoundInTheFirstRoundIsKeptForTheRest() async {
        let sessions = store(), calls = Calls()
        var made = session(steps: [AgentStep(id: "r", rounds: 3)])
        var kept = LocalReviewRun.RepositoryCheck()
        kept.participants = ["r": LocalReviewRunner.Participant(label: "Kept", persona: "Be kind.\n\n", model: nil, provider: .claudeCode)]
        made.localReview = LocalReviewRun(checks: [LocalReviewRun.key(for: worktree): kept])
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [major])
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        // Who the step was resolved as in an earlier round is who it is now.
        #expect(owedText(sessions, made.id)?.contains("(Kept)") == true)
    }

    // MARK: Stopping and Push Anyway

    /// A session whose round is clear and is being written to `gate-clear` slowly; returns once the write has begun.
    private func recordingSession(_ sessions: SessionStore, _ made: CodeSession, written: Calls) async {
        sessions.localReviewRunner = fake(Calls(), replies: [empty])
        sessions.localReviewCancel = { _ in }
        sessions.localReviewRecord = { sha, directory in
            written.add(sha)
            try? await Task.sleep(for: .milliseconds(400))
            return await SessionStore.record(clear: sha, in: directory)
        }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        _ = await eventually { !written.all.isEmpty }
    }

    @Test func aStopWhileTheCleanCommitIsBeingRecordedDoesNothingAndTheSessionIsToldOnlyThatItIsClear() async {
        let sessions = store(), written = Calls(), made = session()
        defer { clean(made.id) }
        await recordingSession(sessions, made, written: written)
        // Stop lands while the write is under way: the hook already lets the commit go, so there is nothing to stop.
        sessions.stopLocalReview(made.id)
        sessions.cancelLocalReview(made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(cleared(made.id) == "aaaaaaa1111\n")
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.contains("clear for aaaaaaa") && !told.contains("stopped"))
        #expect(sessions.sessions[made.id]?.localReview?.round == 1)
    }

    @Test func pushAnywayWhileTheRoundsOwnClearVerdictIsBeingRecordedDoesNothing() async {
        let sessions = store(), written = Calls(), made = session()
        defer { clean(made.id) }
        await recordingSession(sessions, made, written: written)
        sessions.pushAnyway(made.id, sha: "aaaaaaa1111")
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        // One write and one message, and the commit is the review's own clearance, not an override.
        #expect(written.all == ["aaaaaaa1111"])
        #expect(cleared(made.id) == "aaaaaaa1111\n")
        #expect(sessions.sessions[made.id]?.localReview?.overridden == false)
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.contains("clear for aaaaaaa") && !told.contains("letting"))
    }

    @Test func aSecondPushAnywayWhileTheFirstIsWritingWritesAndSaysNothingMore() async {
        let sessions = store(), calls = Calls(), made = session(), written = Calls()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [major])
        sessions.localReviewCancel = { _ in }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        sessions.update(made.id) { $0.localReview?.owed = [] }
        sessions.localReviewRecord = { sha, directory in
            written.add(sha)
            try? await Task.sleep(for: .milliseconds(300))
            return await SessionStore.record(clear: sha, in: directory)
        }
        sessions.pushAnyway(made.id, sha: "aaaaaaa1111")
        // The row is still there while the write is under way, so the button can be pressed again.
        sessions.pushAnyway(made.id, sha: "aaaaaaa1111")
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        try? await Task.sleep(for: .milliseconds(500))
        #expect(written.all == ["aaaaaaa1111"])
        #expect(cleared(made.id) == "aaaaaaa1111\n")
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.components(separatedBy: "is letting aaaaaaa through").count == 2)
        // Once it has finished the commit is clear, so a later press does nothing either.
        sessions.pushAnyway(made.id, sha: "aaaaaaa1111")
        #expect(written.all.count == 1)
    }

    @Test func aSecondPushAnywayElsewhereWhileTheFirstIsWritingWritesOnce() async {
        let sessions = store(), made = session(), written = Calls()
        defer { clean(made.id) }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "ccccccc3333", in: "/Users/someone/harness"), for: made.id)
        // The push is held once its repository has been looked up.
        #expect(await eventually { sessions.sessions[made.id]?.localReview?.elsewhere != nil })
        sessions.localReviewRecord = { sha, directory in
            written.add(sha)
            try? await Task.sleep(for: .milliseconds(300))
            return await SessionStore.record(clear: sha, in: directory)
        }
        sessions.pushAnywayElsewhere(made.id, sha: "ccccccc3333")
        sessions.pushAnywayElsewhere(made.id, sha: "ccccccc3333")
        #expect(await eventually { sessions.sessions[made.id]?.localReview?.elsewhere == nil })
        try? await Task.sleep(for: .milliseconds(400))
        #expect(written.all == ["ccccccc3333"])
        #expect(cleared(made.id) == "ccccccc3333\n")
    }

    @Test func pushAnywayWhileTheAgentPushesTheSameCommitAgainEndsTheRoundThatStarted() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        let major = major, empty = empty
        // The first round holds; the second, on the same commit, is slow.
        let head = self.head
        sessions.localReviewRunner = { script in
            calls.add(script)
            if let state = Self.readState(script, head: head.value) { return state }
            if script.contains("--allowedTools") {
                let n = calls.nextClaude()
                if n == 2 { try? await Task.sleep(for: .seconds(2)) }
                return (0, n == 1 ? major : empty, "")
            }
            return (0, "ok", "")
        }
        sessions.localReviewCancel = { _ in }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })

        sessions.localReviewRecord = { sha, directory in
            try? await Task.sleep(for: .milliseconds(300))
            return await SessionStore.record(clear: sha, in: directory)
        }
        sessions.pushAnyway(made.id, sha: "aaaaaaa1111")
        // The agent pushes the same commit again while Push Anyway writes.
        sessions.localReviewRequestRead(request("tok-2", "aaaaaaa1111"), for: made.id)
        #expect(sessions.localRounds[made.id] != nil)
        #expect(await wait(sessions, made.id) { $0?.status == .clear && $0?.overridden == true })
        // Not left running, with the panel showing clear and a round behind it.
        #expect(sessions.localRounds[made.id] == nil)
    }

    @Test func stoppingARoundLeavesItIdleAndItsLateResultIsIgnored() async throws {
        let sessions = store(), calls = Calls(), cancels = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, delay: .milliseconds(400), replies: [empty])
        recordCancels(sessions, cancels)
        sessions.add(made)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        let round = try #require(await started(sessions, made.id))
        // Let the reviewer start, so there is a late result to ignore.
        #expect(await eventually { calls.claudeCount == 1 })
        sessions.cancelLocalReview(made.id)
        // What it started is killed.
        #expect(await eventually { cancels.all == [SessionStore.combined(LocalReviewRunner.cancelScripts(entries: round.entries, tagPrefix: round.tag))] })
        #expect(!cancels.all.isEmpty)
        #expect(sessions.sessions[made.id]?.localReview?.status == .idle)
        // Not counted: the reviewers' rounds aren't used up by one that never finished.
        #expect(sessions.sessions[made.id]?.localReview?.round == 0)
        #expect(sessions.localRounds[made.id] == nil)
        try? await Task.sleep(for: .milliseconds(800))
        #expect(sessions.sessions[made.id]?.localReview?.status == .idle)
        #expect(cleared(made.id) == nil)
        // The agent was waiting on the round's message, so it is told the round was stopped, once.
        #expect(owedText(sessions, made.id) == "Gannin stopped its local review of aaaaaaa. Push again to have it checked.")
    }

    @Test func stoppingARoundRemovesTheRequestsItTookAndTheOnesQueuedBehindIt() async throws {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, delay: .milliseconds(400), replies: [empty])
        sessions.add(made)
        let directory = prepare(made.id)
        let first = requestFile(directory, "tok-1"), second = requestFile(directory, "tok-2")

        // The round's own request, then a newer one the agent wrote while it ran.
        try request("tok-1", "aaaaaaa1111").write(to: first, atomically: true, encoding: .utf8)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        try request("tok-2", "bbbbbbb2222").write(to: second, atomically: true, encoding: .utf8)
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        // Every token seen is remembered, so none is run when its file is read again.
        #expect(sessions.localSeenTokens[made.id] == ["tok-1", "tok-2"])
        #expect(sessions.localQueued[made.id]?.map(\.token) == ["tok-2"])

        sessions.cancelLocalReview(made.id)
        // The stop's message answers both: the queue is empty and the files are gone,
        // so a relaunch with nothing remembered can't start a round for either.
        #expect(sessions.localQueued[made.id] == nil)
        #expect(await eventually { !FileManager.default.fileExists(atPath: first.path) && !FileManager.default.fileExists(atPath: second.path) })
    }

    @Test func requestFilesAreRemovedByTokenOrAllAtOnceAndAFileBeingWrittenIsLeft() throws {
        let made = session()
        defer { clean(made.id) }
        let directory = prepare(made.id)
        let one = requestFile(directory, "tok-1"), two = requestFile(directory, "tok-2"), writing = requestFile(directory, ".tok-3")
        for (file, token) in [(one, "tok-1"), (two, "tok-2"), (writing, "tok-3")] {
            try request(token, "ddddddd4444").write(to: file, atomically: true, encoding: .utf8)
        }
        SessionStore.removeRequestsNow(in: directory, tokens: ["tok-1"])
        #expect(!FileManager.default.fileExists(atPath: one.path))
        #expect(FileManager.default.fileExists(atPath: two.path))
        SessionStore.removeRequestsNow(in: directory)
        #expect(!FileManager.default.fileExists(atPath: two.path))
        // Not a request yet: the hook moves it to its own name when it is whole.
        #expect(FileManager.default.fileExists(atPath: writing.path))
        // No folder, or nothing in it, is no error.
        SessionStore.removeRequestsNow(in: directory)
        SessionStore.removeRequestsNow(in: directory.appending(path: "missing"))
    }

    @Test func theStopButtonTellsTheSessionItsRoundWasStoppedAndTheRoundIsNotCounted() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, delay: .milliseconds(300), replies: [empty])
        sessions.add(made)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await started(sessions, made.id) != nil)
        #expect(sessions.sessions[made.id]?.localReview?.round == 1)
        sessions.stopLocalReview(made.id)
        #expect(sessions.sessions[made.id]?.localReview?.status == .idle)
        #expect(owedText(sessions, made.id)?.contains("stopped its local review of aaaaaaa") == true)
        // Stopped rounds would otherwise use up a reviewer's rounds, after which its blockers stop holding.
        #expect(sessions.sessions[made.id]?.localReview?.round == 0)

        sessions.localReviewRequestRead(request("tok-2", "aaaaaaa1111"), for: made.id)
        #expect(await started(sessions, made.id) != nil)
        #expect(sessions.sessions[made.id]?.localReview?.round == 1)
    }

    @Test func theStopNoteSurvivesAQuitAndIsSentOnce() async throws {
        defer { clean() }
        let first = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        first.localReviewRunner = fake(calls, delay: .milliseconds(300), replies: [empty])
        recordCancels(first, Calls())
        first.add(made)
        first.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await started(first, made.id) != nil)
        first.stopLocalReview(made.id)
        let note = try #require(first.sessions[made.id]?.localReview?.owedMessage)
        #expect(note.contains("stopped its local review of aaaaaaa"))
        first.flushSave()

        let again = store()
        // Kept with the session, not in memory.
        #expect(again.sessions[made.id]?.localReview?.owedMessage == note)
        #expect(again.pendingPrompts[made.id] == nil)
        again.sendPendingPrompt(made.id)
        again.sendPendingPrompt(made.id)
        #expect(again.sessions[made.id]?.localReview?.owedMessage == nil)
        #expect(again.pendingPrompts[made.id] == nil)
        again.flushSave()
        #expect(store().pendingPrompts[made.id] == nil)
    }

    @Test func theStopButtonDoesNothingWhenNoRoundIsRunning() {
        let sessions = store(), made = session()
        defer { clean(made.id) }
        sessions.add(made)
        recordCancels(sessions, Calls())
        sessions.stopLocalReview(made.id)
        #expect(sessions.pendingPrompts[made.id] == nil)
        // A check saved as running with no round behind it (the round is the
        // registered one, not the saved status) has nothing to stop either.
        sessions.update(made.id) { $0.localReview = LocalReviewRun(status: .running, round: 1, sha: "aaaaaaa1111", requestToken: "tok-1") }
        sessions.stopLocalReview(made.id)
        #expect(owedText(sessions, made.id) == nil)
        #expect(sessions.sessions[made.id]?.localReview?.status == .running)
    }

    @Test func aStopForACheckThatIsNoLongerRunningSendsNoSecondStoppedMessage() {
        let sessions = store(), made = session()
        defer { clean(made.id) }
        sessions.add(made)
        recordCancels(sessions, Calls())
        // A round is registered, but the check was already stopped (idle): the status guard, not an empty registry, decides.
        sessions.update(made.id) { $0.localReview = LocalReviewRun(status: .idle, round: 0, sha: "aaaaaaa1111", requestToken: "tok-1") }
        sessions.localRounds[made.id] = LocalRoundInProgress(task: Task {}, entries: [], tag: "t", sha: "aaaaaaa1111")
        sessions.stopLocalReview(made.id)
        #expect(sessions.localRounds[made.id] == nil)
        #expect(owedText(sessions, made.id) == nil)
        #expect(sessions.sessions[made.id]?.localReview?.status == .idle)
    }

    @Test func pushAnywayAfterTheReviewClearedTheCommitDoesNotOverrideIt() async {
        let sessions = store(), calls = Calls(), wrote = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        prepare(made.id)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        sessions.update(made.id) { $0.localReview?.owed = [] }
        // Whatever Push Anyway does after this is a write; count them.
        sessions.localReviewRecord = { sha, directory in
            wrote.add(sha)
            return await SessionStore.record(clear: sha, in: directory)
        }
        // The confirmation was open while the round finished: refused at once, so no write is started.
        #expect(sessions.pushAnyway(made.id, sha: "aaaaaaa1111") == false)
        #expect(wrote.all.isEmpty)
        #expect(sessions.sessions[made.id]?.localReview?.overridden == false)
        #expect(cleared(made.id) == "aaaaaaa1111\n")
        #expect(owedText(sessions, made.id) == nil)
    }

    @Test func aRequestLeftByAQuitIsMootOnceTheCommitIsLetThrough() async throws {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        // As a relaunch leaves a round a quit interrupted: idle, its token forgotten.
        var interrupted = made
        interrupted.localReview = LocalReviewRun(status: .idle, round: 0, sha: "aaaaaaa1111")
        sessions.add(interrupted)
        let file = requestFile(prepare(made.id), "tok-1")
        try request("tok-1", "aaaaaaa1111").write(to: file, atomically: true, encoding: .utf8)

        // Push Anyway before the request is read again.
        sessions.pushAnyway(made.id, sha: "aaaaaaa1111")
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(await eventually { !FileManager.default.fileExists(atPath: file.path) })
        // Read after all (the file was read before it was removed): not run on a commit already through.
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        // Looked up first, then dropped.
        #expect(await eventually { sessions.localRounds[made.id] == nil })
        #expect(calls.claudeCount == 0)
        // A different commit is a new push.
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(sessions.localRounds[made.id] != nil)
    }

    @Test func pushAnywayAfterAStopLetsTheCommitThrough() async {
        let sessions = store(), made = session()
        defer { clean(made.id) }
        var stopped = made
        stopped.localReview = LocalReviewRun(status: .idle, round: 0, sha: "aaaaaaa1111", requestToken: "tok-1")
        sessions.add(stopped)
        prepare(made.id)
        sessions.pushAnyway(made.id, sha: "aaaaaaa1111")
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(cleared(made.id) == "aaaaaaa1111\n")
    }

    @Test func pushAnywayLetsThroughOnlyTheCommitTheConfirmationNamed() async {
        let sessions = store(), made = session()
        defer { clean(made.id) }
        var held = made
        held.localReview = LocalReviewRun(status: .holding, round: 1, sha: "bbbbbbb2222", requestToken: "tok-2")
        sessions.add(held)
        prepare(made.id)
        // The dialog was opened for aaaaaaa; the agent has pushed bbbbbbb since.
        sessions.pushAnyway(made.id, sha: "aaaaaaa1111")
        try? await Task.sleep(for: .milliseconds(200))
        #expect(sessions.sessions[made.id]?.localReview?.status == .holding)
        #expect(cleared(made.id) == nil)

        sessions.pushAnyway(made.id, sha: "bbbbbbb2222")
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(cleared(made.id) == "bbbbbbb2222\n")
    }

    @Test func pushAnywayWhileARoundRunsStopsItAndLetsItsCommitThrough() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        let release = Switch(false)
        sessions.localReviewRunner = fake(calls, until: release, replies: [empty])
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await started(sessions, made.id) != nil)
        // The reviewer is waiting, so the round is still running when Push Anyway is pressed.
        #expect(await eventually { calls.claudeCount == 1 })

        sessions.pushAnyway(made.id, sha: "aaaaaaa1111")
        #expect(sessions.localRounds[made.id] == nil)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        let run = sessions.sessions[made.id]?.localReview
        #expect(run?.overridden == true)
        // The stopped round's late result is ignored: only the override was told to the session.
        release.value = true
        #expect(await eventually { calls.reviewerReturned })
        for _ in 0..<20 { await Task.yield() }
        #expect(sessions.sessions[made.id]?.localReview?.overridden == true)
        #expect(owedText(sessions, made.id)?.contains("letting aaaaaaa through") == true)
        #expect(owedText(sessions, made.id)?.contains("clear for aaaaaaa") == false)
    }

    @Test func pushAnywayForAHeldCommitLeavesTheRoundOfANewerPushRunning() async {
        let sessions = store(), calls = Calls(), lookups = Calls(), release = Switch(false), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [major, empty])
        // The second request's repository lookup waits for the test.
        sessions.localReviewTop = { directory in
            if lookups.nextClaude() == 2 { for _ in 0..<1000 where !release.value { try? await Task.sleep(for: .milliseconds(10)) } }
            return SessionStore.RepositoryTop(path: directory, isRepository: true)
        }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        // The agent pushes a newer commit; its request is being looked up when Push Anyway is confirmed for the held one.
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(sessions.localRounds[made.id]?.sha == "bbbbbbb2222")
        #expect(sessions.pushAnyway(made.id, sha: "aaaaaaa1111"))
        // The newer push is not stopped: it still gets its round.
        #expect(sessions.localRounds[made.id]?.sha == "bbbbbbb2222")
        release.value = true
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-2" && $0?.status == .clear })
        #expect(calls.claudeCount == 2)
        #expect(cleared(made.id)?.contains("bbbbbbb2222") == true)
    }

    @Test func pushAnywayKeepsRequestsForOtherCommitsQueuedAndAnswersTheOnesForItsOwn() async {
        let sessions = store(), calls = Calls(), release = Switch(false), made = session()
        defer { clean(made.id) }
        head.perRound = ["aaaaaaa1111", "bbbbbbb2222"]
        sessions.localReviewRunner = fake(calls, until: release, replies: [empty])
        sessions.localReviewCancel = { _ in }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await started(sessions, made.id) != nil)
        sessions.localReviewRequestRead(request("tok-2", "aaaaaaa1111"), for: made.id)
        sessions.localReviewRequestRead(request("tok-3", "bbbbbbb2222"), for: made.id)
        #expect(sessions.localQueued[made.id]?.map(\.token) == ["tok-2", "tok-3"])

        #expect(sessions.pushAnyway(made.id, sha: "aaaaaaa1111"))
        // The same commit's request is answered by Push Anyway's message; the other commit's still waits for its round.
        #expect(sessions.localQueued[made.id]?.map(\.token) != ["tok-2", "tok-3"])
        #expect(sessions.localQueued[made.id]?.contains { $0.sha == "aaaaaaa1111" } != true)
        release.value = true
        #expect(await wait(sessions, made.id) { $0?.sha == "bbbbbbb2222" && $0?.status == .clear })
        #expect(cleared(made.id)?.contains("bbbbbbb2222") == true)
    }

    @Test func aReviewerThatCanRunIsDecidedByTheStepsProviderElseItsSpecialists() {
        let known = HarnessSpecialist(path: "specialists/a.md", name: "a", title: "A", summary: nil, provider: "junie", model: nil, focus: nil, soul: "x")
        let unknown = HarnessSpecialist(path: "specialists/b.md", name: "b", title: "B", summary: nil, provider: "a-provider-from-the-future", model: nil, focus: nil, soul: "x")
        let specialists = ["a": known, "b": unknown]
        #expect(LocalReviewRunner.canRun(AgentStep(id: "r", specialist: "a"), specialists: specialists))
        // The specialist's provider is what the step runs on when it names none.
        #expect(!LocalReviewRunner.canRun(AgentStep(id: "r", specialist: "b"), specialists: specialists))
        // The step's own provider wins over its specialist's.
        #expect(LocalReviewRunner.canRun(AgentStep(id: "r", specialist: "b", provider: "junie"), specialists: specialists))
        // A specialist that isn't found leaves the step's own provider (Claude Code): the round fails it and counts it.
        #expect(LocalReviewRunner.canRun(AgentStep(id: "r", specialist: "ghost"), specialists: specialists))
        #expect(!LocalReviewRunner.canRun(AgentStep(id: "c", command: "make"), specialists: specialists))
    }

    @Test func whatTheSessionStartedWithDecidesWhetherItsReviewersReplacePairReview() {
        var made = session(steps: [AgentStep(id: "r", specialist: "b")])
        // Decided when the session started, with the specialist's unknown provider known.
        made.workflow?.localHasReviewer = false
        #expect(!made.localReviewHasReviewer && !made.gateReplacesPairReview)
        made.workflow?.localHasReviewer = true
        #expect(made.gateReplacesPairReview)
        // A session saved before it was kept reads the steps' own providers.
        made.workflow?.localHasReviewer = nil
        #expect(made.localReviewHasReviewer)
    }

    @Test func theBriefsLocalReviewSectionDoesNotDependOnWhetherTheHookIsInstalled() {
        var made = session()
        let before = brief(made)
        made.gateInstalled = nil
        let notYet = brief(made)
        made.gateInstalled = false
        #expect(brief(made) == notYet)
        #expect(before.contains("## Before you push") && notYet.contains("## Before you push"))
    }

    @Test func aStoppedRoundOneShowsAsStoppedNotAsWaiting() {
        var run = LocalReviewRun(status: .running, round: 1, sha: "aaaaaaa1111", requestToken: "tok-1")
        run.interrupt()
        #expect(run.round == 0)
        #expect(run.summary == "Stopped: the next push is checked again")
    }

    @Test func pushAnywayLetsTheHeldCommitThrough() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [major])
        sessions.add(made)
        prepare(made.id)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        sessions.pushAnyway(made.id, sha: "aaaaaaa1111")

        // The file is written off the main actor.
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        let run = sessions.sessions[made.id]?.localReview
        #expect(run?.overridden == true)
        #expect(cleared(made.id) == "aaaaaaa1111\n")
        #expect(owedText(sessions, made.id)?.contains("letting aaaaaaa through") == true)
    }

    @Test func aSessionRemovedWhilePushAnywayWritesDoesNotGetItsFolderBack() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [major])
        sessions.add(made)
        let directory = prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })

        // Push Anyway is pressed, and the session is removed while it writes: its
        // folder is deleted with it, and the write must not make it again.
        let wrote = Calls()
        sessions.localReviewRecord = { sha, directory in
            try? await Task.sleep(for: .milliseconds(200))
            let problem = await SessionStore.record(clear: sha, in: directory)
            wrote.add("done")
            return problem
        }
        sessions.pushAnyway(made.id, sha: "aaaaaaa1111")
        sessions.remove(made.id)
        try? FileManager.default.removeItem(at: directory)
        #expect(await eventually { !wrote.all.isEmpty })
        // A moment for what follows the write, which has nothing to do.
        try? await Task.sleep(for: .milliseconds(100))
        #expect(sessions.sessions[made.id] == nil)
        #expect(!FileManager.default.fileExists(atPath: directory.path))
    }

    @Test func pushAnywayWithNothingHeldDoesNothing() {
        let sessions = store(), made = session()
        defer { clean(made.id) }
        sessions.add(made)
        sessions.pushAnyway(made.id, sha: "aaaaaaa1111")
        #expect(cleared(made.id) == nil)
        #expect(sessions.sessions[made.id]?.localReview == nil)
    }

    // MARK: Without the Push Anyway panel nothing is gated

    @Test func aBuildWithoutThePushAnywayPanelGatesNoSessionAndInstallsNoHook() {
        LocalReviewGate.$pushAnywayAvailable.withValue(false) {
            let sessions = store(), made = session()
            defer { clean(made.id) }
            var wants = made
            wants.gateInstalled = nil
            sessions.add(wants)
            #expect(!wants.wantsGate && !sessions.wantsGate(wants) && !sessions.gatesPushes(made))
            // The settings carry no hook, and the session keeps that it has none.
            let settings = sessions.localSettings(for: wants, directory: "/tmp/s", rules: SessionRules.current)
            #expect(!settings.contains(LocalReviewGate.hookCommand(directory: "/tmp/s")))
            #expect(sessions.sessions[wants.id]?.gateInstalled == false)
            // Pair review is not given up for a gate that isn't there.
            #expect(!wants.gateReplacesPairReview)
            #expect(SessionScript.start(wants, root: "~/Code/acme/api", directory: #""$HOME"/.gannin/sessions/x"#).contains("ready-for-review"))
            // A request from a hook that is somehow there is ignored.
            sessions.localReviewRunner = { _ in (0, "", "") }
            sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
            #expect(sessions.localRounds[made.id] == nil)
        }
        // This build has the section with Push Anyway, so the constant is on.
        #expect(LocalReviewGate.hasPushAnywayPanel)
    }

    // MARK: Who a step is, looked up where the harness is

    @Test func specialistsAreLookedUpInTheHarnessOnTheBranchItIsConfiguredOn() {
        let sessions = store()
        defer { clean() }
        var made = session()
        made.harnessRepo = "acme/harness"
        sessions.harnessSetup = { org, repo in org == "acme" && repo == "acme/harness" ? HarnessConfig(repo: repo, branch: "develop") : nil }
        #expect(sessions.localReviewSetup(for: made)?.branch == "develop")
        // A harness that isn't configured is its repository on the default branch; a session with none has none.
        sessions.harnessSetup = { _, _ in nil }
        #expect(sessions.localReviewSetup(for: made)?.repo == "acme/harness" && sessions.localReviewSetup(for: made)?.branch == nil)
        made.harnessRepo = nil
        #expect(sessions.localReviewSetup(for: made) == nil)
        // An index read from another branch isn't there to ask: the lookup is by the setup's branch.
        let store = HarnessStore(auth: AuthStore())
        #expect(store.index(for: "acme", HarnessConfig(repo: "acme/harness", branch: "develop")) == nil)
    }

    @Test func aSpecialistThatIsNeverFoundDoesntLoopTheAgentForeverInAReviewersOnlyStage() async {
        let sessions = store(), calls = Calls()
        let made = session(steps: [AgentStep(id: "r", specialist: "ghost", rounds: 2)])
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        prepare(made.id)
        for n in 1...3 {
            sessions.localReviewRequestRead(request("tok-\(n)", "aaaaaaa000\(n)"), for: made.id)
            #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-\(n)" && $0?.status == .holding })
        }
        // No reviewer ran, and nothing ever cleared: the person running the session is the way out.
        #expect(calls.claudeCount == 0 && cleared(made.id) == nil)
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.contains("No specialist named ghost was found") && told.contains("Nothing has checked this commit") && told.contains("Push Anyway"))
        #expect(!told.contains("may not be loaded yet") && !told.contains("Push again in a moment"))
        // Each round counted for it, as it does for any reviewer that fails.
        #expect(sessions.sessions[made.id]?.localReview?.check(for: worktree).stepRounds["r"] == 2)
        // And Push Anyway lets it through.
        sessions.pushAnyway(made.id, sha: "aaaaaaa0003")
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(cleared(made.id) == "aaaaaaa0003\n")
    }

    @Test func aStageWithACommandStillClearsWhenItsSpecialistNeverTurnsUp() async {
        let sessions = store(), calls = Calls()
        let made = session(steps: [AgentStep(id: "c", command: "make test"), AgentStep(id: "r", specialist: "ghost", rounds: 1)])
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(owedText(sessions, made.id)?.contains("a reviewer didn't answer") == true)
    }

    /// A specialist missing only because its harness isn't loaded yet is
    /// treated as any missing one: a failed step, charged a round. Found in a
    /// later round, it runs with the rounds it has left, so a two-round
    /// reviewer missed in round 1 reviews once, with no round left to hold
    /// for, and its major doesn't hold the push.
    @Test func aSpecialistMissingUntilItsHarnessIsLoadedIsAFailedStepChargedARound() async throws {
        let sessions = store(), calls = Calls(), loaded = Switch(false)
        var made = session(steps: [AgentStep(id: "r", specialist: "personal/alex", rounds: 2)])
        made.harnessRepo = "acme/harness"
        defer { clean(made.id) }
        let alex = HarnessSpecialist(path: "personal/alex", name: "personal/alex", title: "Alex", summary: nil, provider: nil, model: nil, focus: nil, soul: "Be kind.")
        // The harness has no index here, so the specialist is found only once `loaded` is on.
        sessions.personalSpecialists = { _ in loaded.value ? ["personal/alex": alex] : [:] }
        sessions.localReviewRunner = fake(calls, replies: [major])
        sessions.add(made)
        prepare(made.id)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-1" && $0?.status == .holding })
        let first = try #require(sessions.sessions[made.id]?.localReview)
        #expect(calls.claudeCount == 0)
        #expect(first.results.map(\.status) == [.failed])
        #expect(first.results.first?.summary.contains("No specialist named personal/alex was found") == true)
        #expect(first.check(for: worktree).stepRounds["r"] == 1)
        // Not kept as who the step is: the next round looks it up again.
        #expect(first.check(for: worktree).participants["r"] == nil)
        #expect(cleared(made.id) == nil)

        loaded.value = true
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-2" && $0?.status != .running })
        let second = try #require(sessions.sessions[made.id]?.localReview)
        #expect(calls.claudeCount == 1)
        #expect(second.check(for: worktree).participants["r"]?.persona.contains("Be kind.") == true)
        #expect(second.check(for: worktree).stepRounds["r"] == 2)
        // Its major was raised in its last round, so it doesn't hold the push.
        #expect(second.status == .clear)
        #expect(second.results.first?.findings.map(\.comment) == ["Off by one"])
        #expect(cleared(made.id) == "bbbbbbb2222\n")
    }

    // MARK: A commit nothing reviewed

    @Test func aReviewerThatCantRunInAReviewersOnlyStageDoesntClearTheCommit() async throws {
        defer { clean() }
        let sessions = realStore()
        var (made, _, issue) = harnessSession()
        try makeRepository(at: issue)
        defer { clean(made.id) }
        made.gateInstalled = true
        sessions.add(made)
        prepare(made.id)
        // The real scripts, with no `claude` on the path: the reviewer can't run.
        let environment = ["PATH": "/usr/bin:/bin", "TMPDIR": FileManager.default.temporaryDirectory.path, "HOME": folder.path]
        sessions.localReviewRunner = { script in await Task.detached { Self.bashNow(script, environment: environment) }.value }
        sessions.localReviewCancel = { _ in }
        let sha = try gitOutput(["rev-parse", "HEAD"], in: issue)
        sessions.localReviewRequestRead(request("tok-1", sha, in: issue.path), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        #expect(cleared(made.id) == nil)
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.contains("Nothing has checked this commit") && told.contains("Push Anyway"))
        #expect(sessions.sessions[made.id]?.localReview?.results.first?.status == .failed)
    }

    // MARK: HEAD must be the commit asked about

    @Test func aRoundWhoseHeadMovedHoldsWithoutCountingAndTheNextPushIsChecked() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        prepare(made.id)
        // The worktree has moved on from the commit the request names.
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        head.moved = "bbbbbbb2222"
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        #expect(cleared(made.id) == nil)
        #expect(calls.claudeCount == 0)
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.contains("HEAD is bbbbbbb, not aaaaaaa") && told.contains("Push again"))
        #expect(sessions.sessions[made.id]?.localReview?.check(for: worktree).stepRounds["r"] == 0)
        // Pushed again from where HEAD is.
        head.moved = nil
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-2" && $0?.status == .clear })
        #expect(cleared(made.id) == "bbbbbbb2222\n")
    }

    @Test func aRequestLeftByAQuitIsHeldIfTheWorktreeMovedOnBeforeItRanAgain() async throws {
        defer { clean() }
        let sessions = realStore()
        var (made, _, issue) = harnessSession()
        try makeRepository(at: issue)
        defer { clean(made.id) }
        made.gateInstalled = true
        sessions.add(made)
        prepare(made.id)
        let environment = ["PATH": "/usr/bin:/bin", "TMPDIR": FileManager.default.temporaryDirectory.path, "HOME": folder.path]
        sessions.localReviewRunner = { script in await Task.detached { Self.bashNow(script, environment: environment) }.value }
        sessions.localReviewCancel = { _ in }
        // The request names the commit before the one the user has since made.
        let first = try gitOutput(["rev-parse", "HEAD"], in: issue)
        try git(["commit", "--allow-empty", "-q", "-m", "second"], in: issue)
        let second = try gitOutput(["rev-parse", "HEAD"], in: issue)
        #expect(first != second)
        sessions.localReviewRequestRead(request("tok-1", first, in: issue.path), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        #expect(cleared(made.id) == nil)
        #expect(sessions.sessions[made.id]?.localReview?.results.isEmpty == true)
        #expect(owedText(sessions, made.id)?.contains("HEAD is \(second.prefix(7))") == true)
    }

    // MARK: Looking up a request's repository

    @Test func aRequestReadDuringARoundIsAnsweredEvenIfItsRepositoryIsLookedUpSlowlyAfterTheRoundEnded() async {
        let sessions = store(), calls = Calls(), lookups = Calls(), slow = Switch(false), made = session()
        defer { clean(made.id) }
        head.moved = "aaaaaaa1111"
        sessions.localReviewRunner = fake(calls, delay: .milliseconds(150), replies: [empty])
        // The second request's lookup is held until the first round is over.
        sessions.localReviewTop = { directory in
            if lookups.nextClaude() == 2 { for _ in 0..<400 where !slow.value { try? await Task.sleep(for: .milliseconds(10)) } }
            return SessionStore.RepositoryTop(path: directory, isRepository: true)
        }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        // The second request waited for the first round; its lookup is now the round in progress.
        #expect(await eventually { sessions.sessions[made.id]?.localReview?.owedMessage?.contains("clear for aaaaaaa") == true && sessions.localRounds[made.id]?.resolving == true })
        // Only now does the second lookup finish, and the request gets its own round, which holds: HEAD isn't its commit.
        slow.value = true
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-2" && $0?.status == .holding })
        #expect(calls.claudeCount == 1)
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.contains("clear for aaaaaaa") && told.contains("HEAD is aaaaaaa"), "\(told)")
    }

    @Test func aPushFromElsewhereReadWhileARoundsRepositoryIsLookedUpIsAnsweredAfterItAndNeitherAnswerIsLost() async {
        let sessions = store(), calls = Calls(), release = Switch(false), made = session()
        defer { clean(made.id) }
        head.moved = "aaaaaaa1111"
        sessions.localReviewRunner = fake(calls, delay: .milliseconds(200), replies: [empty])
        // The worktree's lookup is held until the other push has been answered.
        sessions.localReviewTop = { directory in
            if directory.hasSuffix("/harness") == false { for _ in 0..<400 where !release.value { try? await Task.sleep(for: .milliseconds(10)) } }
            return SessionStore.RepositoryTop(path: directory, isRepository: true)
        }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        sessions.localReviewRequestRead(request("tok-2", "ccccccc3333", in: "/Users/someone/harness"), for: made.id)
        // It waits behind the worktree's request, whose lookup is held.
        #expect(sessions.localQueued[made.id]?.map(\.token) == ["tok-2"])
        release.value = true
        #expect(await eventually { sessions.sessions[made.id]?.localReview?.elsewhere != nil && sessions.localRounds[made.id] == nil })
        // The round's message and the answer about the other push are both owed.
        #expect(sessions.sessions[made.id]?.localReview?.round == 1)
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.contains("clear for aaaaaaa") && told.contains("/Users/someone/harness"), "\(told)")
    }

    @Test func aLateRequestForACommitPushAnywayAlreadyLetThroughRunsNoRound() async {
        // The agent is told the commit is already clear, not left waiting.
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        let directory = prepare(made.id)
        try? "aaaaaaa1111\n".write(to: directory.appending(path: LocalReviewGate.clearFile), atomically: true, encoding: .utf8)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await eventually { sessions.sessions[made.id]?.localReview?.owedMessage?.contains("already cleared aaaaaaa") == true && sessions.localRounds[made.id] == nil })
        #expect(calls.all.isEmpty)
        #expect(sessions.sessions[made.id]?.localReview?.status == .idle && sessions.sessions[made.id]?.localReview?.sha == nil)
    }

    @Test func aDirectoryWhoseRepositoryCantBeNamedFailsClosedAndTheSessionIsToldHowToGetOut() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        // Git gave no answer, or it isn't a repository: the hook's own directory must not be taken for it.
        sessions.localReviewTop = { SessionStore.RepositoryTop(path: $0, isRepository: false) }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await eventually { sessions.sessions[made.id]?.localReview?.elsewhere != nil && sessions.localRounds[made.id] == nil })
        #expect(calls.all.isEmpty && cleared(made.id) == nil)
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.contains("couldn't tell which repository") && told.contains("Push Anyway") && told.contains("push from inside"))
    }

    @Test func stoppingWhileTheRepositoryIsBeingLookedUpStopsTheRequestAndTellsTheAgent() async {
        let sessions = store(), calls = Calls(), open = Switch(false), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.localReviewTop = { directory in
            for _ in 0..<400 where !open.value { try? await Task.sleep(for: .milliseconds(10)) }
            return SessionStore.RepositoryTop(path: directory, isRepository: true)
        }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        // Registered while git is still being asked, so there is something to stop.
        #expect(sessions.localRounds[made.id]?.resolving == true)
        #expect(sessions.cancelLocalReview(made.id) == "aaaaaaa1111")
        #expect(owedText(sessions, made.id)?.contains("stopped its local review of aaaaaaa. Push again") == true)
        // The lookup finishing later starts nothing.
        open.value = true
        try? await Task.sleep(for: .milliseconds(200))
        #expect(calls.all.isEmpty && sessions.localRounds[made.id] == nil)
        #expect(sessions.sessions[made.id]?.localReview?.status != .running)
    }

    @Test func endingASessionWhileTheRepositoryIsBeingLookedUpTellsTheAgentToPushAgain() async {
        let sessions = store(), open = Switch(false), made = session()
        defer { clean(made.id) }
        sessions.localReviewTop = { directory in
            for _ in 0..<400 where !open.value { try? await Task.sleep(for: .milliseconds(10)) }
            return SessionStore.RepositoryTop(path: directory, isRepository: true)
        }
        sessions.add(made)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        sessions.end(made.id)
        #expect(owedText(sessions, made.id)?.contains("stopped its local review of aaaaaaa when this session ended. Push again") == true)
        open.value = true
    }

    @Test func gitThatHangsIsStoppedAndAnswersAsNotARepository() async throws {
        defer { clean() }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let hang = folder.appending(path: "hang.sh")
        try "#!/bin/sh\nsleep 30\n".write(to: hang, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: hang.path)
        let started = Date.now
        let top = await SessionStore.repositoryTop(of: folder.path, timeout: 0.3, git: [hang.path])
        #expect(top == SessionStore.RepositoryTop(path: folder.path, isRepository: false))
        #expect(Date.now.timeIntervalSince(started) < 10)
    }

    @Test func aRepositoryIsNamedByItsTopLevelAndAFolderOutsideOneIsNotARepository() async throws {
        defer { clean() }
        let repository = folder.appending(path: "repo", directoryHint: .isDirectory)
        try makeRepository(at: repository)
        let sub = repository.appending(path: "a/b", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: sub, withIntermediateDirectories: true)
        let top = await SessionStore.repositoryTop(of: sub.path)
        #expect(top.isRepository && URL(filePath: top.path).resolvingSymlinksInPath().path == repository.resolvingSymlinksInPath().path)
        let outside = FileManager.default.temporaryDirectory.appending(path: "LocalReviewNoRepo-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: outside, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: outside) }
        // A temporary folder isn't inside a repository, unless the machine's temporary folder is in one.
        let none = await SessionStore.repositoryTop(of: outside.path)
        if !none.isRepository { #expect(none.path == outside.path) }
    }

    @Test func aRepositoryTopNamesTheBranchCheckedOutAndNoneOnADetachedHead() async throws {
        defer { clean() }
        let repository = folder.appending(path: "repo", directoryHint: .isDirectory)
        try makeRepository(at: repository)
        let named = await SessionStore.repositoryTop(of: repository.path)
        #expect(named.isRepository && named.branch?.isEmpty == false)
        let detach = Process()
        detach.executableURL = URL(filePath: "/usr/bin/env")
        detach.arguments = ["git", "checkout", "--detach", "--quiet"]
        detach.currentDirectoryURL = repository
        try detach.run()
        detach.waitUntilExit()
        let detached = await SessionStore.repositoryTop(of: repository.path)
        #expect(detached.isRepository && detached.branch == nil)
    }

    @Test func aBranchTheAgentMadeIsRecordedOnceWhenItsPushReachesTheGate() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty, empty, empty])
        let own = made.branch
        let current = Switch(false)
        sessions.localReviewTop = { SessionStore.RepositoryTop(path: $0, isRepository: true, branch: current.value ? own : "agent/extra") }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await eventually { sessions.sessions[made.id]?.pushedBranches == ["agent/extra"] })
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-1" && $0?.status == .clear })
        // The same branch again adds nothing, and the session's own is never listed.
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-2" && $0?.status == .clear })
        current.value = true
        sessions.localReviewRequestRead(request("tok-3", "ccccccc3333"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-3" && $0?.status == .clear })
        #expect(sessions.sessions[made.id]?.pushedBranches == ["agent/extra"])
        #expect(sessions.sessions[made.id]?.searchedBranches == [own, "agent/extra"])
    }

    // MARK: One check per repository

    @Test func eachRepositoryOfAHarnessSessionKeepsItsOwnCheck() async throws {
        defer { clean() }
        let sessions = realStore(), calls = Calls()
        var (made, _, issue) = harnessSession()
        let api = issue.appending(path: "api", directoryHint: .isDirectory), web = issue.appending(path: "web", directoryHint: .isDirectory)
        try makeRepository(at: api)
        try makeRepository(at: web)
        defer { clean(made.id) }
        made.gateInstalled = true
        // The API's round finds a major, the web's finds nothing, then the API's is looked at again.
        sessions.localReviewRunner = fake(calls, replies: [major, empty, empty])
        sessions.add(made)
        prepare(made.id)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111", in: api.path), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-1" && $0?.status == .holding })
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222", in: web.path), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-2" && $0?.status == .clear })
        // Web's commit was let through; that neither reset nor counted for the API's check.
        let run = try #require(sessions.sessions[made.id]?.localReview)
        let apiCheck = run.check(for: api.path), webCheck = run.check(for: web.path)
        #expect(apiCheck.round == 1 && !apiCheck.finished && apiCheck.earlier.map(\.finding.comment) == ["Off by one"])
        #expect(webCheck.round == 1 && webCheck.finished && webCheck.earlier.isEmpty)
        #expect(Set(run.checks.keys) == [LocalReviewRun.key(for: api.path), LocalReviewRun.key(for: web.path)])

        // The API's next push is its second round, and is asked to check its own finding.
        sessions.localReviewRequestRead(request("tok-3", "ccccccc3333", in: api.path), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-3" && $0?.status == .clear })
        let after = try #require(sessions.sessions[made.id]?.localReview)
        #expect(after.round == 2 && after.check(for: api.path).round == 2 && after.check(for: web.path).round == 1)
        #expect(cleared(made.id) == "bbbbbbb2222\nccccccc3333\n")
    }

    @Test func pushAnywayEndsTheCheckOfTheRepositoryItLetThrough() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [major, empty])
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        sessions.pushAnyway(made.id, sha: "aaaaaaa1111")
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(sessions.sessions[made.id]?.localReview?.check(for: worktree).finished == true)
        // The next push starts a new check, from round one and with nothing earlier.
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-2" && $0?.status == .clear })
        #expect(sessions.sessions[made.id]?.localReview?.round == 1)
        #expect(sessions.sessions[made.id]?.localReview?.check(for: worktree).earlier.isEmpty == true)
    }

    // MARK: A crash during recovery

    @Test func aRoundsTagIsKeptUntilItsRecoveryHasFinishedSoASecondCrashDoesntLoseIt() async throws {
        defer { clean() }
        let first = store(), made = session()
        defer { clean(made.id) }
        first.add(made)
        prepare(made.id)
        first.update(made.id) { $0.localReview = LocalReviewRun(status: .running, round: 1, sha: "aaaaaaa1111", requestToken: "tok-1", roundTag: "tag-old") }
        first.flushSave()

        // A second launch begins recovering, and is killed before it finishes.
        let second = store()
        second.localReviewRecover = { _ in try? await Task.sleep(for: .seconds(30)) }
        #expect(second.sessions[made.id]?.localReview?.roundTag == nil)
        #expect(second.sessions[made.id]?.localReview?.pendingRecovery == ["tag-old"])
        second.update(made.id) { _ in }
        second.flushSave()

        // A third launch still has it to recover, and forgets it only once the recovery has run.
        let third = store(), recovered = Calls()
        #expect(third.sessions[made.id]?.localReview?.pendingRecovery == ["tag-old"])
        third.localReviewRecover = { script in recovered.add(script) }
        await third.localRecovery?.value
        #expect(recovered.all == [LocalReviewRunner.recoveryScript(tagPrefix: "tag-old")])
        #expect(third.sessions[made.id]?.localReview?.pendingRecovery.isEmpty == true)
    }

    @Test func aRoundInProgressDuringARecoveryKeepsTheOldTagToo() async throws {
        defer { clean() }
        let first = store(), made = session()
        defer { clean(made.id) }
        first.add(made)
        prepare(made.id)
        first.update(made.id) { $0.localReview = LocalReviewRun(status: .running, round: 1, sha: "aaaaaaa1111", requestToken: "tok-1", roundTag: "tag-old") }
        first.flushSave()
        let again = store(), calls = Calls(), recovering = Switch(true)
        // The recovery runs until the test lets it finish.
        again.localReviewRecover = { _ in
            for _ in 0..<1000 where recovering.value { try? await Task.sleep(for: .milliseconds(10)) }
        }
        again.localReviewRunner = fake(calls, replies: [empty])
        again.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        // The new round has its own tag, and the old one stays beside it until its recovery has run.
        #expect(await eventually { again.sessions[made.id]?.localReview?.status == .running })
        let tag = try #require(again.sessions[made.id]?.localReview?.roundTag)
        #expect(tag != "tag-old")
        #expect(again.sessions[made.id]?.localReview?.pendingRecovery == ["tag-old"])
        // The round waits for the recovery: none of its scripts has run.
        #expect(calls.all.isEmpty)
        // A crash now loses neither: the next launch recovers both.
        again.flushSave()
        let third = store(), recovered = Calls()
        third.localReviewRecover = { recovered.add($0) }
        #expect(third.sessions[made.id]?.localReview?.pendingRecovery == ["tag-old", tag])
        await third.localRecovery?.value
        #expect(recovered.all == [LocalReviewRunner.recoveryScript(tagPrefix: "tag-old"), LocalReviewRunner.recoveryScript(tagPrefix: tag)])

        recovering.value = false
        #expect(await wait(again, made.id) { $0?.status == .clear })
        #expect(again.sessions[made.id]?.localReview?.pendingRecovery.isEmpty == true)
        #expect(again.sessions[made.id]?.localReview?.roundTag == nil)
    }

    // MARK: What the panel and the brief say

    @Test func theChecksStandingIsSaidInALine() {
        #expect(LocalReviewRun().summary == "Waiting for the session to push")
        // A stop keeps the round's token; a quit forgets it so the request still on disk runs again.
        #expect(LocalReviewRun(status: .idle, round: 2, sha: "aaaaaaa1111", requestToken: "tok-1").summary == "Stopped: the next push is checked again")
        #expect(LocalReviewRun(status: .idle, round: 2, sha: "aaaaaaa1111").summary == "Interrupted when Gannin quit: aaaaaaa is checked again once the session is running")
        // A push from elsewhere made this run, so nothing of the session's own is waiting for a push.
        let held = LocalReviewRun.ElsewherePush(directory: "/harness", sha: "ccccccc3333")
        #expect(LocalReviewRun(elsewhere: held).summary == "Nothing in this worktree has been pushed yet")
        #expect(LocalReviewRun().summary == "Waiting for the session to push")
        #expect(LocalReviewRun(status: .running, round: 2, sha: "aaaaaaa1111").summary == "Round 2: checking aaaaaaa")
        // A hold says what the session was told: a failed command, findings, or only that there's a reason.
        let failedCommand = LocalReview.StepResult(stepID: "t", label: "npm test", kind: .command, provider: "Command", status: .failed, summary: "boom")
        let found = LocalReview.StepResult(stepID: "r", label: "Sec", kind: .reviewer, provider: "Claude Code", status: .holding, summary: "", findings: [SessionTranscript.Finding(path: "a.swift", line: 3, comment: "Off by one", severity: "major")])
        #expect(LocalReviewRun(status: .holding, round: 1, sha: "aaaaaaa1111", results: [failedCommand]).summary == "Round 1 held aaaaaaa: a command failed")
        #expect(LocalReviewRun(status: .holding, round: 1, sha: "aaaaaaa1111", results: [found]).summary == "Round 1 held aaaaaaa: its findings are with the session")
        #expect(LocalReviewRun(status: .holding, round: 1, sha: "aaaaaaa1111", results: [failedCommand, found]).summary == "Round 1 held aaaaaaa: a command failed and its findings are with the session")
        #expect(LocalReviewRun(status: .holding, round: 1, sha: "aaaaaaa1111").summary == "Round 1 held aaaaaaa: the session was told why")
        #expect(LocalReviewRun(status: .clear, round: 1, sha: "aaaaaaa1111").summary == "aaaaaaa is clear after 1 round")
        #expect(LocalReviewRun(status: .clear, round: 3, sha: "aaaaaaa1111").summary == "aaaaaaa is clear after 3 rounds")
        #expect(LocalReviewRun(status: .clear, round: 1, sha: "aaaaaaa1111", overridden: true).summary == "aaaaaaa let through without waiting for the review")
    }

    /// The brief as it is written: when a session starts, before its settings
    /// (and so `gateInstalled`) are, so with the hook not yet recorded.
    private func brief(_ made: CodeSession) -> String {
        var fresh = made
        fresh.gateInstalled = nil
        return SessionBrief.make(session: fresh, record: nil, detail: nil, parent: nil, harness: nil, goals: [], rules: SessionRules())
    }

    @Test func aGatedSessionsBriefListsItsCommandsAndReviewersAndLeavesOutThePairReviewStep() {
        let made = session(steps: [AgentStep(id: "t", command: "npm test"), AgentStep(id: "r", specialist: "sec")])
        let text = brief(made)
        #expect(text.contains("## Before you push"))
        #expect(text.contains("`git push`, `gh pr create` and `gh pr ready` are held until it's clear"))
        #expect(text.contains("These must pass, run in the worktree exactly as written; run them yourself as you work:\n\n- `npm test`"))
        #expect(text.contains("These review the change first:\n\n- sec"))
        #expect(!text.contains("ready-for-review"))
    }

    @Test func theBriefSaysWhichReviewersHoldOnEveryFinding() {
        var strict = AgentStep(id: "s", specialist: "sec")
        strict.holds = "all"
        let lenient = AgentStep(id: "l", specialist: "style")
        #expect(brief(session(steps: [strict, lenient])).contains("holds the push while any reviewer has a round left, and so does every finding of sec, minors and nits too; other minors and nits are suggestions. To get a held push through, fix what a reviewer holds the push for, or say why not, commit, then push again."))
        #expect(brief(session(steps: [strict])).contains("Every finding a reviewer raises holds the push while any reviewer has a round left, minors and nits too. To get a held push through"))
        #expect(brief(session(steps: [lenient])).contains("A blocker or a major a reviewer raises holds the push while any reviewer has a round left; minors and nits are suggestions. To get a held push through"))
        var personal = AgentStep(id: "p", specialist: "personal/mine")
        personal.holds = "all"
        let text = brief(session(steps: [personal, lenient]))
        #expect(!text.contains("personal/mine"))
        // The personal specialist is "a reviewer" in the sentence about who holds on every finding.
        #expect(text.contains("and so does every finding of a reviewer, minors and nits too"))
    }

    @Test func theBriefDescribesWhichFindingsHoldAsTheCheckDecidesThem() {
        func step(_ id: String, rounds: Int? = nil, holds: String? = nil, provider: String? = nil) -> AgentStep {
            var made = AgentStep(id: id, specialist: id, provider: provider)
            made.rounds = rounds
            made.holds = holds
            return made
        }
        func findings(_ steps: [AgentStep]) -> String { brief(session(steps: steps)) }
        // A strict reviewer with three rounds and a plain one with one: a round-1 blocker of the plain one holds
        // (the strict reviewer has rounds left), and the strict reviewer's minors hold; the plain one's minors don't.
        let mixed = findings([step("strict", rounds: 3, holds: "all"), step("plain", rounds: 1)])
        #expect(mixed.contains("A blocker or a major a reviewer raises holds the push while any reviewer has a round left, and so does every finding of strict, minors and nits too; other minors and nits are suggestions."))
        #expect(!mixed.contains("none holds the push"))
        // A provider this Gannin doesn't know fails each round and has rounds left like any other: blockers hold.
        let unknown = findings([step("plain", rounds: 1), step("future", provider: "mystery")])
        #expect(unknown.contains("A blocker or a major a reviewer raises holds the push while any reviewer has a round left; minors and nits are suggestions."))
        #expect(!unknown.contains("none holds the push"))
        // Every reviewer on one round: nothing holds, and nothing is said to.
        let single = findings([step("a", rounds: 1), step("b", rounds: 1, holds: "all")])
        #expect(single.contains("A reviewer's findings come to you as suggestions: none holds the push."))
        #expect(!single.contains("say why not") && !single.contains("holds the push while any reviewer"))
        // Everyone set to hold on all, with rounds to spare.
        let all = findings([step("a", holds: "all"), step("b", holds: "all")])
        #expect(all.contains("Every finding a reviewer raises holds the push while any reviewer has a round left, minors and nits too."))
        // A command and a reviewer that can't hold: only the command is made to pass.
        let both = brief(session(steps: [AgentStep(id: "t", command: "npm test"), step("a", rounds: 1)]))
        #expect(both.contains("A failing command holds the push. A reviewer's findings come to you as suggestions: none holds the push. To get a held push through, make a failing command pass, commit, then push again."))
    }

    @Test func aBriefWrittenBeforeTheSettingsAreHasTheCheckAndItsCommands() {
        // `gateInstalled` is nil until the settings are written, which is after the brief.
        var made = session(steps: [AgentStep(id: "t", command: "make lint"), AgentStep(id: "r", specialist: "sec")])
        made.gateInstalled = nil
        #expect(made.wantsGate && !made.gatesPushes)
        let text = SessionBrief.make(session: made, record: nil, detail: nil, parent: nil, harness: nil, goals: [], rules: SessionRules())
        #expect(text.contains("## Before you push"))
        #expect(text.contains("- `make lint`"))
        #expect(text.contains("These review the change first:\n\n- sec"))
        #expect(text.contains("There's no separate request for a second agent's review."))
        // Commands alone: the brief still lists them, and the pair review note stays.
        var commands = session(steps: [AgentStep(id: "t", command: "make lint")])
        commands.gateInstalled = nil
        let commandsText = SessionBrief.make(session: commands, record: nil, detail: nil, parent: nil, harness: nil, goals: [], rules: SessionRules())
        #expect(commandsText.contains("- `make lint`") && commandsText.contains("ready-for-review"))
    }

    @Test func aHarnessSessionsBriefSaysTheSameAboutAPushFromTheHarnessAsTheMessageItIsSent() {
        var made = session()
        made.harnessRepo = "acme/harness"
        made.harnessPath = "/tmp/harness"
        let text = brief(made)
        // Said once, in the plan's line, and as the message to the agent says it: held, not reviewed, don't push it again, you'll be told.
        #expect(text.components(separatedBy: "isn't reviewed and is held until the person running the session lets it through with Push Anyway").count == 2)
        #expect(text.contains("Push Anyway in the Local review section of the Activity pane: don't push it again meanwhile, say in your reply that it is waiting, and you'll be told when it can go."))
        #expect(!text.contains("carry on rather than waiting") && !text.contains("Local review panel"))
        // A session that isn't gated says none of it.
        var plain = made
        plain.workflow = nil
        #expect(!brief(plain).contains("Push Anyway"))
        // And a worktree session has no harness push to speak of.
        #expect(!brief(session()).contains("a push from the harness"))
    }

    @Test func aSessionThatMayOnlyPushItsBranchIsNotToldAPushFromTheHarnessWaitsForPushAnyway() {
        var made = session()
        made.harnessRepo = "acme/harness"
        made.harnessPath = "/tmp/harness"
        var rules = SessionRules()
        rules.pushOnlyToBranch = true
        let text = SessionBrief.make(session: made, record: nil, detail: nil, parent: nil, harness: nil, goals: [], rules: rules)
        // The rule stops the push outright, so Push Anyway can't get it past; the plan line says to leave it unpushed.
        #expect(text.contains("don't push it"))
        #expect(!text.contains("lets it through with Push Anyway"))
    }

    @Test func theMessageForAPushFromElsewhereSaysWhatTheBriefSays() async {
        let sessions = store(), made = session()
        defer { clean(made.id) }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "ccccccc3333", in: "/Users/someone/harness"), for: made.id)
        #expect(await eventually { sessions.sessions[made.id]?.localReview?.elsewhere != nil })
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.contains("don't push it again") && told.contains("Local review section of the session's Activity pane") && told.contains("you'll be told when they have"))
        #expect(!told.contains("panel"))
    }

    @Test func theDialogsTitleMessageAndActionAllNameTheSamePush() {
        let held = LocalReviewRun.ElsewherePush(directory: "/harness", sha: "ccccccc3333")
        let newer = LocalReviewRun.ElsewherePush(directory: "/other", sha: "ddddddd4444")
        // Built from what was pressed, not from the session's current held push, which a later request replaces.
        let dialog = LocalReviewSection.Confirming.elsewhere(held)
        #expect(dialog.title.contains("ccccccc") && dialog.title.contains("/harness"))
        #expect(dialog.message.contains("/harness") && dialog.message.contains("ccccccc"))
        #expect(!dialog.title.contains("ddddddd") && !dialog.title.contains("/other"))
        #expect(LocalReviewSection.Confirming.elsewhere(newer).title.contains("ddddddd"))
        #expect(LocalReviewSection.Confirming.commit("aaaaaaa1111").title.contains("aaaaaaa"))
        #expect(dialog.sha == "ccccccc3333" && LocalReviewSection.Confirming.commit("aaaaaaa1111").sha == "aaaaaaa1111")
    }

    @Test func theDialogsActionLetsThroughWhatItNamedAndNothingTheSessionHasMovedOnTo() async {
        let sessions = store(), made = session(), written = Calls()
        defer { clean(made.id) }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRecord = { sha, directory in
            written.add(sha)
            return await SessionStore.record(clear: sha, in: directory)
        }
        sessions.update(made.id) { $0.localReview = LocalReviewRun(status: .holding, round: 1, sha: "bbbbbbb2222", requestToken: "tok-2") }
        // Opened for aaaaaaa; the agent has pushed bbbbbbb since: nothing is let through, and the button says so.
        #expect(!LocalReviewSection.Confirming.commit("aaaaaaa1111").confirm(in: sessions, session: made.id))
        try? await Task.sleep(for: .milliseconds(200))
        #expect(written.all.isEmpty)
        #expect(LocalReviewSection.Confirming.commit("bbbbbbb2222").confirm(in: sessions, session: made.id))
        #expect(await eventually { written.all == ["bbbbbbb2222"] })
        // The same for a push held elsewhere that a newer one replaced.
        sessions.update(made.id) { $0.localReview?.elsewhere = LocalReviewRun.ElsewherePush(directory: "/harness", sha: "ddddddd4444") }
        #expect(!LocalReviewSection.Confirming.elsewhere(.init(directory: "/harness", sha: "ccccccc3333")).confirm(in: sessions, session: made.id))
        #expect(LocalReviewSection.Confirming.elsewhere(.init(directory: "/harness", sha: "ddddddd4444")).confirm(in: sessions, session: made.id))
    }

    // MARK: Where the gate really is

    @Test func aSessionThatWantsTheGateButWasStartedWithoutItIsNotGatedAndKeepsItsPairReview() {
        // A routine's session handed back to the person while claude runs: wanted now, hook never installed.
        var made = session()
        made.gateInstalled = false
        #expect(made.wantsGate && !made.gatesPushes)
        #expect(made.localReviewPane == .notGated)
        #expect(made.showsPairReviewSection)
        #expect(!made.replacesPairReview && made.gateReplacesPairReview)
        // Before its first start it isn't gated either.
        made.gateInstalled = nil
        #expect(made.localReviewPane == .notGated)
        // Started with the hook: gated, and its reviewers stand in for pair review.
        made.gateInstalled = true
        #expect(made.localReviewPane == .gated)
        #expect(!made.showsPairReviewSection)
        // Commands alone keep pair review even when gated.
        var commands = session(steps: [AgentStep(id: "t", command: "make")])
        #expect(commands.localReviewPane == .gated && commands.showsPairReviewSection)
        commands.workflow = nil
        #expect(commands.localReviewPane == .hidden && commands.showsPairReviewSection)
    }

    @Test func aSessionNotGatedHasNoPushAnywayAndPairReviewRunsForIt() async {
        let sessions = store(), written = Calls(), made = session()
        defer { clean(made.id) }
        var held = made
        held.gateInstalled = false
        held.localReview = LocalReviewRun(status: .holding, round: 1, sha: "aaaaaaa1111", requestToken: "tok-1")
        sessions.add(held)
        sessions.localReviewRecord = { sha, _ in written.add(sha); return nil }
        // A stale held round of a session whose pushes nothing holds: the confirmation does nothing, visibly.
        #expect(!sessions.pushAnyway(made.id, sha: "aaaaaaa1111"))
        #expect(!LocalReviewSection.Confirming.commit("aaaaaaa1111").confirm(in: sessions, session: made.id))
        try? await Task.sleep(for: .milliseconds(200))
        #expect(written.all.isEmpty)
        // And a request for pair review isn't answered as if reviewers had taken its place.
        #expect(!sessions.replacesPairReview(held))
    }

    @Test func aReviewerOnAProviderThisBuildDoesNotKnowDoesNotReplacePairReviewOrAppearAsAReviewer() {
        var unknown = AgentStep(id: "r", specialist: "sec", provider: "mystery")
        unknown.rounds = 2
        let only = session(steps: [unknown])
        #expect(!only.gateReplacesPairReview)
        let text = brief(only)
        #expect(!text.contains("These review the change first:"))
        #expect(text.contains("These name a provider Gannin can't run, so they review nothing:"))
        #expect(!text.contains("There's no separate request for a second agent's review."))
        #expect(text.contains("Required for every change, however small"))
        // One that can run beside it does replace it, and is the one listed.
        let both = session(steps: [unknown, AgentStep(id: "ok", specialist: "style")])
        #expect(both.gateReplacesPairReview)
        #expect(brief(both).contains("These review the change first:\n\n- style\n"))
    }

    @Test func aHelpersBriefHasNoLocalReviewSection() {
        let made = session(steps: [AgentStep(id: "t", command: "npm test"), AgentStep(id: "r", specialist: "sec")])
        let text = brief(made)
        #expect(text.contains("## Before you push") && text.contains("These must pass"))
        let helper = SessionBrief.withoutLocalReview(text)
        #expect(!helper.contains("## Before you push") && !helper.contains("`git push`, `gh pr create`") && !helper.contains("npm test"))
        #expect(!helper.contains("no separate request for a second agent"))
        // What follows the section is kept, and so is what comes before it.
        #expect(helper.contains("## Working here"))
        #expect(helper.hasPrefix(text.components(separatedBy: "## Before you push")[0]))
        // A brief without the section is as it was.
        var ungated = session()
        ungated.workflow = nil
        let plain = brief(ungated)
        #expect(SessionBrief.withoutLocalReview(plain) == plain)
    }

    // MARK: The brief, the start script, the settings and the pane, start by start

    /// What a session's claude was given when it last started, and what the
    /// Activity pane shows now. The brief is written once, when the session is
    /// made; the settings and start script are written again on every start
    /// (`SessionStore.launch`).
    private struct GateState: Equatable {
        /// The brief has its "Before you push" section.
        var briefHasCheck: Bool
        /// The brief tells the agent to run `ready-for-review`.
        var briefAsksForPairReview: Bool
        /// The settings claude last started with carry the gate's hook.
        var hookInstalled: Bool
        /// The start script claude last started with writes `ready-for-review`.
        var scriptWritesReadyForReview: Bool
        /// Those settings allow `ready-for-review` to run.
        var settingsAllowReadyForReview: Bool
        var pane: CodeSession.LocalReviewPane
        var showsPairReviewSection: Bool
        /// A request for pair review is answered with "no separate pair review" (`replacesPairReview`).
        var pairReviewReplaced: Bool
    }

    /// Pushes held, the check briefed, and pair review given up: everything agrees.
    private static let gatedThroughout = GateState(
        briefHasCheck: true, briefAsksForPairReview: false, hookInstalled: true, scriptWritesReadyForReview: false,
        settingsAllowReadyForReview: false, pane: .gated, showsPairReviewSection: false, pairReviewReplaced: true
    )

    /// What `SessionStore.launch` writes for a session on this Mac, in its
    /// order: the settings (which record `gateInstalled`), then the start script.
    private func start(_ sessions: SessionStore, _ id: UUID) throws -> (settings: String, script: String) {
        let made = try #require(sessions.sessions[id])
        let settings = sessions.localSettings(for: made, directory: "/tmp/s", rules: SessionRules.current)
        return (settings, SessionScript.start(made, root: "~/Code/acme/api", directory: #""$HOME"/.gannin/sessions/x"#))
    }

    /// The brief as it is written when a session is made: before its settings, so with no hook recorded yet.
    private func writtenBrief(_ sessions: SessionStore, _ id: UUID) throws -> String {
        try SessionBrief.make(session: #require(sessions.sessions[id]), record: nil, detail: nil, parent: nil, harness: nil, goals: [], rules: SessionRules())
    }

    private func gateState(_ sessions: SessionStore, _ id: UUID, brief: String, started: (settings: String, script: String)) throws -> GateState {
        let made = try #require(sessions.sessions[id])
        let object = try #require(try JSONSerialization.jsonObject(with: Data(started.settings.utf8)) as? [String: Any])
        let allowed = ((object["permissions"] as? [String: Any])?["allow"] as? [String]) ?? []
        let groups = ((object["hooks"] as? [String: Any])?["PreToolUse"] as? [[String: Any]]) ?? []
        let gate = groups.filter { $0["matcher"] as? String == LocalReviewGate.matcher }.flatMap { ($0["hooks"] as? [[String: Any]]) ?? [] }
        return GateState(
            briefHasCheck: brief.contains("## Before you push"),
            briefAsksForPairReview: brief.contains("ready-for-review"),
            hookInstalled: gate.contains { $0["command"] as? String == LocalReviewGate.hookCommand(directory: "/tmp/s") },
            scriptWritesReadyForReview: started.script.contains("ready-for-review"),
            settingsAllowReadyForReview: allowed.contains { $0.contains("ready-for-review") },
            pane: made.localReviewPane,
            showsPairReviewSection: made.showsPairReviewSection,
            pairReviewReplaced: made.replacesPairReview
        )
    }

    private func scheduledRun(resumed: Bool) -> RoutineRunInfo {
        var routine = Routine.new(org: "acme", harnessRepo: "acme/harness", kind: .code, name: "Tidy dependencies")
        routine.limit = .draftPR
        return RoutineRunInfo(routine: routine, run: UUID(), resumed: resumed)
    }

    @Test func aSessionStartedWithTheGateAndRestartedAgreesEverywhere() throws {
        let sessions = store()
        var made = session()
        made.gateInstalled = nil
        defer { clean(made.id) }
        sessions.add(made)
        let brief = try writtenBrief(sessions, made.id)
        #expect(try gateState(sessions, made.id, brief: brief, started: start(sessions, made.id)) == Self.gatedThroughout)
        // A restart writes the settings and script again, from the same session: still the same.
        #expect(try gateState(sessions, made.id, brief: brief, started: start(sessions, made.id)) == Self.gatedThroughout)
    }

    @Test func aScheduledRunsOwnSessionIsNotGatedAndItsBriefScriptAndPaneAgree() throws {
        // `startIssueRun` writes the brief with `routineRun` set. Its run isn't `resumed`, so
        // `handBack` (which only clears a resumed run's) leaves `routineRun` as it is.
        let sessions = store()
        var made = session()
        made.gateInstalled = nil
        made.routineRun = scheduledRun(resumed: false)
        defer { clean(made.id) }
        sessions.add(made)
        let brief = try writtenBrief(sessions, made.id)
        #expect(try gateState(sessions, made.id, brief: brief, started: start(sessions, made.id)) == GateState(
            briefHasCheck: false, briefAsksForPairReview: true, hookInstalled: false, scriptWritesReadyForReview: true,
            settingsAllowReadyForReview: true, pane: .hidden, showsPairReviewSection: true, pairReviewReplaced: false
        ))
    }

    /// Not covered by #619's description: the reverse of the disagreement it
    /// accepts. A gated session's brief says its pushes are held and there is
    /// no pair review. When a routine resumes the session (`resumeIssueRun`
    /// sets a `resumed` run, ends claude and starts it again), the restart has
    /// no hook and writes and allows `ready-for-review`, while the brief,
    /// written once, still describes the check. That lasts through the
    /// hand-back (`handBack` clears `routineRun`, done here by hand as it is
    /// private) until claude is next started.
    @Test func knownDisagreementAGatedSessionResumedByARoutineRunsWithoutTheHookWhileItsBriefSaysItsPushesAreHeld() throws {
        let sessions = store()
        var made = session()
        made.gateInstalled = nil
        defer { clean(made.id) }
        sessions.add(made)
        let brief = try writtenBrief(sessions, made.id)
        #expect(try gateState(sessions, made.id, brief: brief, started: start(sessions, made.id)) == Self.gatedThroughout)

        // Resumed by a routine, and started again for it.
        sessions.update(made.id) { $0.routineRun = self.scheduledRun(resumed: true) }
        let resumed = try start(sessions, made.id)
        #expect(try gateState(sessions, made.id, brief: brief, started: resumed) == GateState(
            briefHasCheck: true, briefAsksForPairReview: false, hookInstalled: false, scriptWritesReadyForReview: true,
            settingsAllowReadyForReview: true, pane: .hidden, showsPairReviewSection: true, pairReviewReplaced: false
        ))

        // Handed back while that claude runs: the pane says it isn't gated; the brief still says it is.
        sessions.update(made.id) { $0.routineRun = nil }
        #expect(try gateState(sessions, made.id, brief: brief, started: resumed) == GateState(
            briefHasCheck: true, briefAsksForPairReview: false, hookInstalled: false, scriptWritesReadyForReview: true,
            settingsAllowReadyForReview: true, pane: .notGated, showsPairReviewSection: true, pairReviewReplaced: false
        ))

        // The next start puts the hook back, and everything agrees again.
        #expect(try gateState(sessions, made.id, brief: brief, started: start(sessions, made.id)) == Self.gatedThroughout)
    }

    /// The disagreement #619 accepts: a session whose brief was written without
    /// the gate, whose claude is later started with the hook, is gated with a
    /// brief that has no "Before you push" section and still asks for
    /// `ready-for-review`, which is no longer written or allowed, and which pair
    /// review answers with "no separate pair review". The start script doesn't
    /// remove a `ready-for-review` an earlier start wrote. The brief would
    /// have the section if it were written again, but nothing rewrites it.
    @Test func acceptedDisagreementARoutineSessionHandedBackAndRestartedIsGatedWithABriefThatHasNoCheck() throws {
        let sessions = store()
        var made = session()
        made.gateInstalled = nil
        made.routineRun = scheduledRun(resumed: false)
        defer { clean(made.id) }
        sessions.add(made)
        let brief = try writtenBrief(sessions, made.id)
        _ = try start(sessions, made.id)
        // A later run resumes it (only a resumed run is handed back), then hands it back while claude runs.
        sessions.update(made.id) { $0.routineRun = self.scheduledRun(resumed: true) }
        let resumed = try start(sessions, made.id)
        sessions.update(made.id) { $0.routineRun = nil }
        // Not gated yet, and the brief, the script, the settings and the pane agree.
        #expect(try gateState(sessions, made.id, brief: brief, started: resumed) == GateState(
            briefHasCheck: false, briefAsksForPairReview: true, hookInstalled: false, scriptWritesReadyForReview: true,
            settingsAllowReadyForReview: true, pane: .notGated, showsPairReviewSection: true, pairReviewReplaced: false
        ))

        // Restarted: gated, with the brief as it was.
        #expect(try gateState(sessions, made.id, brief: brief, started: start(sessions, made.id)) == GateState(
            briefHasCheck: false, briefAsksForPairReview: true, hookInstalled: true, scriptWritesReadyForReview: false,
            settingsAllowReadyForReview: false, pane: .gated, showsPairReviewSection: false, pairReviewReplaced: true
        ))
        #expect(try writtenBrief(sessions, made.id).contains("## Before you push"))
    }

    @Test func acceptedDisagreementABriefFromABuildWithoutThePanelHasNoCheckOnceARestartGatesTheSession() throws {
        let sessions = store()
        var made = session()
        made.gateInstalled = nil
        defer { clean(made.id) }
        sessions.add(made)
        // Made and started by a build without the Push Anyway panel: nothing gated.
        let (brief, old) = try LocalReviewGate.$pushAnywayAvailable.withValue(false) {
            (try writtenBrief(sessions, made.id), try start(sessions, made.id))
        }
        // This build, while that claude still runs: not gated, and everything agrees.
        #expect(try gateState(sessions, made.id, brief: brief, started: old) == GateState(
            briefHasCheck: false, briefAsksForPairReview: true, hookInstalled: false, scriptWritesReadyForReview: true,
            settingsAllowReadyForReview: true, pane: .notGated, showsPairReviewSection: true, pairReviewReplaced: false
        ))
        // Restarted by this build: gated, with the old brief.
        #expect(try gateState(sessions, made.id, brief: brief, started: start(sessions, made.id)) == GateState(
            briefHasCheck: false, briefAsksForPairReview: true, hookInstalled: true, scriptWritesReadyForReview: false,
            settingsAllowReadyForReview: false, pane: .gated, showsPairReviewSection: false, pairReviewReplaced: true
        ))
    }

    // MARK: Push Anyway that can't write

    @Test func aPushAnywayThatCantWriteDuringARunningRoundTellsTheAgentToPushAgain() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        // The reviewer waits for the test (until the round is stopped), so the round is running when Push Anyway is pressed.
        sessions.localReviewRunner = fake(calls, until: Switch(false), replies: [empty])
        sessions.localReviewCancel = { _ in }
        sessions.localReviewRecord = { _, _ in "the disk is full" }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await started(sessions, made.id) != nil)
        #expect(sessions.pushAnyway(made.id, sha: "aaaaaaa1111"))
        // The round is stopped, so no message is coming from it: the agent must hear it has to push again.
        #expect(await eventually { owedText(sessions, made.id)?.contains("the disk is full") == true })
        let told = owedText(sessions, made.id) ?? ""
        #expect(told.contains("still held") && told.contains("Push again"))
        #expect(cleared(made.id) == nil)
        #expect(sessions.localRounds[made.id] == nil)
    }

    @Test func aPushAnywayThatCantWriteAfterAQuitKeepsTheRequestAndTheCheckInterrupted() async throws {
        let sessions = store(), made = session()
        defer { clean(made.id) }
        var interrupted = made
        interrupted.localReview = LocalReviewRun(status: .idle, round: 0, sha: "aaaaaaa1111")
        sessions.add(interrupted)
        sessions.localReviewRecord = { _, _ in "the disk is full" }
        let file = requestFile(prepare(made.id), "tok-1")
        try request("tok-1", "aaaaaaa1111").write(to: file, atomically: true, encoding: .utf8)
        #expect(sessions.pushAnyway(made.id, sha: "aaaaaaa1111"))
        #expect(await eventually { owedText(sessions, made.id)?.contains("the disk is full") == true })
        try? await Task.sleep(for: .milliseconds(200))
        // The request is what runs the interrupted check again, so it stays, and the summary stays true.
        #expect(FileManager.default.fileExists(atPath: file.path))
        #expect(sessions.sessions[made.id]?.localReview?.summary.hasPrefix("Interrupted when Gannin quit") == true)
        #expect(cleared(made.id) == nil)
        // A write that succeeds removes it.
        sessions.localReviewRecord = { sha, directory in await SessionStore.record(clear: sha, in: directory) }
        #expect(sessions.pushAnyway(made.id, sha: "aaaaaaa1111"))
        #expect(await eventually { !FileManager.default.fileExists(atPath: file.path) })
        #expect(cleared(made.id) == "aaaaaaa1111\n")
    }

    @Test func theBriefNamesWhatHoldsThePushOnceAndNeverContradictsItself() {
        var strict = AgentStep(id: "s", specialist: "sec")
        strict.holds = "all"
        let command = AgentStep(id: "t", command: "npm test")
        // A failing command holds the push, with or without reviewers, and is made to pass.
        #expect(brief(session(steps: [command])).contains("A failing command holds the push. To get a held push through, make a failing command pass, commit, then push again."))
        #expect(brief(session(steps: [command, strict])).contains("A failing command holds the push. Every finding a reviewer raises holds the push while any reviewer has a round left, minors and nits too. To get a held push through, make a failing command pass and fix what a reviewer holds the push for, or say why not, commit, then push again."))
        // Explaining never clears a failing command: "say why not" is for a reviewer's finding.
        // (Only this section: a session whose stage is commands alone keeps the pair review note, which says it too.)
        #expect(!SessionBrief.localReviewSection(session(steps: [command]), harness: nil).joined(separator: "\n").contains("say why not"))
        // No reviewer, no mention of findings; no command, no mention of one.
        #expect(!brief(session(steps: [command])).contains("a reviewer raises"))
        #expect(!brief(session(steps: [strict])).contains("A failing command"))
        // Reviewers see the worktree as it stands, and nothing clears while it has changes not committed.
        let text = brief(session(steps: [command, strict]))
        #expect(text.contains("It looks at the worktree as it stands, so commit what you mean to push first: while the worktree has changes that aren't committed, nothing is cleared."))
        // Said once: one sentence on what a failing command does, one on findings.
        #expect(text.components(separatedBy: "A failing command holds the push.").count == 2)
    }

    @Test func aReviewerWithOneRoundIsNotSaidToHoldThePushAloneButAnotherThatCanMakesItHold() {
        var single = AgentStep(id: "s", specialist: "sec")
        single.rounds = 1
        // One round: it holds only while some reviewer has a round left after the current one.
        let one = brief(session(steps: [single]))
        #expect(one.contains("A reviewer's findings come to you as suggestions: none holds the push."))
        #expect(!one.contains("blocker or a major a reviewer raises") && !one.contains("say why not"))
        // Another reviewer that has rounds left makes its blockers hold too, in round 1.
        #expect(brief(session(steps: [single, AgentStep(id: "l", specialist: "style")])).contains("A blocker or a major a reviewer raises holds the push while any reviewer has a round left"))
    }

    @Test func aSessionOfAQuickChangeOrAScheduledRunHasNoLocalReviewInItsBrief() {
        var quick = session()
        quick.quickChange = QuickChangeInfo(note: "Tweak", attachments: [], hasIssue: true)
        #expect(!brief(quick).contains("## Before you push"))
        var scheduled = session()
        var routine = Routine.new(org: "acme", harnessRepo: "acme/harness", kind: .code, name: "Tidy dependencies")
        routine.limit = .draftPR
        scheduled.routineRun = RoutineRunInfo(routine: routine, run: UUID())
        #expect(!brief(scheduled).contains("## Before you push"))
    }

    @Test func aGatedSessionInAHarnessIsNotToldToRunReadyForReview() {
        var gated = session()
        gated.harnessRepo = "acme/harness"
        gated.harnessPath = "/tmp/harness"
        #expect(!brief(gated).contains("Required for every change, however small"))
        #expect(brief(gated).contains("## Before you push"))
        var plain = gated
        plain.workflow = nil
        #expect(brief(plain).contains("Required for every change, however small"))
        // Commands alone look at nothing the way a second agent does: pair review stays, and the brief says so.
        var commands = session(steps: [AgentStep(id: "t", command: "npm test")])
        commands.harnessRepo = "acme/harness"
        commands.harnessPath = "/tmp/harness"
        let text = brief(commands)
        #expect(text.contains("## Before you push") && text.contains("Required for every change, however small"))
        #expect(!text.contains("There's no separate request for a second agent's review."))
        #expect(brief(gated).contains("There's no separate request for a second agent's review."))
    }

    @Test func aPersonalSpecialistIsNotNamedInTheBrief() {
        let text = brief(session(steps: [AgentStep(id: "r", specialist: "personal/mine")]))
        // "A reviewer", as the brief says it: not "Reviewer", which is what a round's label calls a personal specialist.
        #expect(text.contains("These review the change first:\n\n- A reviewer\n"))
        #expect(!text.contains("personal/mine"))
    }

    @Test func aSessionThatIsntGatedKeepsItsBriefAsItWas() {
        var made = session()
        made.workflow = nil
        let text = brief(made)
        #expect(!text.contains("## Before you push"))
        #expect(text.contains("ready-for-review"))
        var sandboxed = session()
        sandboxed.sandbox = "box"
        #expect(!brief(sandboxed).contains("## Before you push"))
    }

    // MARK: Around it

    @Test func aGatedSessionHasNoSeparatePairReview() {
        let sessions = store(), made = session()
        defer { clean(made.id) }
        sessions.add(made)
        sessions.reviewRequested(made.id, note: "")
        #expect(sessions.pendingPrompts[made.id]?.contains("no separate pair review") == true)
        #expect(sessions.sessions[made.id]?.pairing == nil)
    }

    @Test func aReviewSavedByAnOlderBuildWithFewerKeysStillDecodes() throws {
        let run = try JSONDecoder().decode(LocalReviewRun.self, from: Data(#"{"status": "holding", "sha": "abc"}"#.utf8))
        #expect(run.status == .holding && run.sha == "abc" && run.round == 0 && run.results.isEmpty && run.requestToken == nil)
    }

    @Test func aStatusOrResultKindFromANewerBuildDoesNotLoseTheReview() throws {
        let json = #"""
        {"status": "paused", "round": 2, "sha": "abc", "results": [
          {"stepID": "a", "label": "Sec", "kind": "newkind", "provider": "p", "status": "newstatus", "summary": "s", "findings": [], "holdsAll": false},
          {"stepID": "b", "label": "make", "kind": "command", "provider": "Command", "status": "done", "summary": "ok", "findings": [], "holdsAll": false}
        ]}
        """#
        let run = try JSONDecoder().decode(LocalReviewRun.self, from: Data(json.utf8))
        // Read as the cautious ones: idle (the next push asks again), a reviewer that didn't answer.
        #expect(run.status == .idle && run.round == 2 && run.sha == "abc")
        #expect(run.results.map(\.kind) == [.reviewer, .command])
        #expect(run.results.map(\.status) == [.failed, .done])
        // And through the session, whose decode drops a review it can't read.
        var made = session()
        made.localReview = run
        let decoded = try JSONDecoder().decode(CodeSession.self, from: JSONEncoder().encode(made))
        #expect(decoded.localReview == run)
        #expect(decoded.gateInstalled == true)
    }

    @Test func theReviewIsSavedWithTheSessionAndOneLeftRunningByAQuitIsIdleAndItsRequestRunsAgain() throws {
        defer { clean() }
        let first = store()
        var made = session()
        made.localReview = LocalReviewRun(status: .running, round: 2, sha: "aaaaaaa1111", requestToken: "tok-2")
        first.add(made)
        first.flushSave()

        let again = store()
        let run = try #require(again.sessions[made.id]?.localReview)
        #expect(run.status == .idle)
        // The token is forgotten so the request still on disk isn't ignored,
        // and the round that never finished isn't counted.
        #expect(run.round == 1 && run.sha == "aaaaaaa1111" && run.requestToken == nil)
        #expect(again.sessions[made.id]?.workflow?.local?.first?.steps.first?.id == "r")
    }

    @Test func aRoundInterruptedByAQuitRunsAgainAsTheSameRoundAndItsReviewerStillHolds() async throws {
        defer { clean() }
        let first = store()
        var made = session()
        let finding = SessionTranscript.Finding(path: "a.swift", line: 3, comment: "Off by one", severity: "major")
        // Round 1 held on a major; the agent fixed it and pushed; round 2 was
        // running when Gannin quit.
        var check = LocalReviewRun.RepositoryCheck()
        check.round = 2
        check.earlier = [LocalReview.Earlier(stepID: "r", finding: finding)]
        check.stepRounds = ["r": 1]
        made.localReview = LocalReviewRun(status: .running, round: 2, sha: "bbbbbbb2222", directory: worktree, requestToken: "tok-2", checks: [LocalReviewRun.key(for: worktree): check])
        first.add(made)
        first.flushSave()

        let again = store(), calls = Calls()
        // The load took the unfinished round back: the check is at round 1 again.
        #expect(again.sessions[made.id]?.localReview?.round == 1)
        again.localReviewRunner = fake(calls, replies: [major])
        prepare(made.id)
        defer { clean(made.id) }
        // The request is still in the file, and its round is the second.
        again.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(await wait(again, made.id) { $0?.status == .holding })
        #expect(again.sessions[made.id]?.localReview?.round == 2)
        // Counted as the third, no reviewer could hold, and the commit would be let through.
        #expect(cleared(made.id) == nil)
        #expect(owedText(again, made.id)?.contains("round 2, on bbbbbbb, holds the push") == true)
        #expect(again.sessions[made.id]?.localReview?.check(for: worktree).stepRounds["r"] == 2)
    }

    @Test func aSingleRoundReviewerInterruptedByAQuitStillReviewsOnTheRerun() async throws {
        defer { clean() }
        let first = store()
        var made = session(steps: [AgentStep(id: "r", rounds: 1)])
        made.localReview = LocalReviewRun(status: .running, round: 1, sha: "aaaaaaa1111", requestToken: "tok-1")
        first.add(made)
        first.flushSave()

        let again = store(), calls = Calls()
        again.localReviewRunner = fake(calls, replies: [empty])
        prepare(made.id)
        defer { clean(made.id) }
        // The load took the unfinished round back.
        #expect(again.sessions[made.id]?.localReview?.round == 0)
        again.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(again, made.id) { $0?.status == .clear })
        // Counted as the second, the reviewer would sit the round out: no review at all.
        #expect(calls.claudeCount == 1)
        // And the rerun is the round the interrupted one was, not the next.
        #expect(again.sessions[made.id]?.localReview?.round == 1)
        #expect(owedText(again, made.id)?.contains("clear for aaaaaaa (round 1)") == true)
    }

    @Test func aSessionOfAScheduledRunIsNotGated() {
        let sessions = store()
        defer { clean() }
        var made = session()
        var routine = Routine.new(org: "acme", harnessRepo: "acme/harness", kind: .code, name: "Tidy dependencies")
        routine.limit = .draftPR
        made.routineRun = RoutineRunInfo(routine: routine, run: UUID())
        // Started with the hook (it says so) and still not gated: a scheduled run's hold has nobody to answer for it.
        #expect(made.gateInstalled == true)
        #expect(!sessions.wantsGate(made) && !sessions.gatesPushes(made))
    }

    @Test func aSessionSavedWithoutAReviewStillDecodes() throws {
        let made = session()
        let decoded = try JSONDecoder().decode(CodeSession.self, from: JSONEncoder().encode(made))
        #expect(decoded.localReview == nil)
        var held = made
        held.localReview = LocalReviewRun(status: .holding, round: 1, sha: "abc", requestToken: "t")
        #expect(try JSONDecoder().decode(CodeSession.self, from: JSONEncoder().encode(held)).localReview == held.localReview)
    }

    @Test func everyGateRequestIsReadWithTheHookFilesAndOneBeingWrittenIsNot() throws {
        let directory = FileManager.default.temporaryDirectory.appending(path: "HookFiles-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        #expect(HookFiles.read(in: directory).gateRequests.isEmpty)
        let folder = directory.appending(path: LocalReviewGate.requestsFolder, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try "tok-2\n/tmp/wt2\ndef\n".write(to: folder.appending(path: "tok-2"), atomically: true, encoding: .utf8)
        try "tok-1\n/tmp/wt\nabc\n".write(to: folder.appending(path: "tok-1"), atomically: true, encoding: .utf8)
        try "tok-3\n/tmp/wt3\nghi\n".write(to: folder.appending(path: ".tok-3"), atomically: true, encoding: .utf8)
        let read = HookFiles.read(in: directory).gateRequests.compactMap(LocalReviewGate.request(from:))
        #expect(read == [LocalReviewGate.Request(token: "tok-1", worktree: "/tmp/wt", sha: "abc"), LocalReviewGate.Request(token: "tok-2", worktree: "/tmp/wt2", sha: "def")])
    }
}
