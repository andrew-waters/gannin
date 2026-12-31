import Foundation

/// A whole reply for the phone, as long as one frame can carry.
public enum RemoteFullMessage {
    /// `text`, or as much of it as fits in a `fullMessage` frame, and whether it was cut. JSON
    /// escaping can make the encoded text several times its length (a control character is
    /// six bytes), so the fit is measured on the encoded message, not the text.
    public static func fitting(_ text: String) -> (text: String, cut: Bool) {
        var kept = Substring(text)
        while !kept.isEmpty {
            let message = ServerMessage.fullMessage(id: String(repeating: "0", count: 36), text: String(kept), cut: kept.count < text.count)
            if (try? FrameCodec.encode(message)) != nil { return (String(kept), kept.count < text.count) }
            kept = kept.prefix(kept.count / 2)
        }
        return ("", !text.isEmpty)
    }
}

/// A list the Mac sends whole in one message, cut to fit one frame: `RemoteConnection.send` closes
/// the connection on a message too large, and the phone would get the same list again on
/// reconnecting. The caps on text count characters, and one character can be any number of
/// bytes (a family emoji, a letter with stacked accents), so the caps alone can't promise a fit.
public enum RemoteList {
    /// The longest start of `items` whose message fits one frame.
    public static func fitting<Item>(_ items: [Item], in message: ([Item]) -> ServerMessage) -> [Item] {
        var kept = items
        while !kept.isEmpty, (try? FrameCodec.encode(message(kept))) == nil { kept.removeLast() }
        return kept
    }
}

/// Keeps the caller's priority order while fitting both snapshots and individual updates.
public enum RemoteSnapshot {
    public static let maxSessions = 60

    public static func fitting(_ sessions: [RemoteSession]) -> [RemoteSession] {
        var fitted: [RemoteSession] = []
        guard let empty = try? FrameCodec.encode(ServerMessage.snapshot(sessions: [])) else { return [] }
        // The empty envelope includes the array brackets; each element adds its encoded
        // JSON bytes and, after the first, a comma. Exclude the four-byte length prefix.
        var bytes = empty.count - 4
        let encoder = JSONEncoder()
        for session in sessions.prefix(maxSessions) {
            // Do not shorten question text or options: answers must match the original
            // question, and permission choices must describe what the terminal offers.
            guard (try? FrameCodec.encode(ServerMessage.sessionChanged(session: session))) != nil else { continue }
            guard let encoded = try? encoder.encode(session) else { continue }
            let added = encoded.count + (fitted.isEmpty ? 0 : 1)
            guard bytes + added <= RemoteProtocol.maxFrameBytes else { break }
            fitted.append(session)
            bytes += added
        }
        return fitted
    }
}
