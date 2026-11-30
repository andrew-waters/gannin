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
    /// What it holds: it takes the command out of the call's JSON, splits it
    /// into parts at newlines, `;`, `&`, `|`, brackets and `$(` outside
    /// quotes, and reads each part's command word, past `VAR=value` and
    /// wrappers such as `env`, `sudo -u x`, `nice -n 5` and `timeout 60`. A
    /// part is a push when that word is `git` (in any letter case) followed
    /// by `push` (after git's own options, such as `-C <dir>` and `-c k=v`),
    /// or `gh pr create` (or `new`) or `gh pr ready`; what `bash -c` and
    /// `eval` run is read the same way. A part that only mentions the words,
    /// `git push --dry-run` and `--help`, `git push --delete` and
    /// `gh pr ready --undo` are let through. Every call is split this way,
    /// whatever its raw text says: quotes and backslashes can spell a word
    /// out of pieces (`git pu''sh`).
    ///
    /// It is a nudge for a session, not a boundary: a push built from a
    /// variable, an alias, a script, `git -c alias.p=push p`, `echo ... | sh`,
    /// a here-document fed to a shell or `gh api` gets round it, as does
    /// `gh pr create --head <other branch>`.
    ///
    /// A push runs in the directory its `git -C` names, else the last `cd`
    /// before it in the call, else the call's `cwd`: Claude's current
    /// directory, not the session's folder. `~`, `$HOME` and relative paths
    /// are followed. Then:
    /// - A push in a directory that isn't a git repository, or has no commit
    ///   yet, is let through: there is nothing to review.
    /// - The call is held while any of its pushes is of a HEAD not in
    ///   `gate-clear`, and the request is for the first of them.
    /// - A push after a `git commit` (or a checkout, pull, `gh pr checkout`,
    ///   `git update-ref`, `git branch -f` or anything else that moves HEAD)
    ///   in the same call is held with no request: the commit it would push
    ///   isn't made yet. Claude is asked to push in a call of its own.
    /// - A push that names a branch other than the checked out one
    ///   (`git push origin other`, `--all`, `--mirror`) is held with no
    ///   request unless that commit is already clear: a round reviews what is
    ///   checked out, so it can't clear another branch. A tag, a deletion or
    ///   a refspec that doesn't resolve here is not looked at.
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
    /// It runs in bash 3.2, the Mac's own, and writes no temporary file but
    /// its request's.
    private static let check = #"""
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
    # A string field of the call's JSON as it is written there, escapes and all.
    raw() { printf '%s' "$input" | sed -nE 's/.*"'"$1"'"[[:space:]]*:[[:space:]]*"(([^"\\]|\\.)*)".*/\1/p' | sed -n 1p; }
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
    # dropped. A `$(` inside double quotes is read as a command of its own, as
    # the shell does, so the here-document in `git commit -m "$(cat <<EOF`
    # is skipped whatever quotes its text has. A line of \001 means its quotes
    # or brackets don't pair up.
    split='
    function word() {
      if (inw) {
        gsub(/\n/, " ", w)
        if (drop) { if (hd) { delim = w; hd = 0 }; drop = 0 }
        else seg = seg (seg == "" ? "" : "\037") w
      }
      w = ""; inw = 0
    }
    function flush() { word(); if (seg != "") print seg; seg = ""; drop = 0; hd = 0 }
    { s = s (NR > 1 ? "\n" : "") $0 }
    END {
      n = length(s); q = ""
      for (i = 1; i <= n; i++) {
        c = substr(s, i, 1)
        if (q == "\047") { if (c == "\047") q = ""; else w = w c; continue }
        if (q == "\"") {
          if (c == "\"") q = ""
          else if (c == "\\" && i < n && index("\"\\$`\n", substr(s, i + 1, 1))) { i++; if (substr(s, i, 1) != "\n") w = w substr(s, i, 1) }
          else if (c == "$" && i < n && substr(s, i + 1, 1) == "(") {
            i++; sp++; sseg[sp] = seg; sw[sp] = w; dep[sp] = 0
            seg = ""; w = ""; inw = 0; q = ""
          }
          else w = w c
          continue
        }
        if (c == "\\") { i++; if (i <= n && substr(s, i, 1) != "\n") { w = w substr(s, i, 1); inw = 1 }; continue }
        # `$'push'` and `$"push"` quote like `'push'` and "push".
        if (c == "$" && i < n && index("\047\"", substr(s, i + 1, 1))) continue
        if (c == "\047" || c == "\"") { q = c; inw = 1; continue }
        if (c == " " || c == "\t") { word(); continue }
        if (c == "\n") {
          flush()
          while (delim != "" && i < n) {
            rest = substr(s, i + 1); j = index(rest, "\n")
            line = j ? substr(rest, 1, j - 1) : rest
            i = j ? i + j : n
            if (strip) sub(/^\t+/, "", line)
            if (line == delim) break
          }
          delim = ""; strip = 0
          continue
        }
        # The end of a `$(` opened inside double quotes takes up the quoted word
        # it was in again.
        if (c == ")" && sp > 0) {
          flush()
          if (dep[sp] > 0) dep[sp]--
          else { seg = sseg[sp]; w = sw[sp]; inw = 1; q = "\""; sp-- }
          continue
        }
        if (c == "(" && sp > 0) dep[sp]++
        if (c == "$" && i < n && substr(s, i + 1, 1) == "(") { if (sp > 0) dep[sp]++; flush(); i++; continue }
        if (index(";&|()`", c)) { flush(); continue }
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
      if (q != "" || sp > 0) print "\001"
    }'
    [ "$(raw tool_name)" = Bash ] || exit 0
    cmd=$(raw command | awk "$decode")
    cwd=$(raw cwd | awk "$decode")
    # The directory that path $2 names from directory $1 (empty when it isn't
    # known), as `cd` would go; fails when it can't be worked out or isn't there.
    resolve() {
      local p=$2
      case "$p" in
        "~"|"~/"*) [ -n "$HOME" ] || return 1; p=$HOME${p#"~"} ;;
        '$HOME'|'$HOME/'*) [ -n "$HOME" ] || return 1; p=$HOME${p#'$HOME'} ;;
        '${HOME}'|'${HOME}/'*) [ -n "$HOME" ] || return 1; p=$HOME${p#'${HOME}'} ;;
      esac
      case "$p" in ""|*'$'*|*'`'*|"~"*) return 1 ;; esac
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
    held=""; heldsha=""; unsure=0; moved=0; early=0; elsewhere=0
    # What a `git push` names, set by scan before it calls push: the refspecs
    # after the remote, and whether it is `--all` or `--mirror`, or `--delete`.
    prefs=(); pall=0; pdel=0
    # A push from directory $1 (empty when it isn't known). The first commit
    # not let through yet is the one held. A push of a branch that isn't the
    # one checked out can't be reviewed from this worktree, so it is held
    # with no request (`elsewhere`) unless that branch's commit is clear.
    push() {
      local sha r src t
      [ "$moved" = 1 ] && { early=1; return; }
      [ -n "$1" ] || { unsure=1; return; }
      needgit
      git -C "$1" rev-parse --git-dir >/dev/null 2>&1 || return 0
      sha=$(git -C "$1" rev-parse --verify -q HEAD 2>/dev/null) || return 0
      [ "$pdel" = 1 ] && return 0
      if [ "$pall" = 1 ]; then elsewhere=1; return; fi
      for r in "${prefs[@]}"; do
        src=${r%%:*}; src=${src#+}
        case "$src" in ""|HEAD|@) continue ;; esac
        git -C "$1" show-ref --verify -q "refs/tags/$src" 2>/dev/null && continue
        t=$(git -C "$1" rev-parse --verify -q "$src^{commit}" 2>/dev/null) || continue
        [ "$t" = "$sha" ] || cleared "$t" || { elsewhere=1; return; }
      done
      cleared "$sha" && return 0
      [ -n "$heldsha" ] || { held=$1; heldsha=$sha; }
    }
    # Finds the pushes in command text $1, following `cd` in `here`.
    scan() {
      local segs seg w n i j a cmd sub d wrap wname dur saved pgd pwt k skip nth IFS=$'\n'
      segs=$(printf '%s' "$1" | awk "$split") || { unsure=1; return; }
      for seg in $segs; do
        # Words split wrongly could hide a push, so one that may be in there is
        # held as one it can't place.
        if [ "$seg" = $'\001' ]; then case "$1" in *git*push*|*gh*pr*) unsure=1 ;; esac; continue; fi
        IFS=$us; w=($seg); IFS=$'\n'
        n=${#w[@]}; i=0; wrap=0; wname=""; dur=0; pgd=""; pwt=""
        prefs=(); pall=0; pdel=0
        # Past `VAR=value`, wrappers such as env, and shell keywords. A
        # wrapper's own options that take a value (`sudo -u x`, `nice -n 5`,
        # `timeout -s KILL 60`) are skipped with it.
        while [ $i -lt $n ]; do
          a=${w[$i]}
          if [[ $a =~ ^[A-Za-z_][A-Za-z0-9_]*= ]]; then
            case "$a" in GIT_DIR=*) pgd=${a#GIT_DIR=} ;; GIT_WORK_TREE=*) pwt=${a#GIT_WORK_TREE=} ;; esac
            i=$((i+1)); continue
          fi
          case "$a" in
            env|command|exec|nohup|time|sudo|nice|builtin|timeout|xargs|coproc) wrap=1; wname=$a; dur=0; [ "$a" = timeout ] && dur=1 ;;
            '!'|'{'|'}'|if|then|else|elif|do|while|until) ;;
            -*)
              [ $wrap = 1 ] || break
              case "$wname:$a" in
                env:-u|env:-C|env:-S|env:--unset|env:--chdir|sudo:-[ugCDhprtURT]|sudo:--user|sudo:--group|nice:-n|exec:-a|timeout:-s|timeout:-k|xargs:-[nILPdEs]|time:-[fo]) i=$((i+1)) ;;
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
                skip=0; nth=0; k=$((j+1))
                # Indexed, not `"${w[@]:$k}"`: with a newline for IFS, the Mac's
                # bash 3.2 joins a slice into one word.
                while [ $k -lt $n ]; do
                  a=${w[$k]}; k=$((k+1))
                  if [ $skip = 1 ]; then skip=0; continue; fi
                  case "$a" in
                    --dry-run|-n|--help|-h) continue 2 ;;
                    --all|--mirror) pall=1 ;;
                    -d|--delete) pdel=1 ;;
                    -o|--push-option|--receive-pack|--exec|--repo) skip=1 ;;
                    -*) ;;
                    *) nth=$((nth+1)); [ $nth -gt 1 ] && prefs+=("$a") ;;
                  esac
                done
                push "$d" ;;
              update-ref|symbolic-ref) moved=1 ;;
              branch)
                for ((k = j + 1; k < n; k++)); do
                  case "${w[$k]}" in --force|--move|--copy|-[fMmCc]*|-[!-]*[fMmCc]*) moved=1 ;; esac
                done ;;
              commit|merge|rebase|pull|am|cherry-pick|revert|reset|checkout|switch) moved=1 ;;
            esac ;;
          gh)
            j=$((i+1))
            while [ $j -lt $n ]; do case "${w[$j]}" in -R|--repo|--hostname) j=$((j+2)) ;; -*) j=$((j+1)) ;; *) break ;; esac; done
            [ "${w[$j]}" = pr ] || continue
            j=$((j+1))
            while [ $j -lt $n ]; do case "${w[$j]}" in -R|--repo) j=$((j+2)) ;; -*) j=$((j+1)) ;; *) break ;; esac; done
            case "${w[$j]}" in
              checkout|co) moved=1 ;;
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
                -*c*) saved=$here; scan "${w[$((j+1))]}"; here=$saved; break ;;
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
    here=$(resolve "" "$cwd") || here=""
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
