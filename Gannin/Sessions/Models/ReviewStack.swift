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
    func dependents(of pr: StackPullRequest) async throws -> StackSearch
}

/// What a search for a PR's dependents found.
struct StackSearch {
    var pullRequests: [StackPullRequest]
    /// Whether a search had more results than were read, so a dependent may be missing.
    var incomplete = false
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
    /// Whether a search for dependents had more results than were read.
    var incomplete = false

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
        // In the order met, since `order` keeps the order given for PRs
        // with none between them and a dictionary's changes between runs.
        var discovered = [start]
        var truncated = false
        var incomplete = false

        func note(_ pr: StackPullRequest, as role: Role, into queue: inout [StackPullRequest]) {
            guard found[pr.key] == nil else { return }
            guard found.count < limit else { truncated = true; return }
            found[pr.key] = pr
            roles[pr.key] = role
            discovered.append(pr)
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
            let search = try await source.dependents(of: pr)
            if search.incomplete { incomplete = true }
            for dependent in search.pullRequests { note(dependent, as: .needing, into: &queue) }
        }

        let order = PullRequestDependencies.order(discovered.map(\.item))
        let members = order.compactMap { entry in
            found[entry.key].map { Member(pullRequest: $0, role: roles[entry.key] ?? .needed) }
        }
        return ReviewStack(members: members, truncated: truncated, incomplete: incomplete)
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
            let found = try await search("repo:\(pr.repo) is:pr is:open head:\(base)", first: 20).pullRequests
            return found.filter { $0.key.repo == pr.key.repo && $0.headRef == base && $0.headRef != $0.baseRef && !$0.isFork && $0.isOpen }
        }

        /// Search drops the `#` of `#12` and matches any body with a 12 in it,
        /// so the same-repo search is broad and the rest is filtered by reading
        /// each body. Each search is read newest first for up to `pageLimit`
        /// pages, and `incomplete` says when there was more.
        func dependents(of pr: StackPullRequest) async throws -> StackSearch {
            var queries = ["repo:\(pr.repo) is:pr \"#\(pr.number)\" in:body sort:updated-desc",
                           "is:pr \"\(pr.reference)\" in:body sort:updated-desc"]
            if let head = pr.headRef { queries.append("repo:\(pr.repo) is:pr base:\(head) sort:updated-desc") }
            var seen: Set<String> = []
            var found: [StackPullRequest] = []
            var incomplete = false
            for query in queries {
                let (results, more) = try await search(query)
                if more { incomplete = true }
                found += results.filter { seen.insert($0.id).inserted }
            }
            let matching = found.filter { other in
                guard other.key != pr.key else { return false }
                let stacked = pr.headRef != nil && other.baseRef == pr.headRef && other.key.repo == pr.key.repo
                    && pr.headRef != pr.baseRef && !pr.isFork && other.headRef != other.baseRef
                return stacked || other.written.contains(pr.key)
            }
            return StackSearch(pullRequests: matching, incomplete: incomplete)
        }

        static let pageSize = 50
        static let pageLimit = 3

        /// The PRs `query` finds, and whether it had more than were read.
        private func search(_ query: String, first: Int = GitHubStackSource.pageSize) async throws -> (pullRequests: [StackPullRequest], more: Bool) {
            var found: [StackPullRequest] = []
            var cursor: String?
            for _ in 0..<Self.pageLimit {
                var values: [String: Any] = ["q": query]
                if let cursor { values["after"] = cursor }
                let response: StackSearchResponse = try await api.query("""
                    query($q: String!, $after: String) {
                      search(type: ISSUE, query: $q, first: \(first), after: $after) {
                        pageInfo { hasNextPage endCursor }
                        nodes { ...StackPR }
                      }
                    }
                    \(RawStackPullRequest.fragment)
                    """, values: values)
                found += response.search.nodes.compactMap(\.model)
                guard response.search.pageInfo.hasNextPage, let next = response.search.pageInfo.endCursor else { return (found, false) }
                cursor = next
            }
            return (found, true)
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

private struct StackSearchResponse: Decodable {
    struct PageInfo: Decodable { let hasNextPage: Bool; let endCursor: String? }
    struct Search: Decodable { let pageInfo: PageInfo; let nodes: [RawStackPullRequest] }
    let search: Search
}
