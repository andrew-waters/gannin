import AppKit
import SwiftUI
import UserNotifications

/// Asks before quitting while Claude Code sessions run: their terminals are
/// Gannin's children, so quitting ends claude mid-turn, here or (with the
/// ssh connection it runs through) on a server. And opens a session's tab
/// when its notification is clicked.
final class GanninAppDelegate: NSObject, NSApplicationDelegate, UNUserNotificationCenterDelegate {
    /// Set at launch; the delegate is made by SwiftUI before the stores.
    static weak var sessions: SessionStore?
    /// A window's, kept by `capturesOpenWindow()`, for opening the sessions
    /// window from outside any view.
    static var openWindow: OpenWindowAction?

    func applicationDidFinishLaunching(_ notification: Notification) {
        UNUserNotificationCenter.current().delegate = self
        AppAppearance.current.apply()
        QuestionMenuVisibility.shared.install()
        // scripts/relaunch.sh quits with SIGTERM, which skips
        // applicationWillTerminate; write pending session saves first.
        signal(SIGTERM, SIG_IGN)
        let source = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .main)
        source.setEventHandler {
            MainActor.assumeIsolated { Self.flushSaves() }
            exit(0)
        }
        source.resume()
        termSource = source
        #if DEMO
        DemoLaunch.didFinishLaunching()
        #endif
    }

    private var termSource: DispatchSourceSignal?

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        let info = response.notification.request.content.userInfo
        let id = (info["session"] as? String).flatMap(UUID.init(uuidString:))
        let action = response.actionIdentifier
        let review = info["review"] as? String
        let mine = info["mine"] as? String
        let pullRequest = (info["pullRequest"] as? String).flatMap(URL.init(string:))
        await MainActor.run {
            // A pull request Gannin opened for a protected branch, needing
            // a look.
            if let pullRequest {
                NSWorkspace.shared.open(pullRequest)
                return
            }
            // A review request, or one of your PRs.
            if review != nil || mine != nil {
                var keys: [String: String] = [:]
                if let review { keys["review"] = review }
                if let mine { keys["mine"] = mine }
                EngineerWatch.shared.handle(action: action == UNNotificationDefaultActionIdentifier ? "review:open" : action, info: keys)
                if action == "review:claude" { NSApp.activate() }
                return
            }
            guard let id, let sessions = Self.sessions else { return }
            // A quick reply: answer without coming to Gannin.
            if action.hasPrefix("keys:") {
                sessions.handleQuickReply(String(action.dropFirst(5)), for: id)
                return
            }
            sessions.reveal(id)
            Self.openWindow?(id: SessionStore.windowID)
            NSApp.activate()
        }
    }

    /// Shown even with Gannin in front: you may be in another window.
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification) async -> UNNotificationPresentationOptions {
        [.banner, .sound]
    }

    func applicationWillTerminate(_ notification: Notification) {
        Self.flushSaves()
    }

    /// Writes what is waiting to be saved and waits for it to land: the
    /// session list, the PR and issue stores and the workload snapshots,
    /// whose files are written off the main actor. SIGTERM exits without posting
    /// `applicationWillTerminate`, so both ways out come here. Also stops the
    /// processes of local review rounds (after the save, which keeps them
    /// `running` so the next launch runs them again).
    private static func flushSaves() {
        sessions?.flushSave()
        sessions?.stopLocalRoundsForQuit()
        PullRequestStore.shared.flush()
        SharedIssueStore.shared.flush()
        // After the stores, so the file never lists PRs they haven't written.
        OrgSnapshotCache.shared.flush()
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        // The routine scheduler writes its last look at most every five
        // minutes: save it so the next launch dates ended runs and missed
        // times from this quit.
        Self.sessions?.routines?.saveState()
        // The demo build's sessions only look as if they run.
        guard let sessions = Self.sessions, !NetworkGate.isSealed else { return .terminateNow }
        let running = sessions.running
        guard !running.isEmpty else { return .terminateNow }

        let working = running.filter { [.starting, .working].contains(sessions.state($0.id)) }
        let waiting = running.filter { sessions.state($0.id) == .needsYou }
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = running.count == 1
            ? "Quit and end the Claude Code session?"
            : "Quit and end \(running.count) Claude Code sessions?"

        var lines: [String] = []
        for session in running.prefix(8) {
            let scheduled = session.routineRun.map { " (scheduled: \($0.name))" } ?? ""
            lines.append("• \(session.shortReference) \(session.issue.title)\(scheduled): \(sessions.state(session.id).label)")
        }
        if running.count > 8 { lines.append("• and \(running.count - 8) more") }
        var explanation: [String] = []
        if !working.isEmpty {
            explanation.append(working.count == 1
                ? "One is working now and stops mid-task: whatever it's in the middle of is lost, though finished edits stay in its worktree."
                : "\(working.count) are working now and stop mid-task: whatever they're in the middle of is lost, though finished edits stay in their worktrees.")
        }
        if !waiting.isEmpty {
            explanation.append(waiting.count == 1 ? "One is waiting on you." : "\(waiting.count) are waiting on you.")
        }
        let scheduled = running.filter { session in session.routineRun.map { sessions.routines?.run($0.run)?.outcome.isActive == true } ?? false }
        if !scheduled.isEmpty {
            explanation.append(scheduled.count == 1
                ? "One is a scheduled run: its routine records it as failed, as Gannin quit while it ran, and it can be resumed from its session."
                : "\(scheduled.count) are scheduled runs: their routines record them as failed, as Gannin quit while they ran, and they can be resumed from their sessions.")
        }
        if running.contains(where: \.isRemote) {
            explanation.append("Sessions on a server end too, as their ssh connection closes.")
        }
        if running.contains(where: { $0.isSandboxed && !$0.isRemote }) {
            explanation.append("Their sandboxes stop, keeping their folders, and start again when a session is opened.")
        }
        explanation.append("Conversations are kept: opening a session again resumes it where it was.")
        alert.informativeText = lines.joined(separator: "\n") + "\n\n" + explanation.joined(separator: " ")

        alert.addButton(withTitle: "Cancel")
        let quit = alert.addButton(withTitle: running.count == 1 ? "Quit and End Session" : "Quit and End Sessions")
        quit.hasDestructiveAction = true
        guard alert.runModal() == .alertSecondButtonReturn else { return .terminateCancel }
        sessions.stopSandboxesForQuit()
        return .terminateNow
    }
}

extension View {
    /// Keeps this window's `openWindow` for the app delegate.
    func capturesOpenWindow() -> some View { modifier(CapturesOpenWindow()) }
}

private struct CapturesOpenWindow: ViewModifier {
    @Environment(\.openWindow) private var openWindow

    func body(content: Content) -> some View {
        content.onAppear { GanninAppDelegate.openWindow = openWindow }
    }
}

/// Window › Next Session Waiting on You (⇧⌘J), from any window.
struct SessionCommands: Commands {
    let sessions: SessionStore
    @Environment(\.openWindow) private var openWindow

    var body: some Commands {
        CommandGroup(after: .windowArrangement) {
            Button("Next Session Waiting on You") {
                guard let next = sessions.nextWaiting else { return }
                sessions.show(next, with: openWindow)
            }
            .keyboardShortcut("j", modifiers: [.command, .shift])
        }
    }
}
