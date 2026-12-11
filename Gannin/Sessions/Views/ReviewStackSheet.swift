import SwiftUI

/// Review Stack on a PR: finds the PRs it needs and the PRs that need it,
/// shows them in merge order to tick, and reviews the ticked ones in that
/// order (`SessionStore.startStackReviews`).
struct ReviewStackButton: View {
    @Environment(OrgConfigStore.self) private var configs
    let reference: PullRequestReference
    @State private var showing = false

    var body: some View {
        let setup = configs.config(for: reference.org).harness(covering: [reference.repo])
        Button {
            showing = true
        } label: {
            Label("Review Stack", systemImage: "square.stack.3d.up")
        }
        .disabled(setup == nil)
        .help(setup == nil ? "Reviews run in a harness, and none covers this repo" : "Find the PRs this one is stacked with and review them in merge order")
        .sheet(isPresented: $showing) {
            ReviewStackSheet(reference: reference)
        }
    }
}

private struct ReviewStackSheet: View {
    @Environment(SessionStore.self) private var sessions
    @Environment(OrgConfigStore.self) private var configs
    @Environment(\.dismiss) private var dismiss
    let reference: PullRequestReference

    private enum Phase {
        case loading
        case loaded(ReviewStack)
        case failed(String)
    }

    @State private var phase = Phase.loading
    /// PRs unticked, by ID.
    @State private var left: Set<String> = []

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Review Stack for \(reference.repo)#\(reference.number)")
                .font(.headline)
            switch phase {
            case .loading:
                ProgressView("Finding the stack")
                    .frame(maxWidth: .infinity, minHeight: 120)
            case .failed(let message):
                Text(message).foregroundStyle(.secondary)
            case .loaded(let stack):
                content(stack)
            }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                if case .loaded(let stack) = phase {
                    let count = picked(stack).count
                    Button(count == 1 ? "Review 1 PR" : "Review \(count) PRs") { start(stack) }
                        .keyboardShortcut(.defaultAction)
                        .disabled(count == 0)
                }
            }
        }
        .padding(20)
        .frame(width: 560)
        .task { await load() }
    }

    @ViewBuilder
    private func content(_ stack: ReviewStack) -> some View {
        if stack.members.count == 1 {
            Text("This PR isn't stacked with any other: no PR is stacked on its branch, and none names it as a dependency.")
                .foregroundStyle(.secondary)
        } else {
            Text("In merge order, the first needed by those after it. Each review starts once the one before it has a result, and is told the stack and what the earlier reviews found. Merged and closed PRs are shown but not reviewed or followed further.")
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            VStack(alignment: .leading, spacing: 8) {
                ForEach(stack.members) { member in
                    row(member)
                }
            }
            if stack.truncated {
                Text("The stack is longer than \(ReviewStack.limit) PRs; the rest aren't shown.")
                    .font(.caption)
                    .foregroundStyle(.orange)
            }
            if stack.incomplete {
                Text("Results may be incomplete: GitHub's search returned more PRs than were read, so a PR that names one of these may be missing.")
                    .font(.caption)
                    .foregroundStyle(.orange)
            }
        }
    }

    private func row(_ member: ReviewStack.Member) -> some View {
        let pr = member.pullRequest
        return HStack(alignment: .firstTextBaseline, spacing: 8) {
            Toggle("", isOn: Binding(
                get: { reviewable(pr) && !left.contains(pr.id) },
                set: { on in if on { left.remove(pr.id) } else { left.insert(pr.id) } }
            ))
            .labelsHidden()
            .checkboxToggle()
            .disabled(!reviewable(pr))
            VStack(alignment: .leading, spacing: 2) {
                Text(pr.title).lineLimit(1)
                HStack(spacing: 6) {
                    Text(pr.reference).font(.caption.monospaced())
                    Text(label(for: member)).font(.caption)
                }
                .foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
        }
    }

    private func label(for member: ReviewStack.Member) -> String {
        let pr = member.pullRequest
        if !pr.isOpen { return pr.state == "MERGED" ? "Merged" : "Closed" }
        if target(for: pr) == nil { return "No harness covers this repo" }
        switch member.role {
        case .start: return "This PR"
        case .needed: return "Needed first"
        case .needing: return "Needs this"
        }
    }

    private func picked(_ stack: ReviewStack) -> Set<String> {
        Set(stack.members.map(\.pullRequest).filter { reviewable($0) && !left.contains($0.id) }.map(\.id))
    }

    private func reviewable(_ pr: StackPullRequest) -> Bool { pr.isOpen && target(for: pr) != nil }

    /// Where a PR is reviewed: the org its repo belongs to and the harness
    /// that covers it, which may not be the start PR's. Nil when none does.
    private func target(for pr: StackPullRequest) -> StackReviewTarget? {
        let org = pr.key == PRKey(repo: reference.repo, number: reference.number)
            ? reference.org : String(pr.repo.split(separator: "/").first ?? "")
        guard let setup = configs.config(for: org).harness(covering: [pr.repo]),
              let path = SessionStore.harnessPath(org: org, repo: setup.repo) else { return nil }
        return StackReviewTarget(org: org, setup: setup, harnessPath: path)
    }

    private func load() async {
        guard let api = sessions.api() else {
            phase = .failed("Sign in to GitHub first.")
            return
        }
        do {
            let source = GitHubAPI.GitHubStackSource(api: api)
            let stack = try await chargingTo(.details) { () async throws -> ReviewStack? in
                guard let start = try await source.pullRequest(PRKey(repo: reference.repo, number: reference.number)) else { return nil }
                return try await ReviewStack.walk(from: start, source: source)
            }
            phase = stack.map { .loaded($0) } ?? .failed("GitHub didn't return this PR.")
        } catch {
            phase = .failed("Couldn't read the stack: \(error.localizedDescription)")
        }
    }

    private func start(_ stack: ReviewStack) {
        var targets: [String: StackReviewTarget] = [:]
        for pr in stack.members.map(\.pullRequest) { targets[pr.id] = target(for: pr) }
        sessions.startStackReviews(stack, picked: picked(stack), targets: targets)
        dismiss()
    }
}
