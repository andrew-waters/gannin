import GanninRemote
import SwiftUI

/// What a session is waiting on, to answer: its permission prompt or question, or a spinner while
/// it needs you and the Mac hasn't read the prompt yet. `answer` gets the intent and the id of the
/// prompt it answers. Shown on the session's own screen and in Needs you.
struct PromptSection: View {
    let session: RemoteSession
    let busy: Bool
    let answer: (RemoteIntent, String) -> Void

    var body: some View {
        if let prompt = session.prompt {
            switch prompt {
            case .question(let id, let items):
                QuestionCard(items: items, busy: busy) { answers in
                    answer(.answer(answers: answers), id)
                }
                .id(id)
            case .permission(let id, let tool, let command, let truncated, let choices):
                PermissionCard(tool: tool, command: command, truncated: truncated, choices: choices, busy: busy) { number in
                    answer(.choose(number: number), id)
                } deny: {
                    answer(.deny, id)
                }
                .id(id)
            }
        } else if session.state == .needsYou {
            Section { ProgressView("Waiting for the prompt…") }
        }
    }
}

/// A permission prompt: the tool and the whole command Claude wants to run, then the
/// prompt's own choices. Deny is last and never the default.
struct PermissionCard: View {
    let tool: String
    let command: String
    let truncated: Bool
    let choices: [RemoteChoice]
    let busy: Bool
    let choose: (Int) -> Void
    let deny: () -> Void

    var body: some View {
        Section("Claude wants to use \(tool)") {
            if !command.isEmpty {
                ScrollView(.horizontal) {
                    Text(command)
                        .font(.code(.callout))
                        .textSelection(.enabled)
                        .padding(.vertical, 4)
                }
                if truncated {
                    Label("The command is longer than this. Check it on your Mac before allowing.", systemImage: "scissors")
                        .font(.caption)
                        .foregroundStyle(.orange)
                }
            }
            if choices.isEmpty {
                ProgressView("Waiting for the prompt…")
            }
            // Side by side, Deny last. A choice can name the command it allows from now on, too
            // long for a row of three on a phone, so they stack when the labels don't fit across.
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { buttons }
                VStack(spacing: 8) { buttons }
            }
        }
    }

    @ViewBuilder
    private var buttons: some View {
        ForEach(shownChoices, id: \.number) { choice in
            Button { choose(choice.number) } label: {
                Text(choice.label).frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .disabled(busy)
        }
        Button(role: .destructive, action: deny) {
            Text("Deny").frame(maxWidth: .infinity)
        }
        .buttonStyle(.bordered)
        .disabled(busy)
    }

    /// The prompt's choices less its last when that is a "No" (Claude Code's "No, and tell Claude
    /// what to do differently"): Deny sends Esc, which does the same, so showing both offers two
    /// ways to say no. The Mac's notifications leave it out for the same reason (`quickReplies`).
    private var shownChoices: [RemoteChoice] {
        guard choices.count > 1, let last = choices.last, last.label.lowercased().hasPrefix("no") else { return choices }
        return Array(choices.dropLast())
    }
}

/// An AskUserQuestion: each question's options to pick, or an answer of your own.
struct QuestionCard: View {
    let items: [RemoteQuestionItem]
    let busy: Bool
    let send: ([RemoteAnswer]) -> Void
    @State private var picks: [Int: Set<Int>] = [:]
    @State private var other: [Int: String] = [:]

    var body: some View {
        ForEach(items.indices, id: \.self) { index in
            let item = items[index]
            Section(item.header.isEmpty ? "Question" : item.header) {
                Text(item.question).font(.headline)
                ForEach(item.options.indices, id: \.self) { option in
                    Button { toggle(option, in: index, multi: item.multiSelect) } label: {
                        HStack(alignment: .top) {
                            Image(systemName: picks[index, default: []].contains(option) ? (item.multiSelect ? "checkmark.square.fill" : "largecircle.fill.circle") : (item.multiSelect ? "square" : "circle"))
                            VStack(alignment: .leading) {
                                Text(item.options[option].label)
                                if !item.options[option].description.isEmpty {
                                    Text(item.options[option].description).font(.caption).foregroundStyle(.secondary)
                                }
                            }
                        }
                    }
                    .buttonStyle(.plain)
                }
                TextField("Other", text: Binding(
                    get: { other[index, default: ""] },
                    set: { text in
                        other[index] = text
                        if !item.multiSelect, !text.isEmpty { picks[index] = [] }
                    }
                ))
            }
        }
        Section {
            Button("Send answer") {
                let answers = items.indices.compactMap { index in
                    answer(for: index).map { RemoteAnswer(question: items[index].question, answer: $0) }
                }
                send(answers)
            }
            .buttonStyle(.borderedProminent)
            .disabled(busy || items.indices.contains { answer(for: $0) == nil })
        }
    }

    private func toggle(_ option: Int, in index: Int, multi: Bool) {
        if multi {
            if picks[index, default: []].contains(option) { picks[index]?.remove(option) } else { picks[index, default: []].insert(option) }
        } else {
            picks[index] = [option]
            other[index] = ""
        }
    }

    /// The picked options' labels and anything typed, or nil while the question has neither.
    private func answer(for index: Int) -> String? {
        var parts = picks[index, default: []].sorted().map {
            items[index].options[$0].label.replacingOccurrences(of: " (Recommended)", with: "")
        }
        let typed = other[index, default: ""].trimmingCharacters(in: .whitespacesAndNewlines)
        if !typed.isEmpty { parts.append(typed) }
        return parts.isEmpty ? nil : parts.joined(separator: ", ")
    }
}
