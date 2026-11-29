import Foundation
import Testing
@testable import Gannin

/// The hook that holds a push until the local review is clear: its script run
/// in real bash against real git repositories, and the setting that installs it.
struct LocalReviewGateTests {
    private func run(_ executable: String, _ arguments: [String], input: String? = nil, in folder: URL? = nil, environment: [String: String]? = nil) throws -> (status: Int32, output: String, error: String) {
        let process = Process()
        process.executableURL = URL(filePath: executable)
        process.arguments = arguments
        process.currentDirectoryURL = folder
        if let environment { process.environment = environment }
        let stdin = Pipe(), stdout = Pipe(), stderr = Pipe()
        process.standardInput = stdin
        process.standardOutput = stdout
        process.standardError = stderr
        try process.run()
        if let input { stdin.fileHandleForWriting.write(Data(input.utf8)) }
        try stdin.fileHandleForWriting.close()
        let out = stdout.fileHandleForReading.readDataToEndOfFile()
        let err = stderr.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return (process.terminationStatus, String(decoding: out, as: UTF8.self), String(decoding: err, as: UTF8.self))
    }

    private func git(_ arguments: [String], in folder: URL) throws -> String {
        let result = try run("/usr/bin/env", ["git", "-c", "user.email=t@example.com", "-c", "user.name=T"] + arguments, in: folder)
        #expect(result.status == 0)
        return result.output.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// A temporary folder holding a repository with one commit, and a folder
    /// standing for the session's own.
    private struct Box {
        let root: URL, repo: URL, session: URL, sha: String
    }

    private func box() throws -> Box {
        let root = FileManager.default.temporaryDirectory.appending(path: "LocalReviewGateTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        let repo = root.appending(path: "repo"), session = root.appending(path: "session")
        for folder in [repo, session] { try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true) }
        _ = try git(["init", "-q"], in: repo)
        _ = try git(["commit", "--allow-empty", "-q", "-m", "one"], in: repo)
        return Box(root: root, repo: repo, session: session, sha: try git(["rev-parse", "HEAD"], in: repo))
    }

    /// What the hook does with a tool call: its exit status and what it prints.
    private func decide(_ command: String, tool: String = "Bash", cwd: URL, box: Box) throws -> (status: Int32, output: String, error: String) {
        let input: [String: Any] = ["session_id": "s", "cwd": cwd.path, "hook_event_name": "PreToolUse", "tool_name": tool, "tool_input": ["command": command]]
        let json = String(decoding: try JSONSerialization.data(withJSONObject: input, options: [.withoutEscapingSlashes]), as: UTF8.self)
        return try run("/bin/bash", ["-c", LocalReviewGate.hookCommand(directory: SessionScript.quoted(box.session.path))], input: json)
    }

    private func request(_ box: Box) -> LocalReviewGate.Request? {
        (try? String(contentsOf: box.session.appending(path: LocalReviewGate.requestFile), encoding: .utf8)).flatMap(LocalReviewGate.request(from:))
    }

    private func clear(_ sha: String, box: Box) throws {
        let file = box.session.appending(path: LocalReviewGate.clearFile)
        let held = (try? String(contentsOf: file, encoding: .utf8)) ?? ""
        try (held + sha + "\n").write(to: file, atomically: true, encoding: .utf8)
    }

    // MARK: What it lets through

    @Test func aCallThatIsNotAPushIsLetThrough() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let result = try decide("ls -la && git status", cwd: box.repo, box: box)
        #expect(result.status == 0 && result.output.isEmpty)
        #expect(request(box) == nil)
    }

    @Test func aToolThatIsNotBashIsLetThrough() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let result = try decide("git push", tool: "Edit", cwd: box.repo, box: box)
        #expect(result.status == 0 && result.output.isEmpty)
        #expect(request(box) == nil)
    }

    @Test func aPushOutsideAGitWorktreeIsLetThrough() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let result = try decide("git push", cwd: box.root, box: box)
        #expect(result.status == 0 && result.output.isEmpty)
        #expect(request(box) == nil)
    }

    @Test func aClearedCommitIsLetThrough() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        try clear(box.sha, box: box)
        let result = try decide("git push origin main", cwd: box.repo, box: box)
        #expect(result.status == 0 && result.output.isEmpty)
        #expect(request(box) == nil)
    }

    // MARK: What it holds

    @Test func aPushIsHeldAndAsksForARound() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let result = try decide("git push origin main", cwd: box.repo, box: box)
        #expect(result.status == 0)
        #expect(result.output.contains("\"permissionDecision\":\"deny\""))
        #expect(result.output.contains("has started on \(box.sha.prefix(7))."))
        let asked = try #require(request(box))
        #expect(asked.worktree == box.repo.path)
        #expect(asked.sha == box.sha)
        #expect(!asked.token.isEmpty)
        // Written whole, then moved into place.
        #expect(!FileManager.default.fileExists(atPath: box.session.appending(path: "gate-request.tmp").path))
    }

    @Test(arguments: ["gh pr create --fill", "gh pr ready", "git push -u origin HEAD", "npm test && git push"])
    func everyWayOfSendingTheWorkOutIsHeld(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let result = try decide(command, cwd: box.repo, box: box)
        #expect(result.output.contains("\"permissionDecision\":\"deny\""))
        #expect(request(box)?.sha == box.sha)
    }

    @Test func aPushRunWithDashCOrCdIsReviewedInThatDirectory() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        // Run from somewhere else, as a harness session's claude is.
        let dashC = try decide("git -C \(box.repo.path) push", cwd: box.root, box: box)
        #expect(dashC.output.contains("deny"))
        #expect(request(box)?.worktree == box.repo.path)
        try FileManager.default.removeItem(at: box.session.appending(path: LocalReviewGate.requestFile))

        let cd = try decide("cd \(box.repo.path) && git push", cwd: box.root, box: box)
        #expect(cd.output.contains("deny"))
        #expect(request(box)?.worktree == box.repo.path)
        try FileManager.default.removeItem(at: box.session.appending(path: LocalReviewGate.requestFile))

        // A relative directory is the session's cwd's.
        let relative = try decide("git -C repo push", cwd: box.root, box: box)
        #expect(relative.output.contains("deny"))
        #expect(request(box)?.worktree == box.root.path + "/repo")
    }

    @Test func eachCommitNeedsItsOwnClearance() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        try clear(box.sha, box: box)
        _ = try git(["commit", "--allow-empty", "-q", "-m", "two"], in: box.repo)
        let second = try git(["rev-parse", "HEAD"], in: box.repo)
        #expect(second != box.sha)
        let result = try decide("git push", cwd: box.repo, box: box)
        #expect(result.output.contains("deny"))
        #expect(request(box)?.sha == second)
    }

    @Test func aNewRequestHasANewToken() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        _ = try decide("git push", cwd: box.repo, box: box)
        let first = try #require(request(box)).token
        _ = try decide("git push", cwd: box.repo, box: box)
        #expect(try #require(request(box)).token != first)
    }

    // MARK: Failing closed

    @Test func aHookThatCantRunBlocksTheCall() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        // No base64 on the path, so the script can't be unpacked.
        let result = try run("/bin/bash", ["-c", LocalReviewGate.hookCommand(directory: SessionScript.quoted(box.session.path))], input: "{}", environment: ["PATH": "/nonexistent"])
        #expect(result.status == 2)
        #expect(result.error.contains("blocked to be safe"))
    }

    // MARK: The request file and the setting

    @Test func aRequestIsReadFromItsThreeLines() {
        #expect(LocalReviewGate.request(from: "123-4\n/work/tree\nabc123\n") == LocalReviewGate.Request(token: "123-4", worktree: "/work/tree", sha: "abc123"))
        #expect(LocalReviewGate.request(from: " 123-4 \n /work/tree \n abc123 ") == LocalReviewGate.Request(token: "123-4", worktree: "/work/tree", sha: "abc123"))
        #expect(LocalReviewGate.request(from: "123-4\n/work/tree\n") == nil)
        #expect(LocalReviewGate.request(from: "123-4\n/work/tree\n\n") == nil)
        #expect(LocalReviewGate.request(from: "") == nil)
    }

    @Test func theHookIsInTheSettingsOnlyWhenAskedFor() throws {
        func preToolUse(_ settings: String) throws -> [[String: Any]] {
            let object = try #require(try JSONSerialization.jsonObject(with: Data(settings.utf8)) as? [String: Any])
            return try #require((object["hooks"] as? [String: Any])?["PreToolUse"] as? [[String: Any]])
        }
        func commands(_ groups: [[String: Any]], matcher: String) -> [String] {
            groups.filter { $0["matcher"] as? String == matcher }
                .flatMap { ($0["hooks"] as? [[String: Any]]) ?? [] }
                .compactMap { $0["command"] as? String }
        }
        let off = try preToolUse(AgentProviders.claudeCode.settings(directory: "/tmp/s", isRemote: true))
        #expect(commands(off, matcher: LocalReviewGate.matcher).isEmpty)
        let on = try preToolUse(AgentProviders.claudeCode.settings(directory: "/tmp/s", isRemote: true, gate: "the-gate"))
        #expect(commands(on, matcher: LocalReviewGate.matcher) == ["the-gate"])
        // Beside the rules' hook and the state hooks, not instead of them.
        let both = try preToolUse(AgentProviders.claudeCode.settings(directory: "/tmp/s", isRemote: true, rules: "the-rules", gate: "the-gate"))
        #expect(commands(both, matcher: SessionRules.matcher) == ["the-rules"])
        #expect(commands(both, matcher: LocalReviewGate.matcher) == ["the-gate"])
        #expect(both.count == off.count + 2)
    }
}
