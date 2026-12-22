import Foundation
import Testing
@testable import Gannin

/// What an edit to a board item invalidates: that board's item readers, and
/// nothing of another board, nor of this board's definition.
struct ProjectStoreObservationTests {
    /// Whether an observed read has been invalidated.
    nonisolated final class Probe: @unchecked Sendable {
        nonisolated(unsafe) var fired = false
    }

    private func at(_ seconds: Double) -> Date { Date(timeIntervalSince1970: 1_760_000_000 + seconds) }

    private func board(_ number: Int) -> Board {
        Board(id: "board-\(number)", number: number, title: "Board \(number)", url: URL(string: "https://github.com/orgs/acme/projects/\(number)")!, fields: [], views: [])
    }

    private func item(_ id: String, contentID: String) -> BoardItem {
        BoardItem(
            id: id, kind: .issue, contentID: contentID, title: "Item \(id)", number: 3, url: nil, repo: "acme/api", state: "OPEN",
            assignees: [], labels: [IssueLabel(name: "bug", color: "d73a4a")], milestone: nil, parent: nil, subIssuesProgress: nil,
            linkedPullRequests: 0, updatedAt: at(10), values: [:]
        )
    }

    private func cache(_ number: Int, items: [BoardItem]) -> BoardCache {
        BoardCache(
            board: board(number), fetchedAt: at(1),
            items: ["": BoardItems(fetchedAt: at(1), ids: items.map(\.id))],
            itemsByID: Dictionary(uniqueKeysWithValues: items.map { ($0.id, $0) })
        )
    }

    /// Runs `read` and returns a probe that fires when anything it read changes.
    private func watch(_ read: () -> Void) -> Probe {
        let probe = Probe()
        withObservationTracking(read) { probe.fired = true }
        return probe
    }

    private func scratch() -> URL {
        FileManager.default.temporaryDirectory.appending(path: "ProjectStoreObservationTests-\(UUID().uuidString)", directoryHint: .isDirectory)
    }

    /// A store with boards 1 and 2 of "acme" (the issue `c1` is on both) and
    /// board 1 of "beta".
    private func loadedStore(_ directory: URL) -> ProjectStore {
        let store = ProjectStore(auth: AuthStore(), activity: SyncActivity(), directory: directory)
        store.setCache(cache(1, items: [item("i1", contentID: "c1"), item("i2", contentID: "c2")]), key: ProjectStore.key("acme", 1))
        store.setCache(cache(2, items: [item("j1", contentID: "c1")]), key: ProjectStore.key("acme", 2))
        store.setCache(cache(1, items: [item("k1", contentID: "c9")]), key: ProjectStore.key("beta", 1))
        return store
    }

    @Test func anItemEditInvalidatesOnlyThatBoardsItemReaders() {
        let directory = scratch()
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = loadedStore(directory)

        let edited = watch { _ = store.items(org: "acme", number: 1, filter: "") }
        let wholeCache = watch { _ = store.cache(org: "acme", number: 1) }
        let definition = watch { _ = store.board(org: "acme", number: 1) }
        let otherBoard = watch { _ = store.items(org: "acme", number: 2, filter: "") }
        let otherOrg = watch { _ = store.items(org: "beta", number: 1, filter: "") }
        store.recordFieldValue(org: "acme", number: 1, itemID: "i1", field: "Status", value: .text("Done"))

        #expect(edited.fired)
        #expect(wholeCache.fired)
        #expect(!definition.fired)
        #expect(!otherBoard.fired)
        #expect(!otherOrg.fired)
        #expect(store.cache(org: "acme", number: 1)?.itemsByID["i1"]?.values["Status"] == .text("Done"))
    }

    @Test func labelsAssigneesAndClosingReachEveryBoardThatHasTheIssueAndNoOther() {
        let directory = scratch()
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = loadedStore(directory)

        let boardOne = watch { _ = store.items(org: "acme", number: 1, filter: "") }
        let boardTwo = watch { _ = store.items(org: "acme", number: 2, filter: "") }
        let otherOrg = watch { _ = store.items(org: "beta", number: 1, filter: "") }
        store.recordLabels(org: "acme", contentID: "c1", labels: ["bug", "new"])
        #expect(boardOne.fired)
        #expect(boardTwo.fired)
        #expect(!otherOrg.fired)
        #expect(store.cache(org: "acme", number: 1)?.itemsByID["i1"]?.labels.map(\.name) == ["bug", "new"])
        #expect(store.cache(org: "acme", number: 1)?.itemsByID["i1"]?.labels.first?.color == "d73a4a")
        #expect(store.cache(org: "acme", number: 1)?.itemsByID["i2"]?.labels.map(\.name) == ["bug"])

        let assigned = watch { _ = store.items(org: "acme", number: 2, filter: "") }
        let kim = Person(login: "kim", name: nil, avatarUrl: nil)
        store.recordAssignees(org: "acme", contentID: "c1", assignees: [kim])
        #expect(assigned.fired)
        #expect(store.assignees(org: "acme", contentID: "c1") == ["kim"])
        #expect(store.cache(org: "acme", number: 2)?.itemsByID["j1"]?.assignees == [kim])

        let closing = watch { _ = store.items(org: "acme", number: 1, filter: "") }
        store.recordClosed(org: "acme", number: 1, contentID: "c2", closed: true)
        #expect(closing.fired)
        #expect(store.cache(org: "acme", number: 1)?.itemsByID["i2"]?.state == "CLOSED")
        #expect(store.cache(org: "acme", number: 2)?.itemsByID["j1"]?.state == "OPEN")

        let removing = watch { _ = store.items(org: "acme", number: 1, filter: "") }
        store.recordRemoved(org: "acme", number: 1, itemID: "i2")
        #expect(removing.fired)
        #expect(store.cache(org: "acme", number: 1)?.itemsByID["i2"] == nil)
    }

    @Test func anotherBoardsCacheArrivingForTheFirstTimeInvalidatesEveryBoardReader() {
        let directory = scratch()
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = loadedStore(directory)

        let definition = watch { _ = store.board(org: "acme", number: 1) }
        let items = watch { _ = store.items(org: "acme", number: 2, filter: "") }
        store.setCache(cache(3, items: []), key: ProjectStore.key("acme", 3))
        #expect(definition.fired)
        #expect(items.fired)
    }

    @Test func anEditToAMissingBoardOrItemChangesNothing() {
        let directory = scratch()
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = loadedStore(directory)

        let reader = watch { _ = store.cache(org: "acme", number: 1) }
        store.recordFieldValue(org: "acme", number: 9, itemID: "i1", field: "Status", value: nil)
        store.recordFieldValue(org: "acme", number: 1, itemID: "missing", field: "Status", value: nil)
        store.recordClosed(org: "acme", number: 1, contentID: "missing", closed: true)
        store.recordRemoved(org: "acme", number: 1, itemID: "missing")
        store.recordLabels(org: "acme", contentID: "missing", labels: ["x"])
        #expect(!reader.fired)
    }

    @Test func aCacheArrivingReplacingOrClearingUpdatesItsReaders() {
        let directory = scratch()
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = loadedStore(directory)

        let missing = watch { _ = store.cache(org: "acme", number: 3) }
        store.setCache(cache(3, items: []), key: ProjectStore.key("acme", 3))
        #expect(missing.fired, "a reader that saw no cache")

        let held = watch { _ = store.items(org: "acme", number: 1, filter: "") }
        store.setCache(cache(1, items: [item("n1", contentID: "c5")]), key: ProjectStore.key("acme", 1))
        #expect(held.fired, "a wholesale replace")
        #expect(store.cache(org: "acme", number: 1)?.itemsByID.keys.sorted() == ["n1"])

        // A new definition reaches readers of the definition; the same one doesn't.
        let sameDefinition = watch { _ = store.board(org: "acme", number: 1) }
        store.setCache(cache(1, items: []), key: ProjectStore.key("acme", 1))
        #expect(!sameDefinition.fired)
        var changed = cache(1, items: [])
        changed.board = Board(id: "board-1", number: 1, title: "Renamed", url: board(1).url, fields: [], views: [])
        store.setCache(changed, key: ProjectStore.key("acme", 1))
        #expect(sameDefinition.fired)
        #expect(store.board(org: "acme", number: 1)?.title == "Renamed")

        // The replaced box is still the one readers watch.
        store.setCache(cache(1, items: [item("n1", contentID: "c5")]), key: ProjectStore.key("acme", 1))
        let again = watch { _ = store.items(org: "acme", number: 1, filter: "") }
        store.recordFieldValue(org: "acme", number: 1, itemID: "n1", field: "Status", value: .text("Done"))
        #expect(again.fired)

        let before = watch { _ = store.cache(org: "beta", number: 1) }
        store.clear()
        #expect(before.fired, "clear")
        #expect(store.cache(org: "beta", number: 1) == nil)
    }
}
