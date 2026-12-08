import Foundation
import Observation

/// One org's `IssueHistory`, held on its own so an edit to it invalidates
/// only the views reading that org's history. `IssueStore` keeps the boxes
/// outside observation and changes `value` in place for an issue edit, or
/// assigns a whole new one after a sync or a cache load.
@Observable
final class IssueHistoryBox {
    var value: IssueHistory

    init(_ value: IssueHistory) {
        self.value = value
    }

    /// Changes the history in place. Readers are told once, however many
    /// issues `body` touches.
    func edit(_ body: (inout IssueHistory) -> Void) {
        body(&value)
    }
}
