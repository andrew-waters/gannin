import GanninRemote
import SwiftUI

/// Every session on the Mac waiting on you, Work and Reviews alike, each with its permission prompt
/// or question to answer here. A session leaves the list once the Mac reports it has moved on.
struct NeedsYouView: View {
    let client: RemoteClient
    /// Opens a session by its ID.
    let open: (String) -> Void

    var body: some View {
        Form {
            if client.state.hasSnapshot {
                let waiting = client.state.needsYou
                if waiting.isEmpty {
                    ContentUnavailableView(
                        "Nothing needs you", systemImage: "checkmark.circle",
                        description: Text("Claude's permission prompts and questions, from every session on this Mac, appear here.")
                    )
                }
                ForEach(waiting) { session in
                    WaitingSession(client: client, session: session) { open(session.id) }
                }
            } else if client.phase == .connected {
                Section { ProgressView("Loading sessions…") }
            } else {
                Section { ProgressView("Connecting…") }
            }
        }
        .navigationTitle("Needs you")
        .overlay(alignment: .top) {
            if client.phase != .connected, client.state.hasSnapshot {
                Text("Not connected").font(.caption).padding(6).background(.thinMaterial, in: Capsule()).padding(.top, 4)
            }
        }
    }
}

/// One waiting session: which it is, tapping to open it, then its prompt.
private struct WaitingSession: View {
    let client: RemoteClient
    let session: RemoteSession
    let open: () -> Void
    @State private var busy = false
    @State private var notice: String?

    var body: some View {
        Section {
            Button(action: open) {
                HStack {
                    SessionRow(session: session)
                    Image(systemName: "chevron.right")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.tertiary)
                        .accessibilityHidden(true)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHint("Opens the session")
        }
        // Answering is turned off while not connected, but opening the session isn't.
        PromptSection(session: session, busy: busy || client.phase != .connected) { intent, promptID in
            answer(intent, promptID: promptID)
        }
        if let notice {
            Section { Label(notice, systemImage: "exclamationmark.triangle").foregroundStyle(.orange) }
        }
    }

    private func answer(_ intent: RemoteIntent, promptID: String) {
        busy = true
        notice = nil
        Task {
            notice = await client.attempt(intent, session: session.id, promptID: promptID)
            busy = false
        }
    }
}
