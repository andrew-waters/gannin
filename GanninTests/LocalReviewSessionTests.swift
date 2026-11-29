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
        return made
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

    private func request(_ token: String, _ sha: String) -> String { "\(token)\n/tmp/wt\n\(sha)\n" }

    private func cleared(_ id: UUID) -> String? {
        try? String(contentsOf: SessionStore.directory(for: id).appending(path: LocalReviewGate.clearFile), encoding: .utf8)
    }

    private func wait(_ store: SessionStore, _ id: UUID, until done: (LocalReviewRun?) -> Bool) async -> Bool {
        for _ in 0..<200 {
            if done(store.sessions[id]?.localReview) { return true }
            try? await Task.sleep(for: .milliseconds(25))
        }
        return false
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
    }

    // MARK: A round

    @Test func aRequestRunsARoundAndAClearCommitIsLetThrough() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [empty])
        sessions.add(made)

        sessions.localReviewRequestRead(request("tok-1", "abc1234567"), for: made.id)
        #expect(sessions.sessions[made.id]?.localReview?.status == .running)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })

        let run = sessions.sessions[made.id]?.localReview
        #expect(run?.round == 1 && run?.sha == "abc1234567" && run?.requestToken == "tok-1")
        #expect(run?.results.count == 1)
        #expect(cleared(made.id) == "abc1234567\n")
        #expect(sessions.pendingPrompts[made.id]?.contains("clear for abc1234 (round 1)") == true)
        #expect(sessions.localRounds[made.id] == nil)
    }

    @Test func aHeldRoundSendsItsFindingsAndTheNextOneChecksThemAgain() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [major, empty])
        sessions.add(made)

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

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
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

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        sessions.localReviewRequestRead(request("tok-2", "bbbbbbb2222"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .clear })
        #expect(calls.claudeCount == 1)
        #expect(sessions.sessions[made.id]?.localReview?.requestToken == "tok-1")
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

    // MARK: Stopping and Push Anyway

    @Test func stoppingARoundLeavesItIdleAndItsLateResultIsIgnored() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, delay: .milliseconds(400), replies: [empty])
        sessions.add(made)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        sessions.cancelLocalReview(made.id)
        #expect(sessions.sessions[made.id]?.localReview?.status == .idle)
        #expect(sessions.localRounds[made.id] == nil)
        try? await Task.sleep(for: .milliseconds(800))
        #expect(sessions.sessions[made.id]?.localReview?.status == .idle)
        #expect(cleared(made.id) == nil)
        #expect(sessions.pendingPrompts[made.id] == nil)
    }

    @Test func pushAnywayLetsTheHeldCommitThrough() async {
        let sessions = store(), calls = Calls(), made = session()
        defer { clean(made.id) }
        sessions.localReviewRunner = fake(calls, replies: [major])
        sessions.add(made)

        sessions.localReviewRequestRead(request("tok-1", "aaaaaaa1111"), for: made.id)
        #expect(await wait(sessions, made.id) { $0?.status == .holding })
        sessions.pushAnyway(made.id)

        let run = sessions.sessions[made.id]?.localReview
        #expect(run?.status == .clear && run?.overridden == true)
        #expect(cleared(made.id) == "aaaaaaa1111\n")
        #expect(sessions.pendingPrompts[made.id]?.contains("letting aaaaaaa through") == true)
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

    @Test func theReviewIsSavedWithTheSessionAndOneLeftRunningByAQuitIsIdle() throws {
        defer { clean() }
        let first = store()
        var made = session()
        made.localReview = LocalReviewRun(status: .running, round: 2, sha: "aaaaaaa1111", requestToken: "tok-2")
        first.add(made)
        first.flushSave()

        let again = store()
        let run = try #require(again.sessions[made.id]?.localReview)
        #expect(run.status == .idle)
        #expect(run.round == 2 && run.sha == "aaaaaaa1111" && run.requestToken == "tok-2")
        #expect(again.sessions[made.id]?.workflow?.local?.first?.steps.first?.id == "r")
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
