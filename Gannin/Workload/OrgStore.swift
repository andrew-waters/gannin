import Foundation
import Observation

/// The signed-in user's orgs, which of them are starred, and the most recent
/// snapshot of work for each.
@Observable
final class OrgStore {
    static let lookbackDaysKey = "lookbackDays"
    static let defaultLookbackDays = 14
    private static let orgsKey = "orgs"

    private(set) var orgs: [Organisation] = []
    private(set) var starred: Set<String>
    /// The orgs that have a snapshot. The only observed property of the
    /// snapshots: it changes when an org is added or dropped, not when its
    /// snapshot does (that is the org's `OrgBox`).
    private(set) var loaded: Set<String> = []
    @ObservationIgnored private var boxes: [String: OrgBox] = [:]
    private(set) var refreshing: Set<String> = []
    private(set) var errors: [String: String] = [:]
    private(set) var isLoadingOrgs = false

    private let auth: AuthStore
    private let activity: SyncActivity
    @ObservationIgnored private let database: UserDatabase
    @ObservationIgnored private let cache: OrgSnapshotCache
    /// The account's outside repos (set by `GanninApp`, from
    /// `OrgConfigStore`'s root store, so the cache is the same whichever
    /// project a window has).
    @ObservationIgnored var outsideRepos: (_ org: String) -> Set<String> = { _ in [] }

    /// Stars are kept in the synced `UserDatabase`.
    init(auth: AuthStore, activity: SyncActivity, database: UserDatabase, cache: OrgSnapshotCache = .shared) {
        self.auth = auth
        self.activity = activity
        self.database = database
        self.cache = cache
        starred = database.loadStars()
        database.onRemoteChange { [weak self] in
            guard let self else { return }
            let loaded = database.loadStars()
            if loaded != starred { starred = loaded }
        }
        if let data = UserDefaults.standard.data(forKey: Self.orgsKey),
           let cached = try? JSONDecoder().decode([Organisation].self, from: data) {
            orgs = cached
            GitHubAccounts.setUsers(Set(cached.filter(\.isPersonal).map(\.login)))
        }
    }

    var starredOrgs: [Organisation] { orgs.filter { starred.contains($0.login) } }

    var lookbackDays: Int {
        let stored = UserDefaults.standard.integer(forKey: Self.lookbackDaysKey)
        return stored > 0 ? stored : Self.defaultLookbackDays
    }

    func org(login: String) -> Organisation? {
        orgs.first { $0.login == login }
    }

    // MARK: Starring

    func isStarred(_ org: Organisation) -> Bool { starred.contains(org.login) }

    func toggleStar(_ org: Organisation) {
        let star = !starred.contains(org.login)
        if star { starred.insert(org.login) } else { starred.remove(org.login) }
        database.setStar(org.login, star)
    }

    func clearStars() {
        starred = []
        database.deleteAllStars()
    }

    /// Drops the cached snapshots but keeps the org list; each org is
    /// fetched again when next shown or refreshed.
    func clearSnapshots() {
        dropSnapshots()
        errors = [:]
        cache.clear()
    }

    static var cacheDirectory: URL { OrgSnapshotCache.defaultDirectory }

    // MARK: Loading

    func loadOrgs() async {
        guard let api = auth.api else { return }
        isLoadingOrgs = true
        defer { isLoadingOrgs = false }
        await chargingTo(.account) { await loadOrgs(api) }
    }

    private func loadOrgs(_ api: GitHubAPI) async {
        do {
            // Your own account first, then the orgs.
            let viewer = try await api.viewer()
            let personal = Organisation(id: "user:\(viewer.login)", login: viewer.login, name: viewer.name, avatarUrl: viewer.avatarUrl, description: "Your personal account", isUser: true)
            orgs = [personal] + (try await api.organisations())
                .sorted { $0.displayName.localizedCaseInsensitiveCompare($1.displayName) == .orderedAscending }
            GitHubAccounts.setUsers([viewer.login])
            errors["orgs"] = nil
            if let data = try? JSONEncoder().encode(orgs) {
                UserDefaults.standard.set(data, forKey: Self.orgsKey)
            }
        } catch {
            handle(error, key: "orgs")
        }
    }

    // MARK: Reading snapshots
    //
    // Each read depends on `loaded` (so it updates when the org's snapshot
    // first arrives or is dropped) and on the part of the org's box it
    // reads. Prefer the narrow reads: `snapshot(for:)` reads every open PR
    // and issue, so its reader updates on every edit to one.

    private func box(_ login: String) -> OrgBox? {
        _ = loaded
        return boxes[login]
    }

    /// The whole snapshot, for a reader of all of it.
    func snapshot(for login: String) -> OrgSnapshot? { box(login)?.snapshot }

    /// Whether the org has a snapshot in memory.
    func hasSnapshot(for login: String) -> Bool { box(login) != nil }

    func members(for login: String) -> [Person] { box(login)?.base.members ?? [] }

    func teams(for login: String) -> [Team] { box(login)?.base.teams ?? [] }

    /// When the org's last refresh started.
    func fetchedAt(for login: String) -> Date? { box(login)?.base.fetchedAt }

    /// The org's open PRs: depends on each of them.
    func openPullRequests(for login: String) -> [PullRequest] { box(login)?.openPullRequests ?? [] }

    /// One open PR: depends on that PR and on the org's snapshot being
    /// replaced, not on edits to any other PR.
    func pullRequest(id: String, org login: String) -> PullRequest? { box(login)?.pullRequest(id: id) }

    /// An open or recently merged PR in whichever org has it, with that org.
    func pullRequest(id: String) -> (org: String, pullRequest: PullRequest)? {
        _ = loaded
        for (login, box) in boxes {
            if let pr = box.pullRequest(id: id) ?? box.base.mergedPullRequests.first(where: { $0.id == id }) {
                return (login, pr)
            }
        }
        return nil
    }

    /// The org's changes counted since the box was made: moves on every
    /// change to the org's snapshot, in place or wholesale, so a value
    /// derived from it can tell it is stale without comparing them. 0 when
    /// the org has no snapshot.
    func revision(for login: String) -> Int { box(login)?.revision ?? 0 }

    private func setSnapshot(_ snapshot: OrgSnapshot, for login: String) {
        if let box = boxes[login] {
            box.replace(with: snapshot)
        } else {
            boxes[login] = OrgBox(snapshot)
            loaded.insert(login)
        }
    }

    private func dropSnapshots() {
        boxes = [:]
        loaded = []
    }

    /// Pulls the snapshot saved by a previous launch into memory.
    func loadCached(_ login: String) {
        guard boxes[login] == nil, let snapshot = cache.load(login) else { return }
        setSnapshot(snapshot, for: login)
    }

    enum RefreshMode {
        /// Opening an org: members and teams only when stale.
        case automatic
        /// The Refresh button: members and teams too.
        case manual
        /// Everything searched again from scratch.
        case full
    }

    /// Overlap on the changes search, so an update landing while the
    /// previous refresh ran isn't missed.
    private static let changesOverlap: TimeInterval = 5 * 60

    func refresh(_ login: String, mode: RefreshMode = .manual) async {
        await cache.prepare(login)
        loadCached(login)
        guard let api = auth.api, !refreshing.contains(login) else { return }
        refreshing.insert(login)
        defer { refreshing.remove(login) }

        let previous = boxes[login]?.snapshot
        var plan = GitHubAPI.SnapshotPlan()
        if let previous, mode != .full {
            plan.people = mode == .manual || SyncSettings.isDue(.members, since: previous.peopleFetchedAt)
            // Changes only while the last full search is recent and for the
            // same lookback; otherwise search everything again.
            if let full = previous.fullFetchedAt,
               !SyncSettings.isDue(.fullSearch, since: full),
               previous.lookbackDays == lookbackDays,
               !previous.lacksFileCounts {
                plan.changesSince = previous.fetchedAt.addingTimeInterval(-Self.changesOverlap)
            }
        }

        let run = activity.begin(.workload, org: login)
        do {
            let snapshot = try await api.snapshot(
                org: login,
                lookbackDays: lookbackDays,
                previous: previous,
                plan: plan,
                run: run,
                outsideRepos: outsideRepos(login)
            )
            setSnapshot(snapshot, for: login)
            errors[login] = nil
            // Suspends while the save works off the main actor; `refreshing`
            // stays set, so no second refresh of this org starts meanwhile.
            await cache.save(snapshot)
            run.finish()
        } catch is CancellationError {
            run.finish()
        } catch {
            run.finish(error: error)
            handle(error, key: login)
        }
    }

    /// Changes an open PR in the snapshot after a write to GitHub, so it
    /// shows before the next refresh, and in the shared PR store, which saves
    /// once a burst of changes ends (a review request, then another).
    func updatePullRequest(_ id: String, org login: String, _ change: (inout PullRequest) -> Void) {
        guard let updated = boxes[login]?.updatePullRequest(id, change) else { return }
        cache.update(updated, org: login)
    }

    /// Changes an open issue's assignees in the snapshot after a write to
    /// GitHub, so the workload shows them before the next refresh. Only in
    /// memory: the issue's stored assignees are written through `IssueStore`.
    func recordAssignees(_ id: String, org login: String, assignees: [Person]) {
        boxes[login]?.recordAssignees(id, assignees: assignees)
    }

    /// Shows the cached snapshot straight away, then refreshes when there is
    /// none or it is older than the workload's interval (Settings › Sync).
    /// With a cached snapshot, waits out a low rate limit rather than
    /// spending the last of it.
    func refreshIfStale(_ login: String) async {
        await cache.prepare(login)
        loadCached(login)
        if let fetchedAt = boxes[login]?.base.fetchedAt {
            if !auth.shouldFetch(.workload, since: fetchedAt) { return }
        }
        await refresh(login, mode: .automatic)
    }

    func clear() {
        dropSnapshots()
        orgs = []
        errors = [:]
        activity.clear()
        UserDefaults.standard.removeObject(forKey: Self.orgsKey)
        cache.clear()
    }

    private func handle(_ error: Error, key: String) {
        if case APIError.unauthorized = error {
            auth.signOut()
            clear()
            return
        }
        errors[key] = error.localizedDescription
    }
}
