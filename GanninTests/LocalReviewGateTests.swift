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
    private func decide(_ command: String, tool: String = "Bash", cwd: URL, box: Box, session: URL? = nil, escapingSlashes: Bool = false, pretty: Bool = false, environment: [String: String]? = nil) throws -> Outcome {
        let input: [String: Any] = ["session_id": "s", "cwd": cwd.path, "hook_event_name": "PreToolUse", "tool_name": tool, "tool_input": ["command": command, "description": "d"]]
        var options: JSONSerialization.WritingOptions = escapingSlashes ? [] : [.withoutEscapingSlashes]
        if pretty { options.insert(.prettyPrinted) }
        let json = String(decoding: try JSONSerialization.data(withJSONObject: input, options: options), as: UTF8.self)
        return try decide(json: Data(json.utf8), box: box, session: session, environment: environment)
    }

    /// Runs the hook on JSON as it is, bytes and all.
    private func decide(json: Data, box: Box, session: URL? = nil, environment: [String: String]? = nil) throws -> Outcome {
        let hook = LocalReviewGate.hookCommand(directory: SessionScript.quoted((session ?? box.session).path))
        let result = try run("/bin/bash", ["-c", hook], inputData: json, environment: environment ?? self.environment(home: box.root))
        return Outcome(status: result.status, output: result.output, error: result.error)
    }

    private func request(_ box: Box) -> LocalReviewGate.Request? {
        (try? String(contentsOf: box.session.appending(path: LocalReviewGate.requestFile), encoding: .utf8)).flatMap(LocalReviewGate.request(from:))
    }

    private func forgetRequest(_ box: Box) {
        try? FileManager.default.removeItem(at: box.session.appending(path: LocalReviewGate.requestFile))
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
        #expect(try FileManager.default.contentsOfDirectory(atPath: box.session.path) == [LocalReviewGate.requestFile])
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
        "git push origin $(git rev-parse side):side",
        "git push origin `git rev-parse side`:side",
        #"git push origin "$(git rev-parse side):side""#,
    ])
    func aRefspecThatNamesEveryBranchOrIsBuiltByACommandIsHeldLikeAll(command: String) throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        _ = try sideBranch(box)
        try clear(box.sha, box: box)
        let result = try decide(command, cwd: box.repo, box: box)
        #expect(result.held, "\(command): \(result.output) \(result.error)")
        #expect(result.reason.contains("isn't the one checked out"), "\(command)")
        #expect(request(box) == nil)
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

    @Test func aRequestReplacedByAnotherCallIsNotReportedAsStarted() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        // An `mv` that, once it has moved the request into place, has another
        // call's request replace it, as a second hook writing at the same time would.
        let bin = box.root.appending(path: "bin")
        try FileManager.default.createDirectory(at: bin, withIntermediateDirectories: true)
        let stub = bin.appending(path: "mv")
        try "#!/bin/sh\n/bin/mv \"$@\" || exit 1\nprintf 'other\\n/elsewhere\\nabc\\n' > '\(box.session.path)/gate-request'\n".write(to: stub, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: stub.path)
        let racing = environment(home: box.root).merging(["PATH": bin.path + ":" + (ProcessInfo.processInfo.environment["PATH"] ?? "/usr/bin:/bin")]) { $1 }
        let result = try decide("git push", cwd: box.repo, box: box, environment: racing)
        #expect(result.held, "\(result.output) \(result.error)")
        #expect(result.reason.contains("same moment"))
        #expect(!result.reason.contains("has started"))
        // The one that is on file is the other call's, not this one's.
        #expect(request(box)?.token == "other")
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
        // Every tool the hook uses but git.
        let bin = box.root.appending(path: "bin")
        try FileManager.default.createDirectory(at: bin, withIntermediateDirectories: true)
        for tool in ["/bin/bash", "/usr/bin/base64", "/usr/bin/sed", "/usr/bin/awk", "/bin/mkdir", "/bin/mv", "/bin/date"] {
            try FileManager.default.createSymbolicLink(at: bin.appending(path: URL(filePath: tool).lastPathComponent), withDestinationURL: URL(filePath: tool))
        }
        let noGit = ["PATH": bin.path, "HOME": box.root.path]
        let missing = try decide("git push", cwd: box.repo, box: box, environment: noGit)
        #expect(missing.status == 2)
        #expect(missing.error.contains("needs git"))
        // A call that can't push doesn't need git.
        #expect(try decide("ls", cwd: box.repo, box: box, environment: noGit).letThrough)

        let stub = bin.appending(path: "git")
        try "#!/bin/sh\nexit 1\n".write(to: stub, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: stub.path)
        let failing = try decide("git push", cwd: box.repo, box: box, environment: noGit)
        #expect(failing.status == 2)
        #expect(failing.error.contains("couldn't run git"))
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
        // Run in a UTF-8 locale, where sed refuses a line that isn't valid UTF-8.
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

    @Test func aUnicodeEscapeForANewlineIsANewlineInTheCommand() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        // `\u000a` (and the escape of a printable character) as a JSON writer
        // that escapes more than Claude Code does would send them.
        for command in [#"echo hi\u000agit push"#, #"git push"#, #"git push&& ls"#] {
            forgetRequest(box)
            let json = #"{"tool_name":"Bash","cwd":"\#(box.repo.path)","tool_input":{"command":"\#(command)"}}"#
            let result = try decide(json: Data(json.utf8), box: box)
            #expect(result.held, "\(command): \(result.output) \(result.error)")
            #expect(request(box)?.sha == box.sha, "\(command)")
        }
    }

    @Test func aVeryLongCommandIsReadInSecondsNotMinutes() throws {
        let box = try box()
        defer { try? FileManager.default.removeItem(at: box.root) }
        let line = "line of text number with some padding to make it longer\n"
        let heredoc = "cat > f <<EOF\n" + String(repeating: line, count: 6000) + "EOF\ngit push"
        let quoted = "echo '" + String(repeating: "line of text with some padding  ", count: 10_000) + "'; git push"
        let escapes = "echo " + String(repeating: "word ", count: 30_000) + "\ngit push"
        for command in [heredoc, quoted, escapes] {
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
