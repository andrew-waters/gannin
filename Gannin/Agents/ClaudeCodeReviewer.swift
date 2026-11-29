import Foundation

/// Claude Code as a read-only reviewer of a worktree.
///
/// `ask` runs claude in a folder of its own, so it can't look at a worktree.
/// A reviewer of one runs in the worktree itself, which is why it has a
/// script of its own here, beside `askScript`, rather than going through
/// `ask`: what keeps it from editing is the tools it's given, not a copy.
extension ClaudeCodeProvider {
    /// How long a reviewer is given before it is stopped.
    static let reviewTimeout: TimeInterval = 900
    /// Exit status of a reviewer script that `reviewCancelScript` stopped.
    static let reviewStopped: Int32 = 130

    /// What a reviewer may use without asking: it reads the change and the
    /// code around it, and looks up the issue and PR.
    static let reviewTools = "Read,Grep,Glob,Bash(git diff:*),Bash(git diff *),Bash(git log:*),Bash(git log *),Bash(git show:*),Bash(git show *),Bash(git status:*),Bash(git status),Bash(git merge-base:*),Bash(git merge-base *),Bash(gh issue view:*),Bash(gh issue view *),Bash(gh pr view:*),Bash(gh pr view *),Bash(ls:*),Bash(ls *)"
    /// What it may not, whatever else is allowed.
    static let reviewDisallowedTools = "Edit,MultiEdit,Write,NotebookEdit"

    /// A bash script that runs `claude -p` in `folder` on `prompt` and prints
    /// its reply, with `reviewTools` allowed and `reviewDisallowedTools`
    /// disallowed. It exits 127 if claude isn't installed,
    /// `ExtraReviewer.timedOut` if it had to stop it after `timeout` seconds,
    /// `reviewStopped` if `reviewCancelScript` did, else with claude's own
    /// status.
    ///
    /// claude and what it starts run as one process group (`set -m`), so they
    /// can be stopped together, and are given the prompt as a file: the
    /// script is read from standard input, which claude must not consume.
    /// `tag` names the run for the cancel script.
    static func reviewScript(folder: URL, prompt: String, model: String?, tag: String, timeout: TimeInterval = ClaudeCodeProvider.reviewTimeout) -> String {
        var options = ["-p", "--output-format", "text", "--allowedTools", reviewTools, "--disallowedTools", reviewDisallowedTools]
        if let model { options += ["--model", model] }
        return [
            "d=\(reviewFolder(tag: tag))",
            #"mkdir -m 700 "$d" || exit 1"#,
            #"trap 'rm -rf "$d"' EXIT"#,
            "cd \(SessionScript.quoted(folder.path)) || { echo \"The worktree isn't there\" >&2; exit 1; }",
            "command -v claude >/dev/null 2>&1 || { echo 'Claude Code is not installed on this Mac (not found on PATH)' >&2; exit 127; }",
            "printf %s \(Data(prompt.utf8).base64EncodedString()) | base64 -d > \"$d/prompt\"",
            "set -m",
            // Stopped before it started.
            #"[ -e "$d/cancel" ] && exit \#(reviewStopped)"#,
            "claude \(options.map(SessionScript.quoted).joined(separator: " ")) < \"$d/prompt\" > \"$d/out\" 2> \"$d/err\" &",
            "pid=$!",
            #"echo $pid > "$d/pid""#,
            // Stopped in the moment before the pid was written.
            #"[ -e "$d/cancel" ] && kill -TERM -$pid 2>/dev/null"#,
            "( sleep \(Int(timeout)); kill -TERM -$pid 2>/dev/null ) &",
            "watchdog=$!",
            // Disowned, so bash doesn't print a job notice for it into the error text.
            "disown $watchdog",
            "wait $pid",
            "status=$?",
            "kill -TERM -$watchdog 2>/dev/null",
            "kill -TERM -$pid 2>/dev/null",
            #"[ -e "$d/cancel" ] && exit \#(reviewStopped)"#,
            #"[ "$status" -eq 143 ] && { echo 'timed out' >&2; exit \#(ExtraReviewer.timedOut); }"#,
            #"if [ "$status" -ne 0 ]; then tail -n 3 "$d/err" >&2; exit $status; fi"#,
            #"cat "$d/out""#,
        ].joined(separator: "\n") + "\n"
    }

    /// A bash script that stops the run `reviewScript(tag:)` made, claude and
    /// everything it started. It does nothing for a run that has ended.
    static func reviewCancelScript(tag: String) -> String {
        [
            "d=\(reviewFolder(tag: tag))",
            #"[ -d "$d" ] || exit 0"#,
            #"touch "$d/cancel""#,
            #"read -r pid < "$d/pid" 2>/dev/null && kill -TERM -- "-$pid" 2>/dev/null"#,
            "exit 0",
        ].joined(separator: "\n") + "\n"
    }

    /// Where a run keeps its files, as a shell word. `tag` is cut down to
    /// letters, digits and dashes: it ends up in a path.
    private static func reviewFolder(tag: String) -> String {
        let safe = String(tag.filter { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") })
        return #""${TMPDIR:-/tmp}/gannin-claude-review.\#(safe)""#
    }
}
