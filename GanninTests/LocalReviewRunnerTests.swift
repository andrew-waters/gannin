import Foundation
import Testing
@testable import Gannin

/// A round of a workflow's local review: who each step is, which scripts it
/// runs and how their results become a verdict, with the scripts answered by
/// a fake; and the Claude Code reviewer's script run for real against a fake
/// `claude`.
struct LocalReviewRunnerTests {
    private nonisolated final class Scripts: @unchecked Sendable {
        private let lock = NSLock()
        private var scripts: [String] = []
        func add(_ script: String) { lock.lock(); scripts.append(script); lock.unlock() }
        var all: [String] { lock.lock(); defer { lock.unlock() }; return scripts }
    }

    private let worktree = URL(filePath: "/tmp/wt")
    private let major = "```json\n[{\"path\": \"a.swift\", \"line\": 3, \"severity\": \"major\", \"comment\": \"Off by one\"}]\n```"

    private func specialist() -> HarnessSpecialist? {
        HarnessSpecialist(document: HarnessDocument(path: "specialists/security-reviewer.md", sha: "abc", kind: .specialists, text: """
            ---
            type: specialist
            name: sec
            focus: >
              Auth and secrets.
            ---

            # Security reviewer

            You know our auth middleware.
            """))
    }

    private func entries(_ steps: [AgentStep]) -> [LocalReviewRunner.Entry] {
        steps.map { LocalReviewRunner.Entry(step: $0, participant: LocalReviewRunner.participant(for: $0, specialists: [:])) }
    }

    /// Answers the base branch, a Junie script, a Claude script and a command.
    private func fake(
        _ log: Scripts, base: (Int32, String) = (0, "origin/develop\n"), claude: (Int32, String, String) = (0, "```json\n[]\n```", ""),
        command: (Int32, String) = (0, "ok")
    ) -> LocalReviewRunner.Runner {
        { script in
            log.add(script)
            if script.contains("symbolic-ref") { return (base.0, base.1, "") }
            if script.contains("command -v junie") { return (127, "", "junie is not installed on this Mac") }
            if script.contains("--allowedTools") { return (claude.0, claude.1, claude.2) }
            return (command.0, command.1, "")
        }
    }

    private func base64(_ text: String) -> String { Data(text.utf8).base64EncodedString() }

    // MARK: Who a step is

    @Test func aStepIsItsSpecialistsReviewerUnlessItSaysOtherwise() throws {
        let sec = try #require(specialist())
        let found = LocalReviewRunner.participant(for: AgentStep(id: "r", specialist: "SEC", model: ""), specialists: ["sec": sec])
        #expect(found.label == "Security reviewer")
        #expect(found.persona.contains("You are Security reviewer"))
        #expect(found.persona.contains("Your focus for this step: Auth and secrets."))
        #expect(found.persona.hasSuffix("\n\n"))
        #expect(found.model == nil)
        #expect(found.provider == .claudeCode)

        let focused = LocalReviewRunner.participant(for: AgentStep(id: "r", specialist: "sec", focus: "Only the API"), specialists: ["sec": sec])
        #expect(focused.persona.contains("Your focus for this step: Only the API"))
    }

    @Test func aStepWithNoSpecialistIsNamedByWhatItSays() {
        let named = LocalReviewRunner.participant(for: AgentStep(id: "r", specialist: "docs", model: "haiku", focus: "Docs only"), specialists: [:])
        #expect(named.label == "docs")
        #expect(named.persona == "Your focus: Docs only\n\n")
        #expect(named.model == "haiku")
        #expect(LocalReviewRunner.participant(for: AgentStep(id: "j", provider: "junie"), specialists: [:]).provider == .junie)
        #expect(LocalReviewRunner.participant(for: AgentStep(id: "j", provider: "junie"), specialists: [:]).label == "Junie")
        let plain = LocalReviewRunner.participant(for: AgentStep(id: "x"), specialists: [:])
        #expect(plain.label == "Gannin's reviewer" && plain.persona.isEmpty && plain.provider == .claudeCode)
    }

    // MARK: A round

    @Test func aRoundRunsEveryStepAndHoldsOnAMajor() async {
        let log = Scripts()
        let steps = [AgentStep(id: "t", command: "npm test"), AgentStep(id: "r", specialist: "sec", rounds: 2)]
        let verdict = await LocalReviewRunner.round(worktree: worktree, entries: entries(steps), round: 1, earlier: [], tagPrefix: "t1", run: fake(log, claude: (0, major, "")))
        #expect(!verdict.isClear)
        #expect(verdict.results.map(\.label) == ["npm test", "sec"])
        #expect(verdict.results[0].status == .done && verdict.results[0].summary.hasPrefix("Passed in"))
        #expect(verdict.results[1].status == .holding)
        #expect(verdict.results[1].provider == "Claude Code")
        #expect(verdict.results[1].findings.map(\.reviewer) == ["sec"])
        // The base branch, the command and the reviewer.
        #expect(log.all.count == 3)
        #expect(log.all.contains(LocalReviewRunner.commandScript("npm test", in: worktree)))
        let prompt = LocalReview.reviewPrompt(persona: "", base: "origin/develop", earlier: [])
        #expect(log.all.contains { $0.contains(base64(prompt)) && $0.contains("--disallowedTools") })
    }

    @Test func theBaseIsOriginMainWhenTheDefaultBranchIsUnknown() async {
        let log = Scripts()
        _ = await LocalReviewRunner.round(worktree: worktree, entries: entries([AgentStep(id: "r", specialist: "sec")]), round: 1, earlier: [], tagPrefix: "t1", run: fake(log, base: (1, "")))
        let prompt = LocalReview.reviewPrompt(persona: "", base: "origin/main", earlier: [])
        #expect(log.all.contains { $0.contains(base64(prompt)) })
    }

    @Test func earlierFindingsGoToTheNextRoundsReviewers() async {
        let log = Scripts()
        let earlier = [SessionTranscript.Finding(path: "a.swift", line: 3, comment: "Off by one", severity: "major", reviewer: "sec")]
        _ = await LocalReviewRunner.round(worktree: worktree, entries: entries([AgentStep(id: "r", specialist: "sec", rounds: 2)]), round: 2, earlier: earlier, tagPrefix: "t1", run: fake(log))
        let prompt = LocalReview.reviewPrompt(persona: "", base: "origin/develop", earlier: earlier)
        #expect(log.all.contains { $0.contains(base64(prompt)) })
    }

    @Test func aReviewerOutOfRoundsIsNotRunAgain() async {
        let log = Scripts()
        let verdict = await LocalReviewRunner.round(worktree: worktree, entries: entries([AgentStep(id: "r", specialist: "sec", rounds: 1)]), round: 2, earlier: [], tagPrefix: "t1", run: fake(log))
        #expect(verdict.results[0].summary == "Its 1 round is done.")
        #expect(!log.all.contains { $0.contains("--allowedTools") })
        #expect(verdict.isClear)
    }

    @Test func aFailedCommandKeepsTheEndOfItsOutputAndHoldsTheGate() async {
        let log = Scripts()
        let output = (1...30).map { "line \($0)" }.joined(separator: "\n")
        let verdict = await LocalReviewRunner.round(worktree: worktree, entries: entries([AgentStep(id: "t", command: "npm test")]), round: 1, earlier: [], tagPrefix: "t1", run: fake(log, command: (1, output)))
        #expect(!verdict.isClear)
        #expect(verdict.results[0].status == .failed)
        let lines = verdict.results[0].summary.split(separator: "\n")
        #expect(lines.count == 26)
        #expect(lines.first?.hasPrefix("Failed after") == true)
        #expect(lines[1] == "line 6" && lines.last == "line 30")
    }

    @Test func aReplyWithNoListIsAFailureThatDoesntHold() async {
        let log = Scripts()
        let verdict = await LocalReviewRunner.round(worktree: worktree, entries: entries([AgentStep(id: "r", specialist: "sec")]), round: 1, earlier: [], tagPrefix: "t1", run: fake(log, claude: (0, "All good.", "")))
        #expect(verdict.results[0].status == .failed)
        #expect(verdict.results[0].summary == "Gave no list of findings.")
        #expect(verdict.isClear)
    }

    @Test(arguments: [
        (Int32(127), "", "Claude Code isn't installed on this Mac."),
        (Int32(124), "", "Took too long, so it was stopped."),
        (Int32(130), "", "Stopped."),
        (Int32(2), "claude said no", "claude said no"),
        (Int32(2), "", "Claude failed (exit 2)."),
    ])
    func aReviewerThatDidntAnswerSaysWhy(status: Int32, error: String, expected: String) async {
        let log = Scripts()
        let verdict = await LocalReviewRunner.round(worktree: worktree, entries: entries([AgentStep(id: "r", specialist: "sec")]), round: 1, earlier: [], tagPrefix: "t1", run: fake(log, claude: (status, "", error)))
        #expect(verdict.results[0].status == .failed)
        #expect(verdict.results[0].summary == expected)
    }

    @Test func aJunieStepRunsThroughTheExtraReviewer() async {
        let log = Scripts()
        let verdict = await LocalReviewRunner.round(worktree: worktree, entries: entries([AgentStep(id: "j", provider: "junie")]), round: 1, earlier: [], tagPrefix: "t1", run: fake(log))
        #expect(verdict.results[0].provider == "Junie")
        #expect(verdict.results[0].status == .failed)
        #expect(verdict.results[0].summary.contains("junie is not installed"))
        #expect(log.all.contains { $0.contains("command -v junie") })
        #expect(!log.all.contains { $0.contains("--allowedTools") })
    }

    @Test func theRunsAStopCanReachAreTheReviewersNotTheCommands() {
        let steps = entries([AgentStep(id: "t", command: "npm test"), AgentStep(id: "r", specialist: "sec"), AgentStep(id: "j", provider: "junie")])
        let scripts = LocalReviewRunner.cancelScripts(entries: steps, tagPrefix: "t")
        #expect(scripts.count == 2)
        #expect(scripts[0].contains("gannin-claude-review.t-1"))
        #expect(scripts[1].contains("gannin-junie.t-2"))
    }

    // MARK: The Claude Code reviewer's script, run for real

    private func bash(_ script: String, environment: [String: String]) throws -> (status: Int32, output: String, error: String) {
        let process = Process()
        process.executableURL = URL(filePath: "/bin/bash")
        process.arguments = ["-s"]
        process.environment = environment
        let input = Pipe(), output = Pipe(), errors = Pipe()
        process.standardInput = input
        process.standardOutput = output
        process.standardError = errors
        try process.run()
        input.fileHandleForWriting.write(Data(script.utf8))
        try input.fileHandleForWriting.close()
        let out = output.fileHandleForReading.readDataToEndOfFile()
        let err = errors.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return (process.terminationStatus, String(decoding: out, as: UTF8.self), String(decoding: err, as: UTF8.self))
    }

    /// A folder with a worktree, a `bin` holding a fake `claude` running
    /// `body`, and a temporary folder for the script's own files.
    private func sandbox(claude body: String) throws -> (root: URL, worktree: URL, tmp: URL, environment: [String: String]) {
        let root = FileManager.default.temporaryDirectory.appending(path: "LocalReviewRunnerTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        let worktree = root.appending(path: "worktree"), bin = root.appending(path: "bin"), tmp = root.appending(path: "tmp")
        for folder in [worktree, bin, tmp] { try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true) }
        let claude = bin.appending(path: "claude")
        try "#!/bin/bash\n\(body)\n".write(to: claude, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: claude.path)
        return (root, worktree, tmp, ["PATH": "\(bin.path):/usr/bin:/bin", "TMPDIR": tmp.path])
    }

    @Test func theScriptRunsClaudeReadOnlyInTheWorktreeAndCleansUp() throws {
        let probe = FileManager.default.temporaryDirectory.appending(path: "LocalReviewRunnerProbe-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: probe, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: probe) }
        let box = try sandbox(claude: """
            printf '%s\\n' "$@" > '\(probe.path)/args'
            pwd > '\(probe.path)/pwd'
            cat > '\(probe.path)/prompt'
            printf '```json\\n[]\\n```\\n'
            """)
        defer { try? FileManager.default.removeItem(at: box.root) }

        let run = try bash(ClaudeCodeProvider.reviewScript(folder: box.worktree, prompt: "Review it", model: "opus", tag: "abc"), environment: box.environment)

        #expect(run.status == 0)
        #expect(run.output.contains("```json"))
        let args = try String(contentsOf: probe.appending(path: "args"), encoding: .utf8).split(separator: "\n").map(String.init)
        #expect(args.contains("-p"))
        #expect(args.contains(ClaudeCodeProvider.reviewTools))
        #expect(args.contains("Edit,MultiEdit,Write,NotebookEdit"))
        #expect(args.firstIndex(of: "--allowedTools") != nil && args.firstIndex(of: "--disallowedTools") != nil)
        #expect(args.last == "opus" && args.contains("--model"))
        #expect(try String(contentsOf: probe.appending(path: "pwd"), encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines) == box.worktree.path)
        #expect(try String(contentsOf: probe.appending(path: "prompt"), encoding: .utf8) == "Review it")
        #expect(try FileManager.default.contentsOfDirectory(atPath: box.tmp.path).isEmpty)
    }

    @Test func aReviewerThatRunsTooLongIsStopped() throws {
        let box = try sandbox(claude: "sleep 30")
        defer { try? FileManager.default.removeItem(at: box.root) }
        let started = Date.now
        let run = try bash(ClaudeCodeProvider.reviewScript(folder: box.worktree, prompt: "Review it", model: nil, tag: "abc", timeout: 1), environment: box.environment)
        #expect(run.status == ExtraReviewer.timedOut)
        #expect(Date.now.timeIntervalSince(started) < 15)
        #expect(try FileManager.default.contentsOfDirectory(atPath: box.tmp.path).isEmpty)
    }

    @Test func aMissingClaudeIsSaidSo() throws {
        let box = try sandbox(claude: "exit 0")
        defer { try? FileManager.default.removeItem(at: box.root) }
        try FileManager.default.removeItem(at: box.root.appending(path: "bin/claude"))
        let run = try bash(ClaudeCodeProvider.reviewScript(folder: box.worktree, prompt: "Review it", model: nil, tag: "abc"), environment: box.environment)
        #expect(run.status == 127)
        #expect(run.error.contains("Claude Code is not installed"))
    }

    @Test func cancellingAReviewerStopsItAndItsScriptSaysSo() throws {
        let box = try sandbox(claude: "sleep 30")
        defer { try? FileManager.default.removeItem(at: box.root) }
        let process = Process()
        process.executableURL = URL(filePath: "/bin/bash")
        process.arguments = ["-s"]
        process.environment = box.environment
        let input = Pipe()
        process.standardInput = input
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        input.fileHandleForWriting.write(Data(ClaudeCodeProvider.reviewScript(folder: box.worktree, prompt: "Review it", model: nil, tag: "cancel-me").utf8))
        try input.fileHandleForWriting.close()

        let pidFile = box.tmp.appending(path: "gannin-claude-review.cancel-me/pid")
        for _ in 0..<100 where !FileManager.default.fileExists(atPath: pidFile.path) { Thread.sleep(forTimeInterval: 0.1) }
        #expect(FileManager.default.fileExists(atPath: pidFile.path))
        _ = try bash(ClaudeCodeProvider.reviewCancelScript(tag: "cancel-me"), environment: box.environment)
        process.waitUntilExit()

        #expect(process.terminationStatus == ClaudeCodeProvider.reviewStopped)
        #expect(try FileManager.default.contentsOfDirectory(atPath: box.tmp.path).isEmpty)
    }
}
