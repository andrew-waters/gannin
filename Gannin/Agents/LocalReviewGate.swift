import Foundation

/// The gate on a session's `git push`, `gh pr create` and `gh pr ready`: a
/// `PreToolUse` hook in its settings that holds each it recognises until the
/// workflow's local review (`LocalReview`) is clear for the commit being
/// pushed. It recognises commands by their words, not by running them as the
/// shell would, so a push that is encoded, scripted or run from a file gets
/// round it. It keeps a session to the review; never describe it as a
/// security boundary.
///
/// The hook and Gannin talk through files in the session's folder:
/// - `gate-requests/<token>`, written by the hook when it holds a push, one
///   file for each: a token that is new each time, the worktree and the
///   commit, on lines of their own. Gannin runs a round on it, and removes the
///   file once the request is answered. A file for each keeps calls held at
///   the same moment from replacing each other's.
/// - `gate-clear`, written by Gannin: the commits let through, one per line.
///   The hook lets a push of a commit listed there go.
///
/// A session's settings carry the hook only when `SessionStore.wantsGate`.
nonisolated enum LocalReviewGate {
    /// The hook's tool: every push and pull request command is a Bash call.
    static let matcher = "Bash"
    /// The folder the hook writes its requests to, a file for each, named by
    /// its token; read by Gannin.
    static let requestsFolder = "gate-requests"
    /// Written by Gannin, read by the hook.
    static let clearFile = "gate-clear"
    /// Seconds Claude Code lets the hook run, well over what reading even a
    /// very large command takes. Past it the hook is cancelled and, with
    /// `onFailure: "block"` in the setting, the call is blocked.
    static let timeoutSeconds = 60

    /// Whether this build has the panel with Push Anyway, the one way out of a
    /// held push that no round will decide (a command that can't pass, a
    /// reviewer that can't run). The hook holds every push until Gannin clears
    /// it, so no session is gated while this is false (`CodeSession.wantsGate`).
    static let hasPushAnywayPanel = false

    /// What `CodeSession.wantsGate` reads: `hasPushAnywayPanel`, unless a test
    /// scopes another value around the code it runs. A task-local, so tests
    /// running side by side don't change each other's.
    @TaskLocal static var pushAnywayAvailable = hasPushAnywayPanel

    /// A round the hook asked for.
    struct Request: Equatable, Sendable {
        /// New each time the hook holds a push, for Gannin to tell a request
        /// it has seen from a new one.
        var token: String
        /// The top level of the repository the push runs in, where the round
        /// runs: never a subdirectory of it. A folder that isn't a repository
        /// itself but sits inside one (such as a harness issue's folder)
        /// gives the enclosing repository's top level. It is spelt as the
        /// directory was reached, symlinks and all, when that is the same
        /// folder git puts the directory in, and as git's own
        /// `--show-toplevel` otherwise.
        var worktree: String
        var sha: String
    }

    /// The request in the file's text: its first three lines, each trimmed
    /// of spaces and tabs, with any after them ignored. Nil when there are
    /// fewer than three or one of them is empty.
    static func request(from text: String) -> Request? {
        let lines = text.split(separator: "\n", omittingEmptySubsequences: false).map { $0.trimmingCharacters(in: .whitespaces) }
        guard lines.count >= 3, !lines[0].isEmpty, !lines[1].isEmpty, !lines[2].isEmpty else { return nil }
        return Request(token: lines[0], worktree: lines[1], sha: lines[2])
    }

    /// The hook's command for a session whose files are in `directory` (a
    /// shell expression on its box), carried as base64 so its quoting
    /// survives, as `SessionRules`'s hook is. It uses bash, base64, sed, awk,
    /// git, mkdir, mv, rm and date only. It fails closed: if the script can't
    /// be unpacked, a tool is missing when it is needed (git only for a call
    /// that pushes, the others for writing a request) or git isn't running,
    /// or bash fails, the call is blocked (exit 2). A hook that runs past
    /// `timeoutSeconds` blocks it too, but only through the setting's
    /// `onFailure: "block"` (Claude Code 2.1.295 or later): without it a
    /// timed-out PreToolUse hook lets the call go ahead.
    ///
    /// What it holds: it takes the command out of the call's JSON (the first
    /// `command` of its `tool_input`; a call it can't read, or a Bash call with
    /// no command, is blocked), splits it into parts at newlines, `;`, `&`,
    /// `|`, brackets, backticks and `$(` outside quotes, and reads each part's
    /// command word, past `VAR=value`, `function name` and wrappers, named by
    /// their path or not: `env` (and what `env -S`, `-iS` or `--split-string`
    /// is given, read with the words after it as one command line, as `env -S
    /// git push` runs `git push`, and its `-C` directory), `sudo -u x` (and
    /// `-D`), `nice -n 5`, `timeout 60`, `xargs`,
    /// `stdbuf`, `arch` and `xcrun`, with the options of theirs that take a
    /// value. A part is a push when that word is `git` (in any letter case)
    /// followed by `push` (after git's own options, such as `-C <dir>` and
    /// `-c k=v`), or `gh pr create` (or `new`) or `gh pr ready`; what `bash
    /// -c` and `eval` run, what is in `$( )` and backticks (inside double
    /// quotes too, and in arithmetic, which the shell expands) and in the
    /// body of a here-document that expands them is read the same way. A part
    /// that only mentions the words, `git push --dry-run` and `--help` (`-n`
    /// and `-h` too, in a bundle such as `-nv`, up to an `o`, which takes the
    /// rest of its word or the next word as its value), a deletion (`--delete`,
    /// `-d`, `:branch`), `gh pr ready --undo` and `gh pr create --help` are
    /// let through. Every call is split this way, whatever its raw text
    /// says: quotes and backslashes can spell a word out of pieces (`git
    /// pu''sh`).
    ///
    /// It is a nudge for a session, not a boundary: a push built from a
    /// variable, an alias, a script, a wrapper it doesn't know,
    /// `git -c alias.p=push p`, `echo ... | sh`, a here-document fed to a
    /// shell, `git subtree push` or `gh api` gets round it, as does
    /// `gh pr create --head <other branch>`, and so does a plain `git push`
    /// that the repository's configuration makes push more than the checked
    /// out branch (`push.default=matching`, `remote.<name>.push`), and so do
    /// `gh pr ready <number or branch>`, which is reviewed as the checked out
    /// commit like `gh pr ready`, though it names another pull request. A push
    /// with `--recurse-submodules=on-demand` (or `only`) sends submodule
    /// commits no round has seen.
    ///
    /// A call too large to read in the time the hook has is held, whatever it
    /// holds, with a message saying which limit it is past: more than 400,000
    /// bytes of JSON; more than 3000 commands, 10 pushes, 20 refspecs in all or
    /// 1000 command substitutions; a command of more than 4000 words; a word of
    /// more than 5000 quotes and escapes. Each is checked before the work it
    /// bounds, and what is under them is read in time that grows with the size
    /// of the call (git runs are the largest cost, and the pushes and refspecs
    /// bound them). A Claude Code before 2.1.295, without `onFailure: "block"`,
    /// lets a call through when the hook is cancelled at its timeout.
    ///
    /// The hook follows the shell's quoting only as far as it needs to: a `case`
    /// pattern's `)` inside a `$( )` ends it early, and a `cd` in one
    /// element of a pipeline carries on past it. It also takes a `cd` to
    /// happen when it may not: after `false && cd /tmp; git push` the push
    /// is read as running in `/tmp`, and a `cd` in a function's body is read
    /// as run where the function is defined, not where it is called.
    ///
    /// A push runs in the directory its `git -C` (or `env -C`) names, else
    /// the last `cd` before it in the call (one inside `( )`, `$( )`,
    /// backticks or `bash -c` lasts to their end; one inside `eval` lasts, as
    /// `eval` runs in the current shell), else the call's `cwd`: Claude's
    /// current directory, not the session's folder. `~`, `$HOME` and relative
    /// paths are followed; the `cwd` itself is taken literally, whatever
    /// characters its name has. A `cd` follows symlinks as the shell does
    /// (`cd link/..` is the folder holding the link), `git -C` and `env -C`
    /// as the program does (`..` is the real parent of the folder). JSON
    /// `\uXXXX` escapes in the cwd and command, surrogate pairs included, are
    /// read as the UTF-8 they stand for. Then:
    /// - A push in a directory that isn't in a git repository, or whose
    ///   repository has no commit yet, is let through: there is nothing to
    ///   review.
    /// - It is reviewed in that repository's top level, never the directory
    ///   itself: the request's worktree and commit are that top level's and
    ///   its HEAD, so a push from a subdirectory, or from a folder that isn't
    ///   a repository's root, is reviewed whole. The top level is found by
    ///   going up from the directory as spelt (`git rev-parse --show-cdup`),
    ///   keeping symlinks as they were reached, but only when that is the
    ///   folder `git rev-parse --show-toplevel` names for the directory; when
    ///   it isn't (a symlink into another repository's subfolder, where the
    ///   count of `..` is of the real path), git's own top level is used. A
    ///   directory that is inside a linked worktree gets that worktree. A
    ///   directory inside a `.git` folder has no worktree: the push is held
    ///   as one whose repository can't be told.
    /// - The call is held while any of its pushes is of a HEAD not in
    ///   `gate-clear`, and the request is for the first of them. A push that
    ///   names only branches other than the checked out one, all of them
    ///   clear, isn't held for HEAD.
    /// - A request whose worktree has a line break in its name is not written
    ///   (the file has a line a field): the call is held and Claude is told.
    /// - Each call writes a request file of its own (under a dot name, then
    ///   moved to the token's name), so calls held at the same time leave one
    ///   request each for Gannin to read. A call whose request can't be
    ///   written is told so.
    /// - A push after a `git commit` (or a checkout of a branch or commit, a
    ///   pull, `gh pr checkout`, `git update-ref`, `git branch -f` or anything
    ///   else that moves HEAD) in the same call, in the same repository, is
    ///   held with no request: the commit it would push isn't made yet. Claude
    ///   is asked to push in a call of its own. Restoring files (`git checkout
    ///   -- f`, `git reset HEAD f`) doesn't move HEAD.
    /// - A push that names a branch other than the checked out one
    ///   (`git push origin other`, `--all`, `--branches`, `--mirror` or any
    ///   start of them git accepts, a refspec with a `*` or a bare `:`) is held
    ///   with no request unless that commit is already clear: a round reviews
    ///   what is checked out, so it can't clear another branch. The source of
    ///   a refspec is judged by the commit it names, whether a branch, a tag
    ///   (`v1:refs/heads/x`), a sha or `HEAD~1`. Not looked at: a tag pushed
    ///   as a tag (`git push origin v1`, `v1:refs/tags/v1`, `--tags`), a
    ///   deletion, a refspec that doesn't resolve here.
    /// - A refspec with a command substitution in it can't be judged and the
    ///   push is held with no request, saying so; `$(git branch
    ///   --show-current)` and `$(git rev-parse --abbrev-ref HEAD)` (or the
    ///   backtick forms) are the checked out branch, read as such.
    /// - `GIT_WORK_TREE=` (or a `GIT_DIR=` ending in `/.git`) in front of a
    ///   `git` word names the directory checked, in place of the current one.
    /// - A push whose directory can't be worked out (a variable, a folder
    ///   that isn't there, `cd -`, quotes that don't pair up) is held. The
    ///   request is for the HEAD of the call's `cwd` if that isn't clear yet,
    ///   else there is none; either way Claude is asked to push from inside
    ///   the worktree next time.
    /// - If the request can't be written, the call is held and Claude is told
    ///   the review couldn't start, not that it has.
    static func hookCommand(directory: String) -> String {
        let script = Data(("dir=\(directory)\n" + check).utf8).base64EncodedString()
        // The script exits 0 (let through or a JSON denial) or 2 (blocked, with
        // its own message on stderr); anything else means it didn't run as
        // written, and only then does the wrapper say so.
        return #"s=$(printf %s \#(script) | base64 -d); if [ -n "$s" ]; then bash -c "$s"; r=$?; case $r in 0|2) exit $r ;; esac; fi; echo "Gannin's local review couldn't run here, so this is blocked to be safe." >&2; exit 2"#
    }

    /// The hook's script, run with the tool call's JSON on standard input.
    /// It is written for bash 3.2, the Mac's own, and run by the first bash
    /// on the box's `PATH`. It writes no temporary file but its request's.
    private static let check = #"""
    # Bytes, not characters: in a UTF-8 locale the Mac's awk fails on a line that
    # isn't valid UTF-8 (in its regular expression matching), and a command with
    # such text in it would go unread.
    export LC_ALL=C
    IFS= read -r -d '' input
    # Held before anything reads it: every step of reading is linear in the size
    # of the call, and this is what keeps that well inside the hook's time.
    if [ ${#input} -gt 400000 ]; then
      printf '%s\n' '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"This call is larger than Gannin'"'"'s local review reads (400,000 bytes), so it is blocked to be safe. Split it into smaller calls."}}'
      exit 0
    fi
    # Never decide from the raw JSON that a call has no push in it: quotes and
    # backslashes can split a word (`git pu''sh`) so that it reads as no word
    # at all until the command is split into words below.
    need() {
      command -v "$1" >/dev/null 2>&1 || { echo "Gannin's local review needs $1, which isn't on this box, so this is blocked to be safe." >&2; exit 2; }
    }
    need sed; need awk
    gitok=0
    # Git is needed only once a call looks like a push.
    needgit() {
      [ "$gitok" = 1 ] && return
      need git
      git --version >/dev/null 2>&1 || { echo "Gannin's local review couldn't run git here, so this is blocked to be safe." >&2; exit 2; }
      gitok=1
    }
    set -f
    us=$'\037'
    # The call's `tool_name` and `cwd` (top-level keys) and `command` (a key of
    # `tool_input`), each the first string of that name, as one line a field:
    # `N:`, `D:` and `C:` and the value as it is written in the JSON, escapes
    # and all. It reads the JSON's strings and brackets, so a key of the same
    # name in a string or deeper in the call isn't taken for one of these.
    jsonpick='
    BEGIN { RS = "\034" }
    { s = s (NR > 1 ? "\034" : "") $0 }
    END {
      n = length(s); depth = 0; key = ""; haskey = 0
      for (i = 1; i <= n; i++) {
        c = substr(s, i, 1)
        if (c == "\"") {
          # The string is found in chunks up to its next quote or backslash and
          # taken whole: building it up a piece at a time is quadratic in its
          # length.
          i++; vs = i
          while (i <= n) {
            chunk = substr(s, i, 2048)
            if (match(chunk, /["\\]/)) {
              i += RSTART - 1
              if (substr(s, i, 1) == "\\") { i += 2; continue }
              break
            }
            i += length(chunk)
          }
          v = substr(s, vs, i - vs)
          k = i + 1
          while (k <= n && index(" \t\r\n", substr(s, k, 1)) > 0) k++
          if (substr(s, k, 1) == ":") { key = v; haskey = 1; i = k }
          else if (haskey) {
            haskey = 0
            if (depth == 1 && key == "tool_name" && !gn) { print "N:" v; gn = 1 }
            else if (depth == 1 && key == "cwd" && !gd) { print "D:" v; gd = 1 }
            else if (depth == 2 && okey[2] == "tool_input" && key == "command" && !gc) { print "C:" v; gc = 1 }
          }
          continue
        }
        if (c == "{" || c == "[") { depth++; okey[depth] = haskey ? key : ""; haskey = 0; key = ""; continue }
        if (c == "}" || c == "]") { depth--; haskey = 0; continue }
        if (c == ",") haskey = 0
      }
    }'
    picked=$(printf '%s' "$input" | awk "$jsonpick")
    # A field of the call, as `jsonpick` printed it.
    pick() { printf '%s\n' "$picked" | sed -n "s/^$1://p" | sed -n 1p; }
    # Whether the call has the field.
    has() { case "$picked" in "$1:"*|*$'\n'"$1:"*) return 0 ;; esac; return 1; }
    # Takes JSON's escapes out of a string. A \uXXXX is written out as the UTF-8
    # bytes of the character it names (a surrogate pair as the one character it
    # spells), so a folder with an accent in its name is found as it is on disk.
    # Another control character, a lone surrogate or a malformed escape becomes
    # a space.
    decode='function utf8(c) {
      if (c < 128) return sprintf("%c", c)
      if (c < 2048) return sprintf("%c%c", 192 + int(c / 64), 128 + c % 64)
      if (c < 65536) return sprintf("%c%c%c", 224 + int(c / 4096), 128 + int(c / 64) % 64, 128 + c % 64)
      return sprintf("%c%c%c%c", 240 + int(c / 262144), 128 + int(c / 4096) % 64, 128 + int(c / 64) % 64, 128 + c % 64)
    }
    function hex(h,   j, x, v) {
      v = 0
      for (j = 1; j <= 4; j++) {
        x = index("0123456789abcdef", tolower(substr(h, j, 1)))
        if (x == 0) return -1
        v = v * 16 + x - 1
      }
      return v
    }
    # Written a piece at a time as it goes: joining them into one string is
    # quadratic in the number of escapes.
    {
      n = split($0, p, "\\")
      printf "%s", p[1]
      for (k = 2; k <= n; k++) {
        t = p[k]
        # An empty piece is an escaped backslash; the piece after it is plain.
        if (t == "" && k < n) { printf "\\"; k++; printf "%s", p[k]; continue }
        d = substr(t, 1, 1); t = substr(t, 2)
        if (d == "n") printf "\n"
        else if (d == "t") printf "\t"
        else if (d == "r") printf "\r"
        else if (d == "u") {
          v = hex(substr(t, 1, 4)); t = substr(t, 5)
          # A high surrogate and the low one in the escape after it.
          if (v >= 55296 && v <= 56319 && t == "" && k < n && substr(p[k + 1], 1, 1) == "u") {
            lo = hex(substr(p[k + 1], 2, 4))
            if (lo >= 56320 && lo <= 57343) { v = 65536 + (v - 55296) * 1024 + (lo - 56320); k++; t = substr(p[k], 6) }
          }
          if (v == 10) printf "\n"
          else if (v == 9) printf "\t"
          else if (v == 13) printf "\r"
          else if (v >= 32 && v < 55296 || v >= 57344 && v <= 1114111) printf "%s", utf8(v)
          else printf " "
        }
        else if (d == "b" || d == "f") printf " "
        else printf "%s", d
        printf "%s", t
      }
    }'
    # A command's parts, one a line, its words split by \037 with quotes taken
    # off: split at newlines, `;`, `&`, `|`, `(`, `)`, `$(` and backticks
    # outside quotes, with comments, redirections and here-document bodies
    # dropped. A `$(` or backtick inside double quotes is read as a command of
    # its own, as the shell does, so the here-document in
    # `git commit -m "$(cat <<EOF` is skipped whatever quotes its text has.
    # Where a command substitution was in a word, the word holds a \007.
    # A line of \002 is where a subshell or command substitution starts and one
    # of \003 where it ends, so the reader can put back the directory a `cd`
    # inside it changed. A line of \004 and a command is a command substitution
    # in the body of a here-document that expands, its newlines written as \005.
    # A line of \001 means its quotes or brackets don't pair up.
    split='
    # A newline inside a quoted word is written as \005 (the reader turns it
    # back before it reads the word as a script), so the word stays one word.
    # A segment with more than `maxwords` words, or a word with more than
    # `maxpieces` quotes and escapes in it, sets `big`: appending to a string
    # copies it, so both grow as the square of their size.
    function word() {
      if (inw) {
        gsub(/\n/, "\005", w)
        if (drop) { if (hd) { delim = w; dq = wq; hd = 0 }; drop = 0 }
        else { seg = seg (seg == "" ? "" : "\037") w; if (++nw > maxwords) big = 1 }
      }
      w = ""; inw = 0; wq = 0; npieces = 0
    }
    function flush() { word(); if (seg != "") print seg; seg = ""; nw = 0; drop = 0; hd = 0 }
    function enter() { flush(); print "\002"; pd++ }
    function leave() { flush(); if (pd > 0) { print "\003"; pd-- } }
    # A `$(` or backtick opened where the word read so far, the quote it is in
    # and a pending redirection are saved, to be taken up again by subpop when
    # it ends: the command around it is one command, whatever is in it. The
    # \007 that marks the substitution in the word is added by the caller.
    function subpush(k) {
      sp++; sseg[sp] = seg; sw[sp] = w; sqt[sp] = q; sdrop[sp] = drop; shd[sp] = hd; swq[sp] = wq; dep[sp] = 0; kind[sp] = k
      seg = ""; w = ""; inw = 0; q = ""; drop = 0; hd = 0; wq = 0
      print "\002"; pd++
    }
    function subpop() {
      leave()
      seg = sseg[sp]; w = sw[sp]; inw = 1; q = sqt[sp]; drop = sdrop[sp]; hd = shd[sp]; wq = swq[sp]; sp--
    }
    # A `$` or backtick that is text, not a substitution (in single quotes or
    # escaped), is written as \016 or \017 so that it is not read as one later.
    function lit(t) { gsub(/\$/, "\016", t); gsub(/`/, "\017", t); return t }
    # Where each ( in text t is closed by a ), in out: found once for the whole
    # text, so that no ( has to search the rest of it.
    function pairs(t, out,   m, k, chunk, ps, stk) {
      split("", out); m = length(t); ps = 0
      for (k = 1; k <= m; k++) {
        chunk = substr(t, k, 4096)
        if (!match(chunk, /[()]/)) { k += length(chunk) - 1; continue }
        k += RSTART - 1
        if (substr(t, k, 1) == "(") stk[++ps] = k
        else if (ps > 0) { out[stk[ps]] = k; ps-- }
      }
    }
    # How many characters, up to and with the closing one (a regular expression
    # in `endre`), the command at p is when it is `git branch --show-current` or
    # `git rev-parse --abbrev-ref HEAD`, which print the checked out branch;
    # else 0. Such a substitution is a \010 in the word, not a \007 and a
    # command of its own, so a push of it can be read as a push of HEAD.
    function headsub(p, endre) {
      if (!match(substr(s, p, 64), "^ *git +(branch +--show-current|rev-parse +--abbrev-ref +HEAD) *" endre)) return 0
      return RLENGTH
    }
    # Where the `((` at p ends, when what is there reads as arithmetic (it ends
    # in `))`), else 0. Its `<<` is a shift, not a here-document.
    function arithend(p,   e) {
      if (!(p in mclose)) return 0
      e = mclose[p]
      if (substr(s, e - 1, 1) != ")") return 0
      return e
    }
    # The commands in the arithmetic that the `((` at p begins and e ends: the
    # shell runs the `$( )` and backticks in it, so they are read as commands
    # of their own, as \004 lines.
    function arith(p, e) {
      hdbody(substr(s, p + 2, e - p - 3))
    }
    # The commands in `$(` and backticks in the body b of a here-document that
    # expands them, as \004 lines.
    # Newlines in a command are written as \005 to keep it on its line. Only
    # those of a command found are changed: a gsub over the whole body is
    # quadratic in its size.
    function hdbody(b,   m, k, e, ch, d, t, chunk, bclose) {
      m = length(b)
      pairs(b, bclose)
      for (k = 1; k <= m; k++) {
        # Jump to the next character that matters: stepping over a long body a
        # character at a time is quadratic in its length.
        chunk = substr(b, k, 4096)
        if (!match(chunk, /[\\$`]/)) { k += length(chunk) - 1; continue }
        k += RSTART - 1
        ch = substr(b, k, 1)
        if (ch == "\\") { k++; continue }
        if (ch == "$" && substr(b, k + 1, 1) == "(") {
          e = ((k + 1) in bclose) ? bclose[k + 1] : m + 1
          t = substr(b, k + 2, e - k - 2); gsub(/\n/, "\005", t)
          print "\004" t
          k = e
        } else if (ch == "`") {
          e = index(substr(b, k + 1), "`")
          if (e > 0) { t = substr(b, k + 1, e - 1); gsub(/\n/, "\005", t); print "\004" t; k = k + e }
        }
      }
    }
    # The input is read as one record (it has no \034 to split it at, and if it
    # had, the records are joined by it again): adding a line at a time to the
    # text is quadratic in the number of lines.
    BEGIN { RS = "\034" }
    { s = s (NR > 1 ? "\034" : "") $0 }
    END {
      gsub("\005", "\n", s); gsub("\016", "$", s); gsub("\017", "`", s)
      n = length(s); q = ""
      maxwords = 4000; maxpieces = 5000
      special = "[ \t\n\\\\\047\"$`;&|()<>#]"
      pairs(s, mclose)
      for (i = 1; i <= n; i++) {
        if (big) break
        # Inside quotes, text up to the next character that matters is taken in
        # chunks: appending a character at a time is quadratic in its length.
        if (q == "\047") {
          chunk = substr(s, i, 4096); k = index(chunk, "\047")
          if (k == 0) { w = w lit(chunk); i += length(chunk) - 1 }
          else { w = w lit(substr(chunk, 1, k - 1)); i += k - 1; q = "" }
          continue
        }
        if (q == "\"") {
          chunk = substr(s, i, 4096)
          if (!match(chunk, /["\\$`]/)) { w = w chunk; i += length(chunk) - 1; continue }
          if (RSTART > 1) { w = w substr(chunk, 1, RSTART - 1); i += RSTART - 1 }
        }
        c = substr(s, i, 1)
        if (q == "\"") {
          if (c == "\"") q = ""
          else if (c == "\\" && i < n && index("\"\\$`\n", substr(s, i + 1, 1))) { i++; if (++npieces > maxpieces) big = 1; if (substr(s, i, 1) != "\n") w = w lit(substr(s, i, 1)) }
          else if (c == "$" && substr(s, i + 1, 2) == "((" && (e = arithend(i + 1)) > 0) { arith(i + 1, e); w = w "0"; i = e }
          else if (c == "$" && substr(s, i + 1, 1) == "(" && (hm = headsub(i + 2, "\\)")) > 0) { w = w "\010"; i += 1 + hm }
          else if (c == "`" && (hm = headsub(i + 1, "`")) > 0) { w = w "\010"; i += hm }
          else if (c == "$" && i < n && substr(s, i + 1, 1) == "(") { i++; w = w "\007"; subpush("p") }
          else if (c == "`") { w = w "\007"; subpush("b") }
          else w = w c
          continue
        }
        if (c == "\\") { wq = 1; i++; if (++npieces > maxpieces) big = 1; if (i <= n && substr(s, i, 1) != "\n") { w = w lit(substr(s, i, 1)); inw = 1 }; continue }
        # A dollar sign before a quote is dropped: the quote is read as a plain
        # one, and the escapes a `$` and single quote allow are not followed.
        if (c == "$" && i < n && index("\047\"", substr(s, i + 1, 1))) continue
        if (c == "\047" || c == "\"") { q = c; inw = 1; wq = 1; if (++npieces > maxpieces) big = 1; continue }
        if (c == " " || c == "\t") { word(); continue }
        if (c == "\n") {
          flush()
          body = ""
          if (delim != "" && i < n && !strip) {
            # The delimiter line is found in one search: reading line by line
            # copies the rest of the command each time.
            rest = "\n" substr(s, i + 1) "\n"; k = index(rest, "\n" delim "\n")
            if (k == 0) { body = substr(rest, 2, length(rest) - 2); i = n }
            else { body = substr(rest, 2, k - 1); i += k + length(delim); if (i > n) i = n }
            if (dq) body = ""
          } else if (delim != "" && i < n) {
            # A `<<-` body, whose delimiter line may start with tabs: the body
            # is the text up to that line, taken at the end in one piece. Each
            # line is found in a chunk of the text, not by copying the rest of
            # it.
            bs = i + 1; be = n
            while (i < n) {
              chunk = substr(s, i + 1, 4096); j = index(chunk, "\n")
              if (j == 0 && i + 4096 < n) { chunk = substr(s, i + 1); j = index(chunk, "\n") }
              line = j ? substr(chunk, 1, j - 1) : chunk
              prev = i
              i = j ? i + j : n
              sub(/^\t+/, "", line)
              if (line == delim) { be = prev; break }
            }
            if (!dq && be >= bs) body = substr(s, bs, be - bs + 1)
          }
          if (body != "") hdbody(body)
          delim = ""; strip = 0; dq = 0
          continue
        }
        # The end of a `$(` or backtick takes up the word (and quote) it was in
        # again, so the words after it are part of the same command.
        if (c == ")" && sp > 0 && kind[sp] == "p") {
          if (dep[sp] > 0) { dep[sp]--; leave() }
          else subpop()
          continue
        }
        if (c == "`" && sp > 0 && kind[sp] == "b") { subpop(); continue }
        if (c == "(") {
          if (substr(s, i + 1, 1) == "(" && seg == "" && !inw && (e = arithend(i)) > 0) { arith(i, e); i = e; continue }
          if (sp > 0) dep[sp]++
          enter(); continue
        }
        if (c == ")") { leave(); continue }
        if (c == "$" && substr(s, i + 1, 2) == "((" && (e = arithend(i + 1)) > 0) { arith(i + 1, e); w = w "0"; inw = 1; i = e; continue }
        if (c == "$" && substr(s, i + 1, 1) == "(" && (hm = headsub(i + 2, "\\)")) > 0) { w = w "\010"; inw = 1; i += 1 + hm; continue }
        if (c == "`" && (hm = headsub(i + 1, "`")) > 0) { w = w "\010"; inw = 1; i += hm; continue }
        if (c == "$" && i < n && substr(s, i + 1, 1) == "(") { i++; w = w "\007"; subpush("p"); continue }
        if (c == "`") { w = w "\007"; subpush("b"); continue }
        if (index(";&|", c)) { flush(); continue }
        if (c == "#" && !inw) { while (i < n && substr(s, i + 1, 1) != "\n") i++; continue }
        if (c == "<" || c == ">") {
          if (inw && w ~ /^[0-9]+$/) { w = ""; inw = 0 } else word()
          if (c == "<" && substr(s, i + 1, 2) == "<<") i += 2
          else if (c == "<" && substr(s, i + 1, 1) == "<") {
            i++; hd = 1
            if (substr(s, i + 1, 1) == "-") { i++; strip = 1 }
          }
          while (i < n && index("<>&|", substr(s, i + 1, 1))) i++
          drop = 1
          continue
        }
        # The rest of a plain run, up to the next character that matters, is
        # taken at once.
        run = 0
        if (i < n) { chunk = substr(s, i + 1, 4096); run = match(chunk, special) ? RSTART - 1 : length(chunk) }
        w = w c (run > 0 ? substr(s, i + 1, run) : ""); inw = 1; i += run
      }
      if (big) { print "\006"; exit }
      flush()
      if (q != "" || sp > 0) print "\001"
    }'
    # A call whose tool, or whose command when it is a Bash call, can't be read
    # (no JSON, no such field) is held: there is no telling what it runs.
    unreadable() {
      echo "Gannin's local review couldn't read this tool call, so it is blocked to be safe." >&2
      exit 2
    }
    has N || unreadable
    [ "$(pick N)" = Bash ] || exit 0
    has C || unreadable
    cmd=$(pick C | awk "$decode")
    cwd=$(pick D | awk "$decode")
    # The directory that path $2 names from directory $1 (empty when it isn't
    # known), as `cd` would go; fails when it can't be worked out or isn't there.
    # A path with a third argument is a literal folder, such as the call's
    # `cwd`: it isn't a word of the command, so a `$` or a backtick in it is
    # part of its name, not something the shell would expand.
    resolve() {
      local p=$2
      if [ -z "$3" ]; then
        case "$p" in
          "~"|"~/"*) [ -n "$HOME" ] || return 1; p=$HOME${p#"~"} ;;
          '$HOME'|'$HOME/'*) [ -n "$HOME" ] || return 1; p=$HOME${p#'$HOME'} ;;
          '${HOME}'|'${HOME}/'*) [ -n "$HOME" ] || return 1; p=$HOME${p#'${HOME}'} ;;
        esac
        case "$p" in *'$'*|*'`'*|*$'\007'*|*$'\010'*|"~"*) return 1 ;; esac
        # A `$` or backtick that was in single quotes, or escaped, is part of
        # the name.
        p=${p//$'\016'/'$'}; p=${p//$'\017'/'`'}
      fi
      [ -n "$p" ] || return 1
      case "$p" in /*) ;; *) [ -n "$1" ] || return 1; p=$1/$p ;; esac
      # A fourth argument of P follows symlinks all the way, as a program that
      # changes directory itself does, not as the shell's `cd` does.
      if [ "$4" = P ]; then (CDPATH= cd -P -- "$p" 2>/dev/null && pwd -P); else (CDPATH= cd -- "$p" 2>/dev/null && pwd); fi
    }
    # Like resolve, for a directory that a program changes to itself (`git -C`,
    # `env -C`, `sudo -D`): a `..` goes to the real parent of the folder, not
    # to the one before it in the path as typed. The folder is spelt as it was
    # reached when that is the same one, else as it really is.
    resolvec() {
      local l pp base=""
      l=$(resolve "$1" "$2") || return 1
      [ -z "$1" ] || base=$(CDPATH= cd -P -- "$1" 2>/dev/null && pwd -P) || return 1
      pp=$(resolve "$base" "$2" "" P) || return 1
      if [ "$(CDPATH= cd -- "$l" 2>/dev/null && pwd -P)" = "$pp" ]; then printf '%s\n' "$l"; else printf '%s\n' "$pp"; fi
    }
    # Whether Gannin has let commit $1 through.
    cleared() {
      local line
      [ -f "$dir/gate-clear" ] || return 1
      while IFS= read -r line || [ -n "$line" ]; do
        [ "${line//[[:space:]]/}" = "$1" ] && return 0
      done < "$dir/gate-clear"
      return 1
    }
    held=""; heldsha=""; unsure=0; early=0; elsewhere=0
    # A refspec that can't be evaluated (`undet`), and how many pushes were
    # read, which is capped (`toomany`) because each costs several git runs.
    undet=0; npush=0
    # How many commands were read, which is capped for the same reason, and
    # whether an earlier command set `GIT_DIR` or `GIT_WORK_TREE` for the shell,
    # which moves every git command after it to a repository it doesn't name.
    nseg=0; nrefs=0; gitenv=0
    # Where a `$(git branch --show-current)` in the push being read runs.
    bsub=""
    # The directories an earlier command of the call moved HEAD in (`git commit`,
    # a checkout, `gh pr checkout` and the like), or all of them (`movedall`)
    # when the directory of one couldn't be worked out or there are too many to
    # compare with each push. A push after one in the same repository would push
    # a commit that isn't made yet.
    movedin=(); movedall=0
    mark() {
      local m
      [ -n "$1" ] || { movedall=1; return; }
      for m in "${movedin[@]}"; do [ "$m" = "$1" ] && return; done
      if [ ${#movedin[@]} -ge 5 ]; then movedall=1; else movedin[${#movedin[@]}]=$1; fi
    }
    # Reads a push from directory $1; the substitutions in it run where the shell
    # is, which `env -C` doesn't change for them.
    pushin() { bsub=$here; [ "$chg" = 1 ] && bsub=$outer; push "$1"; }
    # Whether the `git checkout` or `git reset` whose words are w (n of them),
    # with its subcommand at index $2, moves HEAD. Paths (after `--`, or `.`, or
    # more than one word for `reset`) restore files and leave it where it is. Any
    # other word may be a branch or a commit, so it counts as a move.
    headmoves() {
      local k a dd=0 na=0 only="" flag=0
      for ((k = $2 + 1; k < n; k++)); do
        a=${w[$k]}
        case "$a" in
          --) dd=1 ;;
          --soft|--hard|--keep|--merge) flag=1 ;;
          -*) ;;
          *) if [ $dd = 0 ]; then na=$((na+1)); only=$a; fi ;;
        esac
      done
      case "$1" in
        checkout)
          [ $dd = 1 ] && return 1
          [ $na = 0 ] && return 1
          [ $na = 1 ] && [ "$only" = . ] && return 1
          return 0 ;;
        reset)
          [ $flag = 1 ] && return 0
          [ $dd = 1 ] && return 1
          [ $na = 0 ] && return 1
          [ $na -ge 2 ] && return 1
          [ "$only" = HEAD ] && return 1
          return 0 ;;
      esac
      return 0
    }
    # Whether the git command whose words are w (n of them), with its subcommand
    # at index $1, only asks what it would do or for help (`--dry-run`, `--help`,
    # or a lone `-h`) and so moves nothing. The word after an option that takes
    # a message or a file isn't an option: `git commit -m --help` commits.
    askedonly() {
      local k a skip=0
      [ $((n - $1)) = 2 ] && [ "${w[$(($1+1))]}" = -h ] && return 0
      for ((k = $1 + 1; k < n; k++)); do
        a=${w[$k]}
        if [ $skip = 1 ]; then skip=0; continue; fi
        case "$a" in
          -m|-F|-C|-c|-t|--message|--file|--author|--date|--reuse-message|--reedit-message|--template) skip=1 ;;
          --dry-run|--help) return 0 ;;
        esac
      done
      return 1
    }
    # Whether the `gh pr` command whose words are w (n of them), with its
    # subcommand at index $1, asks for help. The word after an option that takes
    # a value isn't an option: `gh pr create --title -h` makes a pull request.
    ghhelp() {
      local k a skip=0
      for ((k = $1 + 1; k < n; k++)); do
        a=${w[$k]}
        if [ $skip = 1 ]; then skip=0; continue; fi
        case "$a" in
          -t|-b|-B|-H|-F|-a|-l|-m|-p|-r|-R|--title|--body|--base|--head|--body-file|--assignee|--label|--milestone|--project|--reviewer|--repo|--template) skip=1 ;;
          --help|-h) return 0 ;;
        esac
      done
      return 1
    }
    # What a `git push` names, set by scan before it calls push: the refspecs
    # after the remote, and whether it is `--all` or `--mirror`, or `--delete`.
    prefs=(); pall=0; pdel=0
    # A single quote, and what replaces it inside single quotes.
    sq="'"; sqesc="'\\''"
    # Sets bdry, bdel and bskip from the short options in a bundle `-uo`: `n`
    # and `h` ask only for what a push would do or for help, `d` deletes, and
    # `o` takes the rest of the word as its value, or the next word if there
    # is no rest.
    bundle() {
      local f=$1 c
      bdry=0; bdel=0; bskip=0
      while [ -n "$f" ]; do
        c=${f:0:1}; f=${f:1}
        case "$c" in
          o) [ -z "$f" ] && bskip=1; return ;;
          n|h) bdry=1 ;;
          d) bdel=1 ;;
        esac
      done
    }
    # A push from directory $1 (empty when it isn't known), reviewed in that
    # directory's repository top level: where the push runs may be a
    # subdirectory, or a folder that isn't a repository root, and the round
    # needs the whole checkout. The first commit not let through yet is the one
    # held. A push of a branch that isn't the one checked out can't be reviewed
    # from this worktree, so it is held with no request (`elsewhere`) unless
    # that branch's commit is clear. A push that names only other branches
    # whose commits are clear doesn't need HEAD to be. A deletion sends no
    # commit, so it is never held. A refspec that names every branch (`--all`,
    # `--branches`, `--mirror`, a `*`, a bare `:`) or has a command substitution
    # in it (marked \007) is read as a push of other branches too.
    push() {
      local sha r src dst t top phys m up cur alld=1 named=0 other=0
      # Counted before any git runs: each push costs several of them.
      npush=$((npush + 1))
      [ $npush -gt 10 ] && deny "This call has more than 10 pushes in it, more than Gannin's local review reads in the time it has, so it is blocked to be safe. Push in smaller calls."
      if [ "$movedall" = 1 ]; then early=1; return; fi
      if [ ${#movedin[@]} -gt 0 ]; then
        [ -n "$1" ] || { early=1; return; }
        needgit
        top=$(git -C "$1" rev-parse --show-toplevel 2>/dev/null) || top=$1
        for m in "${movedin[@]}"; do
          t=$(git -C "$m" rev-parse --show-toplevel 2>/dev/null) || t=$m
          [ "$t" = "$top" ] && { early=1; return; }
        done
      fi
      [ -n "$1" ] || { unsure=1; return; }
      needgit
      git -C "$1" rev-parse --git-dir >/dev/null 2>&1 || return 0
      # Inside a repository's `.git` folder (or in a bare repository) git has
      # no top level to name, which is held as a push of an unknown repository.
      phys=$(git -C "$1" rev-parse --show-toplevel 2>/dev/null) || phys=""
      [ -n "$phys" ] || { unsure=1; return; }
      # The top level spelt as the directory was reached (`--show-cdup` up from
      # it, symlinks kept), unless that is a different folder from the one git
      # itself puts the directory in: `--show-cdup` counts the `..` of the real
      # path, so applying it to a path through a symlink can land elsewhere.
      up=$(git -C "$1" rev-parse --show-cdup 2>/dev/null)
      top=$1
      if [ -n "$up" ]; then top=$(resolve "$1" "$up") || top=$phys; fi
      [ "$(git -C "$top" rev-parse --show-toplevel 2>/dev/null)" = "$phys" ] || top=$phys
      sha=$(git -C "$top" rev-parse --verify -q HEAD 2>/dev/null) || return 0
      [ "$pdel" = 1 ] && return 0
      if [ "$pall" = 1 ]; then elsewhere=1; return; fi
      if [ ${#prefs[@]} -gt 0 ]; then
        for r in "${prefs[@]}"; do
          case "${r#+}" in :?*) ;; *) alld=0 ;; esac
        done
        [ $alld = 1 ] && return 0
        nrefs=$((nrefs + ${#prefs[@]}))
        [ $nrefs -gt 20 ] && deny "This call names more than 20 branches or refspecs to push in all, more than Gannin's local review reads in the time it has (each is looked up with git), so it is blocked to be safe. Push fewer at a time."
        cur=""
        for r in "${prefs[@]}"; do
          r=${r#+}
          case "$r" in
            *$'\007'*) undet=1; return ;;
            :|*'*'*) elsewhere=1; return ;;
            :?*) continue ;;
          esac
          # `$(git branch --show-current)` was read as the checked out branch.
          # It is read where the substitution runs (`bsub`), which is not where
          # `git -C` makes the push run.
          if [[ $r == *$'\010'* ]]; then
            [ -n "$bsub" ] || { unsure=1; return; }
            if [ -z "$cur" ]; then cur=$(git -C "$bsub" branch --show-current 2>/dev/null); [ -n "$cur" ] || cur=HEAD; fi
            r=${r//$'\010'/$cur}
          fi
          r=${r//$'\016'/'$'}; r=${r//$'\017'/'`'}
          src=${r%%:*}; dst=""
          case "$r" in *:*) dst=${r#*:} ;; esac
          case "$src" in ""|HEAD|@) other=1; continue ;; esac
          # A tag pushed as a tag isn't looked at; a tag's commit pushed to a
          # branch is judged like any other commit.
          if git -C "$top" show-ref --verify -q "refs/tags/$src" 2>/dev/null; then
            case "$dst" in ""|refs/tags/*) other=1; continue ;; esac
          fi
          t=$(git -C "$top" rev-parse --verify -q "$src^{commit}" 2>/dev/null) || { other=1; continue; }
          if [ "$t" = "$sha" ]; then other=1
          elif cleared "$t"; then named=1
          else elsewhere=1; return
          fi
        done
        [ $named = 1 ] && [ $other = 0 ] && return 0
      fi
      cleared "$sha" && return 0
      [ -n "$heldsha" ] || { held=$top; heldsha=$sha; }
    }
    # Finds the pushes in command text $1, following `cd` in `here`. A `cd` in
    # a subshell or a command substitution lasts to its end, as in the shell.
    scan() {
      local segs seg w n i j a b cmd sub d f wrap wname dur saved pgd pwt k skip nth t chg outer pre sv sn cmdline qw IFS=$'\n'
      local stk text; stk=(); chg=0
      # Text that is a script (what `bash -c`, `eval` and `env -S` are given)
      # comes with its newlines as \005 and its `$` and backticks that were
      # quoted as \016 and \017; the split writes them as they are in the
      # script. (A bash 3.2 substitution of them is quadratic in the text.)
      text=$1
      segs=$(printf '%s' "$text" | awk "$split") || { unsure=1; return; }
      case "$segs" in *$'\006'*) deny "This call is too large or too tangled (a command of more than 4000 words, or a word of more than 5000 quotes and escapes) for Gannin's local review to read in the time it has, so it is blocked to be safe. Split it into smaller calls." ;; esac
      for seg in $segs; do
        # The directory an `env -C` gave the last command was for it alone.
        if [ "$chg" = 1 ]; then here=$outer; chg=0; fi
        case "$seg" in
          $'\002') stk[${#stk[@]}]=$here; continue ;;
          $'\003')
            k=${#stk[@]}
            if [ $k -gt 0 ]; then here=${stk[$((k-1))]}; unset "stk[$((k-1))]"; fi
            continue ;;
          $'\004'*) t=${seg#$'\004'}; saved=$here; scan "$t"; here=$saved; continue ;;
        esac
        nseg=$((nseg + 1))
        [ $nseg -gt 3000 ] && deny "This call has more than 3000 commands in it, more than Gannin's local review reads in the time it has, so it is blocked to be safe. Split it into smaller calls."
        # Words split wrongly could hide a push, so one that may be in there is
        # held as one it can't place.
        if [ "$seg" = $'\001' ]; then case "$text" in *git*push*|*gh*pr*) unsure=1 ;; esac; continue; fi
        IFS=$us; w=($seg); IFS=$'\n'
        n=${#w[@]}; i=0; wrap=0; wname=""; dur=0; pgd=""; pwt=""
        prefs=(); pall=0; pdel=0
        # Past `VAR=value`, wrappers such as env (named by their path or not),
        # and shell keywords. A wrapper's own options that take a value (`sudo
        # -u x`, `nice -n 5`, `timeout -s KILL 60`) are skipped with it, and
        # what `env -S` is given is a command of its own. The directory `env -C`
        # or `sudo -D` names is the one the command runs in, for it alone.
        while [ $i -lt $n ]; do
          a=${w[$i]}
          # Stripping a path off a word is quadratic in its length in bash 3.2,
          # and no command's name is longer than this.
          b=$a; case "$a" in -*) ;; *) [ ${#a} -gt 1000 ] || b=${a##*/} ;; esac
          if [[ $a =~ ^[A-Za-z_][A-Za-z0-9_]*= ]]; then
            case "$a" in GIT_DIR=*) pgd=${a#GIT_DIR=} ;; GIT_WORK_TREE=*) pwt=${a#GIT_WORK_TREE=} ;; esac
            i=$((i+1)); continue
          fi
          case "$b" in
            env|command|exec|nohup|time|sudo|nice|builtin|timeout|xargs|coproc|stdbuf|caffeinate|setsid|arch|xcrun) wrap=1; wname=$b; dur=0; [ "$b" = timeout ] && dur=1 ;;
            '!'|'{'|'}'|if|then|else|elif|do|while|until) ;;
            # `function name`: the name isn't a command.
            function) i=$((i+1)) ;;
            -*)
              [ $wrap = 1 ] || break
              # `env -S string` (also `-iS string`, `-Sstring` and
              # `--split-string=string`) runs the string split into words and
              # then the words after it as one command line: `env -S git push`
              # is `git push`.
              if [ "$wname" = env ]; then
                sn=0
                case "$a" in
                  --split-string) sv=${w[$((i+1))]}; sn=2 ;;
                  --split-string=*) sv=${a#--split-string=}; sn=1 ;;
                  --*) ;;
                  -*S*)
                    pre=${a%%S*}
                    case "$pre" in
                      *[uPCa]*) ;;
                      *) sv=${a#*S}; sn=1; if [ -z "$sv" ]; then sv=${w[$((i+1))]}; sn=2; fi ;;
                    esac ;;
                esac
                if [ $sn -gt 0 ]; then
                  cmdline=$sv
                  for ((k = i + sn; k < n; k++)); do
                    qw=${w[$k]}; cmdline="$cmdline '${qw//$sq/$sqesc}'"
                  done
                  saved=$here; scan "$cmdline"; here=$saved
                  i=$n; break
                fi
              fi
              case "$wname:$a" in
                env:-C|env:--chdir|sudo:-D|sudo:--chdir)
                  [ $chg = 1 ] || outer=$here; chg=1
                  here=$(resolvec "$here" "${w[$((i+1))]}") || here=""; i=$((i+1)) ;;
                env:--chdir=*|sudo:--chdir=*)
                  [ $chg = 1 ] || outer=$here; chg=1
                  here=$(resolvec "$here" "${a#--chdir=}") || here="" ;;
                env:-C?*|sudo:-D?*)
                  [ $chg = 1 ] || outer=$here; chg=1
                  here=$(resolvec "$here" "${a#-?}") || here="" ;;
                env:-[uPa]|env:--unset|env:--argv0|sudo:-[ugChprtURT]|sudo:--user|sudo:--group|nice:-n|exec:-a|timeout:-s|timeout:-k|xargs:-[nILPdEsJRS]|time:-[fo]|caffeinate:-[tw]|timeout:--signal|timeout:--kill-after|nice:--adjustment|stdbuf:-[ioe]|stdbuf:--input|stdbuf:--output|stdbuf:--error|arch:-[de]|arch:-arch|arch:-family|xcrun:-sdk|xcrun:--sdk|xcrun:-toolchain|xcrun:--toolchain) i=$((i+1)) ;;
              esac ;;
            *) if [ $wrap = 1 ] && [ $dur = 1 ]; then dur=0; else break; fi ;;
          esac
          i=$((i+1))
        done
        # Only assignments: a `GIT_DIR=` or `GIT_WORK_TREE=` among them stays set
        # for the commands after it.
        if [ $i -ge $n ]; then [ -z "$pgd$pwt" ] || gitenv=1; continue; fi
        cmd=${w[$i]}
        [ ${#cmd} -gt 1000 ] || cmd=${cmd##*/}
        # The filesystem here doesn't tell GIT from git, so the shell runs both.
        case "$cmd" in [Gg][Ii][Tt]) cmd=git ;; [Gg][Hh]) cmd=gh ;; esac
        # A command word that is a substitution (`$(which git) push`) can be
        # anything: held when a word that a push or pull request command has
        # follows it.
        case "$cmd" in
          *$'\007'*)
            for ((k = i + 1; k < n; k++)); do case "${w[$k]}" in push|pr|ready|create|new) unsure=1 ;; esac; done
            continue ;;
        esac
        case "$cmd" in
          export|declare|typeset|readonly)
            for ((k = i + 1; k < n; k++)); do case "${w[$k]}" in GIT_DIR|GIT_DIR=*|GIT_WORK_TREE|GIT_WORK_TREE=*) gitenv=1 ;; esac; done ;;
          cd|pushd)
            d="~"; j=$((i+1))
            while [ $j -lt $n ]; do
              case "${w[$j]}" in -[LPe@]|--) j=$((j+1)) ;; *) d=${w[$j]}; break ;; esac
            done
            if [ "$d" = - ]; then here=""; else here=$(resolve "$here" "$d") || here=""; fi ;;
          popd) here="" ;;
          git|git-push)
            d=$here; sub=push; j=$i
            if [ "$cmd" = git ]; then
              sub=""; j=$((i+1))
              while [ $j -lt $n ]; do
                case "${w[$j]}" in
                  -C) d=$(resolvec "$d" "${w[$((j+1))]}") || d=""; j=$((j+2)) ;;
                  -c|--config-env|--namespace|--super-prefix|--exec-path) j=$((j+2)) ;;
                  --git-dir|--work-tree) d=""; j=$((j+2)) ;;
                  --git-dir=*|--work-tree=*) d=""; j=$((j+1)) ;;
                  -*) j=$((j+1)) ;;
                  *) sub=${w[$j]}; break ;;
                esac
              done
            fi
            # `GIT_WORK_TREE=` names the worktree; `GIT_DIR=` of a `.git` folder
            # names its parent. Any other `GIT_DIR=` can't be placed.
            if [ -n "$pwt" ]; then d=$(resolve "$d" "$pwt") || d=""
            elif [ -n "$pgd" ]; then
              case "$pgd" in
                .git) ;;
                */.git) d=$(resolve "$d" "${pgd%/.git}") || d="" ;;
                *) d="" ;;
              esac
            elif [ "$gitenv" = 1 ]; then d=""
            fi
            case "$sub" in
              *$'\007'*) unsure=1 ;;
              push)
                prefs=(); pall=0; pdel=0; skip=0; nth=0; k=$((j+1))
                # Indexed, not `"${w[@]:$k}"`: with a newline for IFS, the Mac's
                # bash 3.2 joins a slice into one word.
                while [ $k -lt $n ]; do
                  a=${w[$k]}; k=$((k+1))
                  if [ $skip = 1 ]; then skip=0; continue; fi
                  case "$a" in
                    --dry-run|--help) continue 2 ;;
                    --delete) pdel=1 ;;
                    --push-option|--receive-pack|--exec|--repo) skip=1 ;;
                    --*=*) ;;
                    # Git takes any unambiguous start of a long option. `--a`
                    # could be `--atomic`, so `--all` needs `--al`; `--branches`
                    # is another name for `--all`.
                    --*)
                      if [[ --all == "$a"* && ${#a} -ge 4 ]] || [[ --branches == "$a"* && ${#a} -ge 3 ]] || [[ --mirror == "$a"* && ${#a} -ge 3 ]]; then pall=1
                      elif [[ --dry-run == "$a"* && ${#a} -ge 4 ]]; then continue 2
                      fi ;;
                    # Short options bundle (`-nv`): `n` is a dry run, `h` is help,
                    # `d` a deletion, and `o` takes the next word as its value.
                    -?*)
                      bundle "${a#-}"
                      [ $bdry = 1 ] && continue 2
                      [ $bdel = 1 ] && pdel=1
                      [ $bskip = 1 ] && skip=1 ;;
                    *) nth=$((nth+1)); [ $nth -gt 1 ] && prefs+=("$a") ;;
                  esac
                done
                pushin "$d" ;;
              update-ref|symbolic-ref) mark "$d" ;;
              branch)
                for ((k = j + 1; k < n; k++)); do
                  case "${w[$k]}" in --force|--move|--copy|-[fMmCc]*|-[!-]*[fMmCc]*) mark "$d" ;; esac
                done ;;
              commit|merge|rebase|pull|am|cherry-pick|revert|switch) askedonly $j || mark "$d" ;;
              checkout|reset) headmoves "$sub" "$j" && mark "$d" ;;
            esac ;;
          gh)
            j=$((i+1))
            while [ $j -lt $n ]; do case "${w[$j]}" in -R|--repo|--hostname) j=$((j+2)) ;; -*) j=$((j+1)) ;; *) break ;; esac; done
            case "${w[$j]}" in pr) ;; *$'\007'*) unsure=1; continue ;; *) continue ;; esac
            j=$((j+1))
            while [ $j -lt $n ]; do case "${w[$j]}" in -R|--repo) j=$((j+2)) ;; -*) j=$((j+1)) ;; *) break ;; esac; done
            case "${w[$j]}" in
              checkout|co) mark "$here" ;;
              create|new)
                ghhelp "$j" && continue
                pushin "$here" ;;
              ready)
                ghhelp "$j" && continue
                for ((k = j + 1; k < n; k++)); do [ "${w[$k]}" = --undo ] && continue 2; done
                pushin "$here" ;;
              *$'\007'*) unsure=1 ;;
            esac ;;
          bash|sh|zsh|dash|ksh)
            j=$((i+1))
            while [ $j -lt $n ]; do
              case "${w[$j]}" in
                --*) j=$((j+1)) ;;
                -o|+o|-O|+O) j=$((j+2)) ;;
                -*c*) k=$((j+1)); [ "${w[$k]}" = -- ] && k=$((k+1)); saved=$here; scan "${w[$k]}"; here=$saved; break ;;
                -*) j=$((j+1)) ;;
                *) break ;;
              esac
            done ;;
          eval)
            # `eval` runs in the current shell: a `cd` in it lasts.
            IFS=' '; a="${w[*]:$((i+1))}"; IFS=$'\n'
            scan "$a" ;;
        esac
      done
      if [ "$chg" = 1 ]; then here=$outer; fi
    }
    deny() {
      printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"%s"}}\n' "$1"
      exit 0
    }
    # Reading a call is linear in its size, with a cost for each command
    # (a few ms for a `cd`), push (several git runs) and each substitution in a
    # here-document (an awk run). Each has a limit that is checked before the
    # work it bounds (the call's size at the start, the commands and pushes as
    # they are met, the substitutions here), and a call past one is held, with
    # a message saying which, rather than read.
    subs=$(printf '%s' "$cmd" | awk 'BEGIN { RS = "\034" } { s = s $0 } END { print gsub(/\$\(|`|\(\(/, "&", s) }')
    case "$subs" in ""|*[!0-9]*) subs=0 ;; esac
    if [ "$subs" -gt 1000 ]; then
      deny "This call has more than 1000 command substitutions in it, more than Gannin's local review reads in the time it has, so it is blocked to be safe. Split it into smaller calls."
    fi
    here=$(resolve "" "$cwd" literal) || here=""
    start=$here
    scan "$cmd"
    # Writes a request for a round on commit $2 in directory $1, or holds the
    # call saying why it couldn't.
    ask() {
      local tmp token
      # The request is a line a field, so a folder name with a line break in it
      # can't be written.
      case "$1" in
        *$'\n'*|*$'\r'*) deny "This is held, but Gannin's local review can't take a folder whose name has a line break in it. Push from a checkout whose path has none." ;;
      esac
      need mkdir; need mv; need date; need rm
      token="$(date +%s)-$$-$RANDOM"
      # One file for each request, in a folder of their own: calls held at the
      # same moment can't replace each other's. It is written under a name
      # starting with a dot and moved to its own name, so Gannin never reads one
      # that is half written.
      tmp="$dir/gate-requests/.$token"
      if mkdir -p "$dir/gate-requests" 2>/dev/null && printf '%s\n%s\n%s\n' "$token" "$1" "$2" 2>/dev/null > "$tmp" && mv -f "$tmp" "$dir/gate-requests/$token" 2>/dev/null; then
        return 0
      fi
      rm -f "$tmp" 2>/dev/null
      deny "This is held, but Gannin's local review couldn't start: it can't write to this session's folder. Tell the person running the session."
    }
    waiting="Its findings will come to you here: wait for them without pushing, deal with them, then push again."
    # The commit isn't made yet, so there is nothing to review: what is checked
    # out now may already be clear, and a request for it would let the new one go.
    [ "$early" = 1 ] && deny "This call commits (or checks out, pulls or the like) before it pushes, and Gannin's local review has to see the commit that is pushed. Do that first, then push in a call of its own."
    [ "$undet" = 1 ] && deny "This push names what it pushes with a command substitution that Gannin's local review can't evaluate, so it can't tell what is pushed. Push with an explicit branch name (git push origin <branch>) instead."
    # Gannin reviews what is checked out, so it can't clear a branch that isn't.
    [ "$elsewhere" = 1 ] && deny "This pushes a branch that isn't the one checked out (or every branch), and Gannin's local review only covers the checked out commit. Check the branch out in its worktree, and push it from there with a plain git push."
    if [ -n "$heldsha" ]; then
      ask "$held" "$heldsha"
      deny "This is held until Gannin's local review is clear, and it has started on ${heldsha:0:7}. $waiting"
    fi
    [ "$unsure" = 1 ] || exit 0
    # A push it can't place: review what is checked out where the call runs,
    # if that isn't clear yet, and ask for a push it can follow.
    plain="Push with a plain git push from inside the worktree, or git -C and its full path, so Gannin can tell what is pushed."
    heldsha=""; prefs=(); pall=0; pdel=0
    push "$start"
    if [ -n "$heldsha" ]; then
      ask "$held" "$heldsha"
      deny "Gannin couldn't tell which repository this pushes from, so it is held, and the local review has started on ${heldsha:0:7}, the commit checked out where the call runs. $waiting $plain"
    fi
    deny "Gannin couldn't tell which repository this pushes from, so it is held. $plain"
    """#
}
