import SwiftUI

/// What's typed in a session's message box and not yet sent. One per
/// session, kept by `SessionStore`, so it survives the composer's view going
/// away when the tab changes, and typing re-renders only the views reading it.
@Observable
final class MessageDraft {
    var text = ""
}

/// The harness's prompts offered in a session, as a section of the prompts
/// menu; nothing when it offers none. Building `HarnessPromptLibrary` reads
/// every document of the harness, so this is a view of its own that takes only
/// the values deciding the list: it is built when those or the harness index
/// change, not each time the composer re-runs (which a transcript update
/// causes).
private struct TeamPromptsSection: View {
    @Environment(SessionStore.self) private var sessions
    let sessionID: UUID
    let org: String
    let harnessRepo: String

    var body: some View {
        let library = sessions.promptLibrary(org: org, setup: HarnessConfig(repo: harnessRepo))
        let offered = library.offered(for: .session)
        if !offered.isEmpty {
            Section("The team's prompts") {
                ForEach(offered) { prompt in
                    Button(prompt.title) {
                        guard let session = sessions.sessions[sessionID] else { return }
                        sessions.submit(library.message(for: prompt, values: sessions.promptValues(for: session)), to: sessionID)
                    }
                }
            }
        }
    }
}

/// The bar under a session's terminal: a box to tell it something (sent as a prompt, queued if it's
/// busy), with thumbnails of the attachments going with it; saved prompts (⌃1 to ⌃9); Esc to stop it; how full its context
/// is, with /compact; and how its last test or build went.
struct SessionComposer: View {
    @Environment(SessionStore.self) private var sessions
    let session: CodeSession
    /// The side panel's toggle, when the tab has one.
    var panelShown: Binding<Bool>?
    /// Read in `onAppear`: a default of `PromptSnippet.saved` here would decode
    /// the saved prompts from UserDefaults each time the parent builds this view.
    @State private var snippets: [PromptSnippet] = []
    @FocusState private var focused: Bool

    private var draft: MessageDraft { sessions.messageDraft(for: session.id) }

    var body: some View {
        @Bindable var draft = draft
        let running = sessions.isRunning(session.id)
        let attaching = !sessions.staged(in: session.id).isEmpty
        VStack(spacing: 0) {
            StagedAttachmentsStrip(session: session)
            HStack(spacing: 8) {
                snippetMenu(enabled: running)
                TextField("Tell claude something", text: $draft.text, axis: .vertical)
                    .textFieldStyle(.plain)
                    .lineLimit(1...5)
                    .focused($focused)
                    .onSubmit(send)
                    .disabled(!running)
                Button("Send", action: send)
                    .disabled(!running || (!attaching && draft.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty))
                    .help("Send it as a prompt, with the attachments above it. If claude is working, it reads it when it's done.")
                Button {
                    sessions.interrupt(session.id)
                } label: {
                    Image(systemName: "stop.circle")
                }
                .buttonStyle(.borderless)
                .disabled(!running || sessions.state(session.id) != .working)
                .help("Stop claude mid-turn (Esc), to say something else")
                ComposerModeControl(sessionID: session.id)
                ComposerTranscriptStatus(sessionID: session.id)
                if let panelShown {
                    Button {
                        panelShown.wrappedValue.toggle()
                    } label: {
                        Image(systemName: "sidebar.right")
                    }
                    .buttonStyle(.borderless)
                    .foregroundStyle(panelShown.wrappedValue ? Color.accentColor : .secondary)
                    .help(panelShown.wrappedValue ? "Hide the side panel" : "Show the side panel")
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 7)
        }
        .background(.bar)
        .onAppear { snippets = PromptSnippet.saved }
    }

    private func send() {
        guard sessions.submit(draft.text, withAttachmentsTo: session.id) else { return }
        draft.text = ""
    }

    private func snippetMenu(enabled: Bool) -> some View {
        Menu {
            ForEach(Array(snippets.enumerated()), id: \.element.id) { index, snippet in
                let button = Button(snippet.title) { sessions.submit(snippet.prompt, to: session.id) }
                if index < 9 {
                    button.keyboardShortcut(KeyEquivalent(Character("\(index + 1)")), modifiers: .control)
                } else {
                    button
                }
            }
            if let repo = session.harnessRepo {
                TeamPromptsSection(sessionID: session.id, org: session.org, harnessRepo: repo)
            }
            Divider()
            SettingsLink { Text("Edit Prompts") }
        } label: {
            Image(systemName: "text.badge.plus")
        }
        .menuStyle(.button)
        .buttonStyle(.borderless)
        .menuIndicator(.hidden)
        .fixedSize()
        .disabled(!enabled)
        .help("Send a saved prompt (⌃1 to ⌃9). Edit them in Settings.")
    }
}

/// Attended or Unattended, as claude's footer shows it, switching the
/// running session by Shift+Tab (`SessionStore.switchMode`). Not while
/// claude is asking something: Leave Unattended on its card does that. A view
/// of its own so the mode, transcript and state it reads re-run only it, not
/// the composer's text box.
private struct ComposerModeControl: View {
    @Environment(SessionStore.self) private var sessions
    let sessionID: UUID

    var body: some View {
        let running = sessions.isRunning(sessionID)
        let asking = sessions.transcripts[sessionID]?.question != nil
        let mode = sessions.modes[sessionID]
        let switching = sessions.switchingMode.contains(sessionID)
        let unavailable = sessions.autoUnavailable(sessionID)
        let note = sessions.modeNotes[sessionID]
        Menu {
            modeItem(.default, current: mode)
            modeItem(.auto, current: mode)
                .disabled(unavailable)
            if unavailable {
                Text("Auto mode isn't available in this Claude Code")
            }
            if let note, !unavailable {
                Divider()
                Text(note)
            }
        } label: {
            HStack(spacing: 4) {
                if switching {
                    ProgressView().controlSize(.mini)
                } else if note != nil {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange)
                } else {
                    Image(systemName: mode?.isUnattended == true ? "eye.slash" : "eye")
                }
                Text(mode?.label ?? "Attended")
                    .font(.caption)
            }
            .foregroundStyle(mode?.isUnattended == true ? Color.accentColor : .secondary)
        }
        .menuStyle(.button)
        .buttonStyle(.borderless)
        .menuIndicator(.hidden)
        .fixedSize()
        .disabled(!running || switching || asking || sessions.state(sessionID) == .needsYou)
        .help(modeHelp(mode, note: note))
    }

    private func modeItem(_ target: ClaudeMode, current: ClaudeMode?) -> some View {
        Button {
            Task { await sessions.switchMode(sessionID, to: target) }
        } label: {
            if current == target {
                Label(target.label, systemImage: "checkmark")
            } else {
                Text(target.label)
            }
        }
    }

    private func modeHelp(_ mode: ClaudeMode?, note: String?) -> String {
        let now: String = switch mode {
        case .default?: "Attended: claude asks before edits and commands (Claude Code's default mode)."
        case .auto?: "Unattended: claude carries on without asking, with Claude Code's safety check still blocking risky actions (auto mode)."
        case let other?: "Claude Code's \(other.claudeName) is on. Pick Attended or Unattended to leave it."
        case nil: "Attended or Unattended: whether claude asks before edits and commands."
        }
        return [now, note].compactMap { $0 }.joined(separator: "\n")
    }
}

/// How claude's last test or build went, and how full its context is. A view
/// of its own so the transcript it reads (which changes with every turn)
/// re-runs only it, not the composer's text box. Shows nothing until the
/// session has a transcript.
private struct ComposerTranscriptStatus: View {
    @Environment(SessionStore.self) private var sessions
    let sessionID: UUID

    var body: some View {
        if let transcript = sessions.transcripts[sessionID] {
            if let check = transcript.lastCheck { checkBadge(check) }
            contextGauge(transcript, running: sessions.isRunning(sessionID))
        }
    }

    private func checkBadge(_ check: SessionTranscript.Check) -> some View {
        Label(check.passed ? "Passed" : "Failed", systemImage: check.passed ? "checkmark.circle.fill" : "xmark.circle.fill")
            .font(.caption)
            .foregroundStyle(check.passed ? ChartPalette.good : ChartPalette.critical)
            .help("Last test or build claude ran\(check.at.map { ", \($0.formatted(.relative(presentation: .named)))" } ?? ""):\n\(check.command)")
    }

    private func contextGauge(_ transcript: SessionTranscript, running: Bool) -> some View {
        let share = transcript.contextShare ?? 0
        let color: Color = share > 0.85 ? ChartPalette.critical : share > 0.7 ? .orange : .secondary
        return Menu {
            Text("\(transcript.contextTokens ?? 0) of \(transcript.contextLimit) tokens")
            Button("Compact Now") { sessions.submit("/compact", to: sessionID) }
                .disabled(!running)
        } label: {
            HStack(spacing: 4) {
                Gauge(value: min(share, 1)) { EmptyView() }
                    .gaugeStyle(.accessoryCircularCapacity)
                    .scaleEffect(0.42)
                    .frame(width: 18, height: 18)
                    .tint(color)
                Text("\(Int((share * 100).rounded()))%")
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(color)
            }
        }
        .menuStyle(.button)
        .buttonStyle(.borderless)
        .menuIndicator(.hidden)
        .fixedSize()
        .help("How full claude's context is. /compact summarises the conversation to make room.")
    }
}

/// What claude is waiting on you for, big enough to notice: its question
/// (each of several in turn, then Submit), its options as buttons with
/// their number key and description, the recommended one marked; or a
/// permission prompt, with what it wants to run. Answers are sent as the
/// keys that pick them in the terminal.
struct SessionQuestionCard: View {
    @Environment(SessionStore.self) private var sessions
    let session: CodeSession
    /// Floating over the terminal: a shadow, and a way to put it away.
    var onHide: (() -> Void)? = nil

    /// Whether there's anything to ask: a question, or a permission prompt.
    /// A permission prompt just approved hides at once, before the hook
    /// that would otherwise confirm it (`SessionStore.confirmApproval`).
    static func isAsking(_ session: CodeSession, in sessions: SessionStore) -> Bool {
        isAsking(session.id, in: sessions)
    }

    /// `isAsking` by ID, for a list that picks sessions without reading
    /// every record.
    static func isAsking(_ id: UUID, in sessions: SessionStore) -> Bool {
        guard sessions.isRunning(id) else { return false }
        if sessions.transcripts[id]?.question != nil { return true }
        guard sessions.state(id) == .needsYou else { return false }
        if let tool = sessions.transcripts[id]?.pendingTool, sessions.optimisticApprovals[id] == tool.id { return false }
        return true
    }
    /// The options picked for each question, by its index.
    @State private var picked: [Int: Set<Int>] = [:]
    /// Answers of your own, by question.
    @State private var other: [Int: String] = [:]
    /// The permission or plan prompt's own choices, read off the terminal
    /// once it's drawn.
    @State private var choices: [PermissionChoice] = []

    var body: some View {
        let transcript = sessions.transcripts[session.id]
        VStack(alignment: .leading, spacing: 12) {
            if let question = transcript?.question {
                questionContent(question)
            } else {
                permissionContent(transcript?.pendingTool)
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.orange.opacity(0.08), in: RoundedRectangle(cornerRadius: 12))
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
        .overlay {
            RoundedRectangle(cornerRadius: 12).stroke(Color.orange.opacity(0.7), lineWidth: 1.5)
        }
        .shadow(color: .black.opacity(onHide == nil ? 0 : 0.25), radius: 16, y: 4)
        .onChange(of: transcript?.question?.id, initial: true) {
            picked = [:]
            other = [:]
        }
    }

    // MARK: A question

    /// Every question at once, each with its options as tiles to pick (or
    /// your own words), then Send Answers: claude's dialog is closed and
    /// the answers go as one message pairing each question with its answer.
    /// Its menu isn't driven key by key, which is easy to get wrong. A lone
    /// question with one choice is sent as soon as an option's picked.
    @ViewBuilder
    private func questionContent(_ question: SessionTranscript.Question) -> some View {
        let items = question.items
        let instant = items.count == 1 && items.first?.multiSelect == false
        header(title: items.count == 1 ? "Claude is asking" : "Claude has \(items.count) questions", symbol: "questionmark.bubble.fill") { EmptyView() }
        // Floating over the terminal, long questions would grow past it and
        // lose their top, so they scroll between the header and the buttons.
        ViewThatFits(in: .vertical) {
            questionList(question, instant: instant)
            ScrollView {
                questionList(question, instant: instant)
            }
        }
        HStack {
            let answered = items.indices.filter { answer(items[$0], at: $0) != nil }.count
            Text(answered == items.count ? "Ready to send." : "\(answered) of \(items.count) answered. Any left go as \"your call\".")
                .font(.caption)
                .foregroundStyle(.secondary)
            Spacer()
            Button("Dismiss") { sessions.sendKeys("\u{1B}", to: session.id) }
                .help("Close the questions without answering (Esc), to say something else")
            if !instant || !(other[0] ?? "").isEmpty {
                Button("Send Answers") { send(question) }
                    .buttonStyle(.borderedProminent)
                    .keyboardShortcut(.return, modifiers: .command)
                    .disabled(answered == 0)
            }
        }
    }

    /// Each question with its options as tiles, and room for your own words.
    @ViewBuilder
    private func questionList(_ question: SessionTranscript.Question, instant: Bool) -> some View {
        let items = question.items
        VStack(alignment: .leading, spacing: 12) {
            ForEach(Array(items.enumerated()), id: \.offset) { index, item in
                VStack(alignment: .leading, spacing: 8) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        if !item.header.isEmpty {
                            Text(item.header)
                                .font(.caption.weight(.semibold))
                                .padding(.horizontal, 7)
                                .padding(.vertical, 2)
                                .background(Color.orange.opacity(0.2), in: Capsule())
                        }
                        Text(item.question)
                            .font(.body.weight(.semibold))
                            .fixedSize(horizontal: false, vertical: true)
                        if item.multiSelect {
                            Text("Pick any")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                    LazyVGrid(columns: [GridItem(.adaptive(minimum: 220), spacing: 8, alignment: .top)], alignment: .leading, spacing: 8) {
                        ForEach(Array(item.options.enumerated()), id: \.offset) { option, choice in
                            optionTile(choice, isPicked: picked[index]?.contains(option) == true) {
                                if item.multiSelect {
                                    picked[index, default: []].formSymmetricDifference([option])
                                } else {
                                    picked[index] = [option]
                                    other[index] = nil
                                    if instant { send(question) }
                                }
                            }
                        }
                    }
                    TextField("Or say something else", text: Binding(
                        get: { other[index] ?? "" },
                        set: { text in
                            other[index] = text
                            if !text.isEmpty, !item.multiSelect { picked[index] = nil }
                        }
                    ))
                    .textFieldStyle(.roundedBorder)
                    .onSubmit { if instant, !(other[index] ?? "").isEmpty { send(question) } }
                }
                if index < items.count - 1 { Divider() }
            }
        }
    }

    /// What's been picked or written for a question, as words.
    private func answer(_ item: SessionTranscript.Question.Item, at index: Int) -> String? {
        if let text = other[index]?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty { return text }
        let labels = (picked[index] ?? []).sorted().compactMap { item.options.indices.contains($0) ? item.options[$0].label : nil }
            .map { $0.replacingOccurrences(of: " (Recommended)", with: "") }
        return labels.isEmpty ? nil : labels.joined(separator: "; ")
    }

    private func send(_ question: SessionTranscript.Question) {
        let answers = question.items.enumerated().map { index, item in
            (item.question, answer(item, at: index) ?? "No preference: your call.")
        }
        sessions.answer(answers, to: session.id)
        picked = [:]
        other = [:]
    }

    private func optionTile(_ option: SessionTranscript.Question.Option, isPicked: Bool, action: @escaping () -> Void) -> some View {
        let recommended = option.label.localizedCaseInsensitiveContains("(recommended)")
        let label = option.label.replacingOccurrences(of: " (Recommended)", with: "")
        return Button(action: action) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: isPicked ? "checkmark.circle.fill" : "circle")
                    .font(.body)
                    .foregroundStyle(isPicked ? Color.accentColor : .secondary)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(label).fontWeight(.semibold)
                        if recommended {
                            Text("Recommended")
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(Color.accentColor)
                        }
                    }
                    if !option.description.isEmpty {
                        Text(option.description)
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(isPicked ? Color.accentColor.opacity(0.15) : Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 8))
            .overlay {
                RoundedRectangle(cornerRadius: 8)
                    .stroke(isPicked ? Color.accentColor : recommended ? Color.accentColor.opacity(0.5) : Color.separatorLine, lineWidth: isPicked ? 1.5 : 1)
            }
            .contentShape(RoundedRectangle(cornerRadius: 8))
        }
        .buttonStyle(.plain)
    }

    // MARK: A permission prompt

    @ViewBuilder
    private func permissionContent(_ tool: SessionTranscript.Event?) -> some View {
        let name: String? = if case .tool(let name) = tool?.kind { name } else { nil }
        header(title: permissionTitle(name), symbol: "hand.raised.fill") { EmptyView() }
        if let tool, !tool.text.isEmpty {
            Text(tool.text)
                .font(.callout.monospaced())
                .lineLimit(8)
                .textSelection(.enabled)
                .padding(10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
        } else {
            Text("Look at the terminal for what it wants to do.")
                .font(.callout)
                .foregroundStyle(.secondary)
        }
        HStack {
            if sessions.offersLeaveUnattended(session.id) {
                Button {
                    sessions.leaveUnattended(session.id)
                } label: {
                    Label("Leave Unattended", systemImage: "eye.slash")
                }
                .help("Yes, then the session goes on in Claude Code's auto mode")
                Text("Allow this and stop asking")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            Button("Deny") { sessions.sendKeys("\u{1B}", to: session.id) }
                .help("Esc: say no, then tell claude what to do instead")
            // Whatever the terminal's own prompt offers besides its first
            // and last choice: usually one way not to ask again, but
            // exiting plan mode offers something else entirely, and not
            // every prompt has a middle choice at all.
            ForEach(choices.dropFirst().dropLast()) { choice in
                Button(choice.label) { sessions.approvePermission(choice.number, for: session.id) }
                    .lineLimit(1)
                    .help("The prompt's choice \(choice.number)")
            }
            Button(choices.first?.label ?? "Allow") { sessions.approvePermission(choices.first?.number ?? 1, for: session.id) }
                .buttonStyle(.borderedProminent)
                .lineLimit(1)
                .help("Return, on the prompt's first choice")
        }
        .controlSize(.large)
        .task(id: tool?.id) {
            choices = []
            // The prompt can take a moment to draw after the hook that
            // flags it; a few short tries catch it without a fixed delay.
            for _ in 0..<6 {
                let found = sessions.permissionChoices(for: session.id)
                if !found.isEmpty {
                    choices = found
                    return
                }
                try? await Task.sleep(for: .milliseconds(150))
            }
        }
    }

    private func permissionTitle(_ tool: String?) -> String {
        switch tool {
        case "Bash": "Claude wants to run a command"
        case "Edit", "MultiEdit", "Write", "NotebookEdit": "Claude wants to change a file"
        case "WebFetch", "WebSearch": "Claude wants to go online"
        case "ExitPlanMode": "Claude wants to leave planning and start making changes"
        case let tool?: "Claude wants to use \(tool)"
        case nil: "Claude needs your permission"
        }
    }

    // MARK: Parts

    private func header(title: String, symbol: String, @ViewBuilder trailing: () -> some View) -> some View {
        HStack(spacing: 8) {
            Image(systemName: symbol)
                .font(.title2)
                .foregroundStyle(.orange)
            Text(title)
                .font(.headline)
            Spacer()
            trailing()
            if let onHide {
                Button(action: onHide) {
                    Image(systemName: "chevron.down")
                }
                .buttonStyle(.borderless)
                .help("Put this away and answer in the terminal")
            }
        }
    }
}
