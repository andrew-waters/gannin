import Foundation

/// A throwaway copy of a session's worktree for a reviewer to run in, so
/// whatever it changes is discarded with the copy. Pair review's extra
/// reviewers (`ExtraReviewer.script`) and a local review's Claude Code
/// reviewer (`ClaudeCodeProvider.reviewScript`) both use it.
nonisolated enum WorktreeCopy {
    /// Bash lines that copy the folder `$src` names to `$d/project`. `$d`
    /// must be an existing private folder that the calling script removes
    /// when it ends; the copy's git lives in `$d/git`. They exit 1, saying
    /// why on standard error, when the copy can't be made.
    ///
    /// A worktree's `.git` file points at its admin directory in the main
    /// clone, so a git command run in a plain copy would change the real
    /// index, HEAD and branch. Each `.git` file in the copy is pointed at a
    /// private copy of that admin directory and of the clone's refs and
    /// config instead, borrowing the clone's objects read only (an
    /// alternate), so commits, checkouts and resets stay in the copy.
    static let lines: [String] = [
        // A copy-on-write clone where the volume has them, which is
        // quick however big the worktrees are.
        #"cp -cRP "$src" "$d/project" 2>/dev/null || { rm -rf "$d/project"; cp -RP "$src" "$d/project"; } || { echo "Couldn't copy the worktree" >&2; exit 1; }"#,
        #"n=0"#,
        #"find "$d/project" -maxdepth 3 -name .git -type f | while IFS= read -r f; do"#,
        #"  n=$((n + 1))"#,
        #"  gitdir=$(sed -n 's/^gitdir: //p' "$f")"#,
        // A relative gitdir is relative to where the file was copied from.
        #"  case "$gitdir" in /*) ;; *) gitdir="$(dirname "$src${f#"$d/project"}")/$gitdir" ;; esac"#,
        // Only a linked worktree has a commondir. A submodule's or a
        // separate git dir's `.git` is left as it was, so isn't isolated.
        #"  [ -f "$gitdir/commondir" ] || continue"#,
        #"  common=$(cd "$gitdir" && cd "$(cat "$gitdir/commondir")" && pwd -P) || exit 1"#,
        #"  g="$d/git/$n""#,
        #"  mkdir -p "$g" || exit 1"#,
        #"  rsync -a --exclude /objects --exclude /worktrees --exclude /lfs "$common/" "$g/common/" || exit 1"#,
        #"  mkdir -p "$g/common/objects/info" && echo "$common/objects" > "$g/common/objects/info/alternates" || exit 1"#,
        #"  cp -RP "$gitdir" "$g/admin" || exit 1"#,
        #"  echo "$g/common" > "$g/admin/commondir" && echo "$f" > "$g/admin/gitdir" && echo "gitdir: $g/admin" > "$f" || exit 1"#,
        "done || { echo \"Couldn't set up git in the copy\" >&2; exit 1; }",
    ]

    /// A run folder's name for `tag`, safe in a path and a shell word:
    /// letters, digits and dashes are kept and every other character is
    /// written as `_` and its UTF-8 bytes in hex, so two different tags
    /// never share a folder.
    static func safeName(_ tag: String) -> String {
        var name = ""
        for scalar in tag.unicodeScalars {
            if scalar.isASCII, let ascii = Character(scalar).asciiValue,
               (ascii >= 0x30 && ascii <= 0x39) || (ascii >= 0x41 && ascii <= 0x5A) || (ascii >= 0x61 && ascii <= 0x7A) || ascii == 0x2D {
                name.unicodeScalars.append(scalar)
            } else {
                for byte in String(scalar).utf8 { name += "_" + String(format: "%02x", byte) }
            }
        }
        return name
    }
}
