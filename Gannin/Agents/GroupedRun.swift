import Foundation

/// The parts of a bash script that runs one program as a process group, with
/// its files in a run folder named for a tag, under a time limit, and that a
/// cancel script can stop. A local review's commands
/// (`LocalReviewRunner.commandScript`) and its Claude Code reviewer
/// (`ClaudeCodeProvider.reviewScript`) are built from them.
nonisolated enum GroupedRun {
    /// Exit status of a script that was stopped, before or while it ran.
    static let stoppedStatus: Int32 = 130
    /// Seconds a program is given to end after it is asked to (TERM), on a
    /// stop or at its time limit, before its group is killed (KILL).
    static let killGrace = 10

    /// A run folder for `tag` in the temporary folder, as a shell word.
    static func folder(_ name: String, tag: String) -> String {
        #""${TMPDIR:-/tmp}/gannin-\#(name).\#(WorktreeCopy.safeName(tag))""#
    }

    /// The script's first lines: they make the run folder `$d` (removed
    /// when the script ends), define `stopped`, which is true once the run's
    /// cancel script has run or `stopFile` (a shell word, nil for none)
    /// exists, and end the script if it is already stopped.
    static func opening(folder: String, stopFile: String?) -> [String] {
        [
            "d=\(folder)",
            // Left by a script that died with the app. Tags aren't reused, so
            // it isn't a live run's, and it mustn't make this one fail.
            #"rm -rf "$d""#,
            #"mkdir -m 700 "$d" || exit 1"#,
            #"trap 'rm -rf "$d"' EXIT"#,
            "stopped() { [ -e \"$d/cancel\" ]\(stopFile.map { " || [ -e \($0) ]" } ?? ""); }",
            "stopped && { echo stopped >&2; exit \(stoppedStatus); }",
        ]
    }

    /// Lines that run `command` (with its own redirections, standard input
    /// among them) as a background process group, and wait for it. They
    /// leave its exit status in `$status`, and a `timedout` file in `$d` if
    /// it ran past `timeout` seconds.
    ///
    /// A watchdog asks the group to end (TERM) on a stop or at the limit,
    /// and kills it `killGrace` seconds later, so a program that hangs on
    /// its way out can't hold up `wait`. Whatever the program leaves running
    /// is asked to end when it exits.
    static func running(_ command: String, timeout: TimeInterval) -> [String] {
        [
            // Job control, so the program and everything it starts are a
            // process group that can be stopped together. Bash then gives a
            // background job no stdin of its own, and this script is read from
            // stdin, so `command` must redirect it.
            "set -m",
            // Stopped while it was being set up: don't start it.
            "stopped && { echo stopped >&2; exit \(stoppedStatus); }",
            command + " &",
            "pid=$!",
            #"echo $pid > "$d/pid""#,
            // Stopped in the moment before the pid was written.
            "stopped && kill -TERM -$pid 2>/dev/null",
            // Its output goes nowhere, so it can't hold the script's open.
            "( s=0; while [ $s -lt \(Int(timeout)) ] && ! stopped; do sleep 1; s=$((s + 1)); done; stopped || touch \"$d/timedout\"; kill -TERM -$pid 2>/dev/null; sleep \(killGrace); kill -KILL -$pid 2>/dev/null ) >/dev/null 2>&1 &",
            "watchdog=$!",
            // Disowned, so bash doesn't print a job notice for it into the error text.
            "disown $watchdog",
            "wait $pid",
            "status=$?",
            // The watchdog's group, so its sleep goes too.
            "kill -TERM -$watchdog 2>/dev/null",
            "kill -TERM -$pid 2>/dev/null",
        ]
    }

    /// A bash script that stops the run in `folder`: the program and
    /// everything it started. It does nothing once the run has ended, so it
    /// never leaves a folder behind.
    static func cancelScript(folder: String) -> String {
        [
            "d=\(folder)",
            #"[ -d "$d" ] || exit 0"#,
            #"touch "$d/cancel""#,
            #"read -r pid < "$d/pid" 2>/dev/null && kill -TERM -- "-$pid" 2>/dev/null"#,
            "exit 0",
        ].joined(separator: "\n") + "\n"
    }
}
