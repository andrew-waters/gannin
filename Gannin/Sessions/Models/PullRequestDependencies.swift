import Foundation

/// A pull request named by repo and number, compared without regard to case.
struct PRKey: Hashable, Comparable {
    let repo: String
    let number: Int

    init(repo: String, number: Int) {
        self.repo = repo.lowercased()
        self.number = number
    }

    var text: String { "\(repo)#\(number)" }

    static func < (a: PRKey, b: PRKey) -> Bool { (a.repo, a.number) < (b.repo, b.number) }
}

/// Which PRs need which merged first, read from two signs only: a branch
/// stacked on another PR's branch in the same repo, and a link written in
/// the PR's description. Nothing else is inferred, so a PR that merely
/// mentions another's number depends on nothing.
enum PullRequestDependencies {
    /// What the reading needs of a PR.
    struct Item: Hashable {
        let key: PRKey
        var headRef: String?
        var baseRef: String?
        /// What its description says it needs (`written(in:repo:)`), read once
        /// when the PR is fetched so ordering doesn't parse text again.
        var written: [PRKey] = []
        /// From a fork, so its branch name says nothing about this repo's.
        var isFork = false
        /// `OPEN`, `MERGED` or `CLOSED`.
        var state: String
    }

    struct Wait: Hashable {
        enum Kind: Hashable { case stacked, written }
        let key: PRKey
        let kind: Kind
        /// Its state when it's one of the PRs given, nil for one that isn't.
        let state: String?

        /// Whether it still has to merge: a merged one is done, and a
        /// closed one is shown as a wait too, since it will never merge on its own.
        var isOutstanding: Bool { state != "MERGED" }
    }

    struct Entry: Hashable {
        let key: PRKey
        let waits: [Wait]
        /// Whether it is in a cycle, or waits on one, so no order puts it after everything it waits for.
        let inCycle: Bool

        var outstanding: [Wait] { waits.filter(\.isOutstanding) }
    }

    // MARK: Reading

    private static let reference = try! NSRegularExpression(
        pattern: #"(?:https?://github\.com/([\w.-]+/[\w.-]+)/pull/(\d+))|(?:(?<![\w/.-])(?:([\w.-]+/[\w.-]+)|([\w.-]+))?#(\d+))"#
    )
    private static let phrase = try! NSRegularExpression(
        pattern: #"^\s*(?:[-*>]\s+)?(?:\*\*|__)?(?:depends\s+on|blocked\s+by|needs)(?:\*\*|__)?\s*:?(?:\*\*|__)?\s+(.+)$"#,
        options: [.caseInsensitive]
    )
    private static let heading = try! NSRegularExpression(
        pattern: #"^\s{0,3}(?:#{1,6}\s*(?:\*\*)?dependencies:?(?:\*\*)?\s*#*|(?:\*\*)dependencies:?(?:\*\*)|dependencies:)\s*$"#,
        options: [.caseInsensitive]
    )
    private static let listItem = try! NSRegularExpression(pattern: #"^\s*(?:[-*+]|\d+[.)])\s+(?:\[[ xX]\]\s+)?(.*)$"#)

    /// The PRs a description says must merge first, in the order written:
    /// "Depends on", "Blocked by" or "Needs" (with a colon or without)
    /// followed by `owner/repo#12`, `repo#12`, `#12` or a PR's URL, and the
    /// items of a list under a "Dependencies" heading. `repo` is the PR's own,
    /// for a bare `#12`; a bare `repo#12` is taken to be in the PR's owner.
    static func written(in body: String, repo: String) -> [PRKey] {
        var found: [PRKey] = []
        func add(_ text: String) {
            for key in references(in: text, repo: repo) where !found.contains(key) { found.append(key) }
        }
        var inList = false
        var inFence = false
        for line in withoutComments(body).components(separatedBy: .newlines) {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") { inFence.toggle(); inList = false; continue }
            if inFence { continue }
            if matches(heading, line) { inList = true; continue }
            if inList {
                if let item = capture(listItem, line) { add(item); continue }
                if line.trimmingCharacters(in: .whitespaces).isEmpty { continue }
                inList = false
            }
            if let rest = capture(phrase, line) { add(rest) }
        }
        return found
    }

    /// Between two references of one run: a comma, `&` or `and`.
    private static let separator = try! NSRegularExpression(pattern: #"\s*(?:,\s*(?:and\s+)?|&\s*|\band\s+)"#, options: [.caseInsensitive])

    /// The PRs named at the start of `text`, as a run separated by commas,
    /// `&` or `and`. What follows the run is prose, which only mentions PRs
    /// ("Needs more tests, follow-up to #12") and so is left out.
    static func references(in text: String, repo: String) -> [PRKey] {
        let owner = repo.split(separator: "/").first.map(String.init) ?? repo
        var keys: [PRKey] = []
        var position = text.startIndex
        while position < text.endIndex {
            let rest = NSRange(position..., in: text)
            guard let match = reference.firstMatch(in: text, options: .anchored, range: rest) else { break }
            func group(_ index: Int) -> String? {
                Range(match.range(at: index), in: text).map { String(text[$0]) }
            }
            if let slug = group(1), let number = group(2).flatMap(Int.init) {
                keys.append(PRKey(repo: slug, number: number))
            } else if let number = group(5).flatMap(Int.init) {
                if let slug = group(3) {
                    keys.append(PRKey(repo: slug, number: number))
                } else if let name = group(4) {
                    keys.append(PRKey(repo: "\(owner)/\(name)", number: number))
                } else {
                    keys.append(PRKey(repo: repo, number: number))
                }
            }
            guard let end = Range(match.range, in: text)?.upperBound else { break }
            let after = NSRange(end..., in: text)
            guard let next = separator.firstMatch(in: text, options: .anchored, range: after),
                  let nextEnd = Range(next.range, in: text)?.upperBound else { break }
            position = nextEnd
        }
        return keys
    }

    /// `body` without HTML comments, which PR templates fill with example
    /// text such as `Depends on #123`.
    private static func withoutComments(_ body: String) -> String {
        body.replacingOccurrences(of: #"<!--[\s\S]*?(?:-->|$)"#, with: "", options: .regularExpression)
    }

    private static func matches(_ regex: NSRegularExpression, _ line: String) -> Bool {
        regex.firstMatch(in: line, range: NSRange(line.startIndex..., in: line)) != nil
    }

    private static func capture(_ regex: NSRegularExpression, _ line: String) -> String? {
        guard let match = regex.firstMatch(in: line, range: NSRange(line.startIndex..., in: line)),
              let range = Range(match.range(at: 1), in: line) else { return nil }
        return String(line[range])
    }

    // MARK: Ordering

    /// What each PR waits for: the PR its branch is stacked on and the PRs its
    /// description names, in that order, each once. A PR may name one that
    /// isn't among `items` (it keeps that wait, with no state).
    static func waits(for items: [Item]) -> [PRKey: [Wait]] {
        let byKey = Dictionary(items.map { ($0.key, $0) }, uniquingKeysWith: { first, _ in first })
        var result: [PRKey: [Wait]] = [:]
        for item in items {
            var waits: [Wait] = []
            func add(_ key: PRKey, _ kind: Wait.Kind) {
                guard key != item.key, !waits.contains(where: { $0.key == key }) else { return }
                waits.append(Wait(key: key, kind: kind, state: byKey[key]?.state))
            }
            if let base = item.baseRef {
                // A fork's branch can be named `main`, and a PR whose head
                // and base names match (or one no longer open, whose branch
                // name may be reused) isn't a stack's parent.
                for other in items where other.key != item.key && other.key.repo == item.key.repo
                    && other.headRef == base && other.headRef != other.baseRef
                    && other.state == "OPEN" && !other.isFork {
                    add(other.key, .stacked)
                }
            }
            for key in item.written { add(key, .written) }
            result[item.key] = waits
        }
        return result
    }

    /// `items` in merge order: a PR comes after every PR among them that it
    /// waits for, and PRs with no order between them keep the order given. A
    /// cycle can't be ordered, so its PRs come last, in the order given and
    /// marked `inCycle`, rather than being dropped or looping.
    static func order(_ items: [Item]) -> [Entry] {
        let waits = waits(for: items)
        var seen: Set<PRKey> = []
        let keys = items.map(\.key).filter { seen.insert($0).inserted }
        let present = Set(keys)
        // The PRs still ahead of each one: those it waits for among the items.
        var ahead: [PRKey: Set<PRKey>] = [:]
        for key in keys { ahead[key] = Set((waits[key] ?? []).map(\.key).filter { present.contains($0) }) }
        var ordered: [PRKey] = []
        var remaining = keys
        while !remaining.isEmpty {
            guard let next = remaining.first(where: { ahead[$0]?.isEmpty ?? true }) else { break }
            ordered.append(next)
            remaining.removeAll { $0 == next }
            for key in remaining { ahead[key]?.remove(next) }
        }
        let cyclic = Set(remaining)
        return (ordered + remaining).map { key in
            Entry(key: key, waits: waits[key] ?? [], inCycle: cyclic.contains(key))
        }
    }

    // MARK: Notes

    /// What a list of PRs can say of each one that is part of a stack, by
    /// key: the PRs among `items` it has to merge after, and those that have
    /// to merge after it. A PR it names that isn't among `items` is left out,
    /// since its state isn't known and it may have merged already. A PR in no
    /// stack has no note.
    static func stackNotes(_ items: [Item]) -> [PRKey: String] {
        let entries = order(items)
        var notes: [PRKey: String] = [:]
        for entry in entries {
            var parts: [String] = []
            let after = entry.outstanding.filter { $0.state != nil }.map(\.key.text)
            if !after.isEmpty { parts.append("Merge after " + after.joined(separator: ", ")) }
            let needing = entries
                .filter { other in other.outstanding.contains { $0.key == entry.key && $0.state != nil } }
                .map(\.key.text)
            if !needing.isEmpty { parts.append("Needed by " + needing.joined(separator: ", ")) }
            if !parts.isEmpty { notes[entry.key] = parts.joined(separator: ". ") }
        }
        return notes
    }
}
