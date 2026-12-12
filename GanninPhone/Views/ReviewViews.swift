import GanninRemote
import SwiftUI

extension RemotePullRequest.State {
    var label: String {
        switch self {
        case .open: "Open"
        case .draft: "Draft"
        case .merged: "Merged"
        case .closed: "Closed"
        }
    }

    var color: Color {
        switch self {
        case .open: .green
        case .draft, .closed: .gray
        case .merged: .purple
        }
    }
}

extension RemotePullRequest.Decision {
    var label: String {
        switch self {
        case .approved: "Approved"
        case .changesRequested: "Changes requested"
        case .reviewRequired: "Review required"
        }
    }
}

extension RemoteReviewEvent {
    /// As Post Review's picker names it.
    var label: String {
        switch self {
        case .comment: "Comment"
        case .approve: "Approve"
        case .requestChanges: "Request Changes"
        }
    }

    /// As a posted review is shown on the Mac.
    var postedLabel: String {
        switch self {
        case .comment: "Commented"
        case .approve: "Approved"
        case .requestChanges: "Changes requested"
        }
    }

    var verdictLabel: String {
        switch self {
        case .comment: "Comment"
        case .approve: "Approve"
        case .requestChanges: "Request changes"
        }
    }
}

extension RemotePullRequest {
    /// "2 failed, 1 running", or nil when no checks ran.
    var checksLabel: String? {
        var parts: [String] = []
        if checksFailed > 0 { parts.append("\(checksFailed) failed") }
        if checksPending > 0 { parts.append("\(checksPending) running") }
        if checksPassed > 0 { parts.append("\(checksPassed) passed") }
        return parts.isEmpty ? nil : parts.joined(separator: ", ")
    }
}

extension RemoteSession {
    /// One line under a session in the list: its review, or its first PR.
    var statusLine: String? {
        if let review {
            if let posted = review.posted, review.postedLatest { return "Review: \(posted.postedLabel)" }
            return review.canPost ? "Review ready, not posted" : "Reviewing"
        }
        guard let pr = pullRequests.first else { return nil }
        var parts = [pr.state.label]
        if pr.state == .open || pr.state == .draft {
            if let decision = pr.decision { parts.append(decision.label) }
            if pr.checksFailed > 0 { parts.append("checks failing") }
            if pr.conflicting { parts.append("conflicts") }
        }
        return "\(pr.reference) · " + parts.joined(separator: ", ")
    }
}

/// A session's pull requests, as the Mac last read them.
struct PullRequestsSection: View {
    let pullRequests: [RemotePullRequest]

    var body: some View {
        Section(pullRequests.count == 1 ? "Pull request" : "Pull requests") {
            ForEach(pullRequests) { pr in
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text(pr.reference).font(.caption.monospaced()).foregroundStyle(.secondary)
                        Spacer()
                        Text(pr.state.label)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(pr.state.color)
                    }
                    Text(pr.title).font(.callout)
                    if pr.state == .open || pr.state == .draft {
                        if let decision = pr.decision {
                            Label(decision.label, systemImage: decision == .approved ? "checkmark.circle" : decision == .changesRequested ? "arrow.uturn.backward.circle" : "person.crop.circle.badge.questionmark")
                                .font(.caption)
                        }
                        if let checks = pr.checksLabel {
                            Label("Checks: \(checks)", systemImage: pr.checksFailed > 0 ? "xmark.circle" : pr.checksPending > 0 ? "clock" : "checkmark.circle")
                                .font(.caption)
                                .foregroundStyle(pr.checksFailed > 0 ? .red : .secondary)
                        }
                        if pr.conflicting {
                            Label("Conflicts with its base branch", systemImage: "exclamationmark.triangle")
                                .font(.caption)
                                .foregroundStyle(.orange)
                        }
                    }
                    if let url = URL(string: pr.url) {
                        Link("Open on GitHub", destination: url).font(.caption)
                    }
                }
                .accessibilityElement(children: .combine)
            }
        }
    }
}

/// A PR review's result, the way to post it, and Review Again.
struct ReviewSection: View {
    let client: RemoteClient
    let session: RemoteSession
    let review: RemoteReviewSummary
    @State private var askingAgain = false
    @State private var notice: String?

    var body: some View {
        Section("Review") {
            if let headline = review.headline {
                Text(headline).font(.callout)
            }
            LabeledContent("Claude would", value: review.verdict?.verdictLabel ?? "Not say")
            if let risk = review.risk {
                LabeledContent("Merge risk", value: risk.capitalized)
            }
            if let effort = review.effort {
                LabeledContent("Effort", value: "\(effort) of 5")
            }
            LabeledContent("Findings", value: "\(review.findings)")
            if let posted = review.posted {
                LabeledContent("On GitHub", value: review.postedLatest ? posted.postedLabel : "\(posted.postedLabel), an earlier round")
            } else {
                LabeledContent("On GitHub", value: "Not posted")
            }
            if review.canPost {
                NavigationLink(review.posted != nil && review.postedLatest ? "Post Again…" : "Post Review…") {
                    ReviewPostView(client: client, sessionID: session.id)
                }
                .disabled(client.phase != .connected)
            } else {
                Text("Post becomes available once the review has finished.").font(.caption).foregroundStyle(.secondary)
            }
            if askingAgain {
                ProgressView("Asking Claude to review it again…")
            } else {
                Button("Review Again", action: reviewAgain)
                    .disabled(!review.canReviewAgain || client.phase != .connected)
                if !review.canReviewAgain {
                    Text("Review Again becomes available once Claude is waiting for you.").font(.caption).foregroundStyle(.secondary)
                }
            }
            if let notice {
                Label(notice, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
            }
        }
    }

    /// Has the Mac ask Claude to fetch the pull request and review it afresh.
    private func reviewAgain() {
        askingAgain = true
        notice = nil
        Task {
            defer { askingAgain = false }
            do {
                switch try await client.perform(.reviewAgain, session: session.id) {
                case .ok:
                    UIImpactFeedbackGenerator(style: .light).impactOccurred()
                case .refused(let reason):
                    notice = reason.explanation
                case .failed(let message):
                    notice = message
                }
            } catch {
                notice = error.localizedDescription
            }
        }
    }
}

/// What posting the review sends, read fresh by the Mac, with each finding dismissable, and
/// Post behind a confirmation that names the kind and the PR.
struct ReviewPostView: View {
    let client: RemoteClient
    let sessionID: String
    @Environment(\.dismiss) private var dismiss
    @State private var preview: RemoteReviewPreview?
    @State private var event: RemoteReviewEvent = .comment
    @State private var loading = false
    @State private var posting = false
    @State private var confirming = false
    @State private var error: String?
    @State private var notice: String?

    var body: some View {
        Form {
            if let preview {
                content(preview)
            } else if let error {
                Section {
                    Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
                    Button("Try Again") { Task { await load(fresh: true) } }
                }
            } else {
                Section { ProgressView("Reading the pull request…") }
            }
        }
        .navigationTitle("Post Review")
        .navigationBarTitleDisplayMode(.inline)
        .task { await load(fresh: true) }
        .refreshable { await load(fresh: true) }
        .disabled(posting || client.phase != .connected)
        .confirmationDialog(confirmTitle, isPresented: $confirming, titleVisibility: .visible) {
            Button("Post to GitHub") { Task { await post() } }
        } message: {
            Text(confirmMessage)
        }
    }

    @ViewBuilder
    private func content(_ preview: RemoteReviewPreview) -> some View {
        Section {
            Picker("Review", selection: $event) {
                ForEach(allowedEvents(preview), id: \.self) { Text($0.label).tag($0) }
            }
            .pickerStyle(.segmented)
        } header: {
            Text(preview.reference)
        } footer: {
            if preview.isOwnPullRequest {
                Text("It's your own pull request, so GitHub only takes a comment.")
            }
        }

        if let outOfDate = preview.outOfDate {
            Section { Label("This review may be out of date: \(outOfDate).", systemImage: "clock.badge.exclamationmark").foregroundStyle(.orange) }
        }
        if let failed = preview.commentCheckFailed {
            Section { Label("Couldn't check the PR's comments (\(failed)), so a finding may repeat one already there.", systemImage: "exclamationmark.triangle").foregroundStyle(.orange) }
        }
        if let notice {
            Section { Label(notice, systemImage: "info.circle").foregroundStyle(.orange) }
        }
        if let error {
            Section { Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.red) }
        }

        if !preview.summary.isEmpty {
            Section("Summary") { Text(preview.summary).font(.callout) }
        }

        findings(preview, .inline, title: "Inline comments", footer: preview.ownComments > 0 ? "Your \(preview.ownComments) comment\(preview.ownComments == 1 ? "" : "s") from the Mac go too." : nil)
        findings(preview, .body, title: "In the body", footer: "Not on a line the diff shows, so they go in the review's text.")
        findings(preview, .leftOut, title: "Left out", footer: "The pull request already says much the same, so these aren't posted.")
        findings(preview, .dismissed, title: "Dismissed", footer: "Swipe to bring one back.")

        if !preview.isComplete {
            Section {
                Label("\(preview.findingsNotShown) more finding\(preview.findingsNotShown == 1 ? "" : "s") didn't fit on the phone. Post this review from the Mac.", systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.orange)
            }
        }

        if !preview.threads.isEmpty {
            Section {
                ForEach(Array(preview.threads.enumerated()), id: \.offset) { _, thread in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(thread.line.map { "\(thread.path):\($0)" } ?? thread.path).font(.caption.monospaced()).foregroundStyle(.secondary)
                        Text(thread.body).font(.callout).lineLimit(3)
                    }
                }
            } header: {
                Text("Resolves \(preview.threads.count) thread\(preview.threads.count == 1 ? "" : "s")")
            } footer: {
                Text("Claude says the code or a reply has dealt with these. They're resolved once the review is posted.")
            }
        }

        Section {
            Button(posting ? "Posting…" : "Post to GitHub") { confirming = true }
                .disabled(!canPost(preview))
        }
    }

    @ViewBuilder
    private func findings(_ preview: RemoteReviewPreview, _ placement: RemoteFinding.Placement, title: String, footer: String?) -> some View {
        let items = preview.findings.filter { $0.placement == placement }
        if !items.isEmpty {
            Section {
                ForEach(items) { finding in
                    FindingRow(finding: finding)
                        .swipeActions {
                            if placement == .dismissed {
                                Button("Restore") { Task { await setDismissed(finding, false) } }.tint(.blue)
                            } else {
                                Button("Dismiss", role: .destructive) { Task { await setDismissed(finding, true) } }
                            }
                        }
                }
            } header: {
                Text("\(title) (\(items.count))")
            } footer: {
                if let footer { Text(footer) }
            }
        }
    }

    private func allowedEvents(_ preview: RemoteReviewPreview) -> [RemoteReviewEvent] {
        preview.isOwnPullRequest ? [.comment] : [.comment, .approve, .requestChanges]
    }

    /// As the Mac's Post button: something to send, unless it approves, and everything shown.
    private func canPost(_ preview: RemoteReviewPreview) -> Bool {
        guard preview.isComplete, !posting, !loading else { return false }
        let sends = preview.findings.contains { $0.placement == .inline || $0.placement == .body } || preview.ownComments > 0
            || !preview.summary.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        return event == .approve || sends
    }

    private var confirmTitle: String {
        "Post as \(event.label) to \(preview?.reference ?? "GitHub")?"
    }

    private var confirmMessage: String {
        guard let preview else { return "" }
        let posted = preview.findings.filter { $0.placement == .inline || $0.placement == .body }.count
        var text = "\(posted) finding\(posted == 1 ? "" : "s") go\(posted == 1 ? "es" : "") with the summary, under your GitHub account."
        if let outOfDate = preview.outOfDate { text += " The review may be out of date: \(outOfDate)." }
        if !preview.threads.isEmpty { text += " \(preview.threads.count) thread\(preview.threads.count == 1 ? " is" : "s are") resolved." }
        return text
    }

    private func load(fresh: Bool) async {
        loading = true
        defer { loading = false }
        do {
            switch try await client.reviewPreview(session: sessionID, fresh: fresh) {
            case .ready(let next):
                // The kind picked stays across rebuilds; the first load starts on the Mac's suggestion.
                if preview == nil || !allowedEvents(next).contains(event) { event = next.suggested }
                preview = next
                error = nil
            case .refused(let reason):
                error = reason.explanation
            case .failed(let message):
                error = message
            }
        } catch {
            self.error = error.localizedDescription
        }
    }

    private func setDismissed(_ finding: RemoteFinding, _ dismissed: Bool) async {
        notice = nil
        do {
            switch try await client.perform(.dismissFinding(key: finding.key, dismissed: dismissed), session: sessionID) {
            case .ok:
                await load(fresh: false)
            case .refused(let reason):
                error = reason.explanation
            case .failed(let message):
                error = message
            }
        } catch {
            self.error = error.localizedDescription
        }
    }

    private func post() async {
        guard let preview else { return }
        posting = true
        error = nil
        notice = nil
        defer { posting = false }
        do {
            switch try await client.perform(.postReview(event: event, revision: preview.revision), session: sessionID) {
            case .ok:
                UINotificationFeedbackGenerator().notificationOccurred(.success)
                dismiss()
            case .refused(.reviewChanged):
                notice = RemoteRefusal.reviewChanged.explanation
                await load(fresh: false)
            case .refused(let reason):
                error = reason.explanation
            case .failed(let message):
                error = message
            }
        } catch PhoneError.timedOut {
            error = "The Mac didn't answer in time. The review may still have been posted: check the session before posting again."
        } catch {
            self.error = error.localizedDescription
        }
    }
}

private struct FindingRow: View {
    let finding: RemoteFinding

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack {
                Text(finding.line.map { "\(finding.path):\($0)" } ?? finding.path)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.head)
                if let severity = finding.severity {
                    Spacer()
                    Text(severity.capitalized).font(.caption2.weight(.medium)).foregroundStyle(severity == "blocker" || severity == "major" ? .orange : .secondary)
                }
            }
            Text(finding.comment).font(.callout)
            if let saidBy = finding.saidBy {
                Text("Already said by \(saidBy)").font(.caption).foregroundStyle(.secondary)
            }
        }
        .foregroundStyle(finding.placement == .dismissed ? .secondary : .primary)
    }
}
