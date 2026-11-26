import GanninRemote
import SwiftUI

/// The whole of Claude's last reply in a session, fetched from the Mac: sessions carry only its start.
struct MessageView: View {
    let client: RemoteClient
    let sessionID: String
    @State private var text: String?
    @State private var cut = false
    @State private var error: String?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                if let text {
                    Text(Self.rendered(text))
                        .font(.body)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if cut {
                        Label("Too long for the phone: the rest is on the Mac.", systemImage: "scissors")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                } else if let error {
                    Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
                    Button("Try Again") { Task { await load() } }
                } else {
                    ProgressView("Loading…").frame(maxWidth: .infinity)
                }
            }
            .padding()
        }
        .navigationTitle("Claude's reply")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await load() }
        // A new reply while this is open replaces the one shown.
        .task(id: client.state.session(id: sessionID)?.lastMessage) { await load() }
    }

    private func load() async {
        do {
            let reply = try await client.fullMessage(session: sessionID)
            guard let full = reply.text else {
                error = "The Mac sent nothing. The session may have ended, or too many requests were sent at once."
                return
            }
            text = full
            cut = reply.cut
            error = nil
        } catch {
            // What's already shown stays; only a first load shows the error.
            if text == nil { self.error = error.localizedDescription }
        }
    }

    /// Claude replies in Markdown: shown with its emphasis, code and links, and its line breaks kept.
    private static func rendered(_ text: String) -> AttributedString {
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        return (try? AttributedString(markdown: text, options: options)) ?? AttributedString(text)
    }
}
