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

/// One Mac's sessions, the ones waiting on you first. With `selection`, as a column beside the
/// open session (wide screens); without, each row pushes its session.
struct SessionList: View {
    let client: RemoteClient
    let selection: Binding<String?>?

    var body: some View {
        Group {
            if let selection {
                List(selection: selection) { rows(link: false) }
            } else {
                List { rows(link: true) }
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
        let groups = client.state.grouped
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
                // As on the Mac's session grid: headed only once there's more than one kind to tell apart.
                if groups.count > 1 { Text(group.group.title) }
            }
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
