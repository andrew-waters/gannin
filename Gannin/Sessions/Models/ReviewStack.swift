import Foundation

/// A pull request met while walking a stack.
struct StackPullRequest: Hashable, Identifiable {
    let id: String
    let key: PRKey
    /// As GitHub writes it, for showing.
    let repo: String
    let number: Int
    let title: String
    let url: URL
    /// `OPEN`, `MERGED` or `CLOSED`.
    let state: String
    let headRef: String?
    let baseRef: String?
    let isFork: Bool
    /// What its description says must merge first (`PullRequestDependencies.written`).
    let written: [PRKey]

    var isOpen: Bool { state == "OPEN" }
    var reference: String { "\(repo)#\(number)" }

    var item: PullRequestDependencies.Item {
        .init(key: key, headRef: headRef, baseRef: baseRef, written: written, isFork: isFork, state: state)
    }
}

/// Where a stack's pull requests come from: GitHub, or a stand-in in tests.
protocol StackSource {
    /// One PR, nil when it can't be read (deleted, or not visible to this account).
    func pullRequest(_ key: PRKey) async throws -> StackPullRequest?
    /// The open PRs in `pr`'s repo whose own branch is `pr`'s base: what it is stacked on.
    func stackedParents(of pr: StackPullRequest) async throws -> [StackPullRequest]
    /// The PRs stacked on `pr`'s branch, and those whose description names it.
    func dependents(of pr: StackPullRequest) async throws -> [StackPullRequest]
}

/// The PRs a pull request belongs to a stack with, in merge order.
struct ReviewStack: Hashable {
    enum Role: Hashable {
        /// The PR the walk began from.
        case start
        /// One the start needs merged first, directly or through others.
        case needed
        /// One that needs the start merged first, directly or through others.
        case needing
    }

    struct Member: Hashable, Identifiable {
        let pullRequest: StackPullRequest
        let role: Role
        var id: String { pullRequest.id }
    }

    /// What the walk stops at, so a long chain doesn't take every call it can.
    static let limit = 25

    /// Needed PRs first, as `PullRequestDependencies.order` puts them.
    let members: [Member]
    /// Whether the walk stopped at `limit` with more left to find.
    let truncated: Bool

    /// Walks from `start` up through what it needs (the PR its branch is
    /// stacked on and the PRs its description names) and down through what
    /// needs it (PRs stacked on its branch, and PRs whose description names
    /// it). Siblings that only share an ancestor aren't followed: the walk
    /// goes up from the start, or down from the start, never down from an
    /// ancestor. A merged or closed PR is included but not walked past. A
    /// cycle is walked once.
    static func walk(from start: StackPullRequest, source: StackSource, limit: Int = ReviewStack.limit) async throws -> ReviewStack {
        var found: [PRKey: StackPullRequest] = [start.key: start]
        var roles: [PRKey: Role] = [start.key: .start]
        var truncated = false

        func note(_ pr: StackPullRequest, as role: Role, into queue: inout [StackPullRequest]) {
            guard found[pr.key] == nil else { return }
            guard found.count < limit else { truncated = true; return }
            found[pr.key] = pr
            roles[pr.key] = role
            queue.append(pr)
        }

        var queue = [start]
        while !queue.isEmpty {
            let pr = queue.removeFirst()
            guard pr.key == start.key || pr.isOpen else { continue }
            var needed = try await source.stackedParents(of: pr)
            for key in pr.written where found[key] == nil {
                if let named = try await source.pullRequest(key) { needed.append(named) }
            }
            for parent in needed { note(parent, as: .needed, into: &queue) }
        }

        queue = [start]
        while !queue.isEmpty {
            let pr = queue.removeFirst()
            guard pr.key == start.key || pr.isOpen else { continue }
            for dependent in try await source.dependents(of: pr) { note(dependent, as: .needing, into: &queue) }
        }

        let order = PullRequestDependencies.order(found.values.map(\.item))
        let members = order.compactMap { entry in
            found[entry.key].map { Member(pullRequest: $0, role: roles[entry.key] ?? .needed) }
        }
        return ReviewStack(members: members, truncated: truncated)
    }

    // MARK: Briefing

    /// What a review of one PR in the stack is told: the stack in merge order,
    /// and the findings already raised on the PRs before it, so it reviews
    /// this PR as the next step on them and doesn't repeat what they were told.
    /// `findings` are by PR; one with none is left out.
    static func brief(for pullRequest: StackPullRequest, in members: [StackPullRequest], findings: [PRKey: [SessionTranscript.Finding]]) -> String {
        var lines = ["This PR is one of a stack of \(members.count) that merge in this order, the first needed by the ones after it:", ""]
        for (index, member) in members.enumerated() {
            let here = member.key == pullRequest.key ? "  <- this PR" : ""
            let state = member.isOpen ? "" : " (\(member.state.lowercased()))"
            lines.append("\(index + 1). \(member.reference) \(member.title)\(state)\(here)")
        }
        let before = members.prefix { $0.key != pullRequest.key }
        lines += ["", before.isEmpty
            ? "Nothing in the stack comes before it. Review it on its own, and say if it assumes something the PRs after it have to provide."
            : "Review it as the next step on the PRs before it: what they change is the code it builds on, so read their diffs where this one relies on them, and don't ask for in this PR what one of them already does or is meant to."]
        let raised = before.compactMap { member in findings[member.key].map { (member, $0) } }.filter { !$0.1.isEmpty }
        if !raised.isEmpty {
            lines += ["", "Findings already raised on the PRs before it. Don't repeat them here; mention one only if this PR makes it worse or depends on it staying unfixed:"]
            for (member, items) in raised {
                lines.append("")
                lines.append("\(member.reference):")
                for finding in items.prefix(maxFindings) {
                    let place = finding.line.map { "\(finding.path):\($0)" } ?? finding.path
                    let severity = finding.severity.map { "[\($0)] " } ?? ""
                    let text = finding.comment.replacingOccurrences(of: "\n", with: " ")
                    lines.append("- `\(place)` \(severity)\(text.count > maxFindingLength ? String(text.prefix(maxFindingLength)) + "..." : text)")
                }
                if items.count > maxFindings { lines.append("- and \(items.count - maxFindings) more") }
            }
        }
        return lines.joined(separator: "\n")
    }

    private static let maxFindings = 10
    private static let maxFindingLength = 300
}

// MARK: - GitHub

extension GitHubAPI {
    /// The PRs of a stack, read from GitHub (reads only).
    struct GitHubStackSource: StackSource {
        let api: GitHubAPI

        func pullRequest(_ key: PRKey) async throws -> StackPullRequest? {
            let parts = key.repo.split(separator: "/").map(String.init)
            guard parts.count == 2 else { return nil }
            struct Response: Decodable {
                struct Repository: Decodable { let pullRequest: RawStackPullRequest? }
                let repository: Repository?
            }
            let response: Response = try await api.query("""
                query($owner: String!, $name: String!, $number: Int!) {
                  repository(owner: $owner, name: $name) { pullRequest(number: $number) { ...StackPR } }
                }
                \(RawStackPullRequest.fragment)
                """, values: ["owner": parts[0], "name": parts[1], "number": key.number])
            return response.repository?.pullRequest?.model
        }

        func stackedParents(of pr: StackPullRequest) async throws -> [StackPullRequest] {
            guard let base = pr.baseRef else { return [] }
            let found = try await search(["repo:\(pr.repo) is:pr is:open head:\(base)"])
            return found.filter { $0.key.repo == pr.key.repo && $0.headRef == base && $0.headRef != $0.baseRef && !$0.isFork && $0.isOpen }
        }

        func dependents(of pr: StackPullRequest) async throws -> [StackPullRequest] {
            var queries = ["repo:\(pr.repo) is:pr \"#\(pr.number)\" in:body", "is:pr \"\(pr.reference)\" in:body"]
            if let head = pr.headRef { queries.append("repo:\(pr.repo) is:pr base:\(head)") }
            return try await search(queries).filter { other in
                guard other.key != pr.key else { return false }
                let stacked = pr.headRef != nil && other.baseRef == pr.headRef && other.key.repo == pr.key.repo
                    && pr.headRef != pr.baseRef && !pr.isFork && other.headRef != other.baseRef
                return stacked || other.written.contains(pr.key)
            }
        }

        /// The PRs `queries` find, each once.
        private func search(_ queries: [String]) async throws -> [StackPullRequest] {
            let definitions = queries.indices.map { "$q\($0): String!" }.joined(separator: ", ")
            let fields = queries.indices.map { "s\($0): search(type: ISSUE, query: $q\($0), first: 20) { nodes { ...StackPR } }" }.joined(separator: "\n")
            var values: [String: Any] = [:]
            for (index, query) in queries.enumerated() { values["q\(index)"] = query }
            let response: StackSearchResponse = try await api.query("""
                query(\(definitions)) { \(fields) }
                \(RawStackPullRequest.fragment)
                """, values: values)
            var seen: Set<String> = []
            return response.pullRequests.compactMap(\.model).filter { seen.insert($0.id).inserted }
        }
    }
}

/// Every field optional: a search node that isn't a PR comes back as an empty object.
private struct RawStackPullRequest: Decodable {
    struct Repository: Decodable { let nameWithOwner: String }

    static let fragment = """
        fragment StackPR on PullRequest {
          id number title url state headRefName baseRefName isCrossRepository body
          repository { nameWithOwner }
        }
        """

    let id: String?
    let number: Int?
    let title: String?
    let url: URL?
    let state: String?
    let headRefName: String?
    let baseRefName: String?
    let isCrossRepository: Bool?
    let body: String?
    let repository: Repository?

    var model: StackPullRequest? {
        guard let id, let number, let title, let url, let state, let repository else { return nil }
        return StackPullRequest(
            id: id, key: PRKey(repo: repository.nameWithOwner, number: number), repo: repository.nameWithOwner, number: number,
            title: title, url: url, state: state, headRef: headRefName, baseRef: baseRefName, isFork: isCrossRepository ?? false,
            written: PullRequestDependencies.written(in: body ?? "", repo: repository.nameWithOwner)
        )
    }
}

/// The aliased searches `s0`, `s1` and so on.
private struct StackSearchResponse: Decodable {
    let pullRequests: [RawStackPullRequest]

    private struct Search: Decodable { let nodes: [RawStackPullRequest] }
    private struct Key: CodingKey {
        let stringValue: String
        var intValue: Int? { nil }
        init(stringValue: String) { self.stringValue = stringValue }
        init?(intValue: Int) { nil }
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: Key.self)
        pullRequests = container.allKeys.sorted { $0.stringValue < $1.stringValue }
            .flatMap { (try? container.decode(Search.self, forKey: $0).nodes) ?? [] }
    }
}
