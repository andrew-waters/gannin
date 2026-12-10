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
        var body: String?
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
        for line in body.components(separatedBy: .newlines) {
            if line.trimmingCharacters(in: .whitespaces).hasPrefix("```") { inFence.toggle(); inList = false; continue }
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

    /// Every PR named in `text`.
    static func references(in text: String, repo: String) -> [PRKey] {
        let owner = repo.split(separator: "/").first.map(String.init) ?? repo
        let whole = NSRange(text.startIndex..., in: text)
        return reference.matches(in: text, range: whole).compactMap { match in
            func group(_ index: Int) -> String? {
                Range(match.range(at: index), in: text).map { String(text[$0]) }
            }
            if let slug = group(1), let number = group(2).flatMap(Int.init) { return PRKey(repo: slug, number: number) }
            guard let number = group(5).flatMap(Int.init) else { return nil }
            if let slug = group(3) { return PRKey(repo: slug, number: number) }
            if let name = group(4) { return PRKey(repo: "\(owner)/\(name)", number: number) }
            return PRKey(repo: repo, number: number)
        }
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
                for other in items where other.key != item.key && other.key.repo == item.key.repo && other.headRef == base {
                    add(other.key, .stacked)
                }
            }
            if let body = item.body {
                for key in written(in: body, repo: item.key.repo) { add(key, .written) }
            }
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
}
