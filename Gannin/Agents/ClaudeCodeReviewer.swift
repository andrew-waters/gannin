import Foundation

/// Claude Code as a reviewer of a worktree that can't change it.
///
/// `ask` runs claude in a folder of its own, so it can't look at a worktree,
/// and `oneShotCommand` has no copy, time limit or cancel. A reviewer of a
/// worktree has a script of its own here instead: it runs in a throwaway
/// copy of the worktree (`WorktreeCopy`), so whatever it changes, git
/// included, is discarded with the copy. Its flags also keep the user's and
/// the repo's settings files (their allow rules, hooks and default mode),
/// MCP servers and slash commands out of the run.
extension ClaudeCodeProvider {
    /// How long a reviewer is given before it is stopped.
    static let reviewTimeout: TimeInterval = 900
    /// Exit status of a reviewer script that was stopped.
    static let reviewStopped: Int32 = GroupedRun.stoppedStatus

    /// What a reviewer may use without asking: it reads the change and the
    /// code around it, and looks up the issue and PR.
    static let reviewTools = "Read,Grep,Glob,Bash(git diff:*),Bash(git diff *),Bash(git log:*),Bash(git log *),Bash(git show:*),Bash(git show *),Bash(git status:*),Bash(git status),Bash(git merge-base:*),Bash(git merge-base *),Bash(gh issue view:*),Bash(gh issue view *),Bash(gh pr view:*),Bash(gh pr view *),Bash(ls:*),Bash(ls *)"
    /// What it may not, whatever else is allowed.
    static let reviewDisallowedTools = "Edit,MultiEdit,Write,NotebookEdit"

    /// The flags that keep a reviewer's run to what the script gives it:
    /// - `--restricted` ignores the user, project and local settings files
    ///   (so none of their allow rules, hooks or default mode apply) and
    ///   keeps the file tools to the working directory, the copy.
    /// - `--tools` makes only the read tools and Bash available.
    /// - `--permission-mode dontAsk` and `--permission-prompts none` deny
    ///   whatever `reviewTools` doesn't allow, with nobody asked.
    /// - `--strict-mcp-config` loads no MCP servers, as none are given.
    /// - `--disable-slash-commands` turns off skills and commands.
    /// - `--no-session-persistence` leaves no session to resume.
    static let reviewIsolation = [
        "--restricted", "--tools", "Read,Grep,Glob,Bash", "--permission-mode", "dontAsk", "--permission-prompts", "none",
        "--strict-mcp-config", "--disable-slash-commands", "--no-session-persistence",
    ]

    /// A bash script that copies `folder` (`WorktreeCopy`), runs `claude -p`
    /// in the copy on `prompt` with `reviewIsolation`, `reviewTools` allowed
    /// and `reviewDisallowedTools` disallowed, and prints its reply. The
    /// copy is removed however the script ends.
    ///
    /// It exits 127 if claude isn't installed, `ExtraReviewer.timedOut` if
    /// it had to stop it after `timeout` seconds, `reviewStopped` if
    /// `reviewCancelScript` stopped it or `stopFile` (a shell word, for a
    /// stop that came before the run's folder existed) was there, else
    /// with claude's own status. A failure's reason, on standard error, is
    /// the end of what claude wrote there, else of what it printed.
    ///
    /// claude is given the prompt as a file: the script is read from
    /// standard input, which claude must not consume. `tag` names the run
    /// for the cancel script.
    static func reviewScript(folder: URL, prompt: String, model: String?, tag: String, timeout: TimeInterval = ClaudeCodeProvider.reviewTimeout, stopFile: String? = nil) -> String {
        var options = ["-p", "--output-format", "text"] + reviewIsolation + ["--allowedTools", reviewTools, "--disallowedTools", reviewDisallowedTools]
        if let model { options += ["--model", model] }
        let claude = "claude \(options.map(SessionScript.quoted).joined(separator: " ")) < \"$d/prompt\" > \"$d/out\" 2> \"$d/err\""
        let lines: [String] = GroupedRun.opening(folder: reviewFolder(tag: tag), stopFile: stopFile) + [
            "src=\(SessionScript.quoted(folder.path))",
            #"[ -d "$src" ] || { echo "The worktree isn't there" >&2; exit 1; }"#,
            "command -v claude >/dev/null 2>&1 || { echo 'Claude Code is not installed on this Mac (not found on PATH)' >&2; exit 127; }",
        ] + WorktreeCopy.lines + [
            #"cd "$d/project" || exit 1"#,
            "printf %s \(Data(prompt.utf8).base64EncodedString()) | base64 -d > \"$d/prompt\"",
        ] + GroupedRun.running(claude, timeout: timeout) + [
            "stopped && { echo stopped >&2; exit \(reviewStopped); }",
            #"[ -e "$d/timedout" ] && { echo 'timed out' >&2; exit \#(ExtraReviewer.timedOut); }"#,
            #"if [ "$status" -ne 0 ]; then if [ -s "$d/err" ]; then tail -n 3 "$d/err" >&2; else tail -n 3 "$d/out" >&2; fi; exit $status; fi"#,
            #"cat "$d/out""#,
        ]
        return lines.joined(separator: "\n") + "\n"
    }

    /// A bash script that stops the run `reviewScript(tag:)` made, claude and
    /// everything it started. It does nothing for a run that has ended.
    static func reviewCancelScript(tag: String) -> String {
        GroupedRun.cancelScript(folder: reviewFolder(tag: tag))
    }

    /// Where a run keeps its copy and files, as a shell word.
    private static func reviewFolder(tag: String) -> String {
        GroupedRun.folder("claude-review", tag: tag)
    }
}
