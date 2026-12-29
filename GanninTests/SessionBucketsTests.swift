import Foundation
import Testing
@testable import Gannin

/// `SessionStore` keeps each org's session IDs split into active and
/// archived, whichever way a session is written.
@MainActor
struct SessionBucketsTests {
    private let folder = FileManager.default.temporaryDirectory.appending(path: "SessionBucketsTests-\(UUID().uuidString)", directoryHint: .isDirectory)
    private let suite = "SessionBucketsTests-\(UUID().uuidString)"
    private var defaults: UserDefaults { UserDefaults(suiteName: suite)! }

    private func store() -> SessionStore {
        SessionStore(harness: HarnessStore(auth: AuthStore()), directory: folder, saveDelay: .seconds(60), defaults: defaults)
    }

    private func clean() {
        try? FileManager.default.removeItem(at: folder)
        defaults.removePersistentDomain(forName: suite)
    }

    private func session(_ number: Int, org: String = "acme") -> CodeSession {
        let issue = IssueReference(org: org, id: "I_\(number)", number: number, title: "Issue \(number)", repo: "\(org)/harness",
                                   url: URL(string: "https://github.com/\(org)/harness/issues/\(number)")!)
        return CodeSession(id: UUID(), issue: issue, repo: "\(org)/harness", branch: "b\(number)", createdAt: Date(timeIntervalSince1970: Double(number)),
                           harnessRepo: "\(org)/harness", harnessPath: "~/Code/\(org)/harness")
    }

    @Test func addedSessionsAreActiveInTheirOrg() {
        defer { clean() }
        let sessions = store()
        let mine = session(1)
        let other = session(2, org: "other")
        sessions.add(mine)
        sessions.add(other)

        #expect(sessions.activeSessions(for: "acme").map(\.id) == [mine.id])
        #expect(sessions.activeSessions(for: "other").map(\.id) == [other.id])
        #expect(sessions.archivedSessions(for: "acme").isEmpty)
    }

    @Test func archivingAndResumingMoveASessionBetweenBuckets() {
        defer { clean() }
        let sessions = store()
        let one = session(1)
        sessions.add(one)

        sessions.update(one.id) { $0.archivedAt = .now }
        #expect(sessions.activeSessions(for: "acme").isEmpty)
        #expect(sessions.archivedSessions(for: "acme").map(\.id) == [one.id])

        sessions.update(one.id) { $0.archivedAt = nil }
        #expect(sessions.activeSessions(for: "acme").map(\.id) == [one.id])
        #expect(sessions.archivedSessions(for: "acme").isEmpty)
    }

    @Test func removingASessionDropsItFromItsBucket() {
        defer { clean() }
        let sessions = store()
        let one = session(1)
        let two = session(2)
        sessions.add(one)
        sessions.add(two)
        sessions.update(two.id) { $0.archivedAt = .now }

        sessions.remove(one.id)
        sessions.remove(two.id)

        #expect(sessions.activeSessions(for: "acme").isEmpty)
        #expect(sessions.archivedSessions(for: "acme").isEmpty)
    }

    @Test func sessionsForAnOrgListsBothNewestFirst() {
        defer { clean() }
        let sessions = store()
        let older = session(1)
        let newer = session(2)
        sessions.add(older)
        sessions.add(newer)
        sessions.update(newer.id) { $0.archivedAt = .now }

        #expect(sessions.sessions(for: "acme").map(\.id) == [newer.id, older.id])
    }
}
