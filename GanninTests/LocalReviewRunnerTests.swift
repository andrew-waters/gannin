import Foundation
import Testing
@testable import Gannin

/// The commit a round is asked about, and where the fakes' HEAD is.
private nonisolated let testSha = "aaaaaaa1111111111111111111111111111111aa"

/// A round of a workflow's local review: who each step is, which scripts it
/// runs and how their results become a verdict, with the scripts answered by
/// a fake; and the scripts themselves run for real by bash, against a fake
/// `claude` and real commands.
struct LocalReviewRunnerTests {
    typealias Result = ExtraReviewer.Result

    private nonisolated final class Scripts: @unchecked Sendable {
        private let lock = NSLock()
        private var scripts: [String] = []
        private var notes: [String] = []
        func add(_ script: String) { lock.lock(); scripts.append(script); lock.unlock() }
        func note(_ event: String) { lock.lock(); notes.append(event); lock.unlock() }
        var all: [String] { lock.lock(); defer { lock.unlock() }; return scripts }
        var events: [String] { lock.lock(); defer { lock.unlock() }; return notes }
    }

    /// What the fake runner answers each kind of script with.
    private nonisolated struct Answers: Sendable {
        /// HEAD and an all-clear status, as the scripts print them.
        static let readOK = "\n\(LocalReviewRunner.headMarker)\(testSha)\n\n\(LocalReviewRunner.statusMarker)ok\n"
        var base: Result = (0, readOK + "\n\(LocalReviewRunner.baseMarker)origin/develop\n", "")
        /// What the script that reads the worktree's state at the end answers.
        var status: Result = (0, readOK, "")
        var claude: Result = (0, "```json\n[]\n```", "")
        var junie: Result = (127, "", "junie is not installed on this Mac")
        var command: Result = (0, "ok", "")
    }

    private let worktree = URL(filePath: "/tmp/wt")
    private let major = "```json\n[{\"path\": \"a.swift\", \"line\": 3, \"severity\": \"major\", \"comment\": \"Off by one\"}]\n```"
    private let minor = "```json\n[{\"path\": \"a.swift\", \"line\": 3, \"severity\": \"minor\", \"comment\": \"Rename it\"}]\n```"

    /// A specialist whose own provider is Junie and model is opus.
    private func specialist() -> HarnessSpecialist? {
        HarnessSpecialist(document: HarnessDocument(path: "specialists/security-reviewer.md", sha: "abc", kind: .specialists, text: """
            ---
            type: specialist
            name: sec
            provider: junie
            model: opus
            focus: >
              Auth and secrets.
            ---

            # Security reviewer

            You know our auth middleware.
            """))
    }

    /// Every step in one stage, with no model from Settings. A specialist a
    /// step names that isn't found would keep a round from running its
    /// reviewers, so these take it as found.
    private func entries(_ steps: [AgentStep]) -> [LocalReviewRunner.Entry] {
        steps.map { step in
            var who = LocalReviewRunner.participant(for: step, specialists: [:], settingsModel: nil)
            who.missingSpecialist = nil
            return LocalReviewRunner.Entry(step: step, participant: who, stage: 0)
        }
    }

    private func fake(_ log: Scripts, _ answers: Answers = Answers()) -> LocalReviewRunner.Runner {
        { script in
            log.add(script)
            if script.contains("symbolic-ref") { return answers.base }
            if script.contains("status --porcelain") { return answers.status }
            if script.contains("command -v junie") { return answers.junie }
            if script.contains("--allowedTools") { return answers.claude }
            if script.contains("gannin-command.") { return answers.command }
            return (0, "", "")
        }
    }

    private func round(_ entries: [LocalReviewRunner.Entry], round: Int = 1, earlier: [LocalReview.Earlier] = [], _ log: Scripts, _ answers: Answers = Answers()) async -> LocalReview.Verdict {
        await LocalReviewRunner.round(worktree: worktree, sha: testSha, entries: entries, round: round, earlier: earlier, tagPrefix: "t1", run: fake(log, answers))
    }

    private func base64(_ text: String) -> String { Data(text.utf8).base64EncodedString() }

    // MARK: Who a step is

    @Test func aStepIsItsSpecialistsReviewerUnlessItSaysOtherwise() throws {
        let sec = try #require(specialist())
        let found = LocalReviewRunner.participant(for: AgentStep(id: "r", specialist: "SEC"), specialists: ["sec": sec], settingsModel: "sonnet")
        #expect(found.label == "Security reviewer")
        #expect(found.persona.contains("You are Security reviewer"))
        #expect(found.persona.contains("Your focus for this step: Auth and secrets."))
        #expect(found.persona.hasSuffix("\n\n"))
        #expect(found.provider == .junie)
        #expect(found.model == "opus")

        // The step's own provider and model win over the specialist's.
        let own = LocalReviewRunner.participant(for: AgentStep(id: "r", specialist: "sec", provider: "claude-code", model: "haiku"), specialists: ["sec": sec], settingsModel: "sonnet")
        #expect(own.provider == .claudeCode && own.model == "haiku")

        // An empty model is no model, so the specialist's applies.
        let empty = LocalReviewRunner.participant(for: AgentStep(id: "r", specialist: "sec", model: ""), specialists: ["sec": sec], settingsModel: "sonnet")
        #expect(empty.model == "opus")

        let focused = LocalReviewRunner.participant(for: AgentStep(id: "r", specialist: "sec", focus: "Only the API"), specialists: ["sec": sec], settingsModel: nil)
        #expect(focused.persona.contains("Your focus for this step: Only the API"))
    }

    @Test func aStepWithNoSpecialistIsNamedByWhatItSays() {
        let named = LocalReviewRunner.participant(for: AgentStep(id: "r", specialist: "docs", model: "haiku", focus: "Docs only"), specialists: [:], settingsModel: nil)
        #expect(named.label == "docs")
        #expect(named.persona == "Your focus: Docs only\n\n")
        #expect(named.model == "haiku")
        let junie = LocalReviewRunner.participant(for: AgentStep(id: "j", provider: "junie"), specialists: [:], settingsModel: nil)
        #expect(junie.provider == .junie && junie.label == "Junie")
        let plain = LocalReviewRunner.participant(for: AgentStep(id: "x"), specialists: [:], settingsModel: nil)
        #expect(plain.label == "Gannin's reviewer" && plain.persona.isEmpty && plain.provider == .claudeCode && plain.unknownProvider == nil)
    }

    @Test func aClaudeReviewerWithNoModelTakesTheOneInSettings() {
        #expect(LocalReviewRunner.participant(for: AgentStep(id: "r"), specialists: [:], settingsModel: "sonnet").model == "sonnet")
        #expect(LocalReviewRunner.participant(for: AgentStep(id: "r", model: "haiku"), specialists: [:], settingsModel: "sonnet").model == "haiku")
        // Junie picks its own.
        #expect(LocalReviewRunner.participant(for: AgentStep(id: "j", provider: "junie"), specialists: [:], settingsModel: "sonnet").model == nil)
    }

    @Test func entriesKeepTheStageTheirStepIsIn() {
        let stages = [AgentStage(when: "local", steps: [AgentStep(id: "a", command: "npm ci"), AgentStep(id: "b")]), AgentStage(when: "local", steps: [AgentStep(id: "c")])]
        let found = LocalReviewRunner.entries(stages: stages, specialists: [:], settingsModel: nil)
        #expect(found.map(\.step.id) == ["a", "b", "c"])
        #expect(found.map(\.stage) == [0, 0, 1])
    }

    // MARK: A round

    @Test func aRoundRunsEveryStepAndHoldsOnAMajor() async {
        let log = Scripts()
        var answers = Answers()
        answers.claude = (0, major, "")
        let verdict = await round(entries([AgentStep(id: "t", command: "npm test"), AgentStep(id: "r", specialist: "sec", rounds: 2)]), log, answers)
        #expect(!verdict.isClear)
        #expect(verdict.results.map(\.label) == ["npm test", "sec"])
        #expect(verdict.results[0].status == .done && verdict.results[0].summary.hasPrefix("Passed in"))
        #expect(verdict.results[1].status == .holding)
        #expect(verdict.results[1].provider == "Claude Code")
        #expect(verdict.results[1].findings.map(\.reviewer) == ["sec"])
        // The base branch, the command, the reviewer, the worktree's state and the round's clean-up.
        #expect(log.all.count == 5)
        #expect(log.all.contains { $0.contains("gannin-command.t1-0") && $0.contains(base64("npm test")) })
        let prompt = LocalReview.reviewPrompt(persona: "", base: "origin/develop", earlier: [])
        #expect(log.all.contains { $0.contains(base64(prompt)) && $0.contains("--disallowedTools") })
        #expect(log.all.last?.hasPrefix("rm -rf ") == true && log.all.last?.contains("gannin-local-review.t1") == true)
    }

    @Test func theBaseIsOriginMainWhenNoBranchIsFound() async {
        let log = Scripts()
        var answers = Answers()
        answers.base = (1, Answers.readOK, "")
        _ = await round(entries([AgentStep(id: "r", specialist: "sec")]), log, answers)
        let prompt = LocalReview.reviewPrompt(persona: "", base: "origin/main", earlier: [])
        #expect(log.all.contains { $0.contains(base64(prompt)) })
    }

    @Test func theBaseIsReadPastWhatTheLoginShellPrints() async {
        let log = Scripts()
        var answers = Answers()
        answers.base = (0, "Welcome back!\nNow using node v20\n" + Answers.readOK + "\n\(LocalReviewRunner.baseMarker)origin/develop\nlogout\n", "")
        _ = await round(entries([AgentStep(id: "r", specialist: "sec")]), log, answers)
        let prompt = LocalReview.reviewPrompt(persona: "", base: "origin/develop", earlier: [])
        #expect(log.all.contains { $0.contains(base64(prompt)) })
        #expect(LocalReviewRunner.base(in: "origin/develop\n") == "origin/main")
        #expect(LocalReviewRunner.base(in: "\(LocalReviewRunner.baseMarker)\n") == "origin/main")
    }

    @Test func earlierFindingsGoToTheNextRoundsReviewers() async {
        let log = Scripts()
        let earlier = [SessionTranscript.Finding(path: "a.swift", line: 3, comment: "Off by one", severity: "major", reviewer: "sec")]
        _ = await round(entries([AgentStep(id: "r", specialist: "sec", rounds: 2)]), round: 2, earlier: earlier.map { LocalReview.Earlier(stepID: "r", finding: $0) }, log)
        let prompt = LocalReview.reviewPrompt(persona: "", base: "origin/develop", earlier: earlier)
        #expect(log.all.contains { $0.contains(base64(prompt)) })
    }

    @Test func aReviewerOutOfRoundsIsNotRunAgain() async {
        let log = Scripts()
        let verdict = await round(entries([AgentStep(id: "r", specialist: "sec", rounds: 1)]), round: 2, log)
        #expect(verdict.results[0].summary == "Its 1 round is done.")
        #expect(!log.all.contains { $0.contains("--allowedTools") })
        #expect(verdict.isClear)
    }

    @Test func theModelGoesToTheReviewer() async {
        let log = Scripts()
        _ = await round(entries([AgentStep(id: "r", model: "haiku")]), log)
        #expect(log.all.contains { $0.contains("'--model' 'haiku'") })
    }

    @Test func aReviewerThatHoldsOnEveryFindingHoldsOnAMinor() async {
        let log = Scripts()
        var answers = Answers()
        answers.claude = (0, minor, "")
        let verdict = await round(entries([AgentStep(id: "r", rounds: 2, holds: "all")]), log, answers)
        #expect(verdict.results[0].holdsAll)
        #expect(verdict.results[0].status == .holding)
        #expect(!verdict.isClear)
    }

    @Test func aFailedCommandKeepsTheEndOfItsOutputAndHoldsTheGate() async {
        let log = Scripts()
        var answers = Answers()
        answers.command = (1, (1...30).map { "line \($0)" }.joined(separator: "\n"), "")
        let verdict = await round(entries([AgentStep(id: "t", command: "npm test")]), log, answers)
        #expect(!verdict.isClear)
        #expect(verdict.results[0].status == .failed)
        let lines = verdict.results[0].summary.split(separator: "\n")
        #expect(lines.count == 26)
        #expect(lines.first?.hasPrefix("Failed after") == true)
        #expect(lines[1] == "line 6" && lines.last == "line 30")
    }

    @Test func aCommandThatTimedOutSaysSo() async {
        let log = Scripts()
        var answers = Answers()
        answers.command = (ExtraReviewer.timedOut, "still going", "timed out")
        let verdict = await round(entries([AgentStep(id: "t", command: "npm test")]), log, answers)
        #expect(verdict.results[0].status == .failed)
        #expect(verdict.results[0].summary == "Timed out after 15 minutes:\nstill going")
        // A command's own exit 124, with no word from the script, is just a failure.
        answers.command = (ExtraReviewer.timedOut, "", "")
        #expect(await round(entries([AgentStep(id: "t", command: "npm test")]), log, answers).results[0].summary.hasPrefix("Failed after"))
    }

    @Test func aReplyWithNoListIsAFailureThatDoesntHold() async {
        let log = Scripts()
        var answers = Answers()
        answers.claude = (0, "All good.", "")
        let verdict = await round(entries([AgentStep(id: "r", specialist: "sec")]), log, answers)
        #expect(verdict.results[0].status == .failed)
        #expect(verdict.results[0].summary == "Gave no list of findings.")
        #expect(verdict.isClear)
    }

    @Test(arguments: [
        (Int32(127), "", "Claude Code isn't installed on this Mac."),
        (Int32(127), "claude: bad CPU type", "claude: bad CPU type"),
        (Int32(124), "", "Took too long, so it was stopped."),
        (Int32(130), "", "Stopped."),
        (Int32(2), "claude said no", "claude said no"),
        (Int32(2), "", "Claude failed (exit 2)."),
    ])
    func aReviewerThatDidntAnswerSaysWhy(status: Int32, error: String, expected: String) async {
        let log = Scripts()
        var answers = Answers()
        answers.claude = (status, "", error)
        let verdict = await round(entries([AgentStep(id: "r", specialist: "sec")]), log, answers)
        #expect(verdict.results[0].status == .failed)
        #expect(verdict.results[0].summary == expected)
    }

    @Test func aJunieStepRunsThroughTheExtraReviewer() async {
        let log = Scripts()
        let verdict = await round(entries([AgentStep(id: "j", provider: "junie")]), log)
        #expect(verdict.results[0].provider == "Junie")
        #expect(verdict.results[0].status == .failed)
        #expect(verdict.results[0].summary.contains("junie is not installed"))
        // Checked for the round's stop before Junie's own script.
        #expect(log.all.contains { $0.hasPrefix("[ -e \(LocalReviewRunner.stopFile(tagPrefix: "t1")) ]") && $0.contains("command -v junie") })
        #expect(!log.all.contains { $0.contains("--allowedTools") })
    }

    @Test func junieFindingsAreCreditedToItsStep() async throws {
        let log = Scripts()
        var answers = Answers()
        answers.junie = (0, try #require(String(data: JSONEncoder().encode(["result": major]), encoding: .utf8)), "")
        let sec = try #require(specialist())
        let step = AgentStep(id: "j", specialist: "sec", rounds: 2)
        let entry = LocalReviewRunner.Entry(step: step, participant: LocalReviewRunner.participant(for: step, specialists: ["sec": sec], settingsModel: nil), stage: 0)
        let verdict = await round([entry], log, answers)
        #expect(verdict.results[0].provider == "Junie")
        #expect(verdict.results[0].findings.map(\.reviewer) == ["Security reviewer"])
        #expect(verdict.results[0].status == .holding)
    }

    @Test func aProviderThisBuildDoesntKnowIsntRun() async {
        let log = Scripts()
        let steps = entries([AgentStep(id: "x", provider: "codex", model: "gpt-x")])
        #expect(steps[0].participant.unknownProvider == "codex")
        #expect(steps[0].participant.label == "codex")
        let verdict = await round(steps, log)
        #expect(verdict.results[0].status == .failed)
        #expect(verdict.results[0].provider == "codex")
        #expect(verdict.results[0].summary == "codex isn't a provider this Gannin knows, so it didn't run.")
        #expect(!log.all.contains { $0.contains("--allowedTools") || $0.contains("junie") })
        #expect(LocalReviewRunner.cancelScripts(entries: steps, tagPrefix: "t1").isEmpty)
    }

    @Test func stagesRunInOrderAndAStagesStepsTogether() async {
        let log = Scripts()
        let names = ["first", "second", "third"]
        let runner: LocalReviewRunner.Runner = { script in
            log.add(script)
            guard let name = names.first(where: { script.contains(Data($0.utf8).base64EncodedString()) }) else {
                return script.contains("symbolic-ref") ? Answers().base : script.contains("status --porcelain") ? Answers().status : (0, "", "")
            }
            log.note("start \(name)")
            try? await Task.sleep(for: .milliseconds(300))
            log.note("end \(name)")
            return (0, "ok", "")
        }
        let steps = [
            LocalReviewRunner.Entry(step: AgentStep(id: "1", command: "first"), participant: LocalReviewRunner.participant(for: AgentStep(id: "1"), specialists: [:], settingsModel: nil), stage: 0),
            LocalReviewRunner.Entry(step: AgentStep(id: "2", command: "second"), participant: LocalReviewRunner.participant(for: AgentStep(id: "2"), specialists: [:], settingsModel: nil), stage: 1),
            LocalReviewRunner.Entry(step: AgentStep(id: "3", command: "third"), participant: LocalReviewRunner.participant(for: AgentStep(id: "3"), specialists: [:], settingsModel: nil), stage: 1),
        ]
        let verdict = await LocalReviewRunner.round(worktree: worktree, sha: testSha, entries: steps, round: 1, earlier: [], tagPrefix: "t1", run: runner)
        #expect(verdict.results.map(\.label) == ["first", "second", "third"])
        let events = log.events
        func at(_ event: String) -> Int { events.firstIndex(of: event) ?? -1 }
        #expect(at("end first") >= 0 && at("end first") < at("start second") && at("end first") < at("start third"))
        // The second stage's two steps ran side by side.
        #expect(at("start second") < at("end third") && at("start third") < at("end second"))
    }

    @Test func aRoundStoppedBeforeItsStepsStartRunsNone() async {
        let log = Scripts()
        let runner: LocalReviewRunner.Runner = { script in
            log.add(script)
            // Stopped while the base branch is read.
            if script.contains("symbolic-ref") { try? await Task.sleep(for: .seconds(5)) }
            return (0, "", "")
        }
        let steps = entries([AgentStep(id: "t", command: "npm test"), AgentStep(id: "r"), AgentStep(id: "j", provider: "junie")])
        let task = Task { await LocalReviewRunner.round(worktree: worktree, sha: testSha, entries: steps, round: 1, earlier: [], tagPrefix: "t1", run: runner) }
        task.cancel()
        let verdict = await task.value
        #expect(verdict.results.map(\.summary) == ["Stopped.", "Stopped.", "Stopped."])
        #expect(!log.all.contains { $0.contains("gannin-command.") || $0.contains("--allowedTools") || $0.contains("junie") })
        // The round's folder is still cleaned up.
        #expect(log.all.last?.hasPrefix("rm -rf ") == true)
    }

    @Test func aStopReachesEveryStepThatRunsAndMarksTheRound() {
        let steps = entries([AgentStep(id: "t", command: "npm test"), AgentStep(id: "r", specialist: "sec"), AgentStep(id: "j", provider: "junie")])
        let scripts = LocalReviewRunner.cancelScripts(entries: steps, tagPrefix: "t")
        #expect(scripts.count == 3)
        #expect(scripts[0].contains("gannin-command.t-0"))
        #expect(scripts[1].contains("gannin-claude-review.t-1"))
        #expect(scripts[2].contains("gannin-junie.t-2"))
        #expect(scripts.allSatisfy { $0.contains("touch \(LocalReviewRunner.stopFile(tagPrefix: "t"))") })
    }

    @Test func differentTagsNeverShareAFolder() {
        #expect(WorktreeCopy.safeName("a/b") != WorktreeCopy.safeName("ab"))
        #expect(WorktreeCopy.safeName("a/b") != WorktreeCopy.safeName("a_2fb"))
        #expect(WorktreeCopy.safeName("$(rm)") == "_24_28rm_29")
        let uuid = UUID().uuidString
        #expect(WorktreeCopy.safeName(uuid) == uuid)
    }

    @Test func durationsAreInMinutesOrSeconds() {
        #expect(LocalReviewRunner.duration(900) == "15 minutes")
        #expect(LocalReviewRunner.duration(60) == "1 minute")
        #expect(LocalReviewRunner.duration(1) == "1 second")
        #expect(LocalReviewRunner.duration(90) == "90 seconds")
    }

    // MARK: Scripts run for real

    /// Runs `script` with bash on standard input and waits for it, off the
    /// main actor's thread.
    private nonisolated static func bashNow(_ script: String, environment: [String: String]) -> Result {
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

    private func realRunner(_ environment: [String: String]) -> LocalReviewRunner.Runner {
        { script in await Task.detached { Self.bashNow(script, environment: environment) }.value }
    }

    /// The script's result, failing the test rather than hanging if it
    /// hasn't finished in `deadline` seconds.
    private func bash(_ script: String, environment: [String: String], deadline: TimeInterval = 30) async throws -> Result {
        let result = await ExtraReviewer.run(script, limit: deadline, with: realRunner(environment))
        return try #require(result, "The script didn't finish in \(Int(deadline)) seconds")
    }

    /// Runs `args` and returns its status and standard output.
    @discardableResult
    private nonisolated static func run(_ args: [String], in folder: URL, environment: [String: String]) -> (status: Int32, output: String) {
        let process = Process()
        process.executableURL = URL(filePath: args[0])
        process.arguments = Array(args.dropFirst())
        process.currentDirectoryURL = folder
        process.environment = environment
        let output = Pipe()
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        process.standardInput = FileHandle.nullDevice
        guard (try? process.run()) != nil else { return (-1, "") }
        let data = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return (process.terminationStatus, String(decoding: data, as: UTF8.self))
    }

    private struct Box {
        let root: URL, worktree: URL, tmp: URL, probe: URL
        let environment: [String: String]
        func file(_ name: String) -> URL { probe.appending(path: name) }
    }

    /// A folder with a worktree, a `bin` holding a fake `claude` running
    /// `body`, a temporary folder for the scripts' own files and a probe
    /// folder for the fake to write to.
    private func box(claude body: String = "exit 0") throws -> Box {
        let root = FileManager.default.temporaryDirectory.appending(path: "LocalReviewRunnerTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        let worktree = root.appending(path: "worktree"), bin = root.appending(path: "bin"), tmp = root.appending(path: "tmp"), probe = root.appending(path: "probe")
        for folder in [worktree, bin, tmp, probe] { try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true) }
        let claude = bin.appending(path: "claude")
        try "#!/bin/bash\n\(body)\n".write(to: claude, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: claude.path)
        let environment = [
            "PATH": "\(bin.path):/usr/bin:/bin", "TMPDIR": tmp.path, "HOME": root.path, "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_SYSTEM": "/dev/null",
            "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@example.com", "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@example.com",
        ]
        return Box(root: root, worktree: worktree, tmp: tmp, probe: probe, environment: environment)
    }

    private func waitFor(_ url: URL) async -> Bool {
        for _ in 0..<100 where !FileManager.default.fileExists(atPath: url.path) { try? await Task.sleep(for: .milliseconds(100)) }
        return FileManager.default.fileExists(atPath: url.path)
    }

    private func pid(in url: URL) throws -> Int32 {
        try #require(Int32(String(contentsOf: url, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)))
    }

    /// Gone, or on its way out as signals are delivered.
    private func isGone(_ pid: Int32) async -> Bool {
        for _ in 0..<50 where kill(pid, 0) == 0 { try? await Task.sleep(for: .milliseconds(100)) }
        return kill(pid, 0) != 0
    }

    private func tmpIsEmpty(_ box: Box) -> Bool {
        ((try? FileManager.default.contentsOfDirectory(atPath: box.tmp.path)) ?? ["?"]).isEmpty
    }

    /// The commit `box.worktree`'s HEAD is at.
    private func head(_ box: Box) -> String {
        Self.run(["/usr/bin/git", "rev-parse", "HEAD"], in: box.worktree, environment: box.environment).output.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// A clone at `main` with a commit of `a.txt`, and `box.worktree` as a
    /// linked worktree of it on `feature`.
    private func makeRepo(_ box: Box) {
        let git = "/usr/bin/git", main = box.root.appending(path: "main")
        try? FileManager.default.createDirectory(at: main, withIntermediateDirectories: true)
        try? FileManager.default.removeItem(at: box.worktree)
        Self.run([git, "init", "-q", "-b", "main"], in: main, environment: box.environment)
        try? "original\n".write(to: main.appending(path: "a.txt"), atomically: true, encoding: .utf8)
        Self.run([git, "add", "-A"], in: main, environment: box.environment)
        Self.run([git, "commit", "-q", "-m", "first"], in: main, environment: box.environment)
        Self.run([git, "worktree", "add", "-q", box.worktree.path, "-b", "feature"], in: main, environment: box.environment)
    }

    @Test func theReviewerRunsInACopyThatCantChangeTheWorktree() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        makeRepo(box)
        try "work in progress\n".write(to: box.worktree.appending(path: "a.txt"), atomically: true, encoding: .utf8)
        try """
            #!/bin/bash
            printf '%s\\n' "$@" > '\(box.file("args").path)'
            pwd > '\(box.file("pwd").path)'
            cat > '\(box.file("prompt").path)'
            git diff --output=a.txt HEAD
            git checkout -q -- a.txt
            git checkout -q -b other
            echo new > b.txt
            git add -A
            git commit -q -m sneaky
            printf '```json\\n[]\\n```\\n'
            """.write(to: box.root.appending(path: "bin/claude"), atomically: true, encoding: .utf8)

        let run = try await bash(ClaudeCodeProvider.reviewScript(folder: box.worktree, prompt: "Review it", model: "opus", tag: "abc", timeout: 5), environment: box.environment)

        #expect(run.status == 0)
        #expect(run.output.contains("```json"))
        // The worktree, its work in progress and its git are as they were.
        let main = box.root.appending(path: "main")
        #expect(try String(contentsOf: box.worktree.appending(path: "a.txt"), encoding: .utf8) == "work in progress\n")
        #expect(!FileManager.default.fileExists(atPath: box.worktree.appending(path: "b.txt").path))
        #expect(Self.run(["/usr/bin/git", "rev-parse", "--abbrev-ref", "HEAD"], in: box.worktree, environment: box.environment).output == "feature\n")
        #expect(Self.run(["/usr/bin/git", "status", "--porcelain"], in: box.worktree, environment: box.environment).output == " M a.txt\n")
        #expect(Self.run(["/usr/bin/git", "branch", "--list", "other"], in: main, environment: box.environment).output == "")
        #expect(Self.run(["/usr/bin/git", "rev-list", "--count", "feature"], in: main, environment: box.environment).output == "1\n")
        // It ran in the copy, with the flags that keep settings, MCP and prompts out.
        let ranIn = try String(contentsOf: box.file("pwd"), encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)
        #expect(ranIn != box.worktree.path && ranIn.hasSuffix("/project"))
        let args = try String(contentsOf: box.file("args"), encoding: .utf8).split(separator: "\n").map(String.init)
        for flag in ClaudeCodeProvider.reviewIsolation { #expect(args.contains(flag), "\(flag)") }
        #expect(args.contains(ClaudeCodeProvider.reviewTools) && args.contains(ClaudeCodeProvider.reviewDisallowedTools))
        #expect(args.firstIndex(of: "--permission-mode").map { args[$0 + 1] } == "dontAsk")
        #expect(args.last == "opus" && args.contains("--model"))
        #expect(try String(contentsOf: box.file("prompt"), encoding: .utf8) == "Review it")
        #expect(tmpIsEmpty(box))
    }

    @Test func aReviewerThatRunsTooLongIsStopped() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        try "#!/bin/bash\necho $$ > '\(box.file("pid").path)'\nexec sleep 30\n".write(to: box.root.appending(path: "bin/claude"), atomically: true, encoding: .utf8)
        let started = Date.now
        let run = try await bash(ClaudeCodeProvider.reviewScript(folder: box.worktree, prompt: "Review it", model: nil, tag: "abc", timeout: 1), environment: box.environment)
        #expect(run.status == ExtraReviewer.timedOut)
        #expect(Date.now.timeIntervalSince(started) < 15)
        let claude = try pid(in: box.file("pid"))
        #expect(await isGone(claude))
        #expect(tmpIsEmpty(box))
    }

    @Test func aReviewerThatIgnoresBeingAskedToStopIsKilled() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        try "#!/bin/bash\ntrap '' TERM\necho $$ > '\(box.file("pid").path)'\nwhile :; do sleep 1; done\n".write(to: box.root.appending(path: "bin/claude"), atomically: true, encoding: .utf8)
        let started = Date.now
        let run = try await bash(ClaudeCodeProvider.reviewScript(folder: box.worktree, prompt: "Review it", model: nil, tag: "abc", timeout: 1), environment: box.environment)
        #expect(run.status == ExtraReviewer.timedOut)
        #expect(Date.now.timeIntervalSince(started) < 1 + Double(GroupedRun.killGrace) + 10)
        let claude = try pid(in: box.file("pid"))
        #expect(await isGone(claude))
    }

    @Test func aMissingClaudeIsSaidSo() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        try FileManager.default.removeItem(at: box.root.appending(path: "bin/claude"))
        let run = try await bash(ClaudeCodeProvider.reviewScript(folder: box.worktree, prompt: "Review it", model: nil, tag: "abc"), environment: box.environment)
        #expect(run.status == 127)
        #expect(run.error.contains("Claude Code is not installed"))
        #expect(tmpIsEmpty(box))
    }

    @Test func aFailedReviewersReasonIsWhatItPrintedWhenItWroteNoError() async throws {
        let box = try box(claude: "cat > /dev/null\necho 'Invalid API key'\nexit 1")
        defer { try? FileManager.default.removeItem(at: box.root) }
        let run = try await bash(ClaudeCodeProvider.reviewScript(folder: box.worktree, prompt: "Review it", model: nil, tag: "abc", timeout: 5), environment: box.environment)
        #expect(run.status == 1)
        #expect(run.error.contains("Invalid API key"))
    }

    @Test func cancellingAReviewerStopsIt() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        try "#!/bin/bash\necho $$ > '\(box.file("pid").path)'\nexec sleep 30\n".write(to: box.root.appending(path: "bin/claude"), atomically: true, encoding: .utf8)
        let started = Date.now
        let script = ClaudeCodeProvider.reviewScript(folder: box.worktree, prompt: "Review it", model: nil, tag: "cancel-me")
        let environment = box.environment
        let running = Task { try await bash(script, environment: environment) }

        #expect(await waitFor(box.file("pid")))
        let claude = try pid(in: box.file("pid"))
        _ = try await bash(ClaudeCodeProvider.reviewCancelScript(tag: "cancel-me"), environment: box.environment)
        let run = try await running.value

        #expect(run.status == ClaudeCodeProvider.reviewStopped)
        #expect(Date.now.timeIntervalSince(started) < 15)
        #expect(await isGone(claude))
        #expect(tmpIsEmpty(box))
        // A cancel once the run has ended leaves nothing behind.
        _ = try await bash(ClaudeCodeProvider.reviewCancelScript(tag: "cancel-me"), environment: box.environment)
        #expect(tmpIsEmpty(box))
    }

    @Test func aStopMarkedBeforeAStepStartsKeepsItFromStarting() async throws {
        let box = try box(claude: #"touch "$HOME/claude-ran""#)
        defer { try? FileManager.default.removeItem(at: box.root) }
        let stop = LocalReviewRunner.stopFile(tagPrefix: "round1")
        // Before the round has its folder, a stop leaves nothing behind.
        let steps = entries([AgentStep(id: "t", command: "true"), AgentStep(id: "r")])
        for script in LocalReviewRunner.cancelScripts(entries: steps, tagPrefix: "round1") { _ = try await bash(script, environment: box.environment) }
        #expect(tmpIsEmpty(box))
        // Once it has, the stop is marked, and neither the command nor claude starts.
        _ = try await bash(LocalReviewRunner.prepareScript(worktree: box.worktree, tagPrefix: "round1"), environment: box.environment)
        for script in LocalReviewRunner.cancelScripts(entries: steps, tagPrefix: "round1") { _ = try await bash(script, environment: box.environment) }
        #expect(FileManager.default.fileExists(atPath: box.tmp.appending(path: "gannin-local-review.round1/stop").path))
        let command = try await bash(LocalReviewRunner.commandScript("touch '\(box.file("ran").path)'", in: box.worktree, tag: "c", stopFile: stop), environment: box.environment)
        #expect(command.status == GroupedRun.stoppedStatus)
        #expect(!FileManager.default.fileExists(atPath: box.file("ran").path))
        let review = try await bash(ClaudeCodeProvider.reviewScript(folder: box.worktree, prompt: "x", model: nil, tag: "r", stopFile: stop), environment: box.environment)
        #expect(review.status == ClaudeCodeProvider.reviewStopped)
        #expect(!FileManager.default.fileExists(atPath: box.root.appending(path: "claude-ran").path))
        #expect((try? FileManager.default.contentsOfDirectory(atPath: box.tmp.path)) == ["gannin-local-review.round1"])
    }

    @Test func aStaleRunFolderDoesntStopTheNextRun() async throws {
        let box = try box(claude: "cat > /dev/null\nprintf '```json\\n[]\\n```\\n'")
        defer { try? FileManager.default.removeItem(at: box.root) }
        try FileManager.default.createDirectory(at: box.tmp.appending(path: "gannin-claude-review.abc"), withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: box.tmp.appending(path: "gannin-command.abc"), withIntermediateDirectories: true)
        #expect(try await bash(ClaudeCodeProvider.reviewScript(folder: box.worktree, prompt: "x", model: nil, tag: "abc", timeout: 5), environment: box.environment).status == 0)
        #expect(try await bash(LocalReviewRunner.commandScript("true", in: box.worktree, tag: "abc", timeout: 5), environment: box.environment).status == 0)
        #expect(tmpIsEmpty(box))
    }

    // MARK: Commands, run for real

    private func commandEntry(_ command: String) -> [LocalReviewRunner.Entry] { entries([AgentStep(id: "t", command: command)]) }

    @Test func aCommandThatHangsIsStoppedAtItsLimit() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let started = Date.now
        let verdict = await LocalReviewRunner.round(
            worktree: box.worktree, sha: testSha, entries: commandEntry("echo $$ > '\(box.file("pid").path)'; echo working; exec sleep 300"), round: 1, earlier: [], tagPrefix: "t1",
            limits: LocalReviewRunner.Limits(command: 1, reviewer: 1, grace: 20), run: realRunner(box.environment)
        )
        #expect(verdict.results[0].status == .failed)
        #expect(verdict.results[0].summary == "Timed out after 1 second:\nworking")
        #expect(Date.now.timeIntervalSince(started) < 15)
        let command = try pid(in: box.file("pid"))
        #expect(await isGone(command))
        #expect(tmpIsEmpty(box))
    }

    @Test func aCommandIsStoppedWithTheRound() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let steps = commandEntry("echo $$ > '\(box.file("pid").path)'; exec sleep 300")
        let runner = realRunner(box.environment), worktree = box.worktree
        let started = Date.now
        let task = Task { await LocalReviewRunner.round(worktree: worktree, sha: testSha, entries: steps, round: 1, earlier: [], tagPrefix: "stop-me", run: runner) }
        #expect(await waitFor(box.file("pid")))
        let command = try pid(in: box.file("pid"))
        task.cancel()
        for script in LocalReviewRunner.cancelScripts(entries: steps, tagPrefix: "stop-me") { _ = try await bash(script, environment: box.environment) }
        let verdict = await task.value

        #expect(verdict.results[0].summary == "Stopped.")
        #expect(Date.now.timeIntervalSince(started) < 15)
        #expect(await isGone(command))
        #expect(tmpIsEmpty(box))
    }

    @Test func cancellingTheTaskAloneStopsTheCommandAndTheRoundReturnsPromptly() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let steps = commandEntry("echo $$ > '\(box.file("pid").path)'; exec sleep 300")
        let runner = realRunner(box.environment), worktree = box.worktree
        let task = Task { await LocalReviewRunner.round(worktree: worktree, sha: testSha, entries: steps, round: 1, earlier: [], tagPrefix: "cancel-alone", run: runner) }
        #expect(await waitFor(box.file("pid")))
        let command = try pid(in: box.file("pid"))

        // No cancel script is run by the test: the round stops what it started itself.
        let cancelled = Date.now
        task.cancel()
        let verdict = await task.value

        #expect(verdict.results[0].summary == "Stopped.")
        #expect(Date.now.timeIntervalSince(cancelled) < 5)
        #expect(await isGone(command))
        #expect(tmpIsEmpty(box))
    }

    // MARK: A round whose scripts outlived the app

    /// Starts `command` as a round's command step would run it, then kills the
    /// script that runs it, as a crash of the app does, leaving the command.
    private func orphan(_ command: String, tagPrefix: String, _ box: Box) async throws -> Int32 {
        let script = LocalReviewRunner.commandScript(command, in: box.worktree, tag: "\(tagPrefix)-0", timeout: 300)
        let process = Process()
        process.executableURL = URL(filePath: "/bin/bash")
        process.arguments = ["-s"]
        process.environment = box.environment
        let input = Pipe()
        process.standardInput = input
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        input.fileHandleForWriting.write(Data(script.utf8))
        try input.fileHandleForWriting.close()
        #expect(await waitFor(box.file("pid")))
        #expect(await waitFor(box.tmp.appending(path: "gannin-command.\(tagPrefix)-0/started")))
        let command = try pid(in: box.file("pid"))
        kill(process.processIdentifier, SIGKILL)
        process.waitUntilExit()
        return command
    }

    @Test func aCommandLeftRunningByADeadAppIsStoppedByRecovery() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let command = try await orphan("echo $$ > '\(box.file("pid").path)'; exec sleep 300", tagPrefix: "dead-app", box)
        defer { kill(command, SIGKILL) }
        // The script that ran it is gone, and nothing else stops it.
        #expect(kill(command, 0) == 0)

        let run = try await bash(LocalReviewRunner.recoveryScript(tagPrefix: "dead-app"), environment: box.environment)

        #expect(run.status == 0)
        #expect(await isGone(command))
        // Its folder, which nothing else would remove, goes too.
        #expect(tmpIsEmpty(box))
    }

    @Test func aJunieReviewerLeftByADeadAppIsStoppedByRecoveryWhateverTheTimeZone() async throws {
        var box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        makeRepo(box)
        // A `junie` that records its pid and runs on, in a zone that isn't UTC on both sides.
        let junie = box.root.appending(path: "bin/junie")
        try "#!/bin/bash\necho $$ > '\(box.file("pid").path)'\nexec sleep 300\n".write(to: junie, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: junie.path)
        var environment = box.environment
        environment["TZ"] = "America/New_York"
        box = Box(root: box.root, worktree: box.worktree, tmp: box.tmp, probe: box.probe, environment: environment)

        let script = ExtraReviewer.junie.script(folder: box.worktree, prompt: "review it", tag: "junie-dead-0", timeout: 300)
        let process = Process()
        process.executableURL = URL(filePath: "/bin/bash")
        process.arguments = ["-s"]
        process.environment = environment
        let input = Pipe()
        process.standardInput = input
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        input.fileHandleForWriting.write(Data(script.utf8))
        try input.fileHandleForWriting.close()
        #expect(await waitFor(box.file("pid")))
        #expect(await waitFor(box.tmp.appending(path: "gannin-junie.junie-dead-0/started")))
        let reviewer = try pid(in: box.file("pid"))
        defer { kill(reviewer, SIGKILL) }
        // The start time is written as recovery reads it, so the two compare equal in any zone.
        let written = try String(contentsOf: box.tmp.appending(path: "gannin-junie.junie-dead-0/started"), encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)
        let read = try await bash("LC_ALL=C TZ=UTC0 ps -o lstart= -p \(reviewer)\n", environment: environment).output.trimmingCharacters(in: .whitespacesAndNewlines)
        #expect(!written.isEmpty && written == read)
        // The app dies with its script; what the script started goes on.
        kill(process.processIdentifier, SIGKILL)
        process.waitUntilExit()
        #expect(kill(reviewer, 0) == 0)

        let run = try await bash(LocalReviewRunner.recoveryScript(tagPrefix: "junie-dead"), environment: environment)
        #expect(run.status == 0)
        #expect(await isGone(reviewer))
        // Its folder and copy go once its group is gone.
        #expect(tmpIsEmpty(box))
    }

    @Test func recoveryLeavesAProcessThatIsNotTheOneTheRunStarted() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let command = try await orphan("echo $$ > '\(box.file("pid").path)'; exec sleep 300", tagPrefix: "reused", box)
        defer { kill(command, SIGKILL) }
        // The pid now belongs to something that started at another time.
        try "Mon Jan  1 00:00:00 2001\n".write(to: box.tmp.appending(path: "gannin-command.reused-0/started"), atomically: true, encoding: .utf8)

        _ = try await bash(LocalReviewRunner.recoveryScript(tagPrefix: "reused"), environment: box.environment)

        #expect(kill(command, 0) == 0)
        #expect(tmpIsEmpty(box))
    }

    @Test func recoveryOnlyStopsTheRoundItWasAskedAbout() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let command = try await orphan("echo $$ > '\(box.file("pid").path)'; exec sleep 300", tagPrefix: "other-round", box)
        defer { kill(command, SIGKILL) }

        _ = try await bash(LocalReviewRunner.recoveryScript(tagPrefix: "another-round"), environment: box.environment)

        #expect(kill(command, 0) == 0)
        #expect(FileManager.default.fileExists(atPath: box.tmp.appending(path: "gannin-command.other-round-0").path))
    }

    // MARK: Changes that aren't committed

    @Test func changesNotCommittedAreReadFromARealWorktree() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        makeRepo(box)
        let prepare = LocalReviewRunner.prepareScript(worktree: box.worktree, tagPrefix: "d")
        var run = try await bash(prepare, environment: box.environment)
        #expect(LocalReviewRunner.changed(in: run.output).isEmpty)
        // A clean worktree says so, and names the commit HEAD is at.
        #expect(LocalReviewRunner.problem(in: run) == nil)
        #expect(LocalReviewRunner.head(in: run.output) == head(box))

        try "work in progress\n".write(to: box.worktree.appending(path: "a.txt"), atomically: true, encoding: .utf8)
        try "new\n".write(to: box.worktree.appending(path: "new.txt"), atomically: true, encoding: .utf8)
        run = try await bash(LocalReviewRunner.statusScript(worktree: box.worktree), environment: box.environment)
        #expect(Set(LocalReviewRunner.changed(in: run.output)) == ["M a.txt", "?? new.txt"])
        // The base is still read from the same output.
        run = try await bash(prepare, environment: box.environment)
        #expect(Set(LocalReviewRunner.changed(in: run.output)) == ["M a.txt", "?? new.txt"])
        #expect(LocalReviewRunner.base(in: run.output) == "origin/main")
        // A folder that isn't a repository, or isn't there, can't be checked: it must not read as clean.
        run = try await bash(LocalReviewRunner.statusScript(worktree: box.root.appending(path: "bin")), environment: box.environment)
        #expect(LocalReviewRunner.changed(in: run.output).isEmpty)
        #expect(LocalReviewRunner.unchecked(in: run.output) != nil)
        #expect(LocalReviewRunner.problem(in: run) != nil)
        run = try await bash(LocalReviewRunner.statusScript(worktree: box.root.appending(path: "gone")), environment: box.environment)
        #expect(LocalReviewRunner.unchecked(in: run.output) == "the worktree isn't there")
        run = try await bash(LocalReviewRunner.prepareScript(worktree: box.root.appending(path: "gone"), tagPrefix: "gone"), environment: box.environment)
        #expect(LocalReviewRunner.unchecked(in: run.output) == "the worktree isn't there")
    }

    @Test func aRoundOnAWorktreeThatCantBeCheckedDoesntClearOrRunItsReviewers() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let log = Scripts()
        // `git status` failing, as a corrupt index or a lock would make it.
        let runner: LocalReviewRunner.Runner = { script in
            log.add(script)
            if script.contains("symbolic-ref") { return (0, "\n\(LocalReviewRunner.uncheckedMarker)git status failed\n", "") }
            if script.contains("--allowedTools") { return (0, "```json\n[]\n```", "") }
            return (0, "ok", "")
        }
        let verdict = await LocalReviewRunner.round(worktree: box.worktree, sha: testSha, entries: entries([AgentStep(id: "t", command: "true"), AgentStep(id: "r", specialist: "sec")]), round: 1, earlier: [], tagPrefix: "u", run: runner)
        #expect(!verdict.isClear)
        #expect(verdict.unchecked == "git status failed")
        #expect(verdict.reviewersSkipped)
        #expect(!log.all.contains { $0.contains("--allowedTools") })
        #expect(verdict.charged["r"] == 0)
    }

    @Test func aStepWhoseSpecialistWasntFoundFailsAndIsCountedSoItsRoundsRunOut() async {
        let log = Scripts()
        let missing = LocalReviewRunner.Entry(step: AgentStep(id: "r", specialist: "Security"), participant: LocalReviewRunner.participant(for: AgentStep(id: "r", specialist: "Security"), specialists: [:], settingsModel: nil), stage: 0)
        #expect(missing.participant.missingSpecialist == "Security")
        let verdict = await LocalReviewRunner.round(worktree: worktree, sha: testSha, entries: [missing], round: 1, done: ["r": 0], earlier: [], tagPrefix: "m", reviewedBefore: false, run: fake(log))
        // No reviewer ran, and nothing else did: the round holds as one nothing reviewed.
        #expect(!verdict.isClear && verdict.unreviewed)
        #expect(!log.all.contains { $0.contains("--allowedTools") })
        // It was counted a round, as any reviewer that failed is, so its rounds run out.
        #expect(verdict.charged["r"] == 1)
        #expect(verdict.results[0].status == .failed)
        #expect(verdict.results[0].summary.contains("No specialist named Security was found"))
        #expect(!verdict.results[0].summary.contains("may not be loaded yet"))
        // With a command that passed, it no longer holds once its rounds are used up.
        let withCommand = [LocalReviewRunner.Entry(step: AgentStep(id: "c", command: "true"), participant: missing.participant, stage: 0), missing]
        let later = await LocalReviewRunner.round(worktree: worktree, sha: testSha, entries: withCommand, round: 3, done: ["r": 2], earlier: [], tagPrefix: "m", run: fake(Scripts()))
        #expect(later.isClear)
        // Resolved once, it is kept: the same step with who it was resolved as is not missing.
        var found = missing.participant
        found.missingSpecialist = nil
        let kept = LocalReviewRunner.entries(stages: [AgentStage(when: "local", steps: [missing.step])], specialists: [:], known: ["r": found], settingsModel: nil)
        #expect(kept[0].participant == found)
    }

    @Test func aPersonalSpecialistThatCantBeFoundIsNamedReviewerInTheMessage() {
        let name = HarnessSpecialist.personalPrefix + "my-secret-specialist"
        let step = AgentStep(id: "r", specialist: name)
        #expect(step.namesPersonalSpecialist)
        let who = LocalReviewRunner.participant(for: step, specialists: [:], settingsModel: nil)
        #expect(who.missingSpecialist == name && who.label == "Reviewer")
    }

    @Test func filesTheToolsWriteAreNotCountedAsChanges() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        makeRepo(box)
        try "x".write(to: box.worktree.appending(path: ".DS_Store"), atomically: true, encoding: .utf8)
        let sub = box.worktree.appending(path: "docs")
        try FileManager.default.createDirectory(at: sub, withIntermediateDirectories: true)
        try "x".write(to: sub.appending(path: ".DS_Store"), atomically: true, encoding: .utf8)
        let claude = box.worktree.appending(path: ".claude")
        try FileManager.default.createDirectory(at: claude, withIntermediateDirectories: true)
        try "{}".write(to: claude.appending(path: "settings.local.json"), atomically: true, encoding: .utf8)
        // The script's own `gannin-changed:` lines, read without `changed(in:)`, which drops the tool files a second time.
        func printed(_ output: String) -> [String] {
            output.split(whereSeparator: \.isNewline).filter { $0.hasPrefix(LocalReviewRunner.changedMarker) }
                .map { $0.dropFirst(LocalReviewRunner.changedMarker.count).trimmingCharacters(in: .whitespaces) }
        }
        var run = try await bash(LocalReviewRunner.statusScript(worktree: box.worktree), environment: box.environment)
        #expect(printed(run.output).isEmpty, "\(run.output)")
        #expect(LocalReviewRunner.problem(in: run) == nil)
        #expect(LocalReviewRunner.changed(in: run.output).isEmpty)
        // Anything else beside them still counts, including another file in .claude.
        try "{}".write(to: claude.appending(path: "settings.json"), atomically: true, encoding: .utf8)
        run = try await bash(LocalReviewRunner.statusScript(worktree: box.worktree), environment: box.environment)
        #expect(printed(run.output) == ["?? .claude/settings.json"], "\(run.output)")
        #expect(LocalReviewRunner.changed(in: run.output) == ["?? .claude/settings.json"])
        // A tracked file of that name that changed is a change like any other.
        Self.run(["/usr/bin/git", "add", ".DS_Store"], in: box.worktree, environment: box.environment)
        Self.run(["/usr/bin/git", "commit", "-q", "-m", "tracked"], in: box.worktree, environment: box.environment)
        try "y".write(to: box.worktree.appending(path: ".DS_Store"), atomically: true, encoding: .utf8)
        run = try await bash(LocalReviewRunner.statusScript(worktree: box.worktree), environment: box.environment)
        #expect(printed(run.output).contains("M .DS_Store"), "\(run.output)")
        #expect(LocalReviewRunner.changed(in: run.output).contains("M .DS_Store"))
    }

    @Test func aSubmodulesOwnUncommittedContentIsNotAChangeButANewCommitOfItIs() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        makeRepo(box)
        // A repository to use as a submodule, added to the worktree's.
        let source = box.root.appending(path: "lib")
        try FileManager.default.createDirectory(at: source, withIntermediateDirectories: true)
        Self.run(["/usr/bin/git", "init", "-q"], in: source, environment: box.environment)
        try "lib\n".write(to: source.appending(path: "lib.txt"), atomically: true, encoding: .utf8)
        Self.run(["/usr/bin/git", "add", "."], in: source, environment: box.environment)
        Self.run(["/usr/bin/git", "commit", "-q", "-m", "lib"], in: source, environment: box.environment)
        Self.run(["/usr/bin/git", "-c", "protocol.file.allow=always", "submodule", "add", "-q", source.path, "vendor/lib"], in: box.worktree, environment: box.environment)
        Self.run(["/usr/bin/git", "commit", "-q", "-m", "add submodule"], in: box.worktree, environment: box.environment)
        let inside = box.worktree.appending(path: "vendor/lib")
        try "scratch\n".write(to: inside.appending(path: "untracked.txt"), atomically: true, encoding: .utf8)
        try "changed\n".write(to: inside.appending(path: "lib.txt"), atomically: true, encoding: .utf8)
        var run = try await bash(LocalReviewRunner.statusScript(worktree: box.worktree), environment: box.environment)
        #expect(LocalReviewRunner.changed(in: run.output).isEmpty)
        // A commit made in it moves what the worktree points at: that is a change to commit.
        Self.run(["/usr/bin/git", "commit", "-q", "-a", "-m", "move"], in: inside, environment: box.environment)
        run = try await bash(LocalReviewRunner.statusScript(worktree: box.worktree), environment: box.environment)
        #expect(LocalReviewRunner.changed(in: run.output) == ["M vendor/lib"])
    }

    @Test func aRoundOnAWorktreeWithChangesNotCommittedDoesntClear() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        makeRepo(box)
        try "work in progress\n".write(to: box.worktree.appending(path: "a.txt"), atomically: true, encoding: .utf8)
        let dirty = await LocalReviewRunner.round(worktree: box.worktree, sha: head(box), entries: commandEntry("true"), round: 1, earlier: [], tagPrefix: "dirty", run: realRunner(box.environment))
        #expect(dirty.results[0].status == .done)
        #expect(!dirty.isClear)
        #expect(dirty.dirty == ["M a.txt"])

        // Committed, the same round clears.
        Self.run(["/usr/bin/git", "commit", "-q", "-a", "-m", "work"], in: box.worktree, environment: box.environment)
        let clean = await LocalReviewRunner.round(worktree: box.worktree, sha: head(box), entries: commandEntry("true"), round: 1, earlier: [], tagPrefix: "clean", run: realRunner(box.environment))
        #expect(clean.isClear && clean.dirty.isEmpty)

        // A command that writes an untracked file (coverage output, a cache) doesn't hold the round it ran in: it isn't pushed.
        let leaves = await LocalReviewRunner.round(worktree: box.worktree, sha: head(box), entries: commandEntry("touch generated.txt"), round: 1, earlier: [], tagPrefix: "leaves", run: realRunner(box.environment))
        #expect(leaves.isClear && leaves.dirty.isEmpty)
        // The next round starts with it there, and holds, until it is ignored.
        let next = await LocalReviewRunner.round(worktree: box.worktree, sha: head(box), entries: commandEntry("true"), round: 1, earlier: [], tagPrefix: "next", run: realRunner(box.environment))
        #expect(!next.isClear && next.dirty == ["?? generated.txt"])
        let exclude = box.root.appending(path: "main/.git/info/exclude")
        try FileManager.default.createDirectory(at: exclude.deletingLastPathComponent(), withIntermediateDirectories: true)
        try "generated.txt\n".write(to: exclude, atomically: true, encoding: .utf8)
        let ignored = await LocalReviewRunner.round(worktree: box.worktree, sha: head(box), entries: commandEntry("true"), round: 1, earlier: [], tagPrefix: "ignored2", run: realRunner(box.environment))
        #expect(ignored.isClear)
        // A command that rewrites a tracked file holds: the commit isn't what passed.
        let rewrites = await LocalReviewRunner.round(worktree: box.worktree, sha: head(box), entries: commandEntry("echo x >> a.txt"), round: 1, earlier: [], tagPrefix: "rewrites", run: realRunner(box.environment))
        #expect(!rewrites.isClear)
        #expect(rewrites.dirty == ["M a.txt"])
        #expect(tmpIsEmpty(box))
    }

    @Test func filesGanninWritesIntoTheWorktreeDontMakeItLookChanged() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        makeRepo(box)
        // The start script keeps `.gannin/` out of git through the repository's `info/exclude`.
        let common = box.root.appending(path: "main/.git/info")
        try FileManager.default.createDirectory(at: common, withIntermediateDirectories: true)
        try ".gannin/\n".write(to: common.appending(path: "exclude"), atomically: true, encoding: .utf8)
        let gannin = box.worktree.appending(path: ".gannin")
        try FileManager.default.createDirectory(at: gannin, withIntermediateDirectories: true)
        try "brief\n".write(to: gannin.appending(path: "brief.md"), atomically: true, encoding: .utf8)
        try "{}\n".write(to: gannin.appending(path: "settings.json"), atomically: true, encoding: .utf8)

        let verdict = await LocalReviewRunner.round(worktree: box.worktree, sha: head(box), entries: commandEntry("true"), round: 1, earlier: [], tagPrefix: "ignored", run: realRunner(box.environment))
        #expect(verdict.isClear && verdict.dirty.isEmpty)
    }

    // MARK: A worktree's state must be read, never assumed

    @Test func aStatusScriptThatPrintedNothingIsUncheckedNotClean() async {
        let log = Scripts()
        // A login shell that ended early, or a runner that printed nothing.
        let silent: LocalReviewRunner.Runner = { script in
            log.add(script)
            return (0, "", "")
        }
        let steps = entries([AgentStep(id: "r")])
        let verdict = await LocalReviewRunner.round(worktree: worktree, sha: testSha, entries: steps, round: 1, earlier: [], tagPrefix: "t1", reviewedBefore: false, run: silent)
        #expect(!verdict.isClear)
        #expect(verdict.unchecked != nil)
        // Held at its start, so the reviewer didn't run, and nothing was counted.
        #expect(verdict.reviewersSkipped && verdict.charged["r"] == 0)
        #expect(!log.all.contains { $0.contains("--allowedTools") })
    }

    @Test func aRunnerThatCouldntLaunchTheScriptsLeavesTheRoundHeld() async {
        let failing: LocalReviewRunner.Runner = { _ in (-1, "", "couldn't start /bin/zsh") }
        let verdict = await LocalReviewRunner.round(worktree: worktree, sha: testSha, entries: entries([AgentStep(id: "r")]), round: 1, earlier: [], tagPrefix: "t1", reviewedBefore: false, run: failing)
        // A reviewers-only stage whose every check failed to run would otherwise clear at round 1.
        #expect(!verdict.isClear)
        #expect(verdict.unchecked == "couldn't start /bin/zsh")
        #expect(verdict.charged["r"] == 0)
    }

    @Test func aStatusCheckThatTimesOutIsUnchecked() async {
        let hung: LocalReviewRunner.Runner = { script in
            if script.contains("status --porcelain") { try? await Task.sleep(for: .seconds(30)) }
            return (0, "", "")
        }
        let verdict = await LocalReviewRunner.round(
            worktree: worktree, sha: testSha, entries: entries([AgentStep(id: "t", command: "true")]), round: 1, earlier: [], tagPrefix: "t1",
            limits: LocalReviewRunner.Limits(check: 0.2), run: hung
        )
        #expect(!verdict.isClear)
        #expect(verdict.unchecked == "git didn't answer in time")
    }

    @Test func aRoundWhoseHeadIsNotTheRequestedCommitRunsNothingAndCountsNothing() async {
        let log = Scripts()
        var answers = Answers()
        answers.base = (0, "\n\(LocalReviewRunner.headMarker)bbbbbbb2222222222222222222222222222222bb\n\n\(LocalReviewRunner.statusMarker)ok\n\n\(LocalReviewRunner.baseMarker)origin/main\n", "")
        let steps = entries([AgentStep(id: "t", command: "npm test"), AgentStep(id: "r")])
        let verdict = await round(steps, round: 2, log, answers)
        #expect(!verdict.isClear)
        #expect(verdict.moved == "bbbbbbb2222222222222222222222222222222bb")
        #expect(verdict.results.isEmpty)
        // Neither the command nor the reviewer ran, and the reviewer's rounds are as they were.
        #expect(!log.all.contains { $0.contains("gannin-command.") || $0.contains("--allowedTools") })
        #expect(verdict.charged["r"] == 1)
        // The round's folder is still removed.
        #expect(log.all.last?.hasPrefix("rm -rf ") == true)
        let text = LocalReview.message(round: 2, sha: testSha, verdict: verdict)
        #expect(text.contains("HEAD is bbbbbbb") && text.contains("Push again"))
    }

    @Test func aHeadThatMovedDuringTheRoundHoldsItWithoutCountingTheReviewer() async {
        let log = Scripts()
        var answers = Answers()
        answers.status = (0, "\n\(LocalReviewRunner.headMarker)ccccccc3333333333333333333333333333333cc\n\n\(LocalReviewRunner.statusMarker)ok\n", "")
        let steps = entries([AgentStep(id: "r")])
        let verdict = await round(steps, round: 1, log, answers)
        #expect(!verdict.isClear)
        #expect(verdict.moved == "ccccccc3333333333333333333333333333333cc")
        // It ran, against whatever HEAD became: nothing it found is trusted or counted.
        #expect(verdict.charged["r"] == 0)
    }

    @Test func aRoundOnARealWorktreeHoldsWhenACommitIsMadeWhileItRunsOrHeadIsReset() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        makeRepo(box)
        let asked = head(box)
        let env = box.environment, worktree = box.worktree
        // A command that commits, as an agent working beside the round might.
        let committing = await LocalReviewRunner.round(
            worktree: worktree, sha: asked, entries: commandEntry("echo more >> a.txt; git commit -q -am more"), round: 1, earlier: [], tagPrefix: "moves", run: realRunner(env)
        )
        #expect(!committing.isClear)
        #expect(committing.moved == head(box) && committing.moved != asked)
        // A round asked about the commit before it, as a request left over from a quit is.
        let stale = await LocalReviewRunner.round(worktree: worktree, sha: asked, entries: commandEntry("true"), round: 1, earlier: [], tagPrefix: "stale", run: realRunner(env))
        #expect(!stale.isClear && stale.moved == head(box))
        #expect(stale.results.isEmpty)
        // Reset back to it, the same request is the commit again.
        Self.run(["/usr/bin/git", "reset", "-q", "--hard", asked], in: worktree, environment: env)
        let again = await LocalReviewRunner.round(worktree: worktree, sha: asked, entries: commandEntry("true"), round: 1, earlier: [], tagPrefix: "again", run: realRunner(env))
        #expect(again.isClear && again.moved == nil)
        #expect(tmpIsEmpty(box))
    }

    @Test func aGreatManyToolFilesDontPushARealChangePastTheLimit() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        makeRepo(box)
        // More `.DS_Store` files than the script lists, sorted before the real change.
        for number in 0..<600 {
            let folder = box.worktree.appending(path: "a\(String(format: "%03d", number))")
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try "x".write(to: folder.appending(path: ".DS_Store"), atomically: true, encoding: .utf8)
        }
        try "new\n".write(to: box.worktree.appending(path: "zzz.txt"), atomically: true, encoding: .utf8)
        let run = try await bash(LocalReviewRunner.statusScript(worktree: box.worktree), environment: box.environment)
        #expect(LocalReviewRunner.changed(in: run.output) == ["?? zzz.txt"])
        #expect(LocalReviewRunner.problem(in: run) == nil)
    }

    @Test func moreRealChangesThanTheScriptListsAreUncheckedNotACutOffList() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        makeRepo(box)
        for number in 0..<520 { try "x".write(to: box.worktree.appending(path: "f\(number).txt"), atomically: true, encoding: .utf8) }
        let run = try await bash(LocalReviewRunner.statusScript(worktree: box.worktree), environment: box.environment)
        #expect(LocalReviewRunner.problem(in: run)?.hasPrefix("more than 500") == true)
        #expect(LocalReviewRunner.changed(in: run.output).isEmpty)
    }

    @Test func aReviewerIsCountedARoundOnlyWhenNoCommandHeldTheRound() async {
        let log = Scripts()
        let steps = entries([AgentStep(id: "t", command: "npm test"), AgentStep(id: "r", specialist: "sec")])
        var answers = Answers()
        answers.command = (1, "boom", "")
        // The reviewer reads the code each time, and its rounds aren't used up.
        let held = await LocalReviewRunner.round(worktree: worktree, sha: testSha, entries: steps, round: 3, done: ["r": 0], earlier: [], tagPrefix: "t1", run: fake(log, answers))
        #expect(!held.isClear)
        #expect(log.all.contains { $0.contains("--allowedTools") })
        #expect(held.charged["r"] == 0)
        // With the command passing, the round counts for it.
        let passing = await LocalReviewRunner.round(worktree: worktree, sha: testSha, entries: steps, round: 4, done: ["r": 0], earlier: [], tagPrefix: "t1", run: fake(log))
        #expect(passing.isClear && passing.charged["r"] == 1)
        // A reviewer that has had its rounds sits out, and keeps its count.
        let logOut = Scripts()
        let out = await LocalReviewRunner.round(worktree: worktree, sha: testSha, entries: steps, round: 9, done: ["r": 3], earlier: [], tagPrefix: "t1", run: fake(logOut))
        #expect(!logOut.all.contains { $0.contains("--allowedTools") })
        #expect(out.sitOut == ["sec"])
        #expect(out.charged["r"] == 3)
    }

    @Test func aReviewerStepWithAnUnknownProviderFailsAndIsCountedARoundSoItsRoundsRunOut() async {
        let log = Scripts()
        let steps = entries([AgentStep(id: "x", provider: "codex")])
        let verdict = await LocalReviewRunner.round(worktree: worktree, sha: testSha, entries: steps, round: 1, done: ["x": 0], earlier: [], tagPrefix: "t1", run: fake(log))
        #expect(verdict.results[0].status == .failed)
        #expect(verdict.charged["x"] == 1)
        #expect(!log.all.contains { $0.contains("--allowedTools") })
    }

    @Test func aChildACommandLeavesRunningCantHoldTheRound() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let started = Date.now
        let verdict = await LocalReviewRunner.round(
            worktree: box.worktree, sha: testSha, entries: commandEntry("sleep 300 & echo $! > '\(box.file("pid").path)'; echo done"), round: 1, earlier: [], tagPrefix: "t1",
            limits: LocalReviewRunner.Limits(command: 60, reviewer: 1, grace: 1), run: realRunner(box.environment)
        )
        #expect(verdict.results[0].status == .done)
        #expect(Date.now.timeIntervalSince(started) < 15)
        let child = try pid(in: box.file("pid"))
        #expect(await isGone(child))
        #expect(tmpIsEmpty(box))
    }

    @Test func aCommandsOutputAndStatusComeBack() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let run = try await bash(LocalReviewRunner.commandScript("pwd; echo oops >&2; exit 3", in: box.worktree, tag: "x", timeout: 5), environment: box.environment)
        #expect(run.status == 3)
        // The worktree path may be reached through /private.
        #expect(run.output.hasSuffix(box.worktree.lastPathComponent + "\noops\n"))
        #expect(tmpIsEmpty(box))
    }

    // MARK: The base branch, read for real

    @Test func theBaseIsTheFirstOfOriginsDefaultMainAndMasterThatExists() async throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        makeRepo(box)
        let git = "/usr/bin/git", script = LocalReviewRunner.prepareScript(worktree: box.worktree, tagPrefix: "b")

        var run = try await bash(script, environment: box.environment)
        #expect(LocalReviewRunner.base(in: run.output) == "origin/main")

        Self.run([git, "update-ref", "refs/remotes/origin/master", "HEAD"], in: box.worktree, environment: box.environment)
        run = try await bash(script, environment: box.environment)
        #expect(run.output.hasSuffix("\(LocalReviewRunner.baseMarker)origin/master\n"))
        #expect(LocalReviewRunner.base(in: run.output) == "origin/master")

        Self.run([git, "update-ref", "refs/remotes/origin/develop", "HEAD"], in: box.worktree, environment: box.environment)
        Self.run([git, "symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/develop"], in: box.worktree, environment: box.environment)
        run = try await bash(script, environment: box.environment)
        #expect(LocalReviewRunner.base(in: run.output) == "origin/develop")
    }
}
