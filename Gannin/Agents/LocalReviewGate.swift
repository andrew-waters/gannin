import Foundation

/// The gate on a session's `git push`, `gh pr create` and `gh pr ready`: a
/// `PreToolUse` hook in its settings that holds each until the workflow's
/// local review (`LocalReview`) is clear for the commit being pushed.
///
/// The hook and Gannin talk through two files in the session's folder:
/// - `gate-request`, written by the hook when it holds a push: a token that
///   is new each time, the worktree and the commit, on lines of their own.
///   Gannin runs a round on it.
/// - `gate-clear`, written by Gannin: the commits let through, one per line.
///   The hook lets a push of a commit listed there go.
///
/// It is the hook alone: nothing reads the request yet, so it is not put in
/// any session's settings.
nonisolated enum LocalReviewGate {
    /// The hook's tool: every push and pull request command is a Bash call.
    static let matcher = "Bash"
    /// Written by the hook, read by Gannin.
    static let requestFile = "gate-request"
    /// Written by Gannin, read by the hook.
    static let clearFile = "gate-clear"

    /// A round the hook asked for.
    struct Request: Equatable, Sendable {
        /// New each time the hook holds a push, for Gannin to tell a request
        /// it has seen from a new one.
        var token: String
        /// The directory the push was run in, where the round runs.
        var worktree: String
        var sha: String
    }

    /// The request in the file's text; nil when it isn't three lines, or has
    /// no commit to review.
    static func request(from text: String) -> Request? {
        let lines = text.split(separator: "\n", omittingEmptySubsequences: false).map { $0.trimmingCharacters(in: .whitespaces) }
        guard lines.count >= 3, !lines[0].isEmpty, !lines[1].isEmpty, !lines[2].isEmpty else { return nil }
        return Request(token: lines[0], worktree: lines[1], sha: lines[2])
    }

    /// The hook's command for a session whose files are in `directory` (a
    /// shell expression on its box). Bash, sed, grep, cut, date, mkdir, mv and
    /// git only, carried as base64 so its quoting survives, as
    /// `SessionRules`'s hook is.
    /// It fails closed: if the script can't be unpacked or bash fails, the
    /// call is blocked (exit 2) rather than let through.
    ///
    /// A call that doesn't run `git push`, `gh pr create` or `gh pr ready` is
    /// let through untouched. For one that does, the commit is the HEAD of the
    /// directory it runs in (`git -C <dir>` or `cd <dir> &&` before it, else
    /// the session's own directory); a push in a directory that isn't a git
    /// worktree is let through, as there is nothing to review.
    static func hookCommand(directory: String) -> String {
        let script = Data(("dir=\(directory)\n" + check).utf8).base64EncodedString()
        return #"s=$(printf %s \#(script) | base64 -d) && [ -n "$s" ] && bash -c "$s" || { echo "Gannin's local review couldn't run here, so this is blocked to be safe." >&2; exit 2; }"#
    }

    /// The hook's script, run with the tool call's JSON on standard input.
    private static let check = #"""
    input=$(cat)
    printf '%s' "$input" | grep -Eq '"tool_name" *: *"Bash"' || exit 0
    printf '%s' "$input" | grep -Eq '"command" *: *"[^"]*(git( +-C +[^ "]+)? +push|gh +pr +(create|ready))' || exit 0
    cwd=$(printf '%s' "$input" | sed -n 's/.*"cwd" *: *"\([^"]*\)".*/\1/p')
    target=$(printf '%s' "$input" | sed -n 's/.*"command" *: *"[^"]*git -C \([^ "]*\) push.*/\1/p')
    [ -z "$target" ] && target=$(printf '%s' "$input" | sed -n 's/.*"command" *: *"cd \([^"&;]*[^ "&;]\) *&&.*/\1/p')
    if [ -n "$target" ]; then case "$target" in /*) cwd="$target" ;; *) cwd="$cwd/$target" ;; esac; fi
    sha=$(git -C "$cwd" rev-parse HEAD 2>/dev/null)
    [ -n "$sha" ] || exit 0
    grep -qx "$sha" "$dir/gate-clear" 2>/dev/null && exit 0
    mkdir -p "$dir"
    printf '%s\n%s\n%s\n' "$(date +%s)-$$" "$cwd" "$sha" > "$dir/gate-request.tmp" && mv "$dir/gate-request.tmp" "$dir/gate-request"
    short=$(printf '%s' "$sha" | cut -c1-7)
    printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"Gannin checks each commit on this Mac before it is pushed or a pull request is opened, and has started on %s. Its findings will be sent to you here: wait for them without pushing, deal with them, then push again."}}' "$short"
    exit 0
    """#
}
