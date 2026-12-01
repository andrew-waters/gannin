import Foundation
import Testing
@testable import Gannin

/// A session whose workflow has a local review: the hook's request becomes a
/// round, its verdict clears the commit or holds it, and the session is told.
/// The round's scripts are answered by a fake.
@MainActor
struct LocalReviewSessionTests {
    private nonisolated final class Calls: @unchecked Sendable {
        private let lock = NSLock()
        private var scripts: [String] = []
        private var claude = 0
        func add(_ script: String) { lock.lock(); scripts.append(script); lock.unlock() }
        func nextClaude() -> Int { lock.lock(); defer { lock.unlock() }; claude += 1; return claude }
        var all: [String] { lock.lock(); defer { lock.unlock() }; return scripts }
        var claudeCount: Int { lock.lock(); defer { lock.unlock() }; return claude }
    }

    private let empty = "```json\n[]\n```"
    private let major = "```json\n[{\"path\": \"a.swift\", \"line\": 3, \"severity\": \"major\", \"comment\": \"Off by one\"}]\n```"
    private let folder = FileManager.default.temporaryDirectory.appending(path: "LocalReviewSessionTests-\(UUID().uuidString)", directoryHint: .isDirectory)

    private func store() -> SessionStore {
        SessionStore(harness: HarnessStore(auth: AuthStore()), directory: folder, saveDelay: .milliseconds(500))
    }

    private func session(steps: [AgentStep] = [AgentStep(id: "r", specialist: "sec")]) -> CodeSession {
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
    private func fake(_ calls: Calls, delay: Duration = .zero, replies: [String]) -> LocalReviewRunner.Runner {
        { script in
            calls.add(script)
            if script.contains("symbolic-ref") { return (0, "origin/main\n", "") }
            if script.contains("--allowedTools") {
                let n = calls.nextClaude()
                if delay > .zero { try? await Task.sleep(for: delay) }
                return (0, replies[min(n, replies.count) - 1], "")
            }
            return (0, "ok", "")
        }
    }

    /// A request for the session's worktree, or for `directory` when given.
    private func request(_ token: String, _ sha: String, in directory: String? = nil) -> String { "\(token)\n\(directory ?? worktree)\n\(sha)\n" }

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
        let reviewer = AgentStep(id: "r", specialist: "sec")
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

    @Test func aRequestToGateAQuickChangeIsIgnored() {
        let sessions = store(), calls = Calls()
        var made = session()
        made.quickChange = QuickChangeInfo(note: "Tweak", attachments: [], hasIssue: true)
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(sessions.sessions[made.id]?.localReview == nil)
        #expect(calls.all.isEmpty)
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
        #expect(sessions.sessions[made.id]?.localReview?.status == .running)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })

        let run = sessions.sessions[made.id]?.localReview
        #expect(run?.round == 1 && run?.sha == "abc1234567" && run?.requestToken == "tok-1")
        #expect(run?.results.count == 1)
        #expect(cleared(made.id) == "abc1234567\n")
        #expect(sessions.pendingPrompts[made.id]?.contains("clear for abc1234 (round 1)") == true)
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
        #expect(sessions.pendingPrompts[made.id]?.contains("holds the push") == true)
        #expect(sessions.pendingPrompts[made.id]?.contains("- [major] a.swift:3: Off by one (sec)") == true)
        let earlier = sessions.sessions[made.id]?.localReview?.earlier ?? []
        #expect(earlier.map(\.comment) == ["Off by one"])

        // The agent fixes it, commits and pushes again: a new commit, a new request.
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(sessions.sessions[made.id]?.localReview?.round == 2)
        #expect(cleared(made.id) == "bbbbbbb2222\n")
        let prompt = LocalReview.reviewPrompt(persona: "", base: "origin/main", earlier: earlier)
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
        #expect(sessions.sessions[made.id]?.localReview?.earlier.isEmpty == true)
    }

    @Test func aRequestWhileARoundRunsIsLeftToItsMessage() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, delay: .milliseconds(300), replies: [empty])
        sessions.add(made)
        prepare(made.id)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(calls.claudeCount == 1)
        #expect(sessions.sessions[made.id]?.localReview?.requestToken == "tok-1")

        // The file is read again after the round, as the app does on every
        // hook-file change: the dropped request must not start another. The
        // round stays registered until the request file is removed.
        #expect(await eventually { sessions.localRounds[made.id] == nil })
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(sessions.localRounds[made.id] == nil)
        #expect(calls.claudeCount == 1)
        #expect(cleared(made.id) == "aaaaaaa1111\n")
    }

    @Test func theRequestFileIsRemovedOnceItsRoundIsOver() async throws {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        let directory = SessionStore.directory(for: made.id)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let file = directory.appending(path: LocalReviewGate.requestFile)
        try request("tok-1", "aaaaaaa1111").write(to: file, atomically: true, encoding: .utf8)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        for _ in 0..<100 where FileManager.default.fileExists(atPath: file.path) { try? await Task.sleep(for: .milliseconds(25)) }
        #expect(!FileManager.default.fileExists(atPath: file.path))
    }

    @Test func aRequestNobodyHasSeenIsRemovedTooWhenTheRoundIsOver() async throws {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        let directory = SessionStore.directory(for: made.id)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let file = directory.appending(path: LocalReviewGate.requestFile)
        // The file holds a token no read has seen. It was written while the
        // round ran, by an agent told to wait for the round's message: leaving it
        // would start a round on that push after the message.
        try request("tok-9", "ddddddd4444").write(to: file, atomically: true, encoding: .utf8)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(await eventually { !FileManager.default.fileExists(atPath: file.path) })
        // A message sent after the request was removed: nothing the agent wrote before it is left to run.
        #expect(sessions.pendingPrompts[made.id]?.contains("clear for aaaaaaa") == true)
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
        #expect(sessions.pendingPrompts[made.id]?.contains("couldn't record") == true)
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
        let round = try #require(sessions.localRounds[made.id])
        sessions.end(made.id)
        #expect(sessions.localRounds[made.id] == nil)
        #expect(sessions.sessions[made.id]?.localReview?.status == .idle)
        // What the round started is killed, through the scripts its entries name.
        let wanted = LocalReviewRunner.cancelScripts(entries: round.entries, tagPrefix: round.tag)
        #expect(!wanted.isEmpty)
        #expect(await eventually { Set(cancels.all) == Set(wanted) })
        // The agent was told to wait for the round's message: it is told the
        // round was stopped when it next starts.
        #expect(sessions.pendingPrompts[made.id]?.contains("stopped its local review of aaaaaaa") == true)
    }

    @Test func theNoteForAnAgentWhoseSessionEndedSurvivesAQuitUntilItIsSent() async throws {
        defer { clean() }
        let first = store(), calls = Calls(), made = session()
        first.localReviewRunner = fake(calls, delay: .milliseconds(300), replies: [empty])
        recordCancels(first, Calls())
        first.add(made)
        first.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        first.end(made.id)
        let note = try #require(first.sessions[made.id]?.localReview?.stoppedNote)
        #expect(note.contains("stopped its local review of aaaaaaa"))
        first.flushSave()

        // Quit before claude was started again: the note is read back and waits to be sent.
        let again = store()
        #expect(again.sessions[made.id]?.localReview?.stoppedNote == note)
        #expect(again.pendingPrompts[made.id] == note)
        // Sent, it is cleared, so a later start doesn't send it again.
        again.sendPendingPrompt(made.id)
        #expect(again.sessions[made.id]?.localReview?.stoppedNote == nil)
        #expect(again.pendingPrompts[made.id] == nil)
    }

    @Test func quittingKillsWhatTheRoundsStartedAndLeavesThemRunningForTheNextLaunch() async throws {
        let sessions = store(), calls = Calls(), cancels = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, delay: .milliseconds(300), replies: [empty])
        recordCancels(sessions, cancels)
        sessions.add(made)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        let round = try #require(sessions.localRounds[made.id])
        sessions.stopLocalRoundsForQuit()
        // Killed there and then, not left to a task that may never run.
        #expect(Set(cancels.all) == Set(LocalReviewRunner.cancelScripts(entries: round.entries, tagPrefix: round.tag)))
        #expect(!cancels.all.isEmpty)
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

    @Test func aSessionThatIsntGatedIgnoresARequest() {
        let sessions = store(), calls = Calls()
        var made = session()
        made.workflow = nil
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(sessions.sessions[made.id]?.localReview == nil)
        #expect(calls.all.isEmpty)
    }

    // MARK: Where a push runs

    @Test func aRequestForAnotherDirectoryIsNotRunAndTheSessionIsToldWhereToPush() async throws {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        let file = prepare(made.id).appending(path: LocalReviewGate.requestFile)
        let elsewhere = request("tok-1", "aaaaaaa1111", in: "/Users/someone/other-repo")
        try elsewhere.write(to: file, atomically: true, encoding: .utf8)

        sessions.localReviewRequestRead(elsewhere, for: made.id)
        #expect(sessions.localRounds[made.id] == nil)
        #expect(sessions.sessions[made.id]?.localReview == nil)
        #expect(calls.all.isEmpty)
        let told = sessions.pendingPrompts[made.id] ?? ""
        #expect(told.contains(worktree) && told.contains("/Users/someone/other-repo") && told.contains("Push from inside"))
        #expect(await eventually { !FileManager.default.fileExists(atPath: file.path) })
        // Read again it isn't told again.
        sessions.pendingPrompts[made.id] = nil
        sessions.localReviewRequestRead(elsewhere, for: made.id)
        #expect(sessions.pendingPrompts[made.id] == nil)
    }

    @Test func aRepoFolderInsideTheWorktreeIsReviewedAndALookalikeOrADotDotPathIsNot() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)
        prepare(made.id)
        // A harness session's worktree holds one folder per repo.
        sessions.localReviewRequestRead(request("tok-0", "aaaaaaa1111", in: worktree + "-other"), for: made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111", in: worktree + "/../elsewhere"), for: made.id)
        #expect(sessions.localRounds[made.id] == nil)
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222", in: worktree + "/api"), for: made.id)
        #expect(sessions.localRounds[made.id] != nil)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(sessions.sessions[made.id]?.localReview?.sha == "bbbbbbb2222")
    }

    @Test func theGateRequestInTheHookFilesStartsARoundWhateverTheStateIs() async {
        for state in [nil, SessionState.needsYou.rawValue] {
            let sessions = store(), calls = Calls(), made = session()
            defer { clean(made.id) }
            sessions.localReviewRunner = fake(calls, replies: [empty])
            sessions.add(made)
            prepare(made.id)
            sessions.apply(HookFiles(state: state, gateRequest: request("tok-1", "aaaaaaa1111")), to: made)
            #expect(await eventually { sessions.localRounds[made.id] != nil }, "state \(state ?? "none")")
            #expect(sessions.sessions[made.id]?.localReview?.requestToken == "tok-1")
        }
    }

    // MARK: When a reviewer gives no answer

    @Test func aReviewerThatGivesNoAnswerInALaterRoundKeepsItsEarlierMajorHolding() async {
        let sessions = store(), calls = Calls(), made = session()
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
        let told = sessions.pendingPrompts[made.id] ?? ""
        #expect(told.contains("Still open from an earlier round"))
        #expect(told.contains("- [major] a.swift:3: Off by one (sec)"))
        #expect(told.contains("Reviewers that didn't answer"))

        // Its rounds run out, as they do for any reviewer: the third clears, and says it didn't answer.
        sessions.localReviewRequestRead(request("tok-3", "ccccccc3333"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.requestToken == "tok-3" && $0?.status == .clear })
        #expect(cleared(made.id) == "ccccccc3333\n")
        #expect(sessions.pendingPrompts[made.id]?.contains("though a reviewer didn't answer") == true)
    }

    // MARK: Stopping and Push Anyway

    @Test func aStopWhileTheCleanCommitIsBeingRecordedTellsTheSessionItWentThrough() async {
        let sessions = store(), calls = Calls(), recording = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.localReviewCancel = { _ in }
        sessions.localReviewRecord = { sha, directory in
            recording.add("started")
            try? await Task.sleep(for: .milliseconds(300))
            return await SessionStore.record(clear: sha, in: directory)
        }
        sessions.add(made)
        prepare(made.id)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await eventually { !recording.all.isEmpty })
        // Stop lands while the write is under way: the hook already lets the commit go.
        sessions.cancelLocalReview(made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(cleared(made.id) == "aaaaaaa1111\n")
        #expect(sessions.pendingPrompts[made.id]?.contains("had cleared aaaaaaa when it was stopped") == true)
    }

    @Test func pushAnywayWhileTheAgentPushesTheSameCommitAgainEndsTheRoundThatStarted() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        let major = major, empty = empty
        // The first round holds; the second, on the same commit, is slow.
        sessions.localReviewRunner = { script in
            calls.add(script)
            if script.contains("symbolic-ref") { return (0, "origin/main\n", "") }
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
        sessions.pushAnyway(made.id)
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
        let round = try #require(sessions.localRounds[made.id])
        // Let the reviewer start, so there is a late result to ignore.
        #expect(await eventually { calls.claudeCount == 1 })
        sessions.cancelLocalReview(made.id)
        // What it started is killed.
        #expect(await eventually { Set(cancels.all) == Set(LocalReviewRunner.cancelScripts(entries: round.entries, tagPrefix: round.tag)) })
        #expect(!cancels.all.isEmpty)
        #expect(sessions.sessions[made.id]?.localReview?.status == .idle)
        // Not counted: the reviewers' rounds aren't used up by one that never finished.
        #expect(sessions.sessions[made.id]?.localReview?.round == 0)
        #expect(sessions.localRounds[made.id] == nil)
        try? await Task.sleep(for: .milliseconds(800))
        #expect(sessions.sessions[made.id]?.localReview?.status == .idle)
        #expect(cleared(made.id) == nil)
        #expect(sessions.pendingPrompts[made.id] == nil)
    }

    @Test func stoppingARoundRemovesTheRequestsItTookAndDropped() async throws {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, delay: .milliseconds(400), replies: [empty])
        sessions.add(made)
        let file = prepare(made.id).appending(path: LocalReviewGate.requestFile)

        // The round's own request, then a newer one the agent wrote while it ran.
        try request("tok-1", "aaaaaaa1111").write(to: file, atomically: true, encoding: .utf8)
        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        try request("tok-2", "bbbbbbb2222").write(to: file, atomically: true, encoding: .utf8)
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(sessions.localDroppedTokens[made.id] == ["tok-2"])

        sessions.cancelLocalReview(made.id)
        for _ in 0..<100 where FileManager.default.fileExists(atPath: file.path) { try? await Task.sleep(for: .milliseconds(25)) }
        // After a relaunch, with nothing remembered, reading it can't start a round.
        #expect(!FileManager.default.fileExists(atPath: file.path))
        #expect(try FileManager.default.contentsOfDirectory(atPath: file.deletingLastPathComponent().path).filter { $0.contains("taken") }.isEmpty)
    }

    @Test func aRequestOfADroppedTokenIsRemovedWhenItsRoundIsOver() async throws {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, delay: .milliseconds(200), replies: [empty])
        sessions.add(made)
        let file = prepare(made.id).appending(path: LocalReviewGate.requestFile)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        try request("tok-2", "bbbbbbb2222").write(to: file, atomically: true, encoding: .utf8)
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        for _ in 0..<100 where FileManager.default.fileExists(atPath: file.path) { try? await Task.sleep(for: .milliseconds(25)) }
        #expect(!FileManager.default.fileExists(atPath: file.path))
    }

    @Test func theRequestFileIsRemovedWhateverItHoldsAndNothingIsLeftOver() throws {
        let made = session()
        defer { clean(made.id) }
        let directory = prepare(made.id)
        let file = directory.appending(path: LocalReviewGate.requestFile)
        try request("tok-9", "ddddddd4444").write(to: file, atomically: true, encoding: .utf8)
        SessionStore.removeRequests(in: directory)
        #expect(!FileManager.default.fileExists(atPath: file.path))
        // Moved aside to be removed: nothing left over, and no file is no error.
        #expect(try FileManager.default.contentsOfDirectory(atPath: directory.path).isEmpty)
        SessionStore.removeRequests(in: directory)
        // A request the hook writes after is a new file, and stands.
        try request("tok-10", "eeeeeee5555").write(to: file, atomically: true, encoding: .utf8)
        #expect(FileManager.default.fileExists(atPath: file.path))
    }

    @Test func pushAnywayLetsTheHeldCommitThrough() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [major])
        sessions.add(made)
        prepare(made.id)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        sessions.pushAnyway(made.id)

        // The file is written off the main actor.
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        let run = sessions.sessions[made.id]?.localReview
        #expect(run?.overridden == true)
        #expect(cleared(made.id) == "aaaaaaa1111\n")
        #expect(sessions.pendingPrompts[made.id]?.contains("letting aaaaaaa through") == true)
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
        sessions.pushAnyway(made.id)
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
        sessions.pushAnyway(made.id)
        #expect(cleared(made.id) == nil)
        #expect(sessions.sessions[made.id]?.localReview == nil)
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
        made.localReview = LocalReviewRun(status: .running, round: 2, sha: "bbbbbbb2222", earlier: [finding], requestToken: "tok-2")
        first.add(made)
        first.flushSave()

        let again = store(), calls = Calls()
        again.localReviewRunner = fake(calls, replies: [major])
        prepare(made.id)
        defer { clean(made.id) }
        // The request is still in the file, and its round is the second.
        again.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(again.sessions[made.id]?.localReview?.round == 2)
        #expect(await wait(again, made.id) { $0?.status == .holding })
        // Counted as the third, no reviewer could hold, and the commit would be let through.
        #expect(cleared(made.id) == nil)
    }

    @Test func aSingleRoundReviewerInterruptedByAQuitStillReviewsOnTheRerun() async throws {
        defer { clean() }
        let first = store()
        var made = session(steps: [AgentStep(id: "r", specialist: "sec", rounds: 1)])
        made.localReview = LocalReviewRun(status: .running, round: 1, sha: "aaaaaaa1111", requestToken: "tok-1")
        first.add(made)
        first.flushSave()

        let again = store(), calls = Calls()
        again.localReviewRunner = fake(calls, replies: [empty])
        prepare(made.id)
        defer { clean(made.id) }
        again.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(again, made.id) { $0?.status == .clear })
        // Counted as the second, the reviewer would sit the round out: no review at all.
        #expect(calls.claudeCount == 1)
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

    @Test func theGateRequestIsReadWithTheHookFiles() throws {
        let directory = FileManager.default.temporaryDirectory.appending(path: "HookFiles-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        #expect(HookFiles.read(in: directory).gateRequest == nil)
        try "tok-1\n/tmp/wt\nabc\n".write(to: directory.appending(path: LocalReviewGate.requestFile), atomically: true, encoding: .utf8)
        #expect(LocalReviewGate.request(from: try #require(HookFiles.read(in: directory).gateRequest)) == LocalReviewGate.Request(token: "tok-1", worktree: "/tmp/wt", sha: "abc"))
        #expect(HookFiles.names.contains(LocalReviewGate.requestFile))
    }
}
