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

    /// The shell's own view of how a process's start time is written, for the
    /// writer and the reader of a run's `started` file: the same locale and
    /// zone on both sides, or one start time reads as two (the format follows
    /// them) and a group left by a crash is never stopped.
    static let startEnvironment = "LC_ALL=C TZ=UTC0"

    /// A line that writes the start time of `$pid` into the run's `started` file.
    static let recordStart = "\(startEnvironment) ps -o lstart= -p $pid > \"$d/started\" 2>/dev/null"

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
            // When that process started, so `recoveryScript` can tell it from
            // an unrelated one that was given the same pid since.
            recordStart,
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

    /// A bash script that stops every run of a round `tagPrefix` named that
    /// is still going, and removes their folders and the round's. It is for
    /// a round whose script died with the app (a crash, a kill): the scripts
    /// were children of Gannin, and what they started runs on in a process
    /// group of its own, to its time limit.
    ///
    /// A group is stopped only if the process leading it started when the
    /// run's `started` file says it did, so a pid the system has since given
    /// to something else is left alone. The run's own script, if it is still
    /// there, sees `cancel` and ends. A group asked to end (TERM) is given
    /// `killGrace` seconds, then killed. A run's folder is removed only when
    /// its group is gone, so a group that survived the kill still sees the
    /// `cancel` mark.
    static func recoveryScript(tagPrefix: String) -> String {
        let name = WorktreeCopy.safeName(tagPrefix)
        return [
            #"t="${TMPDIR:-/tmp}""#,
            "for d in \"$t\"/gannin-*.\(name)-*; do",
            #"  [ -d "$d" ] || continue"#,
            #"  touch "$d/cancel" 2>/dev/null"#,
            // The folder goes only once nothing it names is left running: its
            // `cancel` mark is what a watchdog or the run's own script that
            // outlived the app acts on.
            "  alive=0",
            #"  if read -r pid < "$d/pid" 2>/dev/null && [ -n "$pid" ]; then"#,
            // The same locale and zone as the run wrote `started` in, or the
            // same start time could read as two.
            #"    now=$(\#(startEnvironment) ps -o lstart= -p "$pid" 2>/dev/null); was=$(cat "$d/started" 2>/dev/null)"#,
            #"    if [ -n "$now" ] && [ "$now" = "$was" ]; then"#,
            #"      kill -TERM -- "-$pid" 2>/dev/null"#,
            #"      n=0; while [ $n -lt \#(killGrace) ] && kill -0 -- "-$pid" 2>/dev/null; do sleep 1; n=$((n + 1)); done"#,
            #"      kill -KILL -- "-$pid" 2>/dev/null"#,
            #"      sleep 1; kill -0 -- "-$pid" 2>/dev/null && alive=1"#,
            "    fi",
            "  fi",
            #"  [ $alive = 0 ] && rm -rf "$d""#,
            "done",
            "rm -rf \"$t\"/gannin-local-review.\(name)",
            "exit 0",
        ].joined(separator: "\n") + "\n"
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
