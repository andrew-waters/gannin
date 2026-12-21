import SwiftUI

/// A pull request from a session: its state, checks and the review on it,
/// for the session's tab to show and hand back to claude.
struct SessionPullRequest: Identifiable, Hashable {
    struct Check: Identifiable, Hashable {
        enum State { case failed, pending, passed, skipped }
        let name: String
        let state: State
        let url: URL?
        /// The Actions run, for `gh run view`.
        let runID: Int?

        var id: String { name + (url?.absoluteString ?? "") }
    }

    struct Comment: Hashable {
        let author: String
        let body: String
        let url: URL
    }

    /// Something a reviewer asked for: an unresolved thread on a line, or
    /// a review's own words.
    struct Feedback: Identifiable, Hashable {
        let id: String
        let author: String
        /// `path:line`, for a thread.
        let location: String?
        /// "changes requested", for a review.
        let verdict: String?
        let comments: [Comment]
        /// The REST ID of the thread's first comment, which GitHub's
        /// `/replies` endpoint needs: it rejects a reply's own ID. Nil for a review.
        var replyID: Int? = nil

        /// Seen at its latest comment, so a reply makes it new again.
        var key: String { keyPrefix + (comments.last?.url.absoluteString ?? "") }
        /// What every key it's had starts with.
        var keyPrefix: String { Self.keyPrefix(id) }
        static func keyPrefix(_ id: String) -> String { "feedback:\(id):" }
        /// Who said the newest thing in it.
        var latestAuthor: String { comments.last?.author ?? author }
    }

    let id: String
    let number: Int
    let title: String
    let url: URL
    let repo: String
    /// Its author's login: their own replies aren't feedback.
    let author: String?
    /// `OPEN`, `MERGED` or `CLOSED`.
    let state: String
    let isDraft: Bool
    /// `APPROVED`, `CHANGES_REQUESTED`, `REVIEW_REQUIRED`.
    let reviewDecision: String?
    /// `CONFLICTING` when it needs a rebase.
    let mergeable: String?
    let checks: [Check]
    let feedback: [Feedback]
    /// The branch it merges into.
    var baseRef: String? = nil
    /// Its own branch, which another PR's `baseRef` may name.
    var headRef: String? = nil
    /// What its description says must merge first. Only these are kept, not
    /// the description: an edit to its text must not read as a change to the
    /// PR, and a long one would be held and compared on every poll.
    var dependsOn: [PRKey] = []
    /// From a fork.
    var isFork = false
    /// Whether an approval still stands: one given by someone not asked to
    /// review again. `reviewDecision` stays `APPROVED` through a re-request,
    /// so it alone can't say the PR is still approved. Nil when not known.
    var approvalStands: Bool? = nil

    var dependencyItem: PullRequestDependencies.Item {
        .init(key: PRKey(repo: repo, number: number), headRef: headRef, baseRef: baseRef, written: dependsOn, isFork: isFork, state: state)
    }

    var failed: [Check] { checks.filter { $0.state == .failed } }
    var pending: [Check] { checks.filter { $0.state == .pending } }

    var stateLabel: String {
        switch state {
        case "MERGED": "Merged"
        case "CLOSED": "Closed"
        default: isDraft ? "Draft" : "Open"
        }
    }

    var stateColor: Color {
        switch state {
        case "MERGED": .purple
        case "CLOSED": .secondary
        default: isDraft ? .secondary : .green
        }
    }
}

// MARK: - Prompts

enum SessionPrompts {
    /// Where the repo's code is for claude: its worktree in the issue's
    /// folder, or here for a session from before the harness.
    private static func worktree(for repo: String, in session: CodeSession) -> String {
        let name = repo.split(separator: "/").last.map(String.init) ?? repo
        return session.isInHarness ? "`.worktrees/\(session.branch)/\(name)`" : "this worktree"
    }

    static func failures(_ pr: SessionPullRequest, in session: CodeSession) -> String {
        var lines = ["CI is failing on \(pr.repo)#\(pr.number) (\(pr.url.absoluteString)):", ""]
        for check in pr.failed {
            var line = "- \(check.name)"
            if let url = check.url { line += ": \(url.absoluteString)" }
            if let run = check.runID { line += " (`gh run view \(run) --repo \(pr.repo) --log-failed`)" }
            lines.append(line)
        }
        lines += [
            "",
            "Read the failing logs, find the cause and fix it in \(worktree(for: pr.repo, in: session)). Run what you can locally, then commit and push, and tell me what it was.",
        ]
        return lines.joined(separator: "\n")
    }

    static func conflicts(_ pr: SessionPullRequest, in session: CodeSession) -> String {
        let base = pr.baseRef ?? "its base branch"
        return """
        \(pr.repo)#\(pr.number) (\(pr.url.absoluteString)) has conflicts with \(base).

        Fetch the remote that points at \(pr.repo) (origin, or upstream if the branch is from a fork; check `git remote -v`) and bring \(pr.baseRef.map { "its `\($0)`" } ?? "the base branch") into \(worktree(for: pr.repo, in: session)): rebase onto it, or merge it in if others share the branch. Resolve the conflicts and run what you can locally. If you rebased, push with `git push --force-with-lease` to this PR's branch only, never to \(base); a merge needs no force. Then tell me what you resolved.
        """
    }

    static func feedback(_ items: [SessionPullRequest.Feedback], on pr: SessionPullRequest, in session: CodeSession, asksForReplies: Bool = SessionStore.repliesToThreads) -> String {
        var lines = ["Review feedback on \(pr.repo)#\(pr.number) (\(pr.url.absoluteString)):", ""]
        for item in items {
            var heading = "@\(item.author)"
            if let location = item.location { heading += " on `\(location)`" }
            if let verdict = item.verdict { heading += " (\(verdict))" }
            if asksForReplies, let replyID = item.replyID { heading += " (reply ID \(replyID))" }
            lines.append(heading + ":")
            for comment in item.comments {
                if comment.author != item.author { lines.append("@\(comment.author) replied:") }
                lines += comment.body.split(separator: "\n", omittingEmptySubsequences: false).map { "> \($0)" }
            }
            lines.append("")
        }
        lines.append("Address each in \(worktree(for: pr.repo, in: session)), then commit and push.")
        if asksForReplies, items.contains(where: { $0.replyID != nil }) {
            lines.append("Then, on each thread headed with a reply ID that you changed code for, post a short reply (a sentence or two: what you changed, and the commit) with `gh api repos/\(pr.repo)/pulls/\(pr.number)/comments/<reply ID>/replies -f body=...`. Don't reply to threads you left unchanged or disagree with, nor to reviews with no reply ID; tell me about those instead.")
        }
        lines.append("Tell me what you changed, and anything you'd push back on rather than change.")
        return lines.joined(separator: "\n")
    }

    static func diffComments(_ comments: [DiffComment], in session: CodeSession) -> String {
        var lines = ["Comments on your changes so far:", ""]
        for comment in comments {
            let path = session.isInHarness ? ".worktrees/\(session.branch)/\(comment.worktreeName)/\(comment.path)" : comment.path
            lines.append("`\(path):\(comment.line)`\(comment.isOld ? " (a line you removed)" : "")")
            let code = comment.code.trimmingCharacters(in: .whitespaces)
            if !code.isEmpty { lines.append("    \(code)") }
            lines += [comment.body, ""]
        }
        lines.append("Address these, then carry on.")
        return lines.joined(separator: "\n")
    }
}

// MARK: - The pane

/// The session's pull requests: state, review, checks (failures first,
/// with Send to Claude), and the review feedback still open, ticked to send.
struct SessionPullRequestsPane: View {
    @Environment(SessionStore.self) private var sessions
    @Environment(AuthStore.self) private var auth
    let session: CodeSession
    /// Feedback left unticked, by ID.
    @State private var unticked: Set<String> = []
    /// The PR whose "Re-run Failed Checks" confirmation is open, by ID.
    @State private var confirmingRerun: String?
    /// The PR currently re-running checks, by ID.
    @State private var rerunningPR: String?
    /// The PR a re-run failed for, and why.
    @State private var rerunError: (prID: String, message: String)?

    /// A helper's are its issue session's.
    private var owner: UUID { session.parentID ?? session.id }

    var body: some View {
        let pullRequests = sessions.pullRequestInfo[owner]
        let error = sessions.pullRequestErrors[owner]
        if pullRequests == nil, error == nil {
            ProgressView()
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if let pullRequests, !pullRequests.isEmpty {
            Form {
                Section {
                    Toggle("Send new feedback to Claude", isOn: Binding(
                        get: { sessions.sendsFeedback(owner) },
                        set: { sessions.setSendsFeedback($0, for: owner) }
                    ))
                    .help("New failing checks and review comments are pasted into the session for Claude to address: now if it's waiting for you, else when it finishes its turn. Settings > General > Agent sets the default.")
                }
                let entries = PullRequestDependencies.order(pullRequests.map(\.dependencyItem))
                let byKey = Dictionary(pullRequests.map { (PRKey(repo: $0.repo, number: $0.number), $0) }, uniquingKeysWith: { first, _ in first })
                ForEach(entries, id: \.key) { entry in
                    if let pr = byKey[entry.key] { section(pr, entry: entry) }
                }
                if let error {
                    Text(error)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            .formStyle(.grouped)
        } else {
            ContentUnavailableView {
                Label("No pull requests yet", systemImage: "arrow.triangle.pull")
            } description: {
                Text(error ?? "When claude opens one, or one is opened from \(session.branch), it shows here with its checks and review.")
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    @ViewBuilder
    private func section(_ pr: SessionPullRequest, entry: PullRequestDependencies.Entry) -> some View {
        let running = sessions.isRunning(session.id)
        let sent = sessions.sent[session.id] ?? []
        Section {
            Link(destination: pr.url) {
                Text(pr.title)
                    .fontWeight(.semibold)
                    .multilineTextAlignment(.leading)
            }
            HStack(spacing: 12) {
                Label(pr.stateLabel, systemImage: "circle.fill")
                    .foregroundStyle(pr.stateColor)
                if let review = reviewLabel(pr) {
                    Text(review).foregroundStyle(pr.reviewDecision == "CHANGES_REQUESTED" ? .orange : .secondary)
                }
                if pr.mergeable == "CONFLICTING", pr.state == "OPEN" {
                    Text("Conflicts").foregroundStyle(ChartPalette.critical)
                }
            }
            .font(.callout)
            .labelStyle(DotLabelStyle())

            if pr.state == "OPEN", !entry.outstanding.isEmpty {
                LabeledContent("Merge after", value: entry.outstanding.map { wait in
                    wait.state == "CLOSED" ? "\(wait.key.text) (closed)" : wait.key.text
                }.joined(separator: ", "))
                    .font(.callout)
                if entry.inCycle {
                    Text("This PR waits on PRs that wait for each other, so there's no order to merge them in.")
                        .font(.caption)
                        .foregroundStyle(.orange)
                }
            }

            if !pr.checks.isEmpty {
                LabeledContent("Checks", value: summary(pr.checks))
                ForEach(pr.failed) { check in
                    checkRow(check, color: ChartPalette.critical, symbol: "xmark.circle.fill")
                }
                ForEach(pr.pending.prefix(5)) { check in
                    checkRow(check, color: .orange, symbol: "clock")
                }
                if !pr.failed.isEmpty, pr.state == "OPEN" {
                    let key = "checks:\(pr.id):" + pr.failed.map(\.id).joined(separator: ",")
                    let runIDs = Set(pr.failed.compactMap(\.runID))
                    HStack {
                        if sent.contains(key) { Text("Sent to Claude").font(.caption).foregroundStyle(.secondary) }
                        Spacer()
                        if !runIDs.isEmpty {
                            Button("Re-run Failed Checks") { confirmingRerun = pr.id }
                                .disabled(rerunningPR == pr.id)
                                .help("Ask GitHub to run the failed jobs again")
                        }
                        Button("Send Failures to Claude") {
                            if sessions.submit(SessionPrompts.failures(pr, in: session), to: session.id) {
                                sessions.markSent([key], for: session.id)
                            }
                        }
                        .disabled(!running)
                        .help(running ? "Paste the failing checks, with how to read their logs, into claude's prompt" : "Start the session first")
                    }
                    .confirmationDialog(
                        "Re-run the failed checks on \(pr.repo)#\(pr.number)?",
                        isPresented: Binding(get: { confirmingRerun == pr.id }, set: { if !$0 { confirmingRerun = nil } })
                    ) {
                        Button("Re-run Failed Checks") { rerun(runIDs, in: pr) }
                    } message: {
                        Text("GitHub re-runs the jobs that failed.")
                    }
                    if let rerunError, rerunError.prID == pr.id {
                        Text(rerunError.message).font(.caption).foregroundStyle(.red)
                    }
                }
            }

            if !pr.feedback.isEmpty, pr.state == "OPEN" {
                ForEach(pr.feedback) { item in
                    feedbackRow(item, on: pr, sent: sent.contains(item.key))
                }
                let picked = pr.feedback.filter { !unticked.contains($0.id) && !sent.contains($0.key) }
                HStack {
                    Spacer()
                    Button(picked.count == 1 ? "Send 1 to Claude" : "Send \(picked.count) to Claude") {
                        if sessions.submit(SessionPrompts.feedback(picked, on: pr, in: session), to: session.id) {
                            sessions.markSent(picked.map(\.key), for: session.id)
                        }
                    }
                    .disabled(!running || picked.isEmpty)
                    .help(running ? "Paste the ticked feedback into claude's prompt, to address and push" : "Start the session first")
                }
            }
        } header: {
            Text("\(pr.repo)#\(pr.number)")
        }
    }

    private func checkRow(_ check: SessionPullRequest.Check, color: Color, symbol: String) -> some View {
        HStack(spacing: 6) {
            Image(systemName: symbol).foregroundStyle(color)
            if let url = check.url {
                Link(check.name, destination: url).lineLimit(1)
            } else {
                Text(check.name).lineLimit(1)
            }
        }
        .font(.callout)
    }

    private func feedbackRow(_ item: SessionPullRequest.Feedback, on pr: SessionPullRequest, sent: Bool) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Toggle("", isOn: Binding(
                get: { !sent && !unticked.contains(item.id) },
                set: { on in if on { unticked.remove(item.id) } else { unticked.insert(item.id) } }
            ))
            .labelsHidden()
            .checkboxToggle()
            .disabled(sent)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 4) {
                    Text("@\(item.author)").fontWeight(.medium)
                    if let location = item.location {
                        Text(location).font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.head)
                    }
                    if let verdict = item.verdict {
                        Text(verdict).font(.caption).foregroundStyle(.orange)
                    }
                    if sent {
                        Text("Sent").font(.caption).foregroundStyle(.secondary)
                    }
                }
                Text(item.comments.map(\.body).joined(separator: "\n\n"))
                    .font(.callout)
                    .foregroundStyle(sent ? .secondary : .primary)
                    .lineLimit(5)
            }
            Spacer(minLength: 4)
            SaveAsLearningButton(org: session.org, draft: learningDraft(item, on: pr), iconOnly: true)
                .buttonStyle(.borderless)
        }
    }

    /// A thread's words as a learning, scoped to its line: what was said
    /// after the first comment is usually the why.
    private func learningDraft(_ item: SessionPullRequest.Feedback, on pr: SessionPullRequest) -> HarnessLearningDraft {
        let location = item.location?.split(separator: ":", maxSplits: 1).map(String.init) ?? []
        let quote = item.comments.map { "@\($0.author): \($0.body)" }.joined(separator: "\n\n")
        var draft = HarnessLearningDraft.from(
            comment: quote, author: item.comments.last?.author ?? item.author, url: item.comments.last?.url ?? pr.url, repo: pr.repo,
            path: location.first, line: location.count > 1 ? Int(location[1]) : nil
        )
        draft.issues = ["\(pr.repo)#\(pr.number)"]
        return draft
    }

    /// Refetches the PR before re-running: `runIDs` came from the last poll,
    /// which may be minutes old, and GitHub refuses `rerun-failed-jobs` on a
    /// run with no failed jobs, so asking it to re-run a check that has since
    /// passed only produces a confusing error.
    private func rerun(_ runIDs: Set<Int>, in pr: SessionPullRequest) {
        guard let api = auth.api else { return }
        rerunError = nil
        rerunningPR = pr.id
        Task {
            await sessions.refreshPullRequests(owner)
            let stillFailing = Set(sessions.pullRequestInfo[owner]?.first { $0.id == pr.id }?.failed.compactMap(\.runID) ?? [])
            let toRerun = runIDs.intersection(stillFailing)
            if toRerun.isEmpty {
                rerunError = (pr.id, "Those checks aren't failing anymore.")
            } else {
                do {
                    for runID in toRerun {
                        try await api.rerunWorkflow(repo: pr.repo, runID: runID, failedOnly: true)
                    }
                } catch {
                    rerunError = (pr.id, "GitHub didn't take it: \(error.localizedDescription)")
                }
            }
            rerunningPR = nil
        }
    }

    private func reviewLabel(_ pr: SessionPullRequest) -> String? {
        switch pr.reviewDecision {
        case "APPROVED": pr.approvalStands == false ? "Re-review requested" : "Approved"
        case "CHANGES_REQUESTED": "Changes requested"
        case "REVIEW_REQUIRED": pr.state == "OPEN" ? "Review required" : nil
        default: nil
        }
    }

    private func summary(_ checks: [SessionPullRequest.Check]) -> String {
        let failed = checks.filter { $0.state == .failed }.count
        let pending = checks.filter { $0.state == .pending }.count
        let passed = checks.filter { $0.state == .passed }.count
        var parts: [String] = []
        if failed > 0 { parts.append("\(failed) failed") }
        if pending > 0 { parts.append("\(pending) running") }
        if passed > 0 { parts.append("\(passed) passed") }
        return parts.isEmpty ? "None ran" : parts.joined(separator: ", ")
    }
}

/// A small dot before the text, in the label's colour.
private struct DotLabelStyle: LabelStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 5) {
            configuration.icon.font(.system(size: 7))
            configuration.title.foregroundStyle(.primary)
        }
    }
}

// MARK: - GitHub

extension GitHubAPI {
    /// `repos` whose owner isn't `org`, as `repo:` qualifiers to OR into a
    /// search alongside its `org:`/`user:` scope (GitHub ORs them): a
    /// session's own repo might be one the account doesn't own, whose PRs
    /// the branch search otherwise wouldn't find (R13).
    static func outsideRepoQualifiers(_ repos: Set<String>, org: String) -> String {
        repos
            .filter { repo in
                let owner = repo.split(separator: "/").first.map(String.init) ?? repo
                return owner.caseInsensitiveCompare(org) != .orderedSame
            }
            .sorted()
            .map { "repo:\($0)" }
            .joined(separator: " ")
    }

    /// The org's PRs from the branches, and those at the URLs given, each
    /// once: newest first, with the URLs of those a branch search found.
    /// `repos` are the session's own, so one outside the account still has
    /// its branches searched (R13). Each branch is its own search, as one
    /// search can't match several `head:` values. GitHub charges for what's
    /// asked, not what comes back, so each search asks for as many PRs as
    /// `SessionPRLimits.searchResults(tracking:)` gives and 50 threads each.
    /// `tracking` is how many PRs the session already has.
    func sessionPullRequests(org: String, branches: [String], urls: [URL], repos: Set<String> = [], tracking: Int = 0) async throws -> (pullRequests: [SessionPullRequest], searched: Set<URL>) {
        let known = urls.prefix(SessionPRLimits.urls).enumerated().map { ("u\($0.offset)", $0.element) }
        let outside = Self.outsideRepoQualifiers(repos, org: org)
        let scope = outside.isEmpty ? GitHubAccounts.scope(org) : "\(GitHubAccounts.scope(org)) \(outside)"
        let limit = SessionPRLimits.searchResults(tracking: tracking)
        let branches = Array(branches.prefix(SessionPRLimits.branches))
        let definitions = (branches.indices.map { "$q\($0): String!" } + known.map { "$\($0.0): URI!" }).joined(separator: ", ")
        let searches = branches.indices.map { "s\($0): search(type: ISSUE, query: $q\($0), first: \(limit)) { nodes { ...SessionPR } }" }.joined(separator: "\n")
        let lookups = known.map { "\($0.0): resource(url: $\($0.0)) { ...SessionPR }" }.joined(separator: "\n")
        let query = """
            query(\(definitions)) {
              \(searches)
              \(lookups)
            }
            fragment SessionPR on PullRequest {
              id number title url state isDraft reviewDecision mergeable baseRefName headRefName isCrossRepository body
              latestOpinionatedReviews(first: 10) { nodes { state author { login } } }
              reviewRequests(first: 10) { nodes { requestedReviewer { ... on User { login } } } }
              author { login }
              repository { nameWithOwner }
              commits(last: 1) { nodes { commit { statusCheckRollup { contexts(first: 80) { nodes {
                __typename
                ... on CheckRun { name status conclusion detailsUrl startedAt checkSuite { app { slug } workflowRun { databaseId event workflow { name } } } }
                ... on StatusContext { context state targetUrl createdAt }
              } } } } } }
              reviews(last: 30) { nodes { id author { login } state body url } }
              reviewThreads(first: 50) { nodes { id isResolved isOutdated path line originalLine
                root: comments(first: 1) { nodes { databaseId } }
                comments(last: 20) { nodes { author { login } body url } } } }
            }
            """
        var values: [String: Any] = [:]
        for (index, branch) in branches.enumerated() { values["q\(index)"] = "\(scope) is:pr head:\(branch)" }
        for (name, url) in known { values[name] = url.absoluteString }
        let response: SessionPRResponse = try await self.query(query, values: values)
        var seen: Set<String> = []
        let pullRequests = response.pullRequests
            .compactMap { $0.model }
            .filter { seen.insert($0.id).inserted }
            .sorted { $0.number > $1.number }
        return (pullRequests, Set(response.searched.compactMap { $0.model?.url }))
    }
}

/// One session's PRs to look at in `sessionPullRequestFingerprints`.
struct SessionPRProbeRequest {
    let id: UUID
    let org: String
    /// Every branch to search, as `CodeSession.searchedBranches` gives them.
    let branches: [String]
    /// PRs known by URL that a branch search doesn't find.
    let urls: [URL]
    let repos: Set<String>
    /// How many PRs the session already has, which sets the search's size
    /// (`SessionPRLimits.searchResults(tracking:)`).
    let tracking: Int
}

extension GitHubAPI {
    /// What each session's PRs look like at a glance: for every PR the
    /// branch search and the known URLs give, a string of its state, last
    /// update, head commit, review decision, mergeability and check rollup.
    /// For all the sessions in one query that asks for a handful of fields
    /// (GitHub charges for what's asked), so it costs about a point where
    /// reading every session's PRs in full costs several each. A session whose
    /// strings haven't changed has nothing new for `sessionPullRequests`.
    func sessionPullRequestFingerprints(_ requests: [SessionPRProbeRequest]) async throws -> [UUID: Set<String>] {
        guard !requests.isEmpty else { return [:] }
        var definitions: [String] = []
        var fields: [String] = []
        var values: [String: Any] = [:]
        for (index, request) in requests.enumerated() {
            let outside = Self.outsideRepoQualifiers(request.repos, org: request.org)
            let scope = outside.isEmpty ? GitHubAccounts.scope(request.org) : "\(GitHubAccounts.scope(request.org)) \(outside)"
            let limit = SessionPRLimits.searchResults(tracking: request.tracking)
            for (offset, branch) in request.branches.prefix(SessionPRLimits.branches).enumerated() {
                definitions.append("$q\(index)_\(offset): String!")
                values["q\(index)_\(offset)"] = "\(scope) is:pr head:\(branch)"
                fields.append("s\(index)_\(offset): search(type: ISSUE, query: $q\(index)_\(offset), first: \(limit)) { nodes { ...Probe } }")
            }
            for (offset, url) in request.urls.prefix(SessionPRLimits.urls).enumerated() {
                definitions.append("$u\(index)_\(offset): URI!")
                values["u\(index)_\(offset)"] = url.absoluteString
                fields.append("u\(index)_\(offset): resource(url: $u\(index)_\(offset)) { ...Probe }")
            }
        }
        let query = """
            query(\(definitions.joined(separator: ", "))) {
              \(fields.joined(separator: "\n"))
            }
            fragment Probe on PullRequest {
              id state updatedAt mergeable reviewDecision
              reviewRequests(first: 10) { nodes { requestedReviewer { ... on User { login } } } }
              commits(last: 1) { nodes { commit { oid statusCheckRollup { state } } } }
            }
            """
        let response: ProbeResponse = try await self.query(query, values: values)
        var result: [UUID: Set<String>] = [:]
        for (index, request) in requests.enumerated() {
            result[request.id] = response.fingerprints[index] ?? []
        }
        return result
    }
}

/// A coding key for the aliased fields of a query's response.
private struct DynamicKey: CodingKey {
    let stringValue: String
    var intValue: Int? { nil }
    init(stringValue: String) { self.stringValue = stringValue }
    init?(intValue: Int) { nil }
}

/// What a session's PR queries ask for, which the probe must match so it
/// never misses a PR the full read shows.
enum SessionPRLimits {
    static let urls = 10
    /// Branches searched for one session: its own and those the gate saw.
    static let branches = 5
    static let defaultSearchResults = 5
    static let largeSearchResults = 20
    /// A session with this many PRs or more gets the larger search: five
    /// results can leave out a live PR when the branch also has closed ones.
    static let largeSearchThreshold = 4

    /// How many PRs one branch search asks for, given how many PRs the
    /// session already has. The probe and the full read both use it.
    static func searchResults(tracking: Int) -> Int {
        tracking >= largeSearchThreshold ? largeSearchResults : defaultSearchResults
    }
}

/// Each session's fingerprints from the probe, by the request's position:
/// `s0_0`, `s0_1` and so on for its branch searches' nodes and `u0_0`,
/// `u0_1` and so on for its URLs.
struct ProbeResponse: Decodable {
    let fingerprints: [Int: Set<String>]

    private struct Search: Decodable { let nodes: [Probe] }

    /// Every field optional: a URL that isn't a PR comes back as an empty object.
    private struct Probe: Decodable {
        struct Commits: Decodable {
            struct Node: Decodable {
                struct Commit: Decodable {
                    struct Rollup: Decodable { let state: String? }
                    let oid: String?
                    let statusCheckRollup: Rollup?
                }
                let commit: Commit?
            }
            let nodes: [Node?]?
        }
        let id: String?
        let state: String?
        let updatedAt: String?
        let mergeable: String?
        let reviewDecision: String?
        let reviewRequests: Requests?
        let commits: Commits?

        /// Who is asked to review, which the full read turns into whether
        /// an approval still stands: a re-request leaves `reviewDecision`
        /// as it was, so only the requests tell the probe something changed.
        struct Requests: Decodable {
            struct Node: Decodable {
                struct Reviewer: Decodable { let login: String? }
                let requestedReviewer: Reviewer?
            }
            let nodes: [Node?]?
        }

        var fingerprint: String? {
            guard let id else { return nil }
            let commit = commits?.nodes?.compactMap { $0 }.first?.commit
            let asked = (reviewRequests?.nodes ?? []).compactMap { $0?.requestedReviewer?.login }.sorted().joined(separator: ",")
            return [id, state, updatedAt, mergeable, reviewDecision, asked, commit?.oid, commit?.statusCheckRollup?.state]
                .map { $0 ?? "-" }
                .joined(separator: "|")
        }
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: DynamicKey.self)
        var found: [Int: Set<String>] = [:]
        for key in container.allKeys {
            let name = key.stringValue
            if name.hasPrefix("s"), let index = Int(name.dropFirst().prefix { $0 != "_" }) {
                let nodes = (try? container.decode(Search.self, forKey: key).nodes) ?? []
                found[index, default: []].formUnion(nodes.compactMap(\.fingerprint))
            } else if name.hasPrefix("u"), let index = Int(name.dropFirst().prefix { $0 != "_" }),
                      let probe = try? container.decode(Probe.self, forKey: key), let fingerprint = probe.fingerprint {
                found[index, default: []].insert(fingerprint)
            }
        }
        fingerprints = found
    }
}

/// The search's nodes and each looked-up URL, keyed `u0`, `u1` and so on.
private struct SessionPRResponse: Decodable {
    let pullRequests: [SessionRawPullRequest]
    /// The search's alone.
    let searched: [SessionRawPullRequest]

    private struct Search: Decodable { let nodes: [SessionRawPullRequest] }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: DynamicKey.self)
        var found: [SessionRawPullRequest] = []
        var searched: [SessionRawPullRequest] = []
        for key in container.allKeys {
            if key.stringValue.hasPrefix("s"), Int(key.stringValue.dropFirst()) != nil {
                let nodes = (try? container.decode(Search.self, forKey: key).nodes) ?? []
                searched += nodes
                found += nodes
            } else if key.stringValue.hasPrefix("u"), let pr = try? container.decode(SessionRawPullRequest.self, forKey: key) {
                found.append(pr)
            }
        }
        pullRequests = found
        self.searched = searched
    }
}

/// Every field optional: a search node or URL that isn't a PR comes back
/// as an empty object.
struct SessionRawPullRequest: Decodable {
    struct Login: Decodable { let login: String }
    struct Repository: Decodable { let nameWithOwner: String }
    struct Context: Decodable {
        struct Suite: Decodable {
            struct Run: Decodable {
                struct Workflow: Decodable { let name: String? }
                let databaseId: Int?
                let event: String?
                let workflow: Workflow?
            }
            struct App: Decodable { let slug: String? }
            let app: App?
            let workflowRun: Run?
        }
        let __typename: String
        let name: String?
        let status: String?
        let conclusion: String?
        let detailsUrl: String?
        let checkSuite: Suite?
        let context: String?
        let state: String?
        let targetUrl: String?
        let startedAt: String?
        let createdAt: String?

        /// ISO 8601 UTC, so strings order by time. A check run that hasn't
        /// started (a queued re-run) has no `startedAt` and is the newest.
        var began: String { startedAt ?? createdAt ?? (__typename == "StatusContext" ? "" : "\u{FFFF}") }

        /// What a re-run replaces: the same kind of check, from the same
        /// workflow and triggering event (or, outside Actions, the same app),
        /// with the same name. A workflow on both `push` and `pull_request`
        /// runs twice on a commit, and both runs count.
        var identity: String {
            let title = __typename == "StatusContext" ? context : name
            let run = checkSuite?.workflowRun
            let source = run == nil ? checkSuite?.app?.slug : nil
            return [__typename, run?.workflow?.name ?? "", run?.event ?? "", source ?? "", title ?? ""].joined(separator: "\u{0}")
        }
    }
    struct Rollup: Decodable { let contexts: Connection<Context> }
    struct Commit: Decodable { let statusCheckRollup: Rollup? }
    struct CommitNode: Decodable { let commit: Commit }
    struct Review: Decodable {
        let id: String
        let author: Login?
        let state: String
        let body: String
        let url: URL
    }
    struct Comment: Decodable {
        let author: Login?
        let body: String
        let url: URL
    }
    struct OpinionatedReview: Decodable {
        let state: String
        let author: Login?
    }
    /// A team (or other non-user) reviewer comes back as an empty object.
    struct ReviewRequest: Decodable {
        struct Reviewer: Decodable { let login: String? }
        let requestedReviewer: Reviewer?
    }
    struct Thread: Decodable {
        let id: String
        let isResolved: Bool
        let isOutdated: Bool
        let path: String
        let line: Int?
        let originalLine: Int?
        let comments: Connection<Comment>
        let root: Connection<Root>?
    }
    struct Root: Decodable { let databaseId: Int? }

    let id: String?
    let number: Int?
    let title: String?
    let url: URL?
    let state: String?
    let isDraft: Bool?
    let reviewDecision: String?
    let mergeable: String?
    let baseRefName: String?
    let headRefName: String?
    let isCrossRepository: Bool?
    let body: String?
    let latestOpinionatedReviews: Connection<OpinionatedReview>?
    let reviewRequests: Connection<ReviewRequest>?
    let author: Login?
    let repository: Repository?
    let commits: Connection<CommitNode>?
    let reviews: Connection<Review>?
    let reviewThreads: Connection<Thread>?

    var model: SessionPullRequest? {
        guard let id, let number, let title, let url, let state, let repository else { return nil }
        // A re-run adds a run alongside the earlier ones in the rollup, so
        // only the newest of each check is current. This relies on the query's
        // `contexts(first:)` returning both; a PR with more checks than that
        // can lose the newer run and keep the older one.
        var newest: [String: Context] = [:]
        for context in commits?.nodes.last?.commit.statusCheckRollup?.contexts.nodes ?? [] {
            if let kept = newest[context.identity], kept.began >= context.began { continue }
            newest[context.identity] = context
        }
        let checks = newest.values.map { context -> SessionPullRequest.Check in
            if context.__typename == "StatusContext" {
                let state: SessionPullRequest.Check.State = switch context.state {
                case "SUCCESS": .passed
                case "FAILURE", "ERROR": .failed
                default: .pending
                }
                return .init(name: context.context ?? "Status", state: state, url: context.targetUrl.flatMap(URL.init(string:)), runID: nil)
            }
            let state: SessionPullRequest.Check.State = if context.status != "COMPLETED" {
                .pending
            } else {
                switch context.conclusion {
                case "SUCCESS", "NEUTRAL": .passed
                case "SKIPPED", "CANCELLED", "STALE": .skipped
                default: .failed
                }
            }
            return .init(name: context.name ?? "Check", state: state, url: context.detailsUrl.flatMap(URL.init(string:)), runID: context.checkSuite?.workflowRun?.databaseId)
        }
        let prAuthor = author?.login
        // Open threads on lines that still exist, then what reviewers said
        // in a review of its own (not the author's, nor an empty approval).
        var feedback: [SessionPullRequest.Feedback] = (reviewThreads?.nodes ?? [])
            .filter { !$0.isResolved && !$0.isOutdated && !$0.comments.nodes.isEmpty }
            .map { thread in
                let comments = thread.comments.nodes.map { SessionPullRequest.Comment(author: $0.author?.login ?? "someone", body: $0.body, url: $0.url) }
                let line = thread.line ?? thread.originalLine
                return .init(id: thread.id, author: comments[0].author, location: line.map { "\(thread.path):\($0)" } ?? thread.path, verdict: nil, comments: comments, replyID: thread.root?.nodes.first?.databaseId)
            }
        for review in reviews?.nodes ?? [] where review.author?.login != prAuthor
            && !review.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && ["CHANGES_REQUESTED", "COMMENTED"].contains(review.state) {
            let who = review.author?.login ?? "someone"
            feedback.append(.init(
                id: review.id, author: who, location: nil,
                verdict: review.state == "CHANGES_REQUESTED" ? "changes requested" : nil,
                comments: [.init(author: who, body: review.body, url: review.url)]
            ))
        }
        let askedAgain = Set((reviewRequests?.nodes ?? []).compactMap { $0.requestedReviewer?.login })
        let approvalStands = latestOpinionatedReviews.map { reviews in
            reviews.nodes.contains { $0.state == "APPROVED" && !askedAgain.contains($0.author?.login ?? "") }
        }
        return SessionPullRequest(
            id: id, number: number, title: title, url: url, repo: repository.nameWithOwner, author: prAuthor, state: state,
            isDraft: isDraft ?? false, reviewDecision: reviewDecision, mergeable: mergeable,
            checks: checks.sorted { (order($0.state), $0.name) < (order($1.state), $1.name) }, feedback: feedback, baseRef: baseRefName,
            headRef: headRefName, dependsOn: PullRequestDependencies.written(in: body ?? "", repo: repository.nameWithOwner),
            isFork: isCrossRepository ?? false, approvalStands: approvalStands
        )
    }

    private func order(_ state: SessionPullRequest.Check.State) -> Int {
        switch state {
        case .failed: 0
        case .pending: 1
        case .passed: 2
        case .skipped: 3
        }
    }
}
