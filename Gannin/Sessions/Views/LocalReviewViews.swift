import SwiftUI

/// A gated session's local review on its Activity pane: where the check
/// stands, each step's last result, and Stop for a round that is running and
/// Push Anyway for the commit it is holding. Push Anyway is the way out of a
/// check that can't clear, such as a command that keeps failing, since the
/// hook holds every commit the review hasn't cleared.
///
/// A session that wants the gate but whose claude wasn't started with the hook
/// (`CodeSession.localReviewPane` is `.notGated`) gets only a line saying so:
/// there is nothing to stop or let through, and a held round it still has saved
/// is from before.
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

        /// The commit the confirmation named.
        var sha: String {
            switch self {
            case .commit(let sha): sha
            case .elsewhere(let held): held.sha
            }
        }

        /// Lets through what the confirmation named, never what the session has
        /// moved on to. False when the store refused: the push it named has
        /// changed or was already dealt with.
        @discardableResult
        func confirm(in sessions: SessionStore, session id: UUID) -> Bool {
            switch self {
            case .commit(let sha): sessions.pushAnyway(id, sha: sha)
            case .elsewhere(let held): sessions.pushAnywayElsewhere(id, sha: held.sha)
            }
        }
    }

    @State private var confirming: Confirming?
    /// Said when Push Anyway was confirmed for a push that has since changed.
    @State private var notice: String?

    var body: some View {
        let run = session.localReview
        Section {
            // One dialog for the whole section, on a row that is always there:
            // on the section itself a Form may repeat it on each row, and on a
            // row that comes and goes it would vanish with the row.
            LabeledContent("Status") {
                Text(statusLine(run))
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
                Button("Push Anyway", role: .destructive) { confirmed(what) }
            } message: { what in
                Text(what.message)
            }
            if session.localReviewPane == .gated {
                gatedRows(run)
            }
        } header: {
            Text("Local review")
        }
        // A dialog for a push that has been let through, replaced or whose row
        // is gone would otherwise come back naming the old one.
        .onChange(of: run?.elsewhere) { _, _ in confirming = nil; notice = nil }
        .onChange(of: run?.sha) { _, _ in confirming = nil; notice = nil }
        .onChange(of: run?.status) { _, status in
            notice = nil
            if status == .clear { confirming = nil }
        }
        // Nothing holds the session's pushes any more (it was restarted without
        // the hook): a dialog left open would let through a push nothing holds.
        .onChange(of: session.localReviewPane) { _, pane in
            if pane != .gated { confirming = nil; notice = nil }
        }
    }

    private func statusLine(_ run: LocalReviewRun?) -> String {
        switch session.localReviewPane {
        case .gated, .hidden:
            if letting { return "Letting it through…" }
            if looking { return "Looking up which repository the push is in…" }
            return run?.summary ?? "Waiting for the session to push"
        case .notGated: return session.gateInstalled == nil ? "Gated once Claude has started" : "Not gated until Claude is restarted"
        }
    }

    /// A Push Anyway is writing the commit to `gate-clear` and telling the session.
    private var letting: Bool { sessions.localOverriding[session.id]?.isEmpty == false }

    /// A request's repository is being looked up, before any round runs.
    private var looking: Bool { sessions.localResolving.contains(session.id) }

    /// Whether the session's own rules would refuse the held push, so letting
    /// it through would not send it: with Push only to the session's branch on,
    /// a push from the harness (where a plan is pushed) is blocked.
    private func refusedByRules(_ held: LocalReviewRun.ElsewherePush) -> Bool {
        guard SessionRules.current.pushOnlyToBranch, let harness = session.harnessPath else { return false }
        return SessionStore.isWithin(held.directory, SessionStore.expanded(harness))
    }

    @ViewBuilder
    private func gatedRows(_ run: LocalReviewRun?) -> some View {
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
            if refusedByRules(elsewhere) {
                // Letting it through would change nothing: the session's own rule blocks the push.
                Text("The session rule Push only to the session's branch refuses a push from there, so Push Anyway wouldn't send it.")
                    .font(.callout).foregroundStyle(.secondary)
            } else {
                HStack {
                    Spacer()
                    Button("Push \(elsewhere.sha.prefix(7)) from \(URL(filePath: elsewhere.directory).lastPathComponent) Anyway") { notice = nil; confirming = .elsewhere(elsewhere) }
                        .help("Let the commit that directory is at through without a review")
                        .disabled(letting)
                }
            }
        }
        // A row with no button would be an empty one.
        let running = run?.status == .running
        let held = run?.sha != nil && run?.status != .clear
        if running || looking || held {
            HStack {
                Spacer()
                // Stop reaches a request whose repository is still being looked up too.
                if running || looking {
                    Button("Stop") { sessions.stopLocalReview(session.id) }
                        .help("Stop the round and tell the session. The next push is checked again.")
                }
                if let sha = run?.sha, held {
                    Button("Push \(sha.prefix(7)) Anyway") { notice = nil; confirming = .commit(sha) }
                        .help("Let the held commit through without waiting for the review")
                        .disabled(letting)
                }
            }
        }
        if let notice {
            Text(notice)
                .font(.callout)
                .foregroundStyle(.orange)
        }
    }

    /// Runs what the dialog named. If the store refuses because the push has
    /// changed since, the person is told, not left to think it went through.
    private func confirmed(_ what: Confirming) {
        let started = what.confirm(in: sessions, session: session.id)
        guard !started else { return }
        let live = session.localReview
        let current = switch what {
        case .commit: live?.sha == what.sha
        case .elsewhere: live?.elsewhere?.sha == what.sha
        }
        if !current { notice = "That push has changed; nothing was let through." }
    }

    private func tint(_ status: LocalReview.StepResult.Status) -> AnyShapeStyle {
        switch status {
        case .done: AnyShapeStyle(.secondary)
        case .failed: AnyShapeStyle(.red)
        case .holding: AnyShapeStyle(.orange)
        }
    }
}
