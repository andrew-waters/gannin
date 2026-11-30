import Foundation

/// The gate on a session's `git push`, `gh pr create` and `gh pr ready`: a
/// `PreToolUse` hook in its settings that holds each it recognises until the
/// workflow's local review (`LocalReview`) is clear for the commit being
/// pushed. It recognises commands by their words, not by running them as the
/// shell would, so a push that is encoded, scripted or run from a file gets
/// round it. It keeps a session to the review; never describe it as a
/// security boundary.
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
    /// or bash fails, the call is blocked (exit 2).
    ///
    /// What it holds: it takes the command out of the call's JSON (the first
    /// `command` of its `tool_input`; a call it can't read, or a Bash call with
    /// no command, is blocked), splits it into parts at newlines, `;`, `&`,
    /// `|`, brackets, backticks and `$(` outside quotes, and reads each part's
    /// command word, past `VAR=value` and wrappers, named by their path or
    /// not, such as `env` (and what `env -S` is given), `sudo -u x`, `nice -n
    /// 5` and `timeout 60`. A part is a push when that word is `git` (in any
    /// letter case) followed by `push` (after git's own options, such as `-C
    /// <dir>` and `-c k=v`), or `gh pr create` (or `new`) or `gh pr ready`;
    /// what `bash -c` and `eval` run, what is in `$( )` and backticks (inside
    /// double quotes too) and in the body of a here-document that expands
    /// them is read the same way. A part that only mentions the words, `git
    /// push --dry-run` and `--help` (`-n` and `-h` too, in a bundle such as
    /// `-nv`), a deletion (`--delete`, `-d`, `:branch`) and `gh pr ready
    /// --undo` are let through. Every call is split this way, whatever its
    /// raw text says: quotes and backslashes can spell a word out of pieces
    /// (`git pu''sh`).
    ///
    /// It is a nudge for a session, not a boundary: a push built from a
    /// variable, an alias, a script, a wrapper it doesn't know,
    /// `git -c alias.p=push p`, `echo ... | sh`, a here-document fed to a
    /// shell, `git subtree push` or `gh api` gets round it, as does
    /// `gh pr create --head <other branch>`. It follows the shell's quoting
    /// only as far as it needs to: a `case` pattern's `)` inside a `$( )`
    /// ends it early, and a `cd` in one element of a pipeline carries on past
    /// it.
    ///
    /// A push runs in the directory its `git -C` names, else the last `cd`
    /// before it in the call (one inside `( )`, `$( )` or backticks lasts to
    /// their end), else the call's `cwd`: Claude's current directory, not the
    /// session's folder. `~`, `$HOME` and relative paths are followed; the
    /// `cwd` itself is taken literally, whatever characters its name has.
    /// Then:
    /// - A push in a directory that isn't a git repository, or has no commit
    ///   yet, is let through: there is nothing to review.
    /// - The call is held while any of its pushes is of a HEAD not in
    ///   `gate-clear`, and the request is for the first of them.
    /// - A push after a `git commit` (or a checkout of a branch or commit, a
    ///   pull, `gh pr checkout`, `git update-ref`, `git branch -f` or anything
    ///   else that moves HEAD) in the same call, in the same repository, is
    ///   held with no request: the commit it would push isn't made yet. Claude
    ///   is asked to push in a call of its own. Restoring files (`git checkout
    ///   -- f`, `git reset HEAD f`) doesn't move HEAD.
    /// - A push that names a branch other than the checked out one
    ///   (`git push origin other`, `--all`, `--mirror`, a refspec with a `*`,
    ///   a bare `:`, or a command substitution) is held with no request
    ///   unless that commit is already clear: a round reviews what is checked
    ///   out, so it can't clear another branch. A tag, a deletion or a
    ///   refspec that doesn't resolve here is not looked at.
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
        return #"s=$(printf %s \#(script) | base64 -d) && [ -n "$s" ] && bash -c "$s" || { echo "Gannin's local review couldn't run here, so this is blocked to be safe." >&2; exit 2; }"#
    }

    /// The hook's script, run with the tool call's JSON on standard input.
    /// It is written for bash 3.2, the Mac's own, and run by the first bash
    /// on the box's `PATH`. It writes no temporary file but its request's.
    private static let check = #"""
    # Bytes, not characters: in a UTF-8 locale sed refuses a line that isn't
    # valid UTF-8, and a command with such text in it would go unread.
    export LC_ALL=C
    IFS= read -r -d '' input
    # Never decide from the raw JSON that a call has no push in it: quotes and
    # backslashes can split a word (`git pu''sh`) so that it reads as no word
    # at all until the command is split into words below.
    need() {
      command -v "$1" >/dev/null 2>&1 || { echo "Gannin's local review needs $1, which isn't on this box." >&2; exit 1; }
    }
    need sed; need awk
    gitok=0
    # Git is needed only once a call looks like a push.
    needgit() {
      [ "$gitok" = 1 ] && return
      need git
      git --version >/dev/null 2>&1 || { echo "Gannin's local review couldn't run git here." >&2; exit 1; }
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
    { s = s " " $0 }
    END {
      n = length(s); depth = 0; key = ""; haskey = 0
      for (i = 1; i <= n; i++) {
        c = substr(s, i, 1)
        if (c == "\"") {
          v = ""
          for (i++; i <= n; i++) {
            c = substr(s, i, 1)
            if (c == "\\") { v = v substr(s, i, 2); i++; continue }
            if (c == "\"") break
            v = v c
          }
          k = i + 1
          while (k <= n && index(" \t\r", substr(s, k, 1)) > 0) k++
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
    # Takes JSON's escapes out of a string. \uXXXX only stands for a control
    # character in what Claude Code sends, so it becomes a space.
    decode='{
      s = $0; o = ""
      while ((k = index(s, "\\")) > 0) {
        o = o substr(s, 1, k - 1); d = substr(s, k + 1, 1); s = substr(s, k + 2)
        if (d == "n") o = o "\n"; else if (d == "t") o = o "\t"; else if (d == "r") o = o "\r"
        else if (d == "u") { o = o " "; s = substr(s, 5) }
        else if (d == "b" || d == "f") o = o " "
        else o = o d
      }
      printf "%s", o s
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
    function word() {
      if (inw) {
        gsub(/\n/, " ", w)
        if (drop) { if (hd) { delim = w; dq = wq; hd = 0 }; drop = 0 }
        else seg = seg (seg == "" ? "" : "\037") w
      }
      w = ""; inw = 0; wq = 0
    }
    function flush() { word(); if (seg != "") print seg; seg = ""; drop = 0; hd = 0 }
    function enter() { flush(); print "\002"; pd++ }
    function leave() { flush(); if (pd > 0) { print "\003"; pd-- } }
    # Where the `((` at p ends, when what is there reads as arithmetic (it ends
    # in `))`), else 0. Arithmetic runs no command, and its `<<` is a shift.
    function arithend(p,   d, e, ch) {
      d = 0
      for (e = p; e <= n; e++) {
        ch = substr(s, e, 1)
        if (ch == "(") d++
        else if (ch == ")") { d--; if (d == 0) break }
      }
      if (e > n || substr(s, e - 1, 1) != ")") return 0
      return e
    }
    # The commands in `$(` and backticks in the body b of a here-document that
    # expands them, as \004 lines.
    function hdbody(b,   m, k, e, ch, d) {
      m = length(b)
      for (k = 1; k <= m; k++) {
        ch = substr(b, k, 1)
        if (ch == "\\") { k++; continue }
        if (ch == "$" && substr(b, k + 1, 1) == "(") {
          d = 0
          for (e = k + 1; e <= m; e++) {
            ch = substr(b, e, 1)
            if (ch == "(") d++
            else if (ch == ")") { d--; if (d == 0) break }
          }
          print "\004" substr(b, k + 2, e - k - 2)
          k = e
        } else if (ch == "`") {
          e = index(substr(b, k + 1), "`")
          if (e > 0) { print "\004" substr(b, k + 1, e - 1); k = k + e }
        }
      }
    }
    { s = s (NR > 1 ? "\n" : "") $0 }
    END {
      n = length(s); q = ""
      for (i = 1; i <= n; i++) {
        c = substr(s, i, 1)
        if (q == "\047") { if (c == "\047") q = ""; else w = w c; continue }
        if (q == "\"") {
          if (c == "\"") q = ""
          else if (c == "\\" && i < n && index("\"\\$`\n", substr(s, i + 1, 1))) { i++; if (substr(s, i, 1) != "\n") w = w substr(s, i, 1) }
          else if (c == "$" && substr(s, i + 1, 2) == "((" && (e = arithend(i + 1)) > 0) { w = w "0"; i = e }
          else if (c == "$" && i < n && substr(s, i + 1, 1) == "(") {
            i++; w = w "\007"; sp++; sseg[sp] = seg; sw[sp] = w; dep[sp] = 0; kind[sp] = "p"
            seg = ""; w = ""; inw = 0; q = ""; print "\002"; pd++
          }
          else if (c == "`") {
            w = w "\007"; sp++; sseg[sp] = seg; sw[sp] = w; dep[sp] = 0; kind[sp] = "b"
            seg = ""; w = ""; inw = 0; q = ""; print "\002"; pd++
          }
          else w = w c
          continue
        }
        if (c == "\\") { wq = 1; i++; if (i <= n && substr(s, i, 1) != "\n") { w = w substr(s, i, 1); inw = 1 }; continue }
        # A dollar sign before a quote is dropped: the quote is read as a plain
        # one, and the escapes a `$` and single quote allow are not followed.
        if (c == "$" && i < n && index("\047\"", substr(s, i + 1, 1))) continue
        if (c == "\047" || c == "\"") { q = c; inw = 1; wq = 1; continue }
        if (c == " " || c == "\t") { word(); continue }
        if (c == "\n") {
          flush()
          body = ""
          while (delim != "" && i < n) {
            rest = substr(s, i + 1); j = index(rest, "\n")
            line = j ? substr(rest, 1, j - 1) : rest
            i = j ? i + j : n
            if (strip) sub(/^\t+/, "", line)
            if (line == delim) break
            if (!dq) body = body line "\005"
          }
          if (body != "") hdbody(body)
          delim = ""; strip = 0; dq = 0
          continue
        }
        # The end of a `$(` or backtick opened inside double quotes takes up the
        # quoted word it was in again.
        if (c == ")" && sp > 0 && kind[sp] == "p") {
          leave()
          if (dep[sp] > 0) dep[sp]--
          else { seg = sseg[sp]; w = sw[sp]; inw = 1; q = "\""; sp-- }
          continue
        }
        if (c == "`" && sp > 0 && kind[sp] == "b") {
          leave(); seg = sseg[sp]; w = sw[sp]; inw = 1; q = "\""; sp--
          continue
        }
        if (c == "(") {
          if (substr(s, i + 1, 1) == "(" && seg == "" && !inw && (e = arithend(i)) > 0) { i = e; continue }
          if (sp > 0) dep[sp]++
          enter(); continue
        }
        if (c == ")") { leave(); continue }
        if (c == "$" && substr(s, i + 1, 2) == "((" && (e = arithend(i + 1)) > 0) { w = w "0"; inw = 1; i = e; continue }
        if (c == "$" && i < n && substr(s, i + 1, 1) == "(") { if (sp > 0) dep[sp]++; w = w "\007"; inw = 1; enter(); i++; continue }
        if (c == "`") {
          if (bt) { leave(); bt = 0 }
          else { w = w "\007"; inw = 1; enter(); bt = 1 }
          continue
        }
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
        w = w c; inw = 1
      }
      flush()
      if (q != "" || sp > 0 || bt) print "\001"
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
        case "$p" in *'$'*|*'`'*|*$'\007'*|"~"*) return 1 ;; esac
      fi
      [ -n "$p" ] || return 1
      case "$p" in /*) ;; *) [ -n "$1" ] || return 1; p=$1/$p ;; esac
      (CDPATH= cd -- "$p" 2>/dev/null && pwd)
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
    # The directories an earlier command of the call moved HEAD in (`git commit`,
    # a checkout, `gh pr checkout` and the like), or all of them (`movedall`)
    # when the directory of one couldn't be worked out. A push after one in the
    # same repository would push a commit that isn't made yet.
    movedin=(); movedall=0
    mark() { if [ -n "$1" ]; then movedin[${#movedin[@]}]=$1; else movedall=1; fi; }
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
    # What a `git push` names, set by scan before it calls push: the refspecs
    # after the remote, and whether it is `--all` or `--mirror`, or `--delete`.
    prefs=(); pall=0; pdel=0
    # A push from directory $1 (empty when it isn't known). The first commit
    # not let through yet is the one held. A push of a branch that isn't the
    # one checked out can't be reviewed from this worktree, so it is held
    # with no request (`elsewhere`) unless that branch's commit is clear. A
    # deletion sends no commit, so it is never held. A refspec that names every
    # branch (`--all`, `--mirror`, a `*`, a bare `:`) or has a command
    # substitution in it (marked \007) is read as a push of other branches too.
    push() {
      local sha r src t top m alld=1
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
      sha=$(git -C "$1" rev-parse --verify -q HEAD 2>/dev/null) || return 0
      [ "$pdel" = 1 ] && return 0
      if [ "$pall" = 1 ]; then elsewhere=1; return; fi
      if [ ${#prefs[@]} -gt 0 ]; then
        for r in "${prefs[@]}"; do
          case "${r#+}" in :?*) ;; *) alld=0 ;; esac
        done
        [ $alld = 1 ] && return 0
        for r in "${prefs[@]}"; do
          r=${r#+}
          case "$r" in
            *$'\007'*|:|*'*'*) elsewhere=1; return ;;
            :?*) continue ;;
          esac
          src=${r%%:*}
          case "$src" in ""|HEAD|@) continue ;; esac
          git -C "$1" show-ref --verify -q "refs/tags/$src" 2>/dev/null && continue
          t=$(git -C "$1" rev-parse --verify -q "$src^{commit}" 2>/dev/null) || continue
          [ "$t" = "$sha" ] || cleared "$t" || { elsewhere=1; return; }
        done
      fi
      cleared "$sha" && return 0
      [ -n "$heldsha" ] || { held=$1; heldsha=$sha; }
    }
    # Finds the pushes in command text $1, following `cd` in `here`. A `cd` in
    # a subshell or a command substitution lasts to its end, as in the shell.
    scan() {
      local segs seg w n i j a b cmd sub d f wrap wname dur saved pgd pwt k skip nth t IFS=$'\n'
      local stk; stk=()
      segs=$(printf '%s' "$1" | awk "$split") || { unsure=1; return; }
      for seg in $segs; do
        case "$seg" in
          $'\002') stk[${#stk[@]}]=$here; continue ;;
          $'\003')
            k=${#stk[@]}
            if [ $k -gt 0 ]; then here=${stk[$((k-1))]}; unset "stk[$((k-1))]"; fi
            continue ;;
          $'\004'*) t=${seg#$'\004'}; t=${t//$'\005'/$'\n'}; saved=$here; scan "$t"; here=$saved; continue ;;
        esac
        # Words split wrongly could hide a push, so one that may be in there is
        # held as one it can't place.
        if [ "$seg" = $'\001' ]; then case "$1" in *git*push*|*gh*pr*) unsure=1 ;; esac; continue; fi
        IFS=$us; w=($seg); IFS=$'\n'
        n=${#w[@]}; i=0; wrap=0; wname=""; dur=0; pgd=""; pwt=""
        prefs=(); pall=0; pdel=0
        # Past `VAR=value`, wrappers such as env (named by their path or not),
        # and shell keywords. A wrapper's own options that take a value (`sudo
        # -u x`, `nice -n 5`, `timeout -s KILL 60`) are skipped with it, and
        # what `env -S` is given is a command of its own.
        while [ $i -lt $n ]; do
          a=${w[$i]}
          b=$a; case "$a" in -*) ;; *) b=${a##*/} ;; esac
          if [[ $a =~ ^[A-Za-z_][A-Za-z0-9_]*= ]]; then
            case "$a" in GIT_DIR=*) pgd=${a#GIT_DIR=} ;; GIT_WORK_TREE=*) pwt=${a#GIT_WORK_TREE=} ;; esac
            i=$((i+1)); continue
          fi
          case "$b" in
            env|command|exec|nohup|time|sudo|nice|builtin|timeout|xargs|coproc|stdbuf|caffeinate|setsid) wrap=1; wname=$b; dur=0; [ "$b" = timeout ] && dur=1 ;;
            '!'|'{'|'}'|if|then|else|elif|do|while|until) ;;
            -*)
              [ $wrap = 1 ] || break
              case "$wname:$a" in
                env:-S|env:--split-string) saved=$here; scan "${w[$((i+1))]}"; here=$saved; i=$((i+1)) ;;
                env:-S?*) saved=$here; scan "${a#-S}"; here=$saved ;;
                env:-u|env:-C|env:--unset|env:--chdir|sudo:-[ugCDhprtURT]|sudo:--user|sudo:--group|nice:-n|exec:-a|timeout:-s|timeout:-k|xargs:-[nILPdEs]|time:-[fo]|caffeinate:-[tw]) i=$((i+1)) ;;
              esac ;;
            *) if [ $wrap = 1 ] && [ $dur = 1 ]; then dur=0; else break; fi ;;
          esac
          i=$((i+1))
        done
        [ $i -lt $n ] || continue
        cmd=${w[$i]##*/}
        # The filesystem here doesn't tell GIT from git, so the shell runs both.
        case "$cmd" in [Gg][Ii][Tt]) cmd=git ;; [Gg][Hh]) cmd=gh ;; esac
        case "$cmd" in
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
                  -C) d=$(resolve "$d" "${w[$((j+1))]}") || d=""; j=$((j+2)) ;;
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
            fi
            case "$sub" in
              push)
                prefs=(); pall=0; pdel=0; skip=0; nth=0; k=$((j+1))
                # Indexed, not `"${w[@]:$k}"`: with a newline for IFS, the Mac's
                # bash 3.2 joins a slice into one word.
                while [ $k -lt $n ]; do
                  a=${w[$k]}; k=$((k+1))
                  if [ $skip = 1 ]; then skip=0; continue; fi
                  case "$a" in
                    --dry-run|--help) continue 2 ;;
                    --all|--mirror) pall=1 ;;
                    --delete) pdel=1 ;;
                    --push-option|--receive-pack|--exec|--repo) skip=1 ;;
                    --*) ;;
                    # Short options bundle (`-nv`): `n` is a dry run, `h` is help,
                    # `d` a deletion, and `o` takes the next word as its value.
                    -?*)
                      f=${a#-}
                      case "$f" in
                        o*) [ "$f" = o ] && skip=1 ;;
                        *[nh]*) continue 2 ;;
                        *d*) pdel=1 ;;
                      esac ;;
                    *) nth=$((nth+1)); [ $nth -gt 1 ] && prefs+=("$a") ;;
                  esac
                done
                push "$d" ;;
              update-ref|symbolic-ref) mark "$d" ;;
              branch)
                for ((k = j + 1; k < n; k++)); do
                  case "${w[$k]}" in --force|--move|--copy|-[fMmCc]*|-[!-]*[fMmCc]*) mark "$d" ;; esac
                done ;;
              commit|merge|rebase|pull|am|cherry-pick|revert|switch) mark "$d" ;;
              checkout|reset) headmoves "$sub" "$j" && mark "$d" ;;
            esac ;;
          gh)
            j=$((i+1))
            while [ $j -lt $n ]; do case "${w[$j]}" in -R|--repo|--hostname) j=$((j+2)) ;; -*) j=$((j+1)) ;; *) break ;; esac; done
            [ "${w[$j]}" = pr ] || continue
            j=$((j+1))
            while [ $j -lt $n ]; do case "${w[$j]}" in -R|--repo) j=$((j+2)) ;; -*) j=$((j+1)) ;; *) break ;; esac; done
            case "${w[$j]}" in
              checkout|co) mark "$here" ;;
              create|new) push "$here" ;;
              ready)
                for ((k = j + 1; k < n; k++)); do [ "${w[$k]}" = --undo ] && continue 2; done
                push "$here" ;;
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
            IFS=' '; a="${w[*]:$((i+1))}"; IFS=$'\n'
            saved=$here; scan "$a"; here=$saved ;;
        esac
      done
    }
    here=$(resolve "" "$cwd" literal) || here=""
    start=$here
    scan "$cmd"
    deny() {
      printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"%s"}}\n' "$1"
      exit 0
    }
    # Writes a request for a round on commit $2 in directory $1, or holds the
    # call saying why it couldn't.
    ask() {
      local tmp="$dir/gate-request.$$.$RANDOM"
      need mkdir; need mv; need date; need rm
      mkdir -p "$dir" 2>/dev/null && printf '%s\n%s\n%s\n' "$(date +%s)-$$" "$1" "$2" 2>/dev/null > "$tmp" && mv -f "$tmp" "$dir/gate-request" 2>/dev/null && return 0
      rm -f "$tmp" 2>/dev/null
      deny "This is held, but Gannin's local review couldn't start: it can't write to this session's folder. Tell the person running the session."
    }
    waiting="Its findings will come to you here: wait for them without pushing, deal with them, then push again."
    # The commit isn't made yet, so there is nothing to review: what is checked
    # out now may already be clear, and a request for it would let the new one go.
    [ "$early" = 1 ] && deny "This call commits (or checks out, pulls or the like) before it pushes, and Gannin's local review has to see the commit that is pushed. Do that first, then push in a call of its own."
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
