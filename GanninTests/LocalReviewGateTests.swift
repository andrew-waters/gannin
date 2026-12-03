import Foundation
import Testing
@testable import Gannin

/// The hook that holds a push until the local review is clear: its script run
/// in real bash against real git repositories, and the setting that installs it.
struct LocalReviewGateTests {
    private struct Failed: Error, CustomStringConvertible {
        let description: String
    }

    private func run(_ executable: String, _ arguments: [String], input: String? = nil, inputData: Data? = nil, in folder: URL? = nil, environment: [String: String]? = nil) throws -> (status: Int32, output: String, error: String) {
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
        if let inputData { stdin.fileHandleForWriting.write(inputData) }
        try stdin.fileHandleForWriting.close()
        let out = stdout.fileHandleForReading.readDataToEndOfFile()
        let err = stderr.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return (process.terminationStatus, String(decoding: out, as: UTF8.self), String(decoding: err, as: UTF8.self))
    }

    /// This process's environment with `home` as HOME and no global or system
    /// git config, so a developer's own (signing, hooks, default branch)
    /// can't change what git or the hook does.
    private func environment(home: URL) -> [String: String] {
        ProcessInfo.processInfo.environment.merging(["HOME": home.path, "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_SYSTEM": "/dev/null"]) { $1 }
    }

    private func git(_ arguments: [String], in folder: URL, home: URL) throws -> String {
        let result = try run("/usr/bin/env", ["git", "-c", "user.email=t@example.com", "-c", "user.name=T"] + arguments, in: folder, environment: environment(home: home))
        guard result.status == 0 else { throw Failed(description: "git \(arguments.joined(separator: " ")): \(result.error)") }
        return result.output.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// A temporary folder (HOME for the hook) holding two repositories with a
    /// commit each, `my repo` (a space in its name) and `harness`, and a
    /// folder standing for the session's own.
    private struct Box {
        let root: URL, repo: URL, harness: URL, session: URL, sha: String, harnessSha: String
    }

    private func box() throws -> Box {
        let root = FileManager.default.temporaryDirectory.appending(path: "LocalReviewGateTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        do {
            let repo = root.appending(path: "my repo"), harness = root.appending(path: "harness"), session = root.appending(path: "session")
            for folder in [repo, harness, session] { try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true) }
            for folder in [repo, harness] {
                _ = try git(["init", "-q"], in: folder, home: root)
                _ = try git(["commit", "--allow-empty", "-q", "-m", folder.lastPathComponent], in: folder, home: root)
            }
            return Box(root: root, repo: repo, harness: harness, session: session,
                       sha: try git(["rev-parse", "HEAD"], in: repo, home: root), harnessSha: try git(["rev-parse", "HEAD"], in: harness, home: root))
        } catch {
            try? FileManager.default.removeItem(at: root)
            throw error
        }
    }

    /// What the hook did with a tool call.
    private struct Outcome {
        let status: Int32, output: String, error: String

        private var fields: [String: Any]? {
            (try? JSONSerialization.jsonObject(with: Data(output.utf8)) as? [String: Any])?["hookSpecificOutput"] as? [String: Any]
        }
        /// Denied, with the hook's exit status 0 and its JSON well formed.
        var held: Bool { status == 0 && fields?["permissionDecision"] as? String == "deny" }
        var letThrough: Bool { status == 0 && output.isEmpty }
        var reason: String { fields?["permissionDecisionReason"] as? String ?? "" }
    }

    /// Runs the hook on a tool call. `session` is the folder the hook writes
    /// to, the box's by default; `escapingSlashes` sends `/` as `\/`, as some
    /// JSON writers do.
    private func decide(_ command: String, tool: String = "Bash", cwd: URL, box: Box, session: URL? = nil, escapingSlashes: Bool = false, pretty: Bool = false, environment: [String: String]? = nil, runningIn: URL? = nil) throws -> Outcome {
        let input: [String: Any] = ["session_id": "s", "cwd": cwd.path, "hook_event_name": "PreToolUse", "tool_name": tool, "tool_input": ["command": command, "description": "d"]]
        var options: JSONSerialization.WritingOptions = escapingSlashes ? [] : [.withoutEscapingSlashes]
        if pretty { options.insert(.prettyPrinted) }
        let json = String(decoding: try JSONSerialization.data(withJSONObject: input, options: options), as: UTF8.self)
        return try decide(json: Data(json.utf8), box: box, session: session, environment: environment, runningIn: runningIn)
    }

    /// Runs the hook on JSON as it is, bytes and all. `runningIn` is the
    /// hook process's own working directory (not the call's `cwd`).
    private func decide(json: Data, box: Box, session: URL? = nil, environment: [String: String]? = nil, runningIn: URL? = nil) throws -> Outcome {
        let hook = LocalReviewGate.hookCommand(directory: SessionScript.quoted((session ?? box.session).path))
        let result = try run("/bin/bash", ["-c", hook], inputData: json, in: runningIn, environment: environment ?? self.environment(home: box.root))
        return Outcome(status: result.status, output: result.output, error: result.error)
    }

    /// The requests on file, oldest name first. Dotfiles are requests still
    /// being written.
    private func requests(_ box: Box) -> [LocalReviewGate.Request] {
        let folder = box.session.appending(path: LocalReviewGate.requestsFolder)
        let names = ((try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []).filter { !$0.hasPrefix(".") }.sorted()
        return names.compactMap { name in
            (try? String(contentsOf: folder.appending(path: name), encoding: .utf8)).flatMap(LocalReviewGate.request(from:))
        }
    }

    /// The last request on file.
    private func request(_ box: Box) -> LocalReviewGate.Request? {
        requests(box).last
    }

    private func forgetRequest(_ box: Box) {
        try? FileManager.default.removeItem(at: box.session.appending(path: LocalReviewGate.requestsFolder))
    }

    private func clear(_ sha: String, box: Box, lineEnding: String = "\n") throws {
        let file = box.session.appending(path: LocalReviewGate.clearFile)
        let held = (try? String(contentsOf: file, encoding: .utf8)) ?? ""
        try (held + sha + lineEnding).write(to: file, atomically: true, encoding: .utf8)
    }

    /// A command with `{repo}` and `{harness}` standing for the box's paths.
    private func filled(_ command: String, _ box: Box) -> String {
        command.replacingOccurrences(of: "{repo}", with: box.repo.path).replacingOccurrences(of: "{harness}", with: box.harness.path)
    }

    // MARK: What it lets through

    @Test func aCallThatIsNotAPushIsLetThrough() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        #expect(try decide("ls -la && git status", cwd: box.repo, box: box).letThrough)
        #expect(request(box) == nil)
    }

    @Test func aToolThatIsNotBashIsLetThrough() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        #expect(try decide("git push", tool: "Edit", cwd: box.repo, box: box).letThrough)
        #expect(request(box) == nil)
    }

    @Test func aPushOutsideAGitWorktreeIsLetThrough() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        #expect(try decide("git push", cwd: box.root, box: box).letThrough)
        #expect(request(box) == nil)
    }

    @Test func aClearedCommitIsLetThrough() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        try clear(box.sha, box: box)
        #expect(try decide("git push origin main", cwd: box.repo, box: box).letThrough)
        #expect(request(box) == nil)
    }

    @Test func aClearListWithWindowsLineEndingsStillClears() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        try clear(box.harnessSha, box: box, lineEnding: "\r\n")
        try clear(box.sha + " ", box: box, lineEnding: "\r\n")
        #expect(try decide("git push", cwd: box.repo, box: box).letThrough)
    }

    @Test(arguments: [
        "echo git push",
        #"grep -rn "git push" docs"#,
        "git pushall",
        "git stash push -m x",
        "git push --dry-run",
        "gh pr ready --undo",
        #"git commit -m "then gh pr create""#,
        "git log --oneline | grep push",
        #"echo "a; git push""#,
        "cat > notes.txt <<'EOF'\ngit push origin main\nEOF\nls",
        "ls # git push",
        // Claude Code's own way of committing, its message mentioning a
        // push and with a quote that doesn't pair up.
        "git commit -m \"$(cat <<'EOF'\nGet it ready to push: say \"hi\n\nCo-Authored-By: C <c@example.com>\nEOF\n)\"",
        // Quotes that don't pair up, with no push in the words.
        #"echo "ready"#,
        // Help, a deletion and a dry run send nothing, whatever else is on the line.
        "git push --help",
        "git push origin --delete old-branch",
        "git push --dry-run origin main",
        "gh pr ready 5 --undo",
        "gh pr checkout 5",
        // Help for the pull request commands sends nothing, but a value that
        // looks like a flag is not help.
        "gh pr create --help",
        "gh pr create -h",
        "gh pr ready --help",
        // An abbreviated dry run.
        "git push --dry",
        // Short options bundled: a dry run, help and a deletion.
        "git push -nv",
        "git push -fn origin main",
        "git push -h",
        "git push -d origin old-branch",
        // A deletion by refspec is a deletion like `--delete`: nothing is sent.
        "git push origin :old-branch",
        // Text in a here-document that doesn't expand, with the tabs `<<-` strips.
        "cat <<'EOF'\n$(git push)\nEOF\nls",
        "cat <<-EOF\n\tgit push\n\tEOF\nls",
        // A shift is not a here-document, and nothing in it runs.
        "echo $((1 << 2)); ls",
    ])
    func aCallThatOnlyMentionsAPushIsLetThrough(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let result = try decide(command, cwd: box.repo, box: box)
        #expect(result.letThrough, "\(result.output) \(result.error)")
        #expect(request(box) == nil)
    }

    // MARK: What it holds

    @Test func aPushIsHeldAndAsksForARound() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let result = try decide("git push origin main", cwd: box.repo, box: box)
        #expect(result.held)
        #expect(result.reason.contains("has started on \(box.sha.prefix(7))."))
        let asked = try #require(request(box))
        #expect(asked.worktree == box.repo.path)
        #expect(asked.sha == box.sha)
        #expect(!asked.token.isEmpty)
        // Written whole, then moved into place: nothing else is left behind.
        #expect(try FileManager.default.contentsOfDirectory(atPath: box.session.path) == [LocalReviewGate.requestsFolder])
        #expect(try FileManager.default.contentsOfDirectory(atPath: box.session.appending(path: LocalReviewGate.requestsFolder).path) == [asked.token])
    }

    @Test(arguments: [
        "gh pr create --fill",
        "gh pr ready",
        "git push -u origin HEAD",
        "npm test && git push",
        "npm test; git push",
        "npm test\ngit push",
        #"GIT_SSH_COMMAND="ssh -i key" git push"#,
        #"bash -c "git push""#,
        "git -c push.default=current push",
        "git --no-pager push",
        #"echo "done" && git push"#,
        "git push 2>&1 | tail -5",
        "git push >/dev/null",
        "(git push)",
        "/usr/bin/git push",
        "eval git push",
        "env -i PATH=/usr/bin git push",
        #"gh pr create --title "t" --body "gh pr create""#,
        "git\tpush",
        #"echo "$(git push)""#,
        // A word spelt out of pieces: nothing in the call's raw text reads as
        // `push`, `create` or `ready`.
        "git pu''sh",
        #"git p"ush""#,
        #"git pu\sh"#,
        "git $'push'",
        "gh pr cre''ate --fill",
        // `gh pr create` has this alias.
        "gh pr new --fill",
        // Wrappers with an option that takes a value, and git's name in capitals.
        "timeout 60 git push",
        "timeout -s KILL 60 git push",
        "nice -n 5 git push",
        "sudo -u someone git push",
        "env -u FOO git push",
        "exec -a foo git push",
        "echo origin | xargs git push",
        "bash -o pipefail -c 'git push'",
        "GIT push",
        // Wrappers named by their path, one that is given the command to run,
        // and a `--` before `bash -c`'s command.
        "/usr/bin/env git push",
        "/usr/bin/sudo git push",
        "/usr/bin/nice git push",
        "/usr/bin/timeout 60 git push",
        "env -S 'git push'",
        "bash -c -- 'git push'",
        "stdbuf -oL git push",
        "caffeinate -i git push",
        // Wrappers whose options take a value that is not the command.
        "env -P /usr/bin git push",
        "xargs -J % git push %",
        "xargs -R 1 git push",
        "xargs -S 255 git push",
        "stdbuf -o L git push",
        "stdbuf --output L git push",
        "arch -arm64 git push",
        "arch -x86_64 git push",
        "arch -e FOO=1 git push",
        "arch -d FOO git push",
        "xcrun git push",
        "xcrun --sdk macosx git push",
        // `function` is a keyword, and its name is not the command.
        "function f { git push; }; f",
        "function f() { git push; }; f",
        // Arithmetic runs the command substitutions in it, in double quotes too.
        "echo $(( $(git push; echo 1) + 1 ))",
        "(( x = $(git push) ))",
        #"echo "$(( $(git push) + 1 ))""#,
        // The parenthesis of a subshell inside a `$( )` doesn't end it.
        #"echo "$( (true); git push )""#,
        // `gh pr create`'s flag values are not help.
        "gh pr create --title -h",
        // A command substitution in double quotes with backticks, and in the
        // body of a here-document that expands them.
        #"echo "`git push`""#,
        "cat <<EOF | grep x\n$(git push)\nEOF",
        "cat <<EOF\n`git push`\nEOF",
        "cat <<-EOF\n\t$(git push)\n\tEOF",
        // `<<` is a shift in arithmetic: the push on the next line is a push.
        "echo $((1<<2))\ngit push",
        "echo $(( 1 << 2 ))\ngit push",
        "(( x = 1 << 2 ))\ngit push",
        // Short options that don't stop a push.
        "git push -u origin main",
        "git push -fu origin main",
    ])
    func everyWayOfSendingTheWorkOutIsHeld(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let result = try decide(command, cwd: box.repo, box: box)
        #expect(result.held, "\(result.output) \(result.error)")
        #expect(request(box)?.sha == box.sha)
        #expect(request(box)?.worktree == box.repo.path)
    }

    @Test(arguments: [
        #"git commit -m "fix it" && git push"#,
        "git commit -m \"$(cat <<'EOF'\nFix the thing\n\nCo-Authored-By: C <c@example.com>\nEOF\n)\" && git push -u origin HEAD",
        "git add -A && git commit -m wip && git push",
        "git checkout -b fix && git push -u origin fix",
        #"git commit -m "x" && gh pr create --fill"#,
        // Other ways of moving HEAD.
        "gh pr checkout 5 && git push",
        "git update-ref refs/heads/x HEAD && git push",
        "git branch -f side HEAD && git push origin side",
        "git branch -M renamed && git push",
    ])
    func aPushAfterACommitInTheSameCallIsHeldWithoutARound(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        // What is checked out now being clear doesn't let the new commit go.
        try clear(box.sha, box: box)
        let result = try decide(command, cwd: box.repo, box: box)
        #expect(result.held, "\(result.output) \(result.error)")
        #expect(result.reason.contains("push in a call of its own"))
        #expect(request(box) == nil)
    }

    @Test(arguments: [
        #"git -C "{repo}" push"#,
        "git -C '{repo}' push",
        #"git  -C  "{repo}"  push"#,
        #"git -C "../my repo" push"#,
        #"cd "{repo}" && git push"#,
        #"cd "{repo}"; git push"#,
        "cd \"{repo}\"\ngit push",
        #"cd .. && cd "my repo" && git push"#,
        #"git -C ~/"my repo" push"#,
        #"git -C "$HOME/my repo" push"#,
        #"cd ~ && git -C "my repo" push"#,
        #"cd "{repo}" && gh pr create --fill"#,
        #"bash -c 'cd "{repo}" && git push'"#,
        // A directory given to the wrapper is where the command runs.
        #"env -C "{repo}" git push"#,
        #"env --chdir="{repo}" git push"#,
        #"env --chdir "{repo}" git push"#,
        #"sudo -D "{repo}" git push"#,
        #"/usr/bin/env -C "{repo}" git push"#,
    ])
    func aPushIsReviewedInTheDirectoryItRunsIn(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        // Run from another repository whose commit is clear, as a harness
        // session's claude is, so a push taken to be the harness's would go.
        try clear(box.harnessSha, box: box)
        let result = try decide(filled(command, box), cwd: box.harness, box: box)
        #expect(result.held, "\(result.output) \(result.error)")
        #expect(request(box)?.worktree == box.repo.path)
        #expect(request(box)?.sha == box.sha)
    }

    @Test func aDirectoryGivenToAWrapperIsForThatCommandAlone() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        try clear(box.harnessSha, box: box)
        // `env -C` runs one command elsewhere; the push after it is in the
        // call's directory (the repository), where it isn't clear.
        let after = try decide(filled(#"env -C "{harness}" true; git push"#, box), cwd: box.repo, box: box)
        #expect(after.held, "\(after.output) \(after.error)")
        #expect(request(box)?.worktree == box.repo.path)
        // And the push it wraps runs in the harness, which is clear.
        forgetRequest(box)
        let wrapped = try decide(filled(#"env -C "{harness}" git push"#, box), cwd: box.repo, box: box)
        #expect(wrapped.letThrough, "\(wrapped.output) \(wrapped.error)")
        // A directory that can't be worked out holds the push.
        let unknown = try decide(#"env -C "$X" git push"#, cwd: box.repo, box: box)
        #expect(unknown.held)
        #expect(unknown.reason.contains("couldn't tell which repository"))
    }

    @Test(arguments: [
        // A `cd` inside brackets, a substitution or backticks ends with them.
        "(cd /tmp && ls) && git push",
        "(cd .. && ls); git push",
        "x=$(cd .. && pwd) && git push",
        "ls $(cd ~) ; git push",
        "x=`cd ..` && git push",
        #"echo "$(cd ..; pwd)" && git push"#,
        #"cd "{repo}" && (cd /tmp) && git push"#,
    ])
    func aDirectoryChangedInsideBracketsDoesNotCarryOverToLaterPushes(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        // Where the call runs, the push is in the repository. Had the `cd` in
        // the brackets carried over, it would be in `/tmp` or the folder above
        // (neither a repository) and be let through.
        let cwd = command.hasPrefix("cd ") ? box.harness : box.repo
        try clear(box.harnessSha, box: box)
        let result = try decide(filled(command, box), cwd: cwd, box: box)
        #expect(result.held, "\(command): \(result.output) \(result.error)")
        #expect(request(box)?.worktree == box.repo.path, "\(command)")
        #expect(request(box)?.sha == box.sha, "\(command)")
    }

    @Test func aDirectoryChangedInsideBracketsIsTheOneItsOwnCommandsRunIn() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        // The harness is clear and the repo isn't, so a push taken to be the
        // harness's would go through.
        try clear(box.harnessSha, box: box)
        let inBrackets = try decide(filled(#"(cd "{harness}" && git push)"#, box), cwd: box.repo, box: box)
        #expect(inBrackets.letThrough)
        let after = try decide(filled(#"(cd "{harness}" && ls) && git push"#, box), cwd: box.repo, box: box)
        #expect(after.held)
        #expect(request(box)?.worktree == box.repo.path)
        // Braces run in the current shell: their `cd` lasts.
        forgetRequest(box)
        let braces = try decide(filled(#"{ cd "{repo}"; } && git push"#, box), cwd: box.harness, box: box)
        #expect(braces.held)
        #expect(request(box)?.worktree == box.repo.path)
    }

    @Test func aDirectoryItCantWorkOutBecauseOfASubstitutionHoldsThePush() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let result = try decide("cd $(git rev-parse --show-toplevel) && git push", cwd: box.repo, box: box)
        #expect(result.held)
        #expect(result.reason.contains("couldn't tell which repository"))
    }

    @Test(arguments: [
        "git checkout -- f && git push",
        "git checkout . && git push",
        "git reset HEAD f && git push",
        "git reset && git push",
        // Another repository's HEAD is not the one pushed.
        #"git -C "{harness}" commit --allow-empty -m x && git -C "{repo}" push"#,
        "git -C /tmp commit -m x; git push",
        #"git -C "{harness}" commit --allow-empty -m x; git push"#,
        // Asking what a command would do, or for its help, moves nothing.
        "git commit --dry-run && git push",
        "git rebase --help; git push",
        "git merge -h && git push",
        "git pull --dry-run && git push",
    ])
    func commandsThatLeaveHeadWhereItIsDontHoldAClearPush(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        try clear(box.sha, box: box)
        let result = try decide(filled(command, box), cwd: box.repo, box: box)
        #expect(result.letThrough, "\(command): \(result.output) \(result.error)")
    }

    @Test(arguments: [
        "git reset --hard && git push",
        "git reset HEAD~1 && git push",
        "git checkout main && git push",
        "git checkout -b x && git push",
        #"git -C "{repo}" commit --allow-empty -m x && git push"#,
        // A directory it can't work out may be this one: every directory counts as moved.
        #"git -C "$X" commit -m x && git push"#,
        // A message that looks like help is still a commit.
        "git commit -m --help && git push",
        "git commit --dry-run; git commit -m x && git push",
    ])
    func commandsThatMoveHeadHoldAPushAfterThemEvenWhenTheCheckedOutCommitIsClear(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        try clear(box.sha, box: box)
        let result = try decide(filled(command, box), cwd: box.repo, box: box)
        #expect(result.held, "\(command): \(result.output) \(result.error)")
        #expect(result.reason.contains("push in a call of its own"), "\(command)")
        #expect(request(box) == nil)
    }

    @Test(arguments: [
        "git push origin 'refs/heads/*:refs/heads/*'",
        "git push origin :",
        "git push origin +:",
    ])
    func aRefspecThatNamesEveryBranchIsHeldLikeAll(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        _ = try sideBranch(box)
        try clear(box.sha, box: box)
        let result = try decide(command, cwd: box.repo, box: box)
        #expect(result.held, "\(command): \(result.output) \(result.error)")
        #expect(result.reason.contains("isn't the one checked out"), "\(command)")
        #expect(request(box) == nil)
    }

    @Test(arguments: [
        "git push origin $(git rev-parse side):side",
        "git push origin `git rev-parse side`:side",
        #"git push origin "$(git rev-parse side):side""#,
        #"git push -u origin "$(echo main)""#,
    ])
    func aRefspecBuiltByACommandItCantEvaluateIsHeldAndTheReasonIsTrue(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        _ = try sideBranch(box)
        try clear(box.sha, box: box)
        let result = try decide(command, cwd: box.repo, box: box)
        #expect(result.held, "\(command): \(result.output) \(result.error)")
        #expect(result.reason.contains("command substitution"), "\(command)")
        #expect(result.reason.contains("explicit branch name"), "\(command)")
        #expect(!result.reason.contains("isn't the one checked out"), "\(command)")
        #expect(request(box) == nil)
    }

    @Test(arguments: [
        #"git push -u origin "$(git branch --show-current)""#,
        "git push origin $(git rev-parse --abbrev-ref HEAD)",
        "git push origin `git branch --show-current`",
        #"git push origin "HEAD:refs/heads/$(git branch --show-current)""#,
    ])
    func aSubstitutionThatIsTheCheckedOutBranchIsAPushOfHead(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        // Clear for HEAD, it goes; not clear, it is reviewed.
        let held = try decide(command, cwd: box.repo, box: box)
        #expect(held.held, "\(command): \(held.output) \(held.error)")
        #expect(held.reason.contains("has started"), "\(command): \(held.reason)")
        #expect(request(box)?.sha == box.sha, "\(command)")
        try clear(box.sha, box: box)
        #expect(try decide(command, cwd: box.repo, box: box).letThrough, "\(command)")
    }

    /// Makes `side` a branch with a commit of its own and checks the first
    /// branch out again, returning the commit on `side`.
    private func sideBranch(_ box: Box) throws -> String {
        let first = try git(["rev-parse", "--abbrev-ref", "HEAD"], in: box.repo, home: box.root)
        _ = try git(["checkout", "-q", "-b", "side"], in: box.repo, home: box.root)
        _ = try git(["commit", "--allow-empty", "-q", "-m", "side"], in: box.repo, home: box.root)
        let sha = try git(["rev-parse", "HEAD"], in: box.repo, home: box.root)
        _ = try git(["checkout", "-q", first], in: box.repo, home: box.root)
        return sha
    }

    @Test(arguments: [
        "git push origin side",
        "git push origin +side",
        "git push origin side:refs/heads/x",
        "git push -u origin side",
        "git push --all origin",
        "git push --mirror",
        // Another name for `--all`, and the starts of long options that git
        // accepts when they are not ambiguous.
        "git push --branches origin",
        "git push --al origin",
        "git push --br",
        "git push --mirr",
        "git push --m",
    ])
    func aPushOfABranchThatIsNotCheckedOutIsHeldWithoutARound(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        _ = try sideBranch(box)
        // The checked out commit being clear doesn't let `side` go.
        try clear(box.sha, box: box)
        let result = try decide(command, cwd: box.repo, box: box)
        #expect(result.held, "\(result.output) \(result.error)")
        #expect(result.reason.contains("isn't the one checked out"))
        #expect(request(box) == nil)
    }

    @Test func aPushNamingTheCheckedOutCommitOrAClearOneOrNoBranchIsJudgedOnItsOwn() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let side = try sideBranch(box)
        // Naming HEAD, or the branch that is checked out, is a push of HEAD: reviewed.
        let current = try git(["rev-parse", "--abbrev-ref", "HEAD"], in: box.repo, home: box.root)
        for command in ["git push origin HEAD:refs/heads/x", "git push origin \(current)"] {
            forgetRequest(box)
            #expect(try decide(command, cwd: box.repo, box: box).held, "\(command)")
            #expect(request(box)?.sha == box.sha, "\(command)")
        }
        // A tag, a deletion and a branch whose commit is clear aren't held.
        _ = try git(["tag", "v1", side], in: box.repo, home: box.root)
        try clear(box.sha, box: box)
        for command in ["git push origin v1", "git push origin :side", "git push origin --delete side"] {
            #expect(try decide(command, cwd: box.repo, box: box).letThrough, "\(command)")
        }
        try clear(side, box: box)
        #expect(try decide("git push origin side", cwd: box.repo, box: box).letThrough)
    }

    @Test func aTagsCommitPushedToABranchIsJudgedByItsCommit() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let side = try sideBranch(box)
        _ = try git(["tag", "v1", side], in: box.repo, home: box.root)
        try clear(box.sha, box: box)
        for command in ["git push origin v1:refs/heads/x", "git push origin refs/tags/v1:refs/heads/x", "git push origin +v1:x"] {
            let result = try decide(command, cwd: box.repo, box: box)
            #expect(result.held, "\(command): \(result.output) \(result.error)")
            #expect(result.reason.contains("isn't the one checked out"), "\(command)")
            #expect(request(box) == nil, "\(command)")
        }
        // A tag pushed as a tag isn't looked at.
        for command in ["git push origin v1", "git push origin v1:refs/tags/v1", "git push --tags"] {
            #expect(try decide(command, cwd: box.repo, box: box).letThrough, "\(command)")
        }
        // Once its commit is clear the branch push goes.
        try clear(side, box: box)
        #expect(try decide("git push origin v1:refs/heads/x", cwd: box.repo, box: box).letThrough)
        // Any other way to name a commit is judged by it too.
        let back = try git(["rev-parse", "HEAD"], in: box.repo, home: box.root)
        _ = try git(["checkout", "-q", "side"], in: box.repo, home: box.root)
        try FileManager.default.removeItem(at: box.session.appending(path: LocalReviewGate.clearFile))
        try clear(back, box: box)
        for command in ["git push origin HEAD:x", "git push origin \(side):x", "git push origin \(side.prefix(10)):x"] {
            let result = try decide(command, cwd: box.repo, box: box)
            #expect(result.held, "\(command)")
            #expect(request(box)?.sha == side, "\(command)")
            forgetRequest(box)
        }
        _ = try git(["commit", "--allow-empty", "-q", "-m", "third"], in: box.repo, home: box.root)
        let third = try git(["rev-parse", "HEAD"], in: box.repo, home: box.root)
        // The commit before HEAD is `side`, which isn't clear: not HEAD's to ask for.
        let parent = try decide("git push origin HEAD~1:x", cwd: box.repo, box: box)
        #expect(parent.held)
        #expect(parent.reason.contains("isn't the one checked out"))
        #expect(request(box) == nil)
        #expect(third != side)
    }

    @Test(arguments: [
        #"GIT_WORK_TREE="{repo}" git push"#,
        #"GIT_DIR="{repo}/.git" git push"#,
        #"env GIT_DIR="{repo}/.git" git push"#,
    ])
    func aGitDirectoryInFrontOfAPushIsWhereItIsReviewed(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        try clear(box.harnessSha, box: box)
        let result = try decide(filled(command, box), cwd: box.harness, box: box)
        #expect(result.held, "\(result.output) \(result.error)")
        #expect(request(box)?.worktree == box.repo.path)
        #expect(request(box)?.sha == box.sha)
    }

    // MARK: Where a push is reviewed

    /// A folder under the box's repository, created.
    private func subfolder(_ box: Box, _ path: String) throws -> URL {
        let folder = box.repo.appending(path: path, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder
    }

    @Test func aPushFromASubdirectoryIsReviewedAtTheRepositoryTopLevel() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let sub = try subfolder(box, "sub/dir")
        // From the folder itself, after a `cd` into it, and by `git -C`, run
        // from the repository or from elsewhere.
        let calls: [(String, URL)] = [
            ("git push", sub),
            ("cd sub && git push", box.repo),
            (filled(#"cd "{repo}/sub/dir" && git push"#, box), box.harness),
            ("git -C sub push", box.repo),
            (filled(#"git -C "{repo}/sub/dir" push"#, box), box.harness),
            ("env -C sub/dir git push", box.repo),
        ]
        for (command, cwd) in calls {
            forgetRequest(box)
            let result = try decide(command, cwd: cwd, box: box)
            #expect(result.held, "\(command): \(result.output) \(result.error)")
            #expect(request(box)?.worktree == box.repo.path, "\(command)")
            #expect(request(box)?.sha == box.sha, "\(command)")
        }
        // Clear for the repository's HEAD, a push from below it goes.
        try clear(box.sha, box: box)
        #expect(try decide("git push", cwd: sub, box: box).letThrough)
    }

    @Test func aPushFromALinkedWorktreeIsReviewedAtThatWorktree() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let linked = box.root.appending(path: "linked", directoryHint: .isDirectory)
        _ = try git(["worktree", "add", "-q", "-b", "wt", linked.path], in: box.repo, home: box.root)
        _ = try git(["commit", "--allow-empty", "-q", "-m", "on wt"], in: linked, home: box.root)
        let wtSha = try git(["rev-parse", "HEAD"], in: linked, home: box.root)
        let sub = linked.appending(path: "a/b", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: sub, withIntermediateDirectories: true)
        let result = try decide("git push", cwd: sub, box: box)
        #expect(result.held)
        #expect(request(box)?.worktree == linked.path)
        #expect(request(box)?.sha == wtSha)
    }

    @Test func aFolderInsideARepositoryThatIsNotItsRootIsReviewedAtTheRepository() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        // A harness issue's folder: not a repository of its own, so git finds
        // the harness around it.
        let issue = box.harness.appending(path: ".worktrees/some-issue", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: issue, withIntermediateDirectories: true)
        let result = try decide("git push", cwd: issue, box: box)
        #expect(result.held)
        #expect(request(box)?.worktree == box.harness.path)
        #expect(request(box)?.sha == box.harnessSha)
    }

    /// A repository `other` with a folder `pkg`, a folder `fx` that isn't in a
    /// repository, and symlinks `fx/pkglink` and `my repo/sub/pkglink` to
    /// `other/pkg`. Returns `other`'s real path and its commit.
    private func symlinkedFolders(_ box: Box) throws -> (other: URL, sha: String) {
        let other = box.root.appending(path: "other", directoryHint: .isDirectory)
        let pkg = other.appending(path: "pkg/x", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: pkg, withIntermediateDirectories: true)
        _ = try git(["init", "-q"], in: other, home: box.root)
        _ = try git(["commit", "--allow-empty", "-q", "-m", "other"], in: other, home: box.root)
        let fx = box.root.appending(path: "fx", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: fx, withIntermediateDirectories: true)
        try FileManager.default.createSymbolicLink(at: fx.appending(path: "pkglink"), withDestinationURL: other.appending(path: "pkg"))
        _ = try subfolder(box, "sub")
        try FileManager.default.createSymbolicLink(at: box.repo.appending(path: "sub/pkglink"), withDestinationURL: other.appending(path: "pkg"))
        // `realpath`, as git spells a top level: `resolvingSymlinksInPath`
        // would take `/private` off the front of a temporary folder's path.
        let real = realpath(other.path, nil).map { String(cString: $0) } ?? other.path
        return (URL(filePath: real), try git(["rev-parse", "HEAD"], in: other, home: box.root))
    }

    @Test func aPushReachedThroughASymlinkIsReviewedInTheRepositoryItReallyRunsIn() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let linked = try symlinkedFolders(box)
        let fx = box.root.appending(path: "fx", directoryHint: .isDirectory)
        // `my repo` is clear, so a push judged in it would go.
        try clear(box.sha, box: box)
        let calls: [(String, URL)] = [
            ("cd pkglink && git push", fx),
            ("git push", fx.appending(path: "pkglink")),
            ("git push", fx.appending(path: "pkglink/x")),
            ("git push", box.repo.appending(path: "sub/pkglink")),
            ("git -C pkglink/.. push", fx),
            ("git -C pkglink/x/../.. push", fx),
            ("env -C pkglink/.. git push", fx),
            ("cd pkglink/x && git push", fx),
        ]
        for (command, cwd) in calls {
            forgetRequest(box)
            let result = try decide(command, cwd: cwd, box: box)
            #expect(result.held, "\(command) from \(cwd.path): \(result.output) \(result.error)")
            #expect(request(box)?.worktree == linked.other.path, "\(command) from \(cwd.path)")
            #expect(request(box)?.sha == linked.sha, "\(command) from \(cwd.path)")
        }
        // Clear for that repository's commit, they go.
        try clear(linked.sha, box: box)
        for (command, cwd) in calls {
            #expect(try decide(command, cwd: cwd, box: box).letThrough, "\(command) from \(cwd.path)")
        }
    }

    @Test func aSymlinkIsKeptAsReachedWhenItAgreesWithGit() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        // A path to the repository through a symlink to it is spelt as given.
        let alias = box.root.appending(path: "alias")
        try FileManager.default.createSymbolicLink(at: alias, withDestinationURL: box.repo)
        _ = try subfolder(box, "sub")
        for cwd in [alias, alias.appending(path: "sub")] {
            forgetRequest(box)
            #expect(try decide("git push", cwd: cwd, box: box).held)
            #expect(request(box)?.worktree == alias.path, "\(cwd.path)")
            #expect(request(box)?.sha == box.sha)
        }
    }

    @Test(arguments: [".git", ".git/refs"])
    func aPushFromInsideTheGitFolderIsHeldAndNeverTakenForTheWorktree(folder: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let result = try decide("git push", cwd: box.repo.appending(path: folder), box: box)
        #expect(result.held, "\(result.output) \(result.error)")
        #expect(result.reason.contains("couldn't tell which repository"))
        #expect(request(box)?.worktree.hasSuffix(".git") != true)
    }

    @Test func aPushNamingOnlyAnotherClearBranchDoesNotNeedHeadClear() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let first = try git(["rev-parse", "--abbrev-ref", "HEAD"], in: box.repo, home: box.root)
        let linked = box.root.appending(path: "linked", directoryHint: .isDirectory)
        _ = try git(["worktree", "add", "-q", "-b", "wt", linked.path], in: box.repo, home: box.root)
        _ = try git(["commit", "--allow-empty", "-q", "-m", "on wt"], in: linked, home: box.root)
        // The first branch's commit is clear; the worktree's own HEAD is not.
        try clear(box.sha, box: box)
        #expect(try decide("git push origin \(first)", cwd: linked, box: box).letThrough)
        #expect(request(box) == nil)
        // Naming HEAD as well asks for it.
        let both = try decide("git push origin \(first) HEAD", cwd: linked, box: box)
        #expect(both.held)
        #expect(request(box)?.worktree == linked.path)
        // A branch that isn't clear is held with no request.
        forgetRequest(box)
        try FileManager.default.removeItem(at: box.session.appending(path: LocalReviewGate.clearFile))
        let notClear = try decide("git push origin \(first)", cwd: linked, box: box)
        #expect(notClear.held)
        #expect(notClear.reason.contains("isn't the one checked out"))
        #expect(request(box) == nil)
    }

    @Test func aFolderNameWithALineBreakInItIsHeldWithoutARequest() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let folder = box.root.appending(path: "two\nlines", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        _ = try git(["init", "-q"], in: folder, home: box.root)
        _ = try git(["commit", "--allow-empty", "-q", "-m", "x"], in: folder, home: box.root)
        let result = try decide("git push", cwd: folder, box: box)
        #expect(result.held, "\(result.output) \(result.error)")
        #expect(result.reason.contains("line break"))
        #expect(!result.reason.contains("has started"))
        #expect(request(box) == nil)
    }

    @Test func everyCallHeldAtTheSameMomentLeavesItsOwnRequest() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let env = environment(home: box.root)
        let hook = LocalReviewGate.hookCommand(directory: SessionScript.quoted(box.session.path))
        // Twenty hooks running at once, each told it has started a round: each
        // must have a request of its own for Gannin to read.
        var running: [(Process, Pipe)] = []
        for _ in 0..<20 {
            let json = try JSONSerialization.data(withJSONObject: ["tool_name": "Bash", "cwd": box.repo.path, "tool_input": ["command": "git push"]])
            let process = Process(), stdin = Pipe(), stdout = Pipe()
            process.executableURL = URL(filePath: "/bin/bash")
            process.arguments = ["-c", hook]
            process.environment = env
            process.standardInput = stdin
            process.standardOutput = stdout
            process.standardError = FileHandle.nullDevice
            try process.run()
            stdin.fileHandleForWriting.write(json)
            try stdin.fileHandleForWriting.close()
            running.append((process, stdout))
        }
        var started = 0
        for (process, stdout) in running {
            let output = String(decoding: stdout.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
            process.waitUntilExit()
            if output.contains("has started") { started += 1 }
        }
        #expect(started == 20)
        let found = requests(box)
        #expect(found.count == 20)
        #expect(Set(found.map(\.token)).count == 20)
        #expect(found.allSatisfy { $0.sha == box.sha && $0.worktree == box.repo.path })
    }

    @Test func aRequestIsNotReadUntilItIsWhole() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        #expect(try decide("git push", cwd: box.repo, box: box).held)
        // The hook writes under a name starting with a dot and moves the file
        // to its own name: none of the first is left behind, and the second is
        // named by the token on its first line.
        let folder = box.session.appending(path: LocalReviewGate.requestsFolder)
        let names = try FileManager.default.contentsOfDirectory(atPath: folder.path)
        #expect(names.count == 1)
        #expect(!(names.first ?? ".").hasPrefix("."))
        #expect(names.first == request(box)?.token)
    }

    @Test func everyPushInACallNeedsItsCommitClear() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let both = filled(#"git -C "{repo}" push && git -C "{harness}" push"#, box)
        #expect(try decide(both, cwd: box.root, box: box).held)
        #expect(request(box)?.sha == box.sha)

        try clear(box.sha, box: box)
        forgetRequest(box)
        #expect(try decide(both, cwd: box.root, box: box).held)
        #expect(request(box)?.sha == box.harnessSha)
        #expect(request(box)?.worktree == box.harness.path)

        try clear(box.harnessSha, box: box)
        forgetRequest(box)
        #expect(try decide(both, cwd: box.root, box: box).letThrough)
        #expect(request(box) == nil)
    }

    @Test func aPushItCantPlaceIsHeld() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        // Where the call runs isn't clear yet: that commit is reviewed.
        let unknown = try decide(#"git -C "$PROJECT" push"#, cwd: box.harness, box: box)
        #expect(unknown.held)
        #expect(unknown.reason.contains("couldn't tell which repository"))
        #expect(request(box)?.sha == box.harnessSha)

        // Once it is, the push is still held, with nothing to review.
        try clear(box.harnessSha, box: box)
        forgetRequest(box)
        let afterClear = try decide(#"git -C "$PROJECT" push"#, cwd: box.harness, box: box)
        #expect(afterClear.held)
        #expect(afterClear.reason.contains("plain git push"))
        #expect(request(box) == nil)

        for command in [#"git -C "$PROJECT" push"#, "git -C /nonexistent/folder push", "cd - && git push", "git --git-dir=.git push", #"echo "unclosed && git push"#] {
            let result = try decide(command, cwd: box.root, box: box)
            #expect(result.held, "\(command): \(result.output) \(result.error)")
            #expect(request(box) == nil)
        }
    }

    @Test func eachCommitNeedsItsOwnClearance() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        try clear(box.sha, box: box)
        _ = try git(["commit", "--allow-empty", "-q", "-m", "two"], in: box.repo, home: box.root)
        let second = try git(["rev-parse", "HEAD"], in: box.repo, home: box.root)
        #expect(second != box.sha)
        #expect(try decide("git push", cwd: box.repo, box: box).held)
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

    @Test func escapedSlashesInTheCallAreRead() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let result = try decide(filled(#"cd "{repo}" && git push"#, box), cwd: box.harness, box: box, escapingSlashes: true)
        #expect(result.held)
        #expect(request(box)?.worktree == box.repo.path)
    }

    @Test(arguments: [
        "env -S git push",
        "env -S 'git' push",
        "env -S 'git push'",
        "env -Sgit push",
        "env -iS 'git push'",
        "env -iS git push",
        "env -i -S git push",
        "env --split-string='git push'",
        "env --split-string git push",
        "env -S 'env -S git' push",
        "env -C sub -S git push",
        "/usr/bin/env -S git -C . push",
    ])
    func aPushRunThroughEnvSplitStringIsHeld(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        _ = try subfolder(box, "sub")
        let result = try decide(command, cwd: box.repo, box: box)
        #expect(result.held, "\(command): \(result.output) \(result.error)")
        #expect(request(box)?.sha == box.sha, "\(command)")
        try clear(box.sha, box: box)
        #expect(try decide(command, cwd: box.repo, box: box).letThrough, "\(command)")
    }

    @Test(arguments: [
        "env -S 'git push --dry-run'",
        "env -S git push --dry-run",
        "env -S git status",
        "env -S 'echo git push'",
        "env -uS ls",
    ])
    func envSplitStringThatDoesNotPushIsLetThrough(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        #expect(try decide(command, cwd: box.repo, box: box).letThrough, "\(command)")
    }

    @Test(arguments: [
        #"eval "cd ../harness"; git push"#,
        "eval cd ../harness && git push",
        "eval 'cd ../harness' ; git push",
        "eval cd ../harness; git push",
    ])
    func aCdInsideEvalChangesWhereTheNextPushRuns(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        // `my repo` is clear; `harness`, where the push runs, is not.
        try clear(box.sha, box: box)
        let result = try decide(command, cwd: box.repo, box: box)
        #expect(result.held, "\(command): \(result.output) \(result.error)")
        #expect(request(box)?.worktree == box.harness.path, "\(command)")
        #expect(request(box)?.sha == box.harnessSha, "\(command)")
    }

    @Test func aCdInsideASubshellOrBashCStillEndsWithIt() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        try clear(box.sha, box: box)
        for command in ["(cd ../harness); git push", "bash -c 'cd ../harness'; git push", #"eval "(cd ../harness)"; git push"#] {
            #expect(try decide(command, cwd: box.repo, box: box).letThrough, "\(command)")
        }
        // And a push inside the eval is still read.
        #expect(try decide(#"eval "git push""#, cwd: box.harness, box: box).held)
    }

    @Test func optionsBundledWithOTakeItsValueAsGitDoes() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        // `-o` takes the rest of the word, or the next word, as its value:
        // `--dry-run` there is a push option and the push goes ahead.
        for command in ["git push -uo --dry-run", "git push -fo --help", "git push -uo ci.skip", "git push -uoci.skip"] {
            forgetRequest(box)
            let result = try decide(command, cwd: box.repo, box: box)
            #expect(result.held, "\(command): \(result.output) \(result.error)")
            #expect(request(box)?.sha == box.sha, "\(command)")
        }
        // Dry runs and deletions ahead of the `o` are still read as such.
        try clear(box.sha, box: box)
        for command in ["git push -nuo x", "git push -n", "git push -nv", "git push -do x origin side", "git push -ho x"] {
            #expect(try decide(command, cwd: box.repo, box: box).letThrough, "\(command)")
        }
        // The value of `-o` isn't the remote: with `origin/HEAD` naming a
        // commit that isn't clear, `origin` is still the remote and not a
        // refspec for that commit.
        let side = try sideBranch(box)
        _ = try git(["update-ref", "refs/remotes/origin/HEAD", side], in: box.repo, home: box.root)
        let result = try decide("git push -uo ci.skip origin HEAD", cwd: box.repo, box: box)
        #expect(result.letThrough, "\(result.output) \(result.error)")
    }

    @Test func aCallPastALimitIsHeldQuicklyAndSaysWhich() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let bs = "\\"
        // The pushes are counted before git runs for any of them, so a call of
        // thousands is held at once.
        let manyPushes = String(repeating: "git push;", count: 2_000)
        let arithmetic = "echo " + String(repeating: "((", count: 900) + String(repeating: "0123456789", count: 5_000) + "; git push"
        let unclosed = "echo " + String(repeating: "$(( ", count: 8_000) + "\ngit push"
        let manySubstitutions = "echo " + String(repeating: "$(:)", count: 1_001) + "; git push"
        let manyCommands = String(repeating: "echo x; ", count: 3_001) + "git push"
        let manyWords = "echo " + String(repeating: "A ", count: 4_100) + "; git push"
        let manyRefs = "git push origin " + (0..<21).map { "b\($0)" }.joined(separator: " ")
        let manyEscapes = "echo " + String(repeating: bs + "a", count: 6_000) + "; git push"
        #expect(manyEscapes.contains(bs + "a"))
        let tooBig = "echo " + String(repeating: "a", count: 410_000)
        for (name, command, reason) in [
            ("pushes", manyPushes, "more than 10 pushes"),
            ("$((", unclosed, "more than 1000 command substitutions"),
            ("1001 substitutions", manySubstitutions, "more than 1000 command substitutions"),
            ("commands", manyCommands, "more than 3000 commands"),
            ("words", manyWords, "too large or too tangled"),
            ("escapes", manyEscapes, "too large or too tangled"),
            ("refspecs", manyRefs, "more than 20 branches"),
            ("bytes", tooBig, "larger than"),
        ] {
            let start = Date()
            let result = try decide(command, cwd: box.repo, box: box)
            #expect(result.held, "\(name): \(result.output) \(result.error)")
            #expect(result.reason.contains(reason), "\(name): \(result.reason)")
            #expect(request(box) == nil, "\(name)")
            // The hook has 60 seconds; the limits keep a call well inside them.
            #expect(Date().timeIntervalSince(start) < 20, "\(name) took \(Date().timeIntervalSince(start)) seconds")
        }
        // Just inside the limits, a call is read, whatever its shape.
        let big = "echo " + String(repeating: "a", count: 380_000) + "; git push"
        let moreEscapes = "echo " + String(repeating: bs + "a", count: 4_900) + "; git push"
        let thousand = "echo " + String(repeating: "$(:)", count: 1_000) + "; git push"
        let tenPushes = String(repeating: "git push;", count: 10)
        let manyRefsOk = "git push origin " + (0..<20).map { "b\($0)" }.joined(separator: " ")
        // `é` as 60,000 JSON escapes: its bytes in the command are read as a word.
        let accents = rawCall(command: "echo " + String(repeating: bs + "u00e9", count: 60_000) + "; git push", cwd: box.repo.path)
        #expect(accents.count > 360_000)
        for (name, result) in [
            ("word", try decide(big, cwd: box.repo, box: box)),
            ("escapes", try decide(moreEscapes, cwd: box.repo, box: box)),
            ("1000 substitutions", try decide(thousand, cwd: box.repo, box: box)),
            ("ten pushes", try decide(tenPushes, cwd: box.repo, box: box)),
            ("20 refspecs", try decide(manyRefsOk, cwd: box.repo, box: box)),
            ("accents", try decide(json: accents, box: box)),
            ("arithmetic", try decide(arithmetic, cwd: box.repo, box: box)),
        ] {
            #expect(result.held && result.reason.contains("has started"), "\(name): \(result.output) \(result.error)")
        }
    }

    /// The `time` the hook takes on a call, for the shapes that cost the most.
    @Test func theCostliestCallsThatAreReadStayFarInsideTheHooksTimeout() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let big = "echo " + String(repeating: "a", count: 390_000) + "; git push"
        let words = "echo " + String(repeating: "A ", count: 3_900) + "; git push"
        let heredoc = "cat <<-EOF\n" + String(repeating: "\tline $x\n", count: 20_000) + "\tEOF\ngit push"
        let heredocSubs = "cat <<EOF\n" + (0..<999).map { "$(echo \($0))" }.joined(separator: "\n") + "\nEOF\ngit push"
        let commits = (0..<2_990).map { "git -C /tmp/d\($0) commit -qm x;" }.joined(separator: " ") + " git push"
        for (name, command) in [("word", big), ("words", words), ("<<- heredoc", heredoc), ("heredoc substitutions", heredocSubs), ("commits", commits)] {
            let start = Date()
            let result = try decide(command, cwd: box.repo, box: box)
            #expect(result.held, "\(name): \(result.output) \(result.error)")
            #expect(Date().timeIntervalSince(start) < 30, "\(name) took \(Date().timeIntervalSince(start)) seconds")
        }
    }

    // MARK: Substitutions in the middle of a command

    @Test(arguments: [
        "git -C $(git rev-parse --show-toplevel) push",
        "git -C `git rev-parse --show-toplevel` push",
        "git -C $(pwd) push origin main",
        "git -C $(git rev-parse --show-toplevel)/../other push",
        "git -C \"$(pwd)\" push",
        "git -C \"`pwd`\" push",
        "git -C \"$(pwd)/../other\" push",
        "git -C $(dirname $(pwd)) push",
        "git -C \"$(dirname \"$(pwd)\")\" push",
        "git -C $(cd .. && pwd) push",
        "env -C $(pwd)/../other git push",
        "env -C `pwd`/../other git push",
        // The command word or git's subcommand is a substitution.
        "$(which git) push",
        "\"$(which git)\" push",
        "`which git` push",
        "git $(echo push)",
        "git `echo push` origin",
    ])
    func aDirectoryOrCommandMadeByASubstitutionHoldsThePush(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let result = try decide(command, cwd: box.repo, box: box)
        #expect(result.held, "\(command): \(result.output) \(result.error)")
        #expect(result.reason.contains("couldn't tell which repository"), "\(command): \(result.reason)")
    }

    @Test(arguments: [
        "git -c x=$(echo y) push",
        "git -c x=`echo y` push",
        "git -c x=\"$(echo y)\" push",
        "gh -R $(gh repo view --json nameWithOwner -q .nameWithOwner) pr create --fill",
        "gh -R \"$(gh repo view --json nameWithOwner -q .nameWithOwner)\" pr create --fill",
        "git push --push-option=$(whoami)",
        "git push -o $(whoami)",
    ])
    func aSubstitutionInTheMiddleOfAPushKeepsTheCommandWhole(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let result = try decide(command, cwd: box.repo, box: box)
        #expect(result.held, "\(command): \(result.output) \(result.error)")
        #expect(request(box)?.sha == box.sha, "\(command): \(result.reason)")
    }

    @Test(arguments: [
        "git push $(git commit -qm x) origin",
        "git push `git commit -qm x` origin",
        "git push \"$(git commit -qm x)\" origin",
        "git push origin $(git commit -qm x)",
    ])
    func aCommitInASubstitutionBeforeThePushIsSeen(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        try clear(box.sha, box: box)
        let result = try decide(command, cwd: box.repo, box: box)
        #expect(result.held, "\(command): \(result.output) \(result.error)")
        #expect(result.reason.contains("commits"), "\(command): \(result.reason)")
        #expect(request(box) == nil)
    }

    @Test(arguments: [
        "git push $(git remote) side",
        "git push `git remote` side",
        "git push \"$(git remote)\" side",
        "git push \"`git remote`\" side",
        "git push $(git remote)  side",
    ])
    func aBranchNamedAfterASubstitutionIsJudgedLikeAnyOther(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        _ = try sideBranch(box)
        try clear(box.sha, box: box)
        let result = try decide(command, cwd: box.repo, box: box)
        #expect(result.held, "\(command): \(result.output) \(result.error)")
        #expect(result.reason.contains("isn't the one checked out"), "\(command): \(result.reason)")
    }

    @Test func aSubstitutionAfterARedirectIsPartOfItsTarget() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        try clear(box.sha, box: box)
        // The substitution is the redirect's file, not a word of the command:
        // `git push` is still the push it is, and clear.
        #expect(try decide("git push > $(echo out) origin 2>&1", cwd: box.repo, box: box).letThrough)
        #expect(try decide("echo hi > $(echo out) && ls", cwd: box.repo, box: box).letThrough)
    }

    // MARK: Scripts of several lines

    @Test(arguments: [
        "bash -c 'echo hi\ngit push'",
        "bash -c '\n  set -e\n  git push\n'",
        "sh -c \"npm test\ngit push origin main\"",
        "eval 'echo start\ngit push'",
        "env -S 'echo x\ngit push'",
        "bash -c 'cat <<EOF\nhello\nEOF\ngit push'",
        "bash -c 'cat <<EOF\n$(echo hi)\nEOF\ngit push'",
        "bash -c 'if true; then\n  git push\nfi'",
        "zsh -c \"echo a\necho b\ngit push\"",
    ])
    func aPushOnALaterLineOfAQuotedScriptIsHeld(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let result = try decide(command, cwd: box.repo, box: box)
        #expect(result.held, "\(command): \(result.output) \(result.error)")
        #expect(request(box)?.sha == box.sha, "\(command): \(result.reason)")
    }

    @Test func aCommitOrACdOnAnEarlierLineOfAQuotedScriptIsSeenBeforeThePush() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        try clear(box.sha, box: box)
        for command in ["bash -c 'git commit -qm x\ngit push'", "eval 'git commit -qm x\ngit push'", "sh -c \"git commit -qm x\ngit push\""] {
            let result = try decide(command, cwd: box.repo, box: box)
            #expect(result.held, "\(command): \(result.output) \(result.error)")
            #expect(result.reason.contains("commits"), "\(command): \(result.reason)")
        }
        // A `cd` on an earlier line moves the push to the other repository.
        for command in ["eval 'cd {harness}\ngit push'", "bash -c 'cd {harness}\ngit push'", "env -S 'cd {harness}\ngit push'"] {
            forgetRequest(box)
            let result = try decide(filled(command, box), cwd: box.repo, box: box)
            #expect(result.held, "\(command): \(result.output) \(result.error)")
            #expect(request(box)?.worktree == box.harness.path, "\(command): \(result.reason)")
        }
        // A script of several lines with no push in it is let through.
        #expect(try decide("bash -c 'echo a\necho b\n'", cwd: box.repo, box: box).letThrough)
        #expect(try decide("eval 'echo a\ngit status'", cwd: box.repo, box: box).letThrough)
    }

    // MARK: Smaller shapes

    @Test(arguments: [
        "timeout --signal KILL 60 git push",
        "timeout --kill-after 5 60 git push",
        "timeout --signal=KILL 60 git push",
        "nice --adjustment 5 git push",
        "nice --adjustment=5 git push",
        "gh pr ready 123",
    ])
    func aWrapperOptionWithItsValueInAnotherWordIsSkipped(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let result = try decide(command, cwd: box.repo, box: box)
        #expect(result.held, "\(command): \(result.output) \(result.error)")
        #expect(request(box)?.sha == box.sha, "\(command): \(result.reason)")
    }

    @Test(arguments: [
        "export GIT_DIR={harness}/.git; git push",
        "export GIT_WORK_TREE={harness}; git push",
        "GIT_DIR={harness}/.git; git push",
        "declare -x GIT_DIR={harness}/.git; git push",
        "export GIT_DIR={harness}/.git && git push origin main",
    ])
    func aGitDirectoryExportedEarlierMovesThePushToAnUnknownRepository(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        try clear(box.sha, box: box)
        let result = try decide(filled(command, box), cwd: box.repo, box: box)
        #expect(result.held, "\(command): \(result.output) \(result.error)")
        #expect(result.reason.contains("couldn't tell which repository"), "\(command): \(result.reason)")
    }

    @Test func aDollarSignInSingleQuotesOrEscapedIsPartOfTheFolderName() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let folder = box.root.appending(path: "dollar$x", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        _ = try git(["init", "-q"], in: folder, home: box.root)
        _ = try git(["commit", "--allow-empty", "-q", "-m", "x"], in: folder, home: box.root)
        let sha = try git(["rev-parse", "HEAD"], in: folder, home: box.root)
        for command in ["cd 'dollar$x' && git push", "cd \"dollar\\$x\" && git push", "cd dollar\\$x && git push", "git -C 'dollar$x' push", "bash -c \"cd 'dollar\\$x' && git push\""] {
            forgetRequest(box)
            let result = try decide(command, cwd: box.root, box: box)
            #expect(result.held, "\(command): \(result.output) \(result.error)")
            #expect(result.reason.contains("has started"), "\(command): \(result.reason)")
            #expect(request(box)?.worktree == folder.path, "\(command)")
            #expect(request(box)?.sha == sha, "\(command)")
        }
        // An unquoted `$x` is a variable, whose value isn't known.
        let unquoted = try decide("cd dollar$x && git push", cwd: box.root, box: box)
        #expect(unquoted.reason.contains("couldn't tell which repository"), "\(unquoted.reason)")
    }

    @Test func aBranchSubstitutionIsReadWhereItRunsNotWhereThePushDoes() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        // The harness is on a branch of its own with a commit, and clear.
        _ = try git(["checkout", "-q", "-b", "other"], in: box.harness, home: box.root)
        _ = try git(["commit", "--allow-empty", "-q", "-m", "other"], in: box.harness, home: box.root)
        let harnessHead = try git(["rev-parse", "HEAD"], in: box.harness, home: box.root)
        try clear(harnessHead, box: box)
        // `$(git branch --show-current)` runs in the repo (the call's directory),
        // so it names the repo's branch, which isn't the harness's checked out one.
        let held = try decide(filled("git -C {harness} push origin $(git branch --show-current)", box), cwd: box.repo, box: box)
        #expect(held.held, "\(held.output) \(held.error)")
        #expect(held.reason.contains("isn't the one checked out"), "\(held.reason)")
        // Run in the harness, it names the harness's own branch, which is clear.
        #expect(try decide("git push origin $(git branch --show-current)", cwd: box.harness, box: box).letThrough)
    }

    @Test func aGlobInThePushIsNotExpandedAgainstTheHooksFolder() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        try clear(box.sha, box: box)
        // `'*'` names every branch. If the hook expanded it against the files
        // in its own working directory it would be a file's name.
        let files = box.root.appending(path: "files", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: files, withIntermediateDirectories: true)
        try "x".write(to: files.appending(path: "a.txt"), atomically: true, encoding: .utf8)
        let result = try decide("git push origin '*'", cwd: box.repo, box: box, runningIn: files)
        #expect(result.held, "\(result.output) \(result.error)")
        #expect(result.reason.contains("isn't the one checked out"), "\(result.reason)")
    }

    @Test func aPushFromInsideTheGitFolderIsHeldAsOneItCantPlace() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        for command in ["git push", "cd .git && git push", "git -C .git push"] {
            let result = try decide(command, cwd: command == "git push" ? box.repo.appending(path: ".git") : box.repo, box: box)
            #expect(result.held, "\(command): \(result.output) \(result.error)")
            #expect(result.reason.contains("couldn't tell which repository"), "\(command): \(result.reason)")
        }
        // A bare repository has no worktree either.
        let bare = box.root.appending(path: "bare.git", directoryHint: .isDirectory)
        _ = try git(["init", "-q", "--bare", bare.path], in: box.root, home: box.root)
        let result = try decide("git push", cwd: bare, box: box)
        #expect(result.held && result.reason.contains("couldn't tell which repository"), "\(result.reason)")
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

    @Test func aPushIsBlockedWithoutAWorkingGit() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        // Every tool the hook uses but git: bash, base64, sed, awk, mkdir, mv,
        // rm and date.
        let bin = box.root.appending(path: "bin")
        try FileManager.default.createDirectory(at: bin, withIntermediateDirectories: true)
        for tool in ["/bin/bash", "/usr/bin/base64", "/usr/bin/sed", "/usr/bin/awk", "/bin/mkdir", "/bin/mv", "/bin/rm", "/bin/date"] {
            try FileManager.default.createSymbolicLink(at: bin.appending(path: URL(filePath: tool).lastPathComponent), withDestinationURL: URL(filePath: tool))
        }
        let noGit = ["PATH": bin.path, "HOME": box.root.path]
        let missing = try decide("git push", cwd: box.repo, box: box, environment: noGit)
        #expect(missing.status == 2)
        #expect(missing.error.contains("needs git"))
        // Only the script's own message, not the wrapper's as well.
        #expect(!missing.error.contains("couldn't run here"))
        // A call that can't push doesn't need git.
        #expect(try decide("ls", cwd: box.repo, box: box, environment: noGit).letThrough)

        let stub = bin.appending(path: "git")
        try "#!/bin/sh\nexit 1\n".write(to: stub, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: stub.path)
        let failing = try decide("git push", cwd: box.repo, box: box, environment: noGit)
        #expect(failing.status == 2)
        #expect(failing.error.contains("couldn't run git"))
        #expect(!failing.error.contains("couldn't run here"))
    }

    @Test func aRequestItCantWriteHoldsThePushAndSaysWhy() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        // A session folder inside a file can't be made, whoever runs this.
        let file = box.root.appending(path: "a-file")
        try "x".write(to: file, atomically: true, encoding: .utf8)
        let result = try decide("git push", cwd: box.repo, box: box, session: file.appending(path: "session"))
        #expect(result.held)
        #expect(result.reason.contains("couldn't start"))
        #expect(!result.reason.contains("has started"))
    }

    @Test(arguments: [
        "",
        "hello",
        "{",
        #"{"cwd":"/tmp","tool_input":{"command":"git push"}}"#,
        #"{"tool_name":"Bash","cwd":"/tmp","tool_input":{}}"#,
    ])
    func aCallItCantReadIsBlocked(json: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let result = try decide(json: Data(json.utf8), box: box)
        #expect(result.status == 2)
        #expect(result.error.contains("couldn't read"))
        #expect(request(box) == nil)
    }

    @Test func aCallForAnotherToolIsLetThroughWhateverItsInputLooksLike() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        #expect(try decide(json: Data(#"{"tool_name":"Read","tool_input":{"file_path":"/tmp/x"}}"#.utf8), box: box).letThrough)
    }

    @Test func theCommandIsTheFirstOneInToolInputWhateverElseIsInTheCall() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        // A `command` key before it, after it and inside a string, none of them the call's.
        let json = #"{"x":{"command":"ls"},"tool_name":"Bash","cwd":"\#(box.repo.path)","tool_input":{"description":"a \"command\":\"ls\"","command":"git push"},"y":{"command":"ls"}}"#
        let result = try decide(json: Data(json.utf8), box: box)
        #expect(result.held, "\(result.output) \(result.error)")
        #expect(request(box)?.sha == box.sha)
    }

    @Test func aCallWrittenOverSeveralLinesIsRead() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let result = try decide("git push", cwd: box.repo, box: box, pretty: true)
        #expect(result.held, "\(result.output) \(result.error)")
        #expect(request(box)?.sha == box.sha)
    }

    @Test func aCommandWithBytesThatAreNotUTF8IsStillRead() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        var json = Data(#"{"tool_name":"Bash","cwd":"\#(box.repo.path)","tool_input":{"command":"echo "#.utf8)
        json.append(contentsOf: [0xFF, 0xFE])
        json.append(Data(#" && git push"}}"#.utf8))
        // Run in a UTF-8 locale, where awk and sed fail on a line that isn't valid UTF-8.
        let utf8 = environment(home: box.root).merging(["LC_ALL": "en_US.UTF-8", "LANG": "en_US.UTF-8"]) { $1 }
        let result = try decide(json: json, box: box, environment: utf8)
        // Held with a round started, not blocked because the call couldn't be
        // read (without `LC_ALL=C` awk fails on the bytes and the hook exits 2),
        // and not held as a push it couldn't place.
        #expect(result.held, "\(result.output) \(result.error)")
        #expect(result.reason.contains("has started"), "\(result.reason)")
        #expect(!result.reason.contains("couldn't tell"))
        #expect(request(box)?.sha == box.sha)
    }

    /// The call's JSON with `command` and `cwd` as the JSON text given, so
    /// escapes in them are sent as they are written here.
    private func rawCall(command: String, cwd: String) -> Data {
        Data(("{\"tool_name\":\"Bash\",\"cwd\":\"" + cwd + "\",\"tool_input\":{\"command\":\"" + command + "\"}}").utf8)
    }

    @Test func aUnicodeEscapeIsReadAsTheCharacterItNames() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let bs = "\\"  // One backslash: these escapes must reach the hook as escapes.
        // A newline, and escapes of the printable letters of `push`, as a JSON
        // writer that escapes more than Claude Code does would send them.
        let commands = ["echo hi\(bs)u000agit push", "git \(bs)u0070\(bs)u0075\(bs)u0073\(bs)u0068", "git push\(bs)u0026\(bs)u0026 ls", "git push\(bs)u003b ls"]
        for command in commands {
            #expect(command.contains(bs + "u00"))
            forgetRequest(box)
            let result = try decide(json: rawCall(command: command, cwd: box.repo.path), box: box)
            #expect(result.held, "\(command): \(result.output) \(result.error)")
            #expect(request(box)?.sha == box.sha, "\(command)")
        }
        // Escapes that aren't a push are left alone.
        #expect(try decide(json: rawCall(command: "echo \(bs)u0067it \(bs)u0070ush", cwd: box.repo.path), box: box).letThrough)
    }

    @Test func aFolderWithNonASCIICharactersInItsNameIsFoundWhenTheyAreEscaped() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let bs = "\\"
        // `é` (one escape), and an emoji outside the basic plane, which JSON
        // writes as a surrogate pair.
        for (name, escaped) in [("caf\u{e9}", "caf\(bs)u00e9"), ("smile\u{1F600}", "smile\(bs)ud83d\(bs)ude00"), ("caf\u{e9}2", "caf\(bs)u00E9\(bs)u0032")] {
            let folder = box.root.appending(path: name, directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            _ = try git(["init", "-q"], in: folder, home: box.root)
            _ = try git(["commit", "--allow-empty", "-q", "-m", name], in: folder, home: box.root)
            let sha = try git(["rev-parse", "HEAD"], in: folder, home: box.root)
            let parent = box.root.path.replacingOccurrences(of: "\\", with: "\(bs)\(bs)")
            // As the cwd, and as a `cd` in the command.
            for (command, cwd) in [("git push", parent + "/" + escaped), ("cd \(escaped) && git push", parent)] {
                forgetRequest(box)
                let result = try decide(json: rawCall(command: command, cwd: cwd), box: box)
                #expect(result.held, "\(command) in \(cwd): \(result.output) \(result.error)")
                #expect(result.reason.contains("has started"), "\(command): \(result.reason)")
                #expect(request(box)?.worktree == folder.path, "\(command)")
                #expect(request(box)?.sha == sha, "\(command)")
            }
        }
    }

    @Test func aLoneSurrogateIsNotTakenForACharacter() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let bs = "\\"
        // It becomes a space and doesn't stop the push after it being read.
        let result = try decide(json: rawCall(command: "echo a\(bs)ud83d b; git push", cwd: box.repo.path), box: box)
        #expect(result.held, "\(result.output) \(result.error)")
        #expect(request(box)?.sha == box.sha)
    }

    @Test func aVeryLongCommandIsReadInSecondsNotMinutes() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let line = "line of text number with some padding to make it longer\n"
        let heredoc = "cat > f <<EOF\n" + String(repeating: line, count: 6000) + "EOF\ngit push"
        let quoted = "echo '" + String(repeating: "line of text with some padding  ", count: 10_000) + "'; git push"
        let words = "echo " + String(repeating: "word ", count: 3_900) + "\ngit push"
        for command in [heredoc, quoted, words] {
            forgetRequest(box)
            let start = Date()
            let result = try decide(command, cwd: box.repo, box: box)
            #expect(result.held, "\(result.output) \(result.error)")
            #expect(request(box)?.sha == box.sha)
            // Well over what reading one takes, so only a cost that grows with
            // the square of the length can fail it.
            #expect(Date().timeIntervalSince(start) < 20, "\(command.count) characters took \(Date().timeIntervalSince(start)) seconds")
        }
    }

    @Test func aWorkingDirectoryWithADollarSignOrABacktickInItsNameCanStillPush() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        for name in ["dollar$HOME", "tick`x`"] {
            let folder = box.root.appending(path: name)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            _ = try git(["init", "-q"], in: folder, home: box.root)
            _ = try git(["commit", "--allow-empty", "-q", "-m", name], in: folder, home: box.root)
            let sha = try git(["rev-parse", "HEAD"], in: folder, home: box.root)
            forgetRequest(box)
            // Held and asked for a round there, rather than not placed.
            let result = try decide("git push", cwd: folder, box: box)
            #expect(result.held, "\(name)")
            #expect(result.reason.contains("has started"), "\(name): \(result.reason)")
            #expect(request(box)?.worktree == folder.path, "\(name)")
            #expect(request(box)?.sha == sha, "\(name)")
            // Once clear it goes.
            try clear(sha, box: box)
            #expect(try decide("git push", cwd: folder, box: box).letThrough, "\(name)")
        }
    }

    // MARK: The request file and the setting

    @Test func aRequestIsReadFromItsFirstThreeLines() {
        #expect(LocalReviewGate.request(from: "123-4\n/work/tree\nabc123\n") == LocalReviewGate.Request(token: "123-4", worktree: "/work/tree", sha: "abc123"))
        #expect(LocalReviewGate.request(from: " 123-4 \n /work/tree \n abc123 ") == LocalReviewGate.Request(token: "123-4", worktree: "/work/tree", sha: "abc123"))
        #expect(LocalReviewGate.request(from: "123-4\n/work/tree\nabc123\nmore") == LocalReviewGate.Request(token: "123-4", worktree: "/work/tree", sha: "abc123"))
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
        // A timed-out hook or one that exits with an unexpected code would
        // otherwise let the call through.
        let hook = try #require(on.first { $0["matcher"] as? String == LocalReviewGate.matcher }?["hooks"] as? [[String: Any]])
        #expect(hook.first?["onFailure"] as? String == "block")
        #expect(hook.first?["timeout"] as? Int == LocalReviewGate.timeoutSeconds)
        // Beside the rules' hook and the state hooks, not instead of them.
        let both = try preToolUse(AgentProviders.claudeCode.settings(directory: "/tmp/s", isRemote: true, rules: "the-rules", gate: "the-gate"))
        #expect(commands(both, matcher: SessionRules.matcher) == ["the-rules"])
        #expect(commands(both, matcher: LocalReviewGate.matcher) == ["the-gate"])
        #expect(both.count == off.count + 2)
    }
}
