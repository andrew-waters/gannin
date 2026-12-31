import GanninRemote
import SwiftUI

extension RemoteSessionState {
    var label: String {
        switch self {
        case .starting: "Starting"
        case .working: "Working"
        case .needsYou: "Needs you"
        case .idle: "Your turn"
        case .exited: "Claude exited"
        case .stopped: "Stopped"
        }
    }

    var color: Color {
        switch self {
        case .needsYou: .orange
        case .working, .starting: .blue
        case .idle: .green
        case .exited, .stopped: .gray
        }
    }
}

/// One Mac's sessions under Work and Reviews tabs, the ones waiting on you first, and under Reviews
/// the reviews asked of you, to start. With `selection`, as a column beside the open session (wide
/// screens); without, each row pushes its session.
struct SessionList: View {
    let client: RemoteClient
    let selection: Binding<String?>?
    /// Opens a session by its ID: a review just started from here.
    let open: (String) -> Void
    @AppStorage("phone.sessionsTab") private var chosenTab = RemoteSessionTab.work
    /// The pull request whose review is being started.
    @State private var starting: String?
    @State private var startProblem: String?

    var body: some View {
        Group {
            if let selection {
                List(selection: selection) { rows(link: false) }
            } else {
                List { rows(link: true) }
            }
        }
        .safeAreaInset(edge: .top) {
            if client.state.tabs.count > 1 {
                SessionTabs(state: client.state, chosen: $chosenTab)
                    .padding(.horizontal)
                .padding(.bottom, 8)
                .background(.bar)
            }
        }
        // A new "Needs you" is a tap on the wrist while the app is open. There's no push: iOS
        // suspends the app soon after it leaves the screen.
        .onChange(of: client.state.needsYou.count) { old, new in
            if new > old { UINotificationFeedbackGenerator().notificationOccurred(.warning) }
        }
        .alert("Couldn't start the review", isPresented: Binding(get: { startProblem != nil }, set: { if !$0 { startProblem = nil } })) {
            Button("OK") {}
        } message: {
            Text(startProblem ?? "")
        }
    }

    @ViewBuilder
    private func rows(link: Bool) -> some View {
        switch client.phase {
        case .connecting:
            Section { ProgressView("Connecting…") }
        case .offline(let reason):
            Section { Label(reason, systemImage: "wifi.slash").foregroundStyle(.secondary) }
        default:
            EmptyView()
        }
        if client.phase == .connected, !client.state.hasSnapshot {
            Section { ProgressView("Loading sessions…") }
        } else if client.state.hasSnapshot, client.state.isEmpty {
            ContentUnavailableView("No sessions", systemImage: "terminal", description: Text("Sessions on this Mac appear here."))
        }
        let groups = client.state.grouped(in: shownTab)
        ForEach(groups, id: \.group) { group in
            Section {
                ForEach(group.sessions) { session in
                    if link {
                        // By value, so the open session is part of the path `MacsView` keeps across layouts.
                        NavigationLink(value: PhoneRoute.session(session.id)) { SessionRow(session: session) }
                    } else {
                        SessionRow(session: session).tag(session.id)
                    }
                }
            } header: {
                // Reviews and Awaiting author share a tab: headed only once both are there to tell apart.
                if groups.count > 1 { Text(group.group.title) }
            }
        }
        if shownTab == .reviews, !client.state.reviewRequests.isEmpty {
            Section {
                ForEach(client.state.reviewRequests) { request in
                    ReviewRequestRow(request: request, starting: starting == request.id, enabled: starting == nil && client.phase == .connected) {
                        start(request)
                    }
                }
            } header: {
                Text("Reviews asked of you")
            } footer: {
                Text("Review starts Claude's review on the Mac, as Review with Claude does there.")
            }
        }
    }

    /// Starts the review on the Mac and opens it once the Mac lists it, which comes in an update
    /// of its own, shortly after the answer.
    private func start(_ request: RemoteReviewRequest) {
        starting = request.id
        Task {
            defer { starting = nil }
            do {
                switch try await client.startReview(pullRequest: request.id) {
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

    /// The tab chosen, unless only the other has sessions: then that one, with no tabs shown.
    private var shownTab: RemoteSessionTab {
        let tabs = client.state.tabs
        return tabs.count == 1 ? tabs[0] : chosenTab
    }
}

/// Work and Reviews, drawn like a segmented control, each badged with how many of its sessions need
/// you, so one waiting in the other tab isn't missed. Buttons rather than a segmented `Picker`,
/// which can't carry a badge.
private struct SessionTabs: View {
    let state: RemoteSessionsState
    @Binding var chosen: RemoteSessionTab

    /// The chosen tab's fill: white on the light track, a lighter grey on the dark one, as
    /// UIKit's segmented control draws it.
    private static let selectedFill = Color(UIColor { $0.userInterfaceStyle == .dark ? .systemGray2 : .systemBackground })

    var body: some View {
        HStack(spacing: 2) {
            ForEach(RemoteSessionTab.allCases, id: \.self) { tab in
                let waiting = state.needsYou(in: tab).count
                Button {
                    chosen = tab
                } label: {
                    HStack(spacing: 6) {
                        Text(tab.title)
                        if waiting > 0 {
                            Text(waiting, format: .number)
                                .font(.caption.weight(.bold).monospacedDigit())
                                .foregroundStyle(.white)
                                .padding(.horizontal, 6)
                                .frame(minWidth: 20, minHeight: 20)
                                .background(Capsule().fill(RemoteSessionState.needsYou.color))
                        }
                    }
                    .font(.subheadline.weight(.semibold))
                    .frame(maxWidth: .infinity, minHeight: 32)
                    .background {
                        if tab == chosen {
                            Capsule().fill(Self.selectedFill).shadow(color: .black.opacity(0.12), radius: 2, y: 1)
                        }
                    }
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(tab == chosen ? .isSelected : [])
                .accessibilityValue(waiting > 0 ? "\(waiting) need you" : "")
            }
        }
        .padding(2)
        .background(Capsule().fill(Color(.tertiarySystemFill)))
        .animation(.snappy, value: chosen)
    }
}

extension RemoteSessionTab {
    var title: String {
        switch self {
        case .work: "Work"
        case .reviews: "Reviews"
        }
    }
}

extension RemoteSessionGroup {
    var title: String {
        switch self {
        case .work: "Work"
        case .review: "Reviews"
        case .awaitingAuthor: "Awaiting author"
        }
    }
}

/// A pull request your review is asked on, with Review to start Claude's review of it on the Mac,
/// or why the Mac can't.
private struct ReviewRequestRow: View {
    let request: RemoteReviewRequest
    let starting: Bool
    let enabled: Bool
    let start: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: "eye").foregroundStyle(.tint).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(request.title).font(.headline).lineLimit(2)
                Text(detail).font(.caption).foregroundStyle(.secondary)
                if let reason = request.cannotStart {
                    Text(reason).font(.caption2).foregroundStyle(.secondary)
                }
            }
            Spacer()
            if starting {
                ProgressView().accessibilityLabel("Starting")
            } else if request.cannotStart == nil {
                Button("Review", action: start)
                    .buttonStyle(.bordered)
                    .disabled(!enabled)
            }
        }
        .contextMenu {
            if let url = URL(string: request.url) {
                Link(destination: url) { Label("Open on GitHub", systemImage: "safari") }
            }
        }
    }

    private var detail: String {
        ([request.reference] + [request.author, request.isDraft ? "Draft" : nil].compactMap { $0 }).joined(separator: " · ")
    }
}

struct SessionRow: View {
    let session: RemoteSession

    var body: some View {
        HStack(spacing: 12) {
            Circle().fill(session.state.color).frame(width: 10, height: 10).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(session.title).font(.headline).lineLimit(2)
                Text("\(session.kind) · \(session.reference)").font(.caption).foregroundStyle(.secondary)
                if let status = session.statusLine {
                    Text(status).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                }
            }
            Spacer()
            if session.mode == .unattended {
                Image(systemName: "bolt.fill").foregroundStyle(.secondary).accessibilityLabel("Unattended")
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityValue(session.state.label)
    }
}
