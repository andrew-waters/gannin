import Foundation
import Testing
@testable import Gannin

struct SharedIssueStoreTests {
    private func at(_ seconds: Double) -> Date { Date(timeIntervalSince1970: 1_760_000_000 + seconds) }

    private let folder = "SharedIssueStoreTests-\(UUID().uuidString)"

    private func record(
        _ id: String = "a", updated: Double? = 10, labels: [String] = ["bug"], assignees: [String] = ["kim"],
        statusChanges: [IssueStatusChange] = [], closedAt: Date? = nil
    ) -> IssueRecord {
        IssueRecord(
            id: id, number: 3, title: "Issue \(id)", url: URL(string: "https://github.com/acme/api/issues/3")!, repo: "acme/api",
            author: "sam", assignees: assignees, labels: labels, issueType: "Bug", milestone: "v1", parentID: "p",
            createdAt: at(0), closedAt: closedAt, stateReason: closedAt.map { _ in "COMPLETED" }, statusChanges: statusChanges,
            assignedAt: [at(1)], reopenedAt: [at(2)], subIssuesAddedAt: [at(3)],
            linkedPullRequests: [IssueLinkedPullRequest(number: 7, url: URL(string: "https://github.com/acme/api/pull/7")!, createdAt: at(4), mergedAt: nil, state: "OPEN", repo: nil, activityAt: [at(5)])],
            mentionedInPullRequests: nil,
            projectFields: [IssueProjectFields(projectNumber: 1, projectTitle: "Board", values: ["Status": .option(name: "Todo", position: 0)])],
            updatedAt: updated.map(at)
        )
    }

    private func workload(_ id: String = "a", updated: Double = 10, labels: [IssueLabel] = [IssueLabel(name: "bug", color: "d73a4a")]) -> Gannin.Issue {
        Gannin.Issue(
            id: id, number: 3, title: "Issue \(id)", url: URL(string: "https://github.com/acme/api/issues/3")!, repo: "acme/api",
            author: Person(login: "sam", name: "Sam Jones", avatarUrl: URL(string: "https://example.com/sam.png")),
            state: "OPEN", createdAt: at(0), updatedAt: at(updated), closedAt: nil,
            assignees: [Person(login: "kim", name: "Kim", avatarUrl: URL(string: "https://example.com/kim.png"))],
            labels: labels, linkedPullRequests: []
        )
    }

    @Test func everyFieldOfAnIssueRecordRoundTripsThroughTheStore() {
        let original = record(statusChanges: [IssueStatusChange(at: at(6), status: "Done", projectNumber: 1, projectTitle: "Board")])
        #expect(StoredIssue(history: original).issueRecord == original)
        let closed = record(closedAt: at(9))
        #expect(StoredIssue(history: closed).issueRecord == closed)
    }

    private func added(_ id: String, at seconds: Double, title: String = "Sub") -> IssueSubIssueAdded {
        IssueSubIssueAdded(at: at(seconds), id: id, number: 9, title: title, url: URL(string: "https://github.com/acme/api/issues/9")!, repo: "acme/api")
    }

    @Test func theSubIssuesAddedRoundTripThroughTheStore() throws {
        var original = record()
        original.subIssuesAdded = [added("s1", at: 3)]
        #expect(StoredIssue(history: original).issueRecord == original)
        let data = try JSONEncoder().encode(StoredIssue(history: original))
        let decoded = try JSONDecoder().decode(StoredIssue.self, from: data)
        #expect(decoded.issueRecord?.subIssuesAdded == original.subIssuesAdded)
    }

    @Test func anIssueStoredBeforeSubIssuesWereKeptStillDecodes() throws {
        let data = try JSONEncoder().encode(StoredIssue(history: record()))
        var object = try #require(try JSONSerialization.jsonObject(with: data) as? [String: Any])
        var history = try #require(object["history"] as? [String: Any])
        history.removeValue(forKey: "subIssuesAdded")
        object["history"] = history
        let old = try JSONDecoder().decode(StoredIssue.self, from: JSONSerialization.data(withJSONObject: object))
        #expect(old.issueRecord?.subIssuesAdded == nil)
        #expect(old.issueRecord?.subIssuesAddedAt == [at(3)])
    }

    @Test func aTimelineEntryKeepsItsNameWhenAnotherIsUnknown() {
        let entries = IssueSubIssueAdded.entries(dates: [at(1), at(2), at(3)], named: [added("a", at: 1), added("c", at: 3)]) { _ in nil }
        #expect(entries.map(\.sub?.id) == ["a", nil, "c"])
    }

    @Test func aTimelineEntryHasNoNameWhenNoneWereKept() {
        let entries = IssueSubIssueAdded.entries(dates: [at(1)], named: nil) { _ in nil }
        #expect(entries.count == 1)
        #expect(entries[0].sub == nil)
    }

    @Test func aTimelineEntryShowsTheSubIssuesCurrentTitle() {
        var renamed = record("s1")
        renamed = IssueRecord(
            id: "s1", number: 12, title: "Renamed", url: renamed.url, repo: "acme/web", author: nil, assignees: [], labels: [],
            issueType: nil, milestone: nil, parentID: nil, createdAt: at(0), closedAt: nil, stateReason: nil, statusChanges: [],
            assignedAt: [], reopenedAt: [], subIssuesAddedAt: [], linkedPullRequests: [], mentionedInPullRequests: nil, projectFields: []
        )
        let entries = IssueSubIssueAdded.entries(dates: [at(1), at(2)], named: [added("s1", at: 1, title: "Old"), added("gone", at: 2, title: "Kept")]) { $0 == "s1" ? renamed : nil }
        #expect(entries[0].sub?.title == "Renamed")
        #expect(entries[0].sub?.number == 12)
        #expect(entries[0].sub?.repo == "acme/web")
        // One the history doesn't hold keeps the title it was fetched with.
        #expect(entries[1].sub?.title == "Kept")
    }

    @Test func aWorkloadAndAHistoryFetchOfTheSameIssueShareOneCopy() {
        let store = SharedIssueStore(folder: folder)
        defer { store.clear() }
        store.merge([StoredIssue(workload: workload())], org: "acme")
        store.merge([StoredIssue(history: record())], org: "acme")

        #expect(store.issues(org: "acme").count == 1)
        let held = store.issues(org: "acme")["a"]!
        #expect(held.workload != nil)
        #expect(held.history != nil)
    }

    @Test func aHistoryFetchKeepsTheAvatarsAndLabelColoursOnlyTheWorkloadFetchReads() {
        let store = SharedIssueStore(folder: folder)
        defer { store.clear() }
        let original = workload()
        store.merge([StoredIssue(workload: original)], org: "acme")
        store.merge([StoredIssue(history: record(updated: 20))], org: "acme")

        let held = store.issues(org: "acme")["a"]!
        #expect(held.core.author == original.author)
        #expect(held.core.assignees == original.assignees)
        #expect(held.core.labels == [StoredLabel(name: "bug", color: "d73a4a")])
        // The workload's own part is as it was fetched.
        #expect(held.workloadIssue?.assignees == original.assignees)
    }

    @Test func aLabelOnlyTheHistoryHasSeenGetsTheDefaultColourInTheWorkload() {
        let store = SharedIssueStore(folder: folder)
        defer { store.clear() }
        store.merge([StoredIssue(workload: workload())], org: "acme")
        store.merge([StoredIssue(history: record(updated: 20, labels: ["bug", "new"]))], org: "acme")
        // The workload part stays at its fetch; an edit that reaches the core shows on the next load.
        store.merge([StoredIssue(workload: workload(updated: 20, labels: [IssueLabel(name: "bug", color: "d73a4a")]))], org: "acme")

        let labels = store.issues(org: "acme")["a"]!.workloadIssue?.labels
        #expect(labels?.map(\.name) == ["bug"])
    }

    @Test func aFetchOlderThanTheHeldCoreDoesNotOverwriteIt() {
        let store = SharedIssueStore(folder: folder)
        defer { store.clear() }
        store.merge([StoredIssue(history: record(updated: 30, labels: ["new"]))], org: "acme")
        store.merge([StoredIssue(workload: workload(updated: 10))], org: "acme")

        let held = store.issues(org: "acme")["a"]!
        #expect(held.core.labels.map(\.name) == ["new"])
        #expect(held.core.updatedAt == at(30))
        #expect(held.workload?.updatedAt == at(10))
    }

    @Test func aStoreSkipsOnItsOwnPartsUpdatedAtNotTheCores() {
        let store = SharedIssueStore(folder: folder)
        defer { store.clear() }
        store.merge([StoredIssue(history: record(updated: 10))], org: "acme")
        store.merge([StoredIssue(workload: workload(updated: 30))], org: "acme")

        let held = store.issues(org: "acme")["a"]!
        #expect(held.core.updatedAt == at(30))
        #expect(held.history?.updatedAt == at(10))
    }

    @Test func anEditAtTheSameUpdatedAtReplacesTheHistoryPart() {
        let store = SharedIssueStore(folder: folder)
        defer { store.clear() }
        store.merge([StoredIssue(history: record())], org: "acme")
        store.merge([StoredIssue(history: record(labels: ["bug", "edited"]))], org: "acme")
        #expect(store.issues(org: "acme")["a"]?.issueRecord?.labels == ["bug", "edited"])
    }

    @Test func aLocalEditSticksWhenTheCoreIsNewerThanTheHistoryPart() {
        let store = SharedIssueStore(folder: folder)
        defer { store.clear() }
        store.merge([StoredIssue(history: record(updated: 10))], org: "acme")
        store.merge([StoredIssue(workload: workload(updated: 30))], org: "acme")

        var edited = record(updated: 10, labels: ["bug", "edited"])
        edited.projectFields = [IssueProjectFields(projectNumber: 1, projectTitle: "Board", values: ["Status": .option(name: "Done", position: 2)])]
        store.update("a", org: "acme") {
            $0.applyHistoryEdits(of: edited)
            $0.setLabels(edited.labels)
        }

        let held = store.issues(org: "acme")["a"]!
        #expect(held.core.labels == [StoredLabel(name: "bug", color: "d73a4a"), StoredLabel(name: "edited", color: nil)])
        #expect(held.issueRecord?.projectFields == edited.projectFields)
        #expect(held.core.updatedAt == at(30))
        store.flush()
        #expect(SharedIssueStore(folder: folder).issues(org: "acme")["a"]?.issueRecord?.labels == ["bug", "edited"])
    }

    @Test func pruningAPartThatIsAlreadyGoneWritesNothing() throws {
        let store = SharedIssueStore(folder: folder)
        defer { store.clear() }
        store.merge([StoredIssue(history: record("a"))], org: "acme")
        store.flush()
        let file = store.cacheDirectory.appending(path: "acme.json")
        try FileManager.default.removeItem(at: file)

        store.prune(.workload, org: "acme", keeping: [])
        // Waits for any write the prune made, so the absence below means none.
        store.flush()
        #expect(!FileManager.default.fileExists(atPath: file.path))
    }

    @Test func pruningAPartKeepsTheOtherAndDropsAnIssueLeftWithNone() {
        let store = SharedIssueStore(folder: folder)
        defer { store.clear() }
        store.merge([StoredIssue(workload: workload("a")), StoredIssue(workload: workload("b"))], org: "acme")
        store.merge([StoredIssue(history: record("a"))], org: "acme")

        store.prune(.workload, org: "acme", keeping: [])
        let held = store.issues(org: "acme")
        #expect(held["a"]?.workload == nil)
        #expect(held["a"]?.history != nil)
        #expect(held["b"] == nil)
    }

    @Test func clearingOnePartLeavesTheOtherInEveryOrg() {
        let store = SharedIssueStore(folder: folder)
        defer { store.clear() }
        store.merge([StoredIssue(workload: workload())], org: "acme")
        store.merge([StoredIssue(history: record())], org: "acme")
        store.clear(.history)
        #expect(store.issues(org: "acme")["a"]?.history == nil)
        #expect(store.issues(org: "acme")["a"]?.workload != nil)
    }

    @Test func issuesSurviveBeingReadBackFromDisk() {
        let store = SharedIssueStore(folder: folder)
        defer { store.clear() }
        store.merge([StoredIssue(workload: workload()), StoredIssue(history: record("b"))], org: "acme")
        store.flush()
        let reread = SharedIssueStore(folder: folder)
        #expect(reread.issues(org: "acme") == store.issues(org: "acme"))
    }

    @Test func aClearRightAfterAMergeLeavesNoFolderBehind() {
        let store = SharedIssueStore(folder: folder)
        defer { store.clear() }
        store.merge([StoredIssue(history: record("a"))], org: "acme")
        store.clear()
        store.flush()
        #expect(!FileManager.default.fileExists(atPath: store.cacheDirectory.path))
    }

    @Test func aReadRightAfterAClearSeesNothingBeforeTheFolderIsGone() {
        let store = SharedIssueStore(folder: folder)
        defer { store.clear() }
        store.merge([StoredIssue(history: record("a"))], org: "acme")
        store.flush()
        store.clear()
        #expect(store.issues(org: "acme").isEmpty)
    }

    @Test func prepareDoesNotReplaceWhatWasLoadedWhileItRead() async {
        let writer = SharedIssueStore(folder: folder)
        defer { writer.clear() }
        writer.merge([StoredIssue(history: record("a"))], org: "acme")
        writer.flush()

        let store = SharedIssueStore(folder: folder)
        let preparing = Task { await store.prepare("acme") }
        // Lets `prepare` start its read, then changes the org before it ends.
        await Task.yield()
        store.merge([StoredIssue(history: record("b"))], org: "acme")
        await preparing.value
        #expect(store.issues(org: "acme").keys.sorted() == ["a", "b"])
    }

    @Test func prepareDoesNotBringBackWhatWasClearedWhileItRead() async {
        let writer = SharedIssueStore(folder: folder)
        defer { writer.clear() }
        writer.merge([StoredIssue(history: record("a"))], org: "acme")
        writer.flush()

        let store = SharedIssueStore(folder: folder)
        let preparing = Task { await store.prepare("acme") }
        await Task.yield()
        store.clear()
        await preparing.value
        #expect(store.issues(org: "acme").isEmpty)
    }

    @Test func aHistoryFileHoldsNoIssuesAndAnOldOneStillDecodes() throws {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        var history = IssueHistory(orgLogin: "acme", coveredFrom: at(0), syncedAt: at(1), openFetchedAt: at(1), issues: ["a": record()])
        history.storedIDs = ["a"]
        let data = try encoder.encode(history)
        #expect((try JSONSerialization.jsonObject(with: data) as? [String: Any])?["issues"] == nil)
        #expect((try? decoder.decode(IssueHistory.Legacy.self, from: data)) == nil)

        struct OldFile: Encodable {
            var version = 1
            var orgLogin = "acme"
            var coveredFrom: Date
            var syncedAt: Date
            var openFetchedAt: Date
            var issues: [String: IssueRecord]
        }
        let old = try encoder.encode(OldFile(coveredFrom: at(0), syncedAt: at(1), openFetchedAt: at(1), issues: ["a": record()]))
        #expect(try decoder.decode(IssueHistory.Legacy.self, from: old).issues["a"] == record())
        #expect(try decoder.decode(IssueHistory.self, from: old).storedIDs == nil)
    }

    // MARK: IssueStore.loadCached

    private func issueStore(_ shared: SharedIssueStore, _ directory: URL) -> IssueStore {
        IssueStore(auth: AuthStore(), activity: SyncActivity(), issueStore: shared, directory: directory)
    }

    private func writeOldHistory(_ records: [IssueRecord], to directory: URL) throws {
        struct OldFile: Encodable {
            var version = 1
            var orgLogin = "acme"
            var coveredFrom: Date
            var syncedAt: Date
            var openFetchedAt: Date
            var issues: [String: IssueRecord]
        }
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let file = OldFile(coveredFrom: at(0), syncedAt: at(1), openFetchedAt: at(1), issues: Dictionary(uniqueKeysWithValues: records.map { ($0.id, $0) }))
        try encoder.encode(file).write(to: directory.appending(path: "acme.json"))
    }

    @Test func aHistoryFromBeforeTheStoreMovesItsIssuesIntoItAndIsRewrittenWithoutThem() throws {
        let directory = URL.applicationSupportDirectory.appending(path: "SharedIssueStoreTests-dir-\(UUID().uuidString)", directoryHint: .isDirectory)
        let shared = SharedIssueStore(folder: folder)
        defer { try? FileManager.default.removeItem(at: directory); shared.clear() }
        let records = [record("a"), record("b", closedAt: at(9))]
        try writeOldHistory(records, to: directory)

        let store = issueStore(shared, directory)
        store.loadCached("acme")
        #expect(store.history(for: "acme")?.issues == Dictionary(uniqueKeysWithValues: records.map { ($0.id, $0) }))
        #expect(shared.issues(org: "acme")["a"]?.history != nil)
        let rewritten = try JSONSerialization.jsonObject(with: Data(contentsOf: directory.appending(path: "acme.json"))) as? [String: Any]
        #expect(rewritten?["issues"] == nil)

        // A fresh launch reads the rewritten file and the store.
        shared.flush()
        let again = issueStore(SharedIssueStore(folder: folder), directory)
        again.loadCached("acme")
        #expect(again.history(for: "acme")?.issues.count == 2)
        #expect(again.history(for: "acme")?.issues["a"] == records[0])
    }

    @Test func recordingAssigneesChangesTheHistoryRecordAndTheSharedCore() throws {
        let directory = URL.applicationSupportDirectory.appending(path: "SharedIssueStoreTests-dir-\(UUID().uuidString)", directoryHint: .isDirectory)
        let shared = SharedIssueStore(folder: folder)
        defer { try? FileManager.default.removeItem(at: directory); shared.clear() }
        try writeOldHistory([record("a")], to: directory)
        let store = issueStore(shared, directory)
        store.loadCached("acme")

        let sam = Person(login: "sam", name: nil, avatarUrl: nil)
        store.recordAssignees(org: "acme", issueID: "a", assignees: [sam])
        #expect(store.history(for: "acme")?.issues["a"]?.assignees == ["sam"])
        #expect(shared.issues(org: "acme")["a"]?.core.assignees == [sam])

        store.recordAssignees(org: "acme", issueID: "a", assignees: [])
        #expect(store.history(for: "acme")?.issues["a"]?.assignees == [])
        #expect(shared.issues(org: "acme")["a"]?.core.assignees == [])
    }

    @Test func aHistoryWhoseIssueStoreWasClearedIsDroppedSoItFetchesAgain() throws {
        let directory = URL.applicationSupportDirectory.appending(path: "SharedIssueStoreTests-dir-\(UUID().uuidString)", directoryHint: .isDirectory)
        let shared = SharedIssueStore(folder: folder)
        defer { try? FileManager.default.removeItem(at: directory); shared.clear() }
        try writeOldHistory([record("a")], to: directory)
        issueStore(shared, directory).loadCached("acme")
        shared.clear()
        // The second store has its own writer, so it can't see that `shared` is still
        // resetting and would read the file the migration saved.
        shared.flush()

        let store = issueStore(SharedIssueStore(folder: folder), directory)
        store.loadCached("acme")
        #expect(store.history(for: "acme") == nil)
    }

    @Test func anEditIsKeptInTheStoreAndShownByTheNextLoad() throws {
        let directory = URL.applicationSupportDirectory.appending(path: "SharedIssueStoreTests-dir-\(UUID().uuidString)", directoryHint: .isDirectory)
        let shared = SharedIssueStore(folder: folder)
        defer { try? FileManager.default.removeItem(at: directory); shared.clear() }
        try writeOldHistory([record("a")], to: directory)
        let store = issueStore(shared, directory)
        store.loadCached("acme")
        store.recordLabels(org: "acme", issueID: "a", labels: ["bug", "edited"])
        store.recordFieldValue(org: "acme", issueID: "a", projectNumber: 1, projectTitle: "Board", field: "Status", value: .option(name: "Done", position: 2))

        shared.flush()
        let again = issueStore(SharedIssueStore(folder: folder), directory)
        again.loadCached("acme")
        let reloaded = again.history(for: "acme")?.issues["a"]
        #expect(reloaded?.labels == ["bug", "edited"])
        #expect(reloaded?.fields(onProject: 1)?.values["Status"] == .option(name: "Done", position: 2))
    }

    @Test func aStatusEditDoesNotWriteTheHistorysOlderLabelsOverTheCores() throws {
        let directory = URL.applicationSupportDirectory.appending(path: "SharedIssueStoreTests-dir-\(UUID().uuidString)", directoryHint: .isDirectory)
        let shared = SharedIssueStore(folder: folder)
        defer { try? FileManager.default.removeItem(at: directory); shared.clear() }
        try writeOldHistory([record("a", updated: 10, labels: ["bug"])], to: directory)
        let store = issueStore(shared, directory)
        store.loadCached("acme")
        // The workload has since fetched the issue with another label.
        shared.merge([StoredIssue(workload: workload(updated: 30, labels: [IssueLabel(name: "bug", color: "d73a4a"), IssueLabel(name: "p1", color: "ff0000")]))], org: "acme")

        store.recordFieldValue(org: "acme", issueID: "a", projectNumber: 1, projectTitle: "Board", field: "Status", value: .option(name: "Done", position: 2))
        store.recordStatusChange(org: "acme", issueID: "a", status: "Done", projectNumber: 1, projectTitle: "Board")

        let held = shared.issues(org: "acme")["a"]!
        #expect(held.core.labels.map(\.name) == ["bug", "p1"])
        #expect(held.issueRecord?.statusChanges.last?.status == "Done")
        #expect(held.issueRecord?.fields(onProject: 1)?.values["Status"] == .option(name: "Done", position: 2))
    }

    @Test func aLabelEditIsWrittenToTheCore() throws {
        let directory = URL.applicationSupportDirectory.appending(path: "SharedIssueStoreTests-dir-\(UUID().uuidString)", directoryHint: .isDirectory)
        let shared = SharedIssueStore(folder: folder)
        defer { try? FileManager.default.removeItem(at: directory); shared.clear() }
        try writeOldHistory([record("a", updated: 10, labels: ["bug"])], to: directory)
        let store = issueStore(shared, directory)
        store.loadCached("acme")
        store.recordLabels(org: "acme", issueID: "a", labels: ["bug", "p1"])
        #expect(shared.issues(org: "acme")["a"]?.core.labels.map(\.name) == ["bug", "p1"])
    }
}
