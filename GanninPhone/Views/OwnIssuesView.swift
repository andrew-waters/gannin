import GanninRemote
import SwiftUI

/// The open issues assigned to you, as the Mac's Inbox lists them under Your issues: in progress
/// first. Each starts Work on This or Plan This on the Mac, as the buttons there do, or opens the
/// session it already has. Grouped by org when there's more than one.
struct OwnIssuesView: View {
    let client: RemoteClient
    /// Opens a session by its ID: one just started, or the issue's own.
    let open: (String) -> Void
    /// The issue whose session is being started.
    @State private var starting: String?
    @State private var startProblem: String?
    /// The issue Work on This was tapped on, while the phone asks whether to record it.
    @State private var askingToRecord: RemoteOwnIssue?

    var body: some View {
        List {
            if let issues = client.state.ownIssues {
                if issues.isEmpty {
                    ContentUnavailableView(
                        "No open issues", systemImage: "smallcircle.filled.circle",
                        description: Text("Open issues assigned to you appear here, from the orgs whose Inbox or Issues a window on the Mac has shown.")
                    )
                }
                let orgs = orgs(issues)
                ForEach(orgs, id: \.self) { org in
                    Section {
                        ForEach(issues.filter { $0.org == org }) { issue in
                            OwnIssueRow(
                                issue: issue, starting: starting == issue.id, enabled: starting == nil && client.phase == .connected,
                                work: { work(issue) }, plan: { start(issue, as: .plan, record: false) }
                            )
                        }
                    } header: {
                        if orgs.count > 1 { Text(org) }
                    }
                }
            } else if client.phase == .connected {
                Section { ProgressView("Loading issues…") }
            } else {
                Section { ProgressView("Connecting…") }
            }
        }
        .navigationTitle("Your issues")
        .confirmationDialog(
            "Record this session in \(askingToRecord?.asksToRecordIn ?? "the project")?",
            isPresented: Binding(get: { askingToRecord != nil }, set: { if !$0 { askingToRecord = nil } }),
            titleVisibility: .visible, presenting: askingToRecord
        ) { issue in
            Button("Commit to Harness") { start(issue, as: .work, record: true) }
            Button("Don't Record") { start(issue, as: .work, record: false) }
        } message: { _ in
            Text("The Mac commits the session's brief and session.json to the project, on its default branch, so the team can see the session. When Claude opens a pull request, it's added.")
        }
        .alert("Couldn't start", isPresented: Binding(get: { startProblem != nil }, set: { if !$0 { startProblem = nil } })) {
            Button("OK") {}
        } message: {
            Text(startProblem ?? "")
        }
    }

    /// The orgs in the order the Mac sent their issues.
    private func orgs(_ issues: [RemoteOwnIssue]) -> [String] {
        var seen: Set<String> = []
        return issues.map(\.org).filter { seen.insert($0).inserted }
    }

    /// Work on This, asking first whether to record it when the Mac would ask.
    private func work(_ issue: RemoteOwnIssue) {
        if issue.asksToRecordIn != nil {
            askingToRecord = issue
        } else {
            start(issue, as: .work, record: false)
        }
    }

    /// Starts the session on the Mac and opens it once the Mac lists it, which comes in an update
    /// of its own, shortly after the answer.
    private func start(_ issue: RemoteOwnIssue, as kind: RemoteIssueStart, record: Bool) {
        starting = issue.id
        Task {
            defer { starting = nil }
            do {
                switch try await client.startIssue(issue.id, as: kind, record: record) {
                case .started(let session):
                    UIImpactFeedbackGenerator(style: .light).impactOccurred()
                    var waited = 0
                    while client.state.session(id: session) == nil, waited < 20 {
                        waited += 1
                        try? await Task.sleep(for: .milliseconds(250))
                    }
                    if client.state.session(id: session) != nil { open(session) }
                case .refused(let reason):
                    startProblem = reason.explanation
                case .failed(let message):
                    startProblem = message
                }
            } catch {
                startProblem = error.localizedDescription
            }
        }
    }
}

/// An issue of yours: its status, then Work on This and Plan This, each Open once the issue has
/// that session.
private struct OwnIssueRow: View {
    let issue: RemoteOwnIssue
    let starting: Bool
    let enabled: Bool
    let work: () -> Void
    let plan: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                Circle().fill(issue.inProgress ? Color.blue : Color.secondary.opacity(0.4)).frame(width: 10, height: 10).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(issue.title).font(.headline).lineLimit(2)
                    Text(issue.reference).font(.code(.caption)).foregroundStyle(.secondary)
                    Text(issue.status).font(.caption).foregroundStyle(issue.inProgress ? .primary : .secondary)
                    Text("Last moved \(issue.movedAt.formatted(.relative(presentation: .named)))")
                        .font(.caption2).foregroundStyle(.secondary)
                    if let reason = issue.cannotStart {
                        Text(reason).font(.caption2).foregroundStyle(.secondary)
                    }
                }
            }
            .accessibilityElement(children: .combine)
            HStack(spacing: 8) {
                if starting {
                    ProgressView().accessibilityLabel("Starting")
                } else {
                    // Opening goes through the Mac too, which starts Claude in it if it isn't running.
                    if issue.workSession != nil {
                        Button("Open Session", systemImage: "terminal", action: work).disabled(!enabled)
                    } else if issue.cannotStart == nil {
                        Button("Work on This", systemImage: "terminal", action: work).disabled(!enabled)
                    }
                    if issue.planSession != nil {
                        Button("Open Plan", systemImage: "list.bullet.clipboard", action: plan).disabled(!enabled)
                    } else if issue.cannotStart == nil {
                        Button("Plan This", systemImage: "list.bullet", action: plan).disabled(!enabled)
                    }
                }
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .padding(.leading, 22)
        }
        .contextMenu {
            if let url = URL(string: issue.url) {
                Link(destination: url) { Label("Open on GitHub", systemImage: "safari") }
            }
        }
    }
}
