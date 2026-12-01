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
    /// The commit the open confirmation names, kept from when Push Anyway was
    /// pressed: the session's own can move on while the dialog is up.
    @State private var confirmingSha: String?
    /// The push held outside the worktree that the open confirmation names.
    @State private var confirmingElsewhere: LocalReviewRun.ElsewherePush?

    var body: some View {
        let run = session.localReview
        Section {
            LabeledContent("Status") {
                Text(run?.summary ?? "Waiting for the session to push")
                    .multilineTextAlignment(.trailing)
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
                    Button("Push Anyway") { confirmingElsewhere = elsewhere }
                        .help("Let the commit that directory is at through without a review")
                }
                // On this row, not on the section with the other dialog, so each
                // view has one. The row goes with the held push.
                .confirmationDialog(
                    "Let \(elsewhere.sha.prefix(7)) in \(elsewhere.directory) through without a review?",
                    isPresented: Binding(get: { confirmingElsewhere != nil }, set: { if !$0 { confirmingElsewhere = nil } }),
                    titleVisibility: .visible, presenting: confirmingElsewhere
                ) { held in
                    Button("Push Anyway", role: .destructive) { sessions.pushAnywayElsewhere(session.id, sha: held.sha) }
                } message: { held in
                    Text("\(held.directory) isn't this session's worktree, so Gannin reviewed nothing there. The session is told it can push \(held.sha.prefix(7)).")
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
                    if run?.sha != nil, run?.status != .clear {
                        Button("Push Anyway") { confirmingSha = run?.sha }
                            .help("Let the held commit through without waiting for the review")
                    }
                }
            }
        } header: {
            Text("Local review")
        }
        // On the section, which stays, not on a row that comes and goes.
        .confirmationDialog(
            "Let \(confirmingSha.map { String($0.prefix(7)) } ?? "this commit") through without waiting for its local review?",
            isPresented: Binding(get: { confirmingSha != nil }, set: { if !$0 { confirmingSha = nil } }),
            titleVisibility: .visible, presenting: confirmingSha
        ) { sha in
            // The commit the dialog was shown for, handed to the action by
            // `presenting`: one the agent pushed since isn't let through unseen,
            // and the action has one even if dismissing clears the state first.
            Button("Push Anyway", role: .destructive) { sessions.pushAnyway(session.id, sha: sha) }
        } message: { _ in
            Text("The session is told it can push. The reviewers and commands don't run on this commit.")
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
