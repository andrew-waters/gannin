import Foundation
import Observation

/// One board's cache, held on its own so an edit to one of its items
/// invalidates only the views reading that board. The cache's parts are
/// separate properties so a reader of the board's definition (`board`) isn't
/// invalidated when an item changes. `ProjectStore` keeps the boxes outside
/// observation, edits `itemsByID` in place for an item edit and assigns
/// `value` after a fetch or a cache load.
@Observable
final class BoardCacheBox {
    private(set) var board: Board
    private(set) var fetchedAt: Date
    private(set) var items: [String: BoardItems]
    private(set) var itemsByID: [String: BoardItem]

    init(_ cache: BoardCache) {
        board = cache.board
        fetchedAt = cache.fetchedAt
        items = cache.items
        itemsByID = cache.itemsByID
    }

    /// The whole cache, which reads every part of the box.
    var value: BoardCache {
        get { BoardCache(board: board, fetchedAt: fetchedAt, items: items, itemsByID: itemsByID) }
        set {
            // A fetch usually brings the same definition back, so readers of
            // only `board` are left alone unless it changed. The items are
            // assigned without comparing: a fetch of items usually changes
            // them, and comparing every item would cost more than a redraw.
            if board != newValue.board { board = newValue.board }
            fetchedAt = newValue.fetchedAt
            items = newValue.items
            itemsByID = newValue.itemsByID
        }
    }

    /// Changes the items in place, for `ProjectStore`'s `record*` methods.
    /// Readers are told once, however many items `body` touches.
    func editItems(_ body: (inout [String: BoardItem]) -> Void) {
        body(&itemsByID)
    }

    /// The items matching `filter`, in the order last fetched.
    func resolvedItems(for filter: String) -> [BoardItem]? {
        items[filter]?.ids.compactMap { itemsByID[$0] }
    }
}
