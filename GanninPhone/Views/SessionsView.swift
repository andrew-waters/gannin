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

/// One Mac's sessions under Work and Reviews tabs, the ones waiting on you first. With `selection`,
/// as a column beside the open session (wide screens); without, each row pushes its session.
struct SessionList: View {
    let client: RemoteClient
    let selection: Binding<String?>?
    @AppStorage("phone.sessionsTab") private var chosenTab = RemoteSessionTab.work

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
        } else if client.state.hasSnapshot, client.state.sessions.isEmpty {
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
