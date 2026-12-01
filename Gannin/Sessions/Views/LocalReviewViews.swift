import SwiftUI

/// A gated session's local review on its Activity pane: where the check
/// stands, each step's last result, and Stop for a round that is running and
/// Push Anyway for the commit it is holding. Push Anyway is the way out of a
/// check that can't clear, such as a command that keeps failing, since the
/// hook holds every commit the review hasn't cleared.
struct LocalReviewSection: View {
    @Environment(SessionStore.self) private var sessions
    /// The working session.
    let session: CodeSession

    /// What an open confirmation names, kept from when its button was pressed:
    /// the session's own can move on while the dialog is up, and the title,
    /// message and action all read this, never the live state.
    enum Confirming: Equatable {
        case commit(String)
        case elsewhere(LocalReviewRun.ElsewherePush)

        var title: String {
            switch self {
            case .commit(let sha): "Let \(sha.prefix(7)) through without waiting for its local review?"
            case .elsewhere(let held): "Let \(held.sha.prefix(7)) in \(held.directory) through without a review?"
            }
        }

        var message: String {
            switch self {
            case .commit: "The session is told it can push. The reviewers and commands don't run on this commit."
            case .elsewhere(let held): "\(held.directory) isn't this session's worktree, so Gannin reviewed nothing there. The session is told it can push \(held.sha.prefix(7))."
            }
        }
    }

    @State private var confirming: Confirming?

    var body: some View {
        let run = session.localReview
        Section {
            // One dialog for the whole section, on a row that is always there:
            // on the section itself a Form may repeat it on each row, and on a
            // row that comes and goes it would vanish with the row.
            LabeledContent("Status") {
                Text(run?.summary ?? "Waiting for the session to push")
                    .multilineTextAlignment(.trailing)
            }
            .confirmationDialog(
                confirming?.title ?? "Let this through?",
                isPresented: Binding(get: { confirming != nil }, set: { if !$0 { confirming = nil } }),
                titleVisibility: .visible, presenting: confirming
            ) { what in
                // What the dialog was shown for, handed over by `presenting`: a
                // commit the agent pushed since isn't let through unseen, and the
                // action has it even if dismissing clears the state first.
                switch what {
                case .commit(let sha):
                    Button("Push Anyway", role: .destructive) { sessions.pushAnyway(session.id, sha: sha) }
                case .elsewhere(let held):
                    Button("Push Anyway", role: .destructive) { sessions.pushAnywayElsewhere(session.id, sha: held.sha) }
                }
            } message: { what in
                Text(what.message)
            }
            ForEach(run?.results ?? [], id: \.stepID) { result in
                LabeledContent(result.label) {
                    Text(result.summary)
                        .multilineTextAlignment(.trailing)
                        .foregroundStyle(tint(result.status))
                }
            }
            // A push the hook held outside this worktree: no round was run for it,
            // so this is its only way out in the app.
            if let elsewhere = run?.elsewhere {
                LabeledContent("Held elsewhere") {
                    Text("A push from \(elsewhere.directory) (\(elsewhere.sha.prefix(7))) is held. That directory isn't this session's worktree, so nothing was reviewed.")
                        .multilineTextAlignment(.trailing)
                        .foregroundStyle(.orange)
                }
                HStack {
                    Spacer()
                    Button("Push Anyway") { confirming = .elsewhere(elsewhere) }
                        .help("Let the commit that directory is at through without a review")
                }
            }
            // A row with no button would be an empty one.
            if run?.status == .running || (run?.sha != nil && run?.status != .clear) {
                HStack {
                    Spacer()
                    if run?.status == .running {
                        Button("Stop") { sessions.stopLocalReview(session.id) }
                            .help("Stop the round and tell the session. The next push is checked again.")
                    }
                    if let sha = run?.sha, run?.status != .clear {
                        Button("Push Anyway") { confirming = .commit(sha) }
                            .help("Let the held commit through without waiting for the review")
                    }
                }
            }
        } header: {
            Text("Local review")
        }
        // A dialog for a push that has been let through, or whose row is gone,
        // would otherwise come back with old content.
        .onChange(of: run?.elsewhere) { _, held in
            if case .elsewhere = confirming, held == nil { confirming = nil }
        }
        .onChange(of: run?.status) { _, status in
            if case .commit = confirming, status == .clear { confirming = nil }
        }
    }

    private func tint(_ status: LocalReview.StepResult.Status) -> AnyShapeStyle {
        switch status {
        case .done: AnyShapeStyle(.secondary)
        case .failed: AnyShapeStyle(.red)
        case .holding: AnyShapeStyle(.orange)
        }
    }
}
