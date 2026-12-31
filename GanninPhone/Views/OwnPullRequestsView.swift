import GanninRemote
import SwiftUI

/// Your open pull requests, as the Mac's Inbox lists them under Your pull requests: what needs you
/// first, each with where it stands and its checks. Grouped by org when there's more than one.
/// Tapping one opens it on GitHub.
struct OwnPullRequestsView: View {
    let client: RemoteClient

    var body: some View {
        List {
            if let pullRequests = client.state.ownPullRequests {
                if pullRequests.isEmpty {
                    ContentUnavailableView(
                        "No open pull requests", systemImage: "arrow.triangle.pull",
                        description: Text("Your open pull requests appear here, from the orgs a window on the Mac has open.")
                    )
                }
                let orgs = orgs(pullRequests)
                ForEach(orgs, id: \.self) { org in
                    Section {
                        ForEach(pullRequests.filter { $0.org == org }) { OwnPullRequestRow(pullRequest: $0) }
                    } header: {
                        if orgs.count > 1 { Text(org) }
                    }
                }
            } else if client.phase == .connected {
                Section { ProgressView("Loading pull requests…") }
            } else {
                Section { ProgressView("Connecting…") }
            }
        }
        .navigationTitle("Your pull requests")
    }

    /// The orgs in the order the Mac sent their pull requests.
    private func orgs(_ pullRequests: [RemoteOwnPullRequest]) -> [String] {
        var seen: Set<String> = []
        return pullRequests.map(\.org).filter { seen.insert($0).inserted }
    }
}

private struct OwnPullRequestRow: View {
    let pullRequest: RemoteOwnPullRequest

    var body: some View {
        let row = HStack(spacing: 12) {
            Circle().fill(pullRequest.tone.color).frame(width: 10, height: 10).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(pullRequest.title).font(.headline).lineLimit(2).foregroundStyle(.primary)
                Text(pullRequest.reference).font(.code(.caption)).foregroundStyle(.secondary)
                Text(pullRequest.standing).font(.caption).foregroundStyle(pullRequest.tone.color)
                Text("Last updated \(pullRequest.updatedAt.formatted(.relative(presentation: .named)))")
                    .font(.caption2).foregroundStyle(.secondary)
            }
            Spacer()
            if let checks = pullRequest.checks {
                Image(systemName: checks.symbol).foregroundStyle(checks.color).accessibilityLabel(checks.label)
            }
        }
        .accessibilityElement(children: .combine)
        if let url = URL(string: pullRequest.url) {
            Link(destination: url) { row }
        } else {
            row
        }
    }
}

extension RemoteOwnPullRequest.Tone {
    /// As the Inbox tints a standing.
    var color: Color {
        switch self {
        case .quiet: .secondary
        case .warning: .orange
        case .critical: .red
        case .good: .green
        case .info: .blue
        }
    }
}

extension RemoteOwnPullRequest.Checks {
    var symbol: String {
        switch self {
        case .passing: "checkmark.circle.fill"
        case .failing: "xmark.circle.fill"
        case .running: "clock.fill"
        }
    }

    var color: Color {
        switch self {
        case .passing: .green
        case .failing: .red
        case .running: .orange
        }
    }

    var label: String {
        switch self {
        case .passing: "Checks passing"
        case .failing: "Checks failing"
        case .running: "Checks running"
        }
    }
}
