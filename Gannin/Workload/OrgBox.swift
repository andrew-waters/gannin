import Foundation
import Observation

/// One open PR held on its own, so changing it invalidates only the views
/// that read this PR (and, through `OrgBox.revision`, the org's rebuild).
@Observable
final class PRCell {
    var value: PullRequest {
        didSet { onChange?() }
    }
    @ObservationIgnored fileprivate var onChange: (() -> Void)?

    init(_ value: PullRequest) {
        self.value = value
    }
}

/// One org's snapshot, split so each kind of reader observes only its part:
/// the org's fixed fields (`base`), each open PR (`cells`) and the open
/// issues (`issues`). `OrgStore` keeps boxes outside observation, so editing
/// one PR or issue in place never invalidates another org's readers.
@Observable
final class OrgBox {
    /// Every revision any box has had, so one that moves is never equal to an
    /// earlier value, even of a box that was dropped and made again.
    private static var lastRevision = 0

    /// The snapshot without its open PRs and issues, which are held below.
    private(set) var base: OrgSnapshot {
        didSet { if !replacing { bump() } }
    }
    /// The open PRs in the snapshot's order. Replaced as a whole by a refresh;
    /// an edit changes a cell's value and leaves this array alone.
    private(set) var cells: [PRCell] {
        didSet {
            index = Self.index(cells)
            if !replacing { bump() }
        }
    }
    private(set) var issues: [Issue] {
        didSet { if !replacing { bump() } }
    }
    /// Bumped on every change to what the box holds, including in-place
    /// edits, so a value derived from it can tell it is stale without
    /// comparing it. Compare it only with an earlier value of the same org.
    private(set) var revision = 0

    @ObservationIgnored private var index: [String: PRCell] = [:]
    /// Set while `replace(with:)` assigns the three parts, so it bumps
    /// `revision` once, after all of them, rather than once per part.
    @ObservationIgnored private var replacing = false

    init(_ snapshot: OrgSnapshot) {
        let (base, cells, issues) = Self.split(snapshot)
        self.base = base
        self.cells = cells
        self.issues = issues
        index = Self.index(cells)
        for cell in cells { cell.onChange = { [weak self] in self?.bump() } }
        bump()
    }

    /// The whole snapshot, which reads every open PR and the issues.
    var snapshot: OrgSnapshot {
        var snapshot = base
        snapshot.openPullRequests = openPullRequests
        snapshot.issues = issues
        return snapshot
    }

    /// Takes a fetched or loaded snapshot in place of what the box holds, so
    /// every reader of the org updates.
    func replace(with snapshot: OrgSnapshot) {
        let (base, cells, issues) = Self.split(snapshot)
        for cell in cells { cell.onChange = { [weak self] in self?.bump() } }
        replacing = true
        self.base = base
        self.cells = cells
        self.issues = issues
        replacing = false
        bump()
    }

    /// The open PRs, which depends on each of them and on nothing else the
    /// box holds.
    var openPullRequests: [PullRequest] { cells.map(\.value) }

    /// An open PR by ID: depends on the cell list and that PR only.
    func pullRequest(id: String) -> PullRequest? {
        _ = cells
        return index[id]?.value
    }

    /// Changes an open PR in place, with no copy of the PR list. Returns the
    /// PR as changed, or nil when the box has no open PR with that ID.
    func updatePullRequest(_ id: String, _ change: (inout PullRequest) -> Void) -> PullRequest? {
        guard let cell = index[id] else { return nil }
        change(&cell.value)
        return cell.value
    }

    /// Changes an open issue's assignees in place, with no copy of the issue
    /// list. Returns whether the box has the issue.
    @discardableResult
    func recordAssignees(_ id: String, assignees: [Person]) -> Bool {
        guard let position = issues.firstIndex(where: { $0.id == id }) else { return false }
        issues[position].assignees = assignees
        return true
    }

    private func bump() {
        Self.lastRevision &+= 1
        revision = Self.lastRevision
    }

    private static func split(_ snapshot: OrgSnapshot) -> (OrgSnapshot, [PRCell], [Issue]) {
        var base = snapshot
        base.openPullRequests = []
        base.issues = []
        return (base, snapshot.openPullRequests.map(PRCell.init), snapshot.issues)
    }

    /// The first cell for each ID, as a search of the list would find.
    private static func index(_ cells: [PRCell]) -> [String: PRCell] {
        Dictionary(cells.map { ($0.value.id, $0) }, uniquingKeysWith: { first, _ in first })
    }
}
