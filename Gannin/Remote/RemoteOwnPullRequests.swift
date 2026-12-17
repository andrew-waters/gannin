import Foundation
import GanninRemote

/// Your open pull requests for the phone, as the Inbox's Your pull requests lists them: picked and
/// ordered by `Inbox.yourPullRequests`, worded by `Inbox.standing`, from each org's workload filtered
/// as a window's is (hidden items, the org's excluded repos and people, and drafts while Exclude
/// drafts is on). Only orgs with a workload in memory are listed: one a window on this Mac has shown
/// since launch.
@MainActor
final class RemoteOwnPullRequests {
    /// What an org's list is built from. `revision` stands in for the snapshot, as in `WindowModel`.
    private struct Inputs: Equatable {
        var revision: Int
        var login: String
        var hidden: Set<String>
        var excludeDrafts: Bool
        var config: OrgConfig
    }

    private let orgs: OrgStore
    private let hidden: HiddenStore
    private let configs: OrgConfigStore
    private let details: DetailStore
    private let auth: AuthStore
    private let defaults: UserDefaults
    /// Each org's last list, rebuilt only when its inputs change: building a `Workload` reads the
    /// whole snapshot, and `RemoteHost` reads this on every session change.
    private var built: [String: (inputs: Inputs, pullRequests: [PullRequest])] = [:]

    init(orgs: OrgStore, hidden: HiddenStore, configs: OrgConfigStore, details: DetailStore, auth: AuthStore, defaults: UserDefaults = .standard) {
        self.orgs = orgs
        self.hidden = hidden
        self.configs = configs
        self.details = details
        self.auth = auth
        self.defaults = defaults
    }

    /// Every org's list in the order of the org list, each in the Inbox's order, at most
    /// `RemoteOwnPullRequest.maxPullRequests` in all, and fewer when they don't fit one message.
    func pullRequests() -> [RemoteOwnPullRequest] {
        RemoteList.fitting(listed()) { .ownPullRequests(pullRequests: $0) }
    }

    private func listed() -> [RemoteOwnPullRequest] {
        guard let login = auth.viewer?.login else { return [] }
        var listed: [RemoteOwnPullRequest] = []
        // A repo two orgs' workloads both cover (one's outside repo) would list its PRs twice.
        var seen: Set<String> = []
        for org in orgs.orgs.map(\.login) where orgs.hasSnapshot(for: org) {
            let config = configs.config(for: org)
            for pr in yours(in: org, login: login, config: config) where seen.insert(pr.id).inserted {
                let checks = details.detail(for: pr.id)?.checks ?? pr.checks
                listed.append(Self.remote(pr, org: org, standing: Inbox.standing(pr, needsReview: config.needsReview(pr.repo)), checks: checks))
                if listed.count == RemoteOwnPullRequest.maxPullRequests { return listed }
            }
        }
        return listed
    }

    private func yours(in org: String, login: String, config: OrgConfig) -> [PullRequest] {
        // `excludeDrafts` is the app-wide setting windows read with @AppStorage.
        let inputs = Inputs(revision: orgs.revision(for: org), login: login, hidden: hidden.keys, excludeDrafts: defaults.bool(forKey: "excludeDrafts"), config: config)
        if let kept = built[org], kept.inputs == inputs { return kept.pullRequests }
        guard let snapshot = orgs.snapshot(for: org) else { return [] }
        let options = Workload.Options(excludeDrafts: inputs.excludeDrafts, hidden: inputs.hidden, showHidden: false, config: config)
        let pullRequests = Inbox.yourPullRequests(Workload(snapshot: snapshot, team: nil, options: options).openPullRequests, login: login)
        built[org] = (inputs, pullRequests)
        return pullRequests
    }

    static func remote(_ pr: PullRequest, org: String, standing: (text: String, tone: Inbox.Tone), checks: ItemDetail.CheckState?) -> RemoteOwnPullRequest {
        let tone: RemoteOwnPullRequest.Tone = switch standing.tone {
        case .quiet: .quiet
        case .warning: .warning
        case .critical: .critical
        case .good: .good
        case .info: .info
        }
        let remoteChecks: RemoteOwnPullRequest.Checks? = switch checks {
        case .success: .passing
        case .failure, .error: .failing
        case .pending, .expected: .running
        case nil: nil
        }
        return RemoteOwnPullRequest(
            id: pr.id, org: org, reference: "\(pr.repo)#\(pr.number)",
            title: String(pr.title.prefix(RemoteOwnPullRequest.maxText)), url: pr.url.absoluteString,
            standing: String(standing.text.prefix(RemoteOwnPullRequest.maxText)), tone: tone,
            checks: remoteChecks, updatedAt: pr.updatedAt
        )
    }
}
