import AppKit
import Foundation
import Observation
import os
import SwiftTerm
import UserNotifications

/// A Claude Code session on one issue, with claude running in a terminal
/// inside Gannin: in the org's harness checkout, the issue having its own
/// folder there (`.worktrees/<branch>/`) for a worktree of each repo it
/// touches, on a branch of its own.
struct CodeSession: Codable, Identifiable, Hashable {
    let id: UUID
    let issue: IssueReference
    /// `owner/name` of the repo the code is in, which needn't be the
    /// issue's: an org can keep its issues in a repo of their own. For a
    /// session in the harness, the harness itself, and claude works out the
    /// code repos.
    let repo: String
    /// A var so a name from an older build, with no worktree made yet, can
    /// be worked out again.
    var branch: String
    let createdAt: Date
    /// The PRs claude opened, spotted in its `gh pr create`: one per repo
    /// the issue touches. GitHub is also searched for the branch's.
    var pullRequests: [URL] = []
    /// The command that reaches the server it runs on (`ssh -t devbox`);
    /// nil for this Mac. Kept from when it was made, since that's where its
    /// worktree is.
    var connect: String? = nil
    /// The server's workspace, as a path there (`~/Gannin`), for sessions
    /// made before they ran in the harness.
    var remoteWorkspace: String? = nil
    /// The harness it runs in: `owner/name`, and its checkout on the box the
    /// session runs on (`~` allowed). Nil for sessions made before, which
    /// have one repo's worktree beside its clone in the workspace.
    var harnessRepo: String? = nil
    var harnessPath: String? = nil
    /// Its folder in the harness (`sessions/product-123`), once its brief
    /// and `session.json` are committed there; nil when they weren't.
    var harnessFolder: String? = nil
    /// A helper on another's issue (writing tests, reviewing): the session
    /// it helps, in the same folder and branch with its own conversation.
    var parentID: UUID? = nil
    /// What the helper is for, as its tab says ("Tests", "Review").
    var role: String? = nil
    /// The helper's first prompt, in place of the issue's.
    var prompt: String? = nil
    /// What the first prompt adds from the team's prompts and skills in
    /// the harness, picked when it started.
    var instructions: String? = nil
    /// A reviewer reads and reports but can't edit files.
    var isReviewer = false
    /// When its claude last did something, for spotting stale sessions.
    var lastActiveAt: Date? = nil
    /// The PR a review session reviews; `issue` then names the PR, so tabs
    /// and rows read the same.
    var reviewOf: PullRequestReference? = nil
    /// A planning session's topic and shared documents.
    var planning: PlanningInfo? = nil
    /// An Ask session's title and first message.
    var ask: AskInfo? = nil
    /// A quick change's note and screenshots, with or without an issue.
    var quickChange: QuickChangeInfo? = nil
    /// A Design and Refine session's page, repos, attendees and findings.
    var refine: RefineInfo? = nil
    /// The name its tab was given, in place of the issue's or PR's title.
    var name: String? = nil
    /// A review's result, kept from its transcript so it can be read again
    /// without starting claude; and what you made of it.
    var reviewResult: SessionTranscript.ReviewResult? = nil
    var reviewDraft: ReviewDraft? = nil
    /// The review config it was started with (the harness's and the repo's,
    /// `ReviewConfig.Layers.resolved`), for its checks and skipped files.
    var reviewConfig: ReviewConfig? = nil
    /// Finished: in the history, its claude ended and worktrees gone.
    var archivedAt: Date? = nil
    /// A review's PR, watched for new commits and comments to review
    /// again; nil until its first review finishes.
    var watch: ReviewWatch? = nil
    /// What's been seen on its PRs (failed checks, and threads and reviews
    /// at their latest comment), kept so a relaunch only flags what came
    /// since; nil until the first look.
    var pullRequestsSeen: Set<String>? = nil
    /// Whether new failures and feedback on its PRs go to claude by
    /// themselves; nil for the user's default (`sendsFeedbackKey`).
    var sendsFeedback: Bool? = nil
    /// Whether a second agent reviews its change when it says it's ready
    /// (`PairReview.swift`); nil for the user's default (`pairReviewKey`).
    var pairsReview: Bool? = nil
    /// That review's loop, once it has been asked for.
    var pairing: PairReview? = nil
    /// The last `review-request` token taken from its hook folder, so one
    /// read again after a relaunch isn't asked twice.
    var reviewRequest: String? = nil
    /// The Apple container it runs in (`SandboxPlacement.containerName`,
    /// its issue's, shared with helpers); nil on the Mac or server itself.
    var sandbox: String? = nil
    /// Why it runs on the Mac although sandboxing was on when it started:
    /// a repo that needs the Mac, no GitHub token, or the user's choice.
    var hostReason: String? = nil
    /// The routine run that started it by itself (`Routines/`).
    var routineRun: RoutineRunInfo? = nil
    /// Files dropped or pasted on its panel for claude, copied into
    /// `.gannin/attachments/` on its box (`SessionAttachments.swift`).
    var attachments: [SessionAttachment]? = nil
    /// The provider its terminal runs (`AgentProvider`); nil for sessions
    /// from before providers, which ran Claude Code.
    var provider: ProviderID? = nil
    /// The model its workflow step names, over the one in Settings; nil
    /// for Settings' (`SessionStore.model`).
    var model: String? = nil
    /// The workflow it was started through, when it isn't the activity's
    /// built-in one (`WorkflowLaunch.swift`).
    var workflow: SessionWorkflow? = nil
    /// A review run through a workflow of more than Gannin's one step, on
    /// its lead review (`ReviewRuns.swift`).
    var reviewRun: ReviewRun? = nil
    /// A step of another review's run, on that step's helper.
    var reviewStep: ReviewStepReference? = nil
    /// Where its workflow's local review stands, once it has held a push
    /// (`LocalReviewSession.swift`).
    var localReview: LocalReviewRun? = nil
    /// Whether the push gate's hook was in the settings claude was last
    /// started with (`SessionStore.wantsGate` when they were written). Nil for
    /// a session started before it was kept, or one never started here.
    var gateInstalled: Bool? = nil
    /// Branches other than `branch` that were checked out when a push reached
    /// the local review gate, so the PRs of a branch the agent made itself are
    /// searched for too. Nil until the gate has seen one.
    var pushedBranches: [String]? = nil

    var isRemote: Bool { connect != nil }
    var isSandboxed: Bool { sandbox != nil }
    var isHelper: Bool { parentID != nil }
    var isPullRequestReview: Bool { reviewOf != nil }
    /// As a tab or row names it.
    var title: String { name ?? ask?.title ?? role.map { "\($0): \(issue.title)" } ?? issue.title }
    var isInHarness: Bool { harnessPath != nil && harnessRepo != nil }

    var org: String { issue.org }
    /// Claude Code wants its session IDs in lower case.
    var claudeID: String { id.uuidString.lowercased() }
    /// How the PR should refer to the issue: with its repo when that's
    /// another one, so GitHub still links them.
    var closingReference: String { repo == issue.repo ? "#\(issue.number)" : issue.reference }
}

extension CodeSession {
    private enum LegacyKeys: String, CodingKey { case pullRequest }

    /// Sessions saved before `repo` worked in the issue's repo.
    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        id = try container.decode(UUID.self, forKey: .id)
        issue = try container.decode(IssueReference.self, forKey: .issue)
        repo = try container.decodeIfPresent(String.self, forKey: .repo) ?? issue.repo
        branch = try container.decode(String.self, forKey: .branch)
        createdAt = try container.decode(Date.self, forKey: .createdAt)
        // Sessions saved when there was one PR at most.
        pullRequests = try container.decodeIfPresent([URL].self, forKey: .pullRequests)
            ?? (try decoder.container(keyedBy: LegacyKeys.self).decodeIfPresent(URL.self, forKey: .pullRequest)).map { [$0] }
            ?? []
        connect = try container.decodeIfPresent(String.self, forKey: .connect)
        remoteWorkspace = try container.decodeIfPresent(String.self, forKey: .remoteWorkspace)
        harnessRepo = try container.decodeIfPresent(String.self, forKey: .harnessRepo)
        harnessPath = try container.decodeIfPresent(String.self, forKey: .harnessPath)
        harnessFolder = try container.decodeIfPresent(String.self, forKey: .harnessFolder)
        parentID = try container.decodeIfPresent(UUID.self, forKey: .parentID)
        role = try container.decodeIfPresent(String.self, forKey: .role)
        prompt = try container.decodeIfPresent(String.self, forKey: .prompt)
        instructions = try container.decodeIfPresent(String.self, forKey: .instructions)
        isReviewer = try container.decodeIfPresent(Bool.self, forKey: .isReviewer) ?? false
        lastActiveAt = try container.decodeIfPresent(Date.self, forKey: .lastActiveAt)
        reviewOf = try container.decodeIfPresent(PullRequestReference.self, forKey: .reviewOf)
        planning = try container.decodeIfPresent(PlanningInfo.self, forKey: .planning)
        ask = try container.decodeIfPresent(AskInfo.self, forKey: .ask)
        quickChange = try? container.decodeIfPresent(QuickChangeInfo.self, forKey: .quickChange)
        refine = try? container.decodeIfPresent(RefineInfo.self, forKey: .refine)
        name = try container.decodeIfPresent(String.self, forKey: .name)
        reviewResult = try container.decodeIfPresent(SessionTranscript.ReviewResult.self, forKey: .reviewResult)
        reviewDraft = try container.decodeIfPresent(ReviewDraft.self, forKey: .reviewDraft)
        reviewConfig = try? container.decodeIfPresent(ReviewConfig.self, forKey: .reviewConfig)
        archivedAt = try container.decodeIfPresent(Date.self, forKey: .archivedAt)
        watch = try container.decodeIfPresent(ReviewWatch.self, forKey: .watch)
        pullRequestsSeen = try container.decodeIfPresent(Set<String>.self, forKey: .pullRequestsSeen)
        sendsFeedback = try container.decodeIfPresent(Bool.self, forKey: .sendsFeedback)
        pairsReview = try container.decodeIfPresent(Bool.self, forKey: .pairsReview)
        pairing = try? container.decodeIfPresent(PairReview.self, forKey: .pairing)
        reviewRequest = try container.decodeIfPresent(String.self, forKey: .reviewRequest)
        sandbox = try container.decodeIfPresent(String.self, forKey: .sandbox)
        hostReason = try container.decodeIfPresent(String.self, forKey: .hostReason)
        routineRun = try? container.decodeIfPresent(RoutineRunInfo.self, forKey: .routineRun)
        attachments = try? container.decodeIfPresent([SessionAttachment].self, forKey: .attachments)
        // A provider this build doesn't know reads as none.
        provider = try? container.decodeIfPresent(ProviderID.self, forKey: .provider)
        model = try? container.decodeIfPresent(String.self, forKey: .model)
        workflow = try? container.decodeIfPresent(SessionWorkflow.self, forKey: .workflow)
        reviewRun = try? container.decodeIfPresent(ReviewRun.self, forKey: .reviewRun)
        reviewStep = try? container.decodeIfPresent(ReviewStepReference.self, forKey: .reviewStep)
        localReview = try? container.decodeIfPresent(LocalReviewRun.self, forKey: .localReview)
        gateInstalled = try? container.decodeIfPresent(Bool.self, forKey: .gateInstalled)
        pushedBranches = try? container.decodeIfPresent([String].self, forKey: .pushedBranches)
    }

    /// Every branch to search GitHub for this session's PRs on: its own, then
    /// those the gate saw pushed.
    var searchedBranches: [String] {
        [branch] + (pushedBranches ?? []).filter { $0 != branch }
    }

    /// Branch names never recorded as pushed: a search for `head:main` matches
    /// any PR whose head is a branch of that name, a fork's included.
    static let unrecordedBranches: Set<String> = ["main", "master"]

    /// Whether `notePushedBranch` would change the list, so a caller can skip
    /// a save that changes nothing: a branch that isn't kept yet, or one kept
    /// but not the newest.
    func wouldRecord(pushedBranch pushed: String) -> Bool {
        !pushed.isEmpty && pushed != branch && !Self.unrecordedBranches.contains(pushed) && pushedBranches?.last != pushed
    }

    /// Keeps `pushed` as the newest branch to be searched for, unless it is
    /// the session's own, a default branch name or empty. A branch already
    /// kept moves to the end, so one pushed again isn't the next to drop. Only
    /// the newest `SessionPRLimits.branches - 1` are kept, so the session's
    /// own branch and every kept one fit in one search; the oldest drops
    /// first, as the branch just pushed is the PR that is likely missing.
    /// Returns whether the list changed.
    @discardableResult
    mutating func notePushedBranch(_ pushed: String) -> Bool {
        guard wouldRecord(pushedBranch: pushed) else { return false }
        let others = (pushedBranches ?? []).filter { $0 != pushed }
        pushedBranches = Array((others + [pushed]).suffix(SessionPRLimits.branches - 1))
        return true
    }
}

extension IssueReference {
    /// `owner/name#123`, as a plain string so the number isn't grouped.
    var reference: String { "\(repo)#\(number)" }
}

/// A session as the harness keeps it, in `sessions/<repo>-<number>/session.json`
/// beside its brief, so the team can see who's working on what, where.
struct SessionRecord: Codable {
    /// `owner/name#123`; nil for a quick change with no issue.
    var issue: String?
    var title: String
    var url: URL
    /// The code repos it has worktrees for.
    var repos: [String]
    var branch: String
    var startedBy: String?
    var startedAt: Date
    /// Where it runs: this Mac's name, or the Connect with command.
    var box: String
    var pullRequests: [URL]
    /// Set when Gannin finished it: its PRs merged and its worktrees gone.
    var finishedAt: Date?

    static let encoder: JSONEncoder = {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        encoder.dateEncodingStrategy = .iso8601
        return encoder
    }()

    static let decoder: JSONDecoder = {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return decoder
    }()

    var json: String { String(decoding: (try? Self.encoder.encode(self)) ?? Data(), as: UTF8.self) + "\n" }
}

/// What a session's claude is doing, as its hooks last said.
enum SessionState: String {
    /// Cloning, making the worktree, or starting claude.
    case starting
    case working
    /// A permission prompt or a question: claude is waiting on you.
    case needsYou = "needs-you"
    /// Claude finished its turn.
    case idle
    /// Claude has exited; the shell is still open in the worktree.
    case exited
    /// Nothing is running: the terminal ended, or Gannin was quit.
    case stopped

    var label: String {
        switch self {
        case .starting: "Starting"
        case .working: "Working"
        case .needsYou: "Needs you"
        case .idle: "Your turn"
        case .exited: "Claude exited"
        case .stopped: "Stopped"
        }
    }
}

/// Every session's record by ID, observed per session: a view that reads one
/// session's re-runs when that one changes and not when another does. `keys`
/// and `isEmpty` change only when a session is added or removed. `values`
/// reads every record, so any session's change re-runs a view that read it.
@Observable
final class SessionRecords {
    private(set) var keys: Set<UUID> = []
    @ObservationIgnored private let records = PerSession<CodeSession>()

    subscript(id: UUID) -> CodeSession? { records[id] }
    var values: [CodeSession] { keys.compactMap { records[$0] } }
    var isEmpty: Bool { keys.isEmpty }

    /// Sets or removes (nil) a record. Only the store writes them.
    fileprivate func set(_ session: CodeSession?, for id: UUID) {
        records[id] = session
        if session == nil {
            if keys.contains(id) { keys.remove(id) }
        } else if !keys.contains(id) {
            keys.insert(id)
        }
    }
}

/// Every Claude Code session, kept across launches so a session can be
/// resumed (`claude --resume`) in its worktree. The terminals live here, not
/// in the windows, so closing a session's window leaves claude running.
///
/// Each session has a folder holding its brief, the hooks claude reports
/// through (they write its state to a file, read here every second while
/// anything runs) and the script its terminal runs: clone or pull the
/// harness, clone the repo into its `projects/` if it isn't yet (unless the
/// harness is the code repo itself), add the worktree under `.worktrees/`,
/// copy the brief in, then start or resume claude.
@Observable
final class SessionStore {
    /// Switching tabs and finishing a session both have steps that can hang
    /// (starting a shell, removing a worktree, a harness commit) with
    /// nothing else to show for it; this traces them to Console.app.
    static let log = Logger(subsystem: "dev.andon.gannin", category: "Sessions")

    /// Where Gannin clones a harness that isn't checked out on this Mac yet,
    /// as a path (`~` allowed).
    static let workspaceKey = "sessionsWorkspace"
    static let defaultWorkspace = "~/Gannin"
    /// Run sessions on a server: the command that gets there, such as
    /// `ssh -t devbox`, with `{command}` where the rest goes (else at the
    /// end). Empty runs them on this Mac.
    static let connectKey = "sessionsConnect"

    static var connectCommand: String? {
        let command = (UserDefaults.standard.string(forKey: connectKey) ?? "").trimmingCharacters(in: .whitespaces)
        return command.isEmpty ? nil : command
    }

    /// A harness's checkout on this Mac, as set in the org's Settings.
    static func harnessPathKey(_ org: String, repo: String) -> String { "sessionsHarnessPath.\(org).\(repo)" }
    /// And on the server, which has no default: only you know that box.
    static func remoteHarnessPathKey(_ org: String, repo: String) -> String { "sessionsRemoteHarnessPath.\(org).\(repo)" }

    /// Checkouts set when an org had one harness become that harness's.
    static func migrateHarnessPaths(org: String, primary repo: String) {
        let defaults = UserDefaults.standard
        for (old, new) in [("sessionsHarnessPath.\(org)", harnessPathKey(org, repo: repo)), ("sessionsRemoteHarnessPath.\(org)", remoteHarnessPathKey(org, repo: repo))] {
            if let value = defaults.string(forKey: old), !value.isEmpty, (defaults.string(forKey: new) ?? "").isEmpty {
                defaults.set(value, forKey: new)
            }
            defaults.removeObject(forKey: old)
        }
    }

    /// The harness checkout on this Mac: the one set, else a checkout you
    /// already have, else `<workspace>/<name>` for Gannin to clone
    /// (`<org>-harness` for one called harness).
    static func localHarnessPath(org: String, repo: String) -> String {
        let saved = (UserDefaults.standard.string(forKey: harnessPathKey(org, repo: repo)) ?? "").trimmingCharacters(in: .whitespaces)
        if !saved.isEmpty { return saved }
        return existingCheckout(of: repo) ?? defaultHarnessPath(org: org, repo: repo)
    }

    static func defaultHarnessPath(org: String, repo: String) -> String {
        let workspace = UserDefaults.standard.string(forKey: workspaceKey).flatMap { $0.isEmpty ? nil : $0 } ?? defaultWorkspace
        let name = repo.split(separator: "/").last.map(String.init) ?? repo
        return workspace + "/" + (name == "harness" ? "\(org)-harness" : "\(org)-\(name)")
    }

    static func remoteHarnessPath(org: String, repo: String) -> String? {
        let path = (UserDefaults.standard.string(forKey: remoteHarnessPathKey(org, repo: repo)) ?? "").trimmingCharacters(in: .whitespaces)
        return path.isEmpty ? nil : path
    }

    /// Where new sessions in a harness run it: on the server when there's
    /// a Connect with command, else on this Mac. Nil when that's the
    /// server and its checkout hasn't been set.
    static func harnessPath(org: String, repo: String) -> String? {
        connectCommand == nil ? localHarnessPath(org: org, repo: repo) : remoteHarnessPath(org: org, repo: repo)
    }

    /// Why sessions can't start in the harness, if they can't.
    static func unavailable(org: String, harness: HarnessConfig?, what: String = "Sessions") -> String? {
        guard let harness else {
            return "\(what) run in the org's harness. Pick or create it in the org's Settings, under Harness."
        }
        if connectCommand != nil, remoteHarnessPath(org: org, repo: harness.repo) == nil {
            return "Sessions run on your server. Set where \(harness.repo) is checked out there in the org's Settings, under Harness."
        }
        return nil
    }

    /// A checkout of the repo in one of the usual places, found by its
    /// origin: `~/Code/<owner>/<name>`, and
    /// the like.
    static func existingCheckout(of repo: String) -> String? {
        let parts = repo.split(separator: "/").map(String.init)
        guard parts.count == 2 else { return nil }
        let (owner, name) = (parts[0], parts[1])
        let candidates = ["Code", "Developer", "Projects", "src", "code", "dev"]
            .flatMap { ["~/\($0)/\(owner)/\(name)", "~/\($0)/\(name)"] }
            + ["~/\(owner)/\(name)", "~/\(name)", defaultWorkspace + "/\(owner)/\(name)"]
        return candidates.first { LocalClones.isCheckout($0, of: repo) }
    }

    /// Whether Work on This asks before committing a session's brief and
    /// record to a harness; off once "Don't ask again" is ticked. Per
    /// harness (`owner/name`), as an org can have several.
    static func asksBeforeRecordingKey(repo: String) -> String { "sessionsRecordWithoutAsking.\(repo)" }

    /// A harness's "Don't ask again", else the one its owner had when it
    /// was per org.
    static func recordsWithoutAsking(repo: String) -> Bool {
        let defaults = UserDefaults.standard
        if let own = defaults.object(forKey: asksBeforeRecordingKey(repo: repo)) as? Bool { return own }
        return defaults.bool(forKey: "sessionsRecordWithoutAsking.\(repo.split(separator: "/").first.map(String.init) ?? repo)")
    }

    static func setRecordsWithoutAsking(_ value: Bool, repo: String) {
        UserDefaults.standard.set(value, forKey: asksBeforeRecordingKey(repo: repo))
    }

    /// Whether a run from the agent queue or a pin commits its session's
    /// brief and record to a harness (`owner/name`). On unless switched off.
    static func recordsQueuedSessionsKey(repo: String) -> String { "sessionsRecordQueued.\(repo)" }

    static func recordsQueuedSessions(repo: String) -> Bool {
        UserDefaults.standard.object(forKey: recordsQueuedSessionsKey(repo: repo)) as? Bool ?? true
    }

    static func setRecordsQueuedSessions(_ value: Bool, repo: String) {
        UserDefaults.standard.set(value, forKey: recordsQueuedSessionsKey(repo: repo))
    }

    /// The one window sessions open in, each a tab.
    static let windowID = "sessions"
    /// The open tabs, in order, kept across launches.
    static let tabsKey = "sessionsTabs"

    /// Every session's record, observed per session. Write one only through
    /// `put(_:for:)`, which keeps the ID indexes below in step.
    @ObservationIgnored let sessions = SessionRecords()
    /// The IDs of `sessions` by org, split on `archivedAt`, so a list of one
    /// kind doesn't scan every session.
    private(set) var activeIDs: [String: Set<UUID>] = [:]
    private(set) var archivedIDs: [String: Set<UUID>] = [:]
    /// The session each helper helps and each session's helpers, so tabs don't
    /// read every record. Observed per session: one session gaining a helper
    /// doesn't re-run another's tab.
    @ObservationIgnored private let parents = PerSession<UUID>()
    @ObservationIgnored private let helperSets = PerSession<Set<UUID>>()
    /// The reviews that aren't helpers, for grouping the tabs.
    private(set) var reviewIDs: Set<UUID> = []
    /// Sessions by what they're about, so a view of one PR or issue reads only
    /// its own: each issue's own sessions and its plans not yet ended by issue
    /// ID, and each PR's reviews by PR ID. Observed per ID.
    @ObservationIgnored private let issueSessions = PerKey<String, Set<UUID>>()
    @ObservationIgnored private let issuePlans = PerKey<String, Set<UUID>>()
    @ObservationIgnored private let pullRequestReviews = PerKey<String, Set<UUID>>()

    func parentID(of id: UUID) -> UUID? { parents[id] }
    func helperIDs(of id: UUID) -> Set<UUID> { helperSets[id] ?? [] }
    /// The sessions window's tabs, in order, and the one showing.
    private(set) var tabs: [UUID] = []
    var selectedTab: UUID? {
        didSet {
            guard selectedTab != oldValue else { return }
            Self.log.debug("selectedTab \(oldValue?.uuidString ?? "none", privacy: .public) -> \(self.selectedTab?.uuidString ?? "none", privacy: .public)")
            looked()
        }
    }
    /// Whether the sessions window is key, as it says, so the tab you're
    /// looking at isn't flagged.
    var windowIsKey = false {
        didSet { if windowIsKey != oldValue { looked() } }
    }
    /// Sessions that finished a turn or want an answer since you last looked
    /// at them, and since when: tabs marked, the Dock badge, a notification.
    /// Observed per session, so a tab's mark doesn't re-run for another's.
    @ObservationIgnored let attention = PerSession<Date>()

    /// How many open sessions are waiting on you.
    var waitingCount: Int {
        sessions.keys.filter { attention[$0] != nil }.count
    }
    /// Comments on a session's diff, not yet sent to claude.
    private(set) var drafts: [UUID: [DiffComment]] = [:]
    /// Each session's message box, kept here so its text survives the
    /// composer's view going away when the tab changes.
    @ObservationIgnored private var messageDrafts: [UUID: MessageDraft] = [:]

    func messageDraft(for id: UUID) -> MessageDraft {
        if let draft = messageDrafts[id] { return draft }
        let draft = MessageDraft()
        messageDrafts[id] = draft
        return draft
    }
    /// Review comments and checks already sent to a session's claude, by
    /// their URL, so they aren't offered again. For this launch only.
    private(set) var sent: [UUID: Set<String>] = [:]
    /// Attachments picked to go with the next prompt, by name, in the order
    /// picked (`SessionAttachments.swift`).
    var stagedAttachments: [UUID: [String]] = [:]
    /// Attachments still being copied to their box, as `<session>/<name>`.
    var uploadingAttachments: Set<String> = []
    /// Why an attachment didn't reach its box, by name.
    var attachmentErrors: [UUID: [String: String]] = [:]
    /// Why files dropped or pasted were left out, until the next try.
    var attachmentNotices: [UUID: String] = [:]
    /// What you've made of a review's findings, and comments of your own;
    /// kept with the session.
    var reviewDrafts: [UUID: ReviewDraft] = [:] {
        didSet {
            var changed = false
            for (id, draft) in reviewDrafts where sessions[id] != nil && sessions[id]?.reviewDraft != draft {
                amend(id) { $0.reviewDraft = draft }
                changed = true
            }
            if changed { save() }
        }
    }
    /// Each session's state, observed per session: a tab or composer showing
    /// one doesn't re-run when another's changes.
    @ObservationIgnored private let states = PerSession<SessionState>()
    /// A permission prompt's approval, sent but not yet confirmed: the
    /// tool's id just approved, so its card hides at once rather than
    /// waiting on the hook, and comes back if the state never leaves
    /// `needsYou` (`confirmApproval`). Observed per session, so approving in
    /// one doesn't re-run the views of another that is also at a prompt.
    @ObservationIgnored let optimisticApprovals = PerSession<String>()
    /// Sessions whose terminal showed a permission prompt on the last look.
    @ObservationIgnored private var promptSeen: Set<UUID> = []
    /// claude's permission mode in each session, as its terminal's footer
    /// (else its transcript) last showed it (`SessionMode.swift`).
    var modes: [UUID: ClaudeMode] = [:]
    /// Why a session's last switch between Attended and Unattended didn't
    /// land, shown by its control until the next one does.
    var modeNotes: [UUID: String] = [:]
    /// Sessions being switched between modes now.
    var switchingMode: Set<UUID> = []
    /// Boxes (`modeBox`) whose claude had no auto mode in its cycle, until
    /// claude next starts there.
    var autoUnavailableBoxes: Set<String> = []
    /// Bumped each time a session's hooks say claude edited a file or ran
    /// a command, so its Changes pane reads them again. Observed per session:
    /// one session's edit doesn't re-run another's tab.
    @ObservationIgnored private let changeCounts = PerSession<Int>()
    /// Why a session's last commit to the harness failed, to show on it.
    private(set) var recordErrors: [UUID: String] = [:]
    @ObservationIgnored var terminals: [UUID: SessionTerminal] = [:]
    /// Each session's Changes pane: which file is open and what's been read,
    /// kept here so switching tabs away and back doesn't lose either.
    @ObservationIgnored var changesPanes: [UUID: SessionChanges] = [:]
    /// Each Ask session's Files pane, kept for the same reason.
    @ObservationIgnored var filesPanes: [UUID: SessionFiles] = [:]
    @ObservationIgnored private var polling: Task<Void, Never>?
    /// Which loop `polling` is, so one replaced by `startPolling(wake:)` doesn't clear its successor.
    @ObservationIgnored private var pollGeneration = 0
    /// The last `changed` value each session's hook wrote.
    @ObservationIgnored private var lastChanged: [UUID: String] = [:]
    /// Each session's real context limit, from its statusLine: kept apart
    /// from `transcripts` so `store` can lay it back over `reader.summary`
    /// (whose own guess is a 200K default) whenever an async transcript
    /// read lands after the statusLine was read.
    @ObservationIgnored private var contextWindows: [UUID: Int] = [:]
    /// Server sessions whose hook files are being read over ssh now.
    @ObservationIgnored private var readingRemote: Set<UUID> = []
    @ObservationIgnored private var pollTick = 0
    /// Local sessions' folders, watched for their hooks' writes.
    @ObservationIgnored private var hookWatchers: [UUID: HookFileWatcher] = [:]
    /// Local sessions whose hook files are being read now, and those that
    /// changed again meanwhile.
    @ObservationIgnored private var readingHooks: Set<UUID> = []
    @ObservationIgnored private var rereadHooks: Set<UUID> = []
    /// Screen looks waiting out their delay, one per session.
    @ObservationIgnored private var screenScans: [UUID: Task<Void, Never>] = [:]
    /// A review being started for a PR, by its ID, so concurrent starts for
    /// the same PR (`startReview`) share one instead of making two.
    @ObservationIgnored var startingReviews: [String: Task<CodeSession, Never>] = [:]
    /// Stacks whose reviews are being started in order, by the first PR's ID
    /// (`startStackReviews`).
    @ObservationIgnored var stackReviewRuns: [String: Task<Void, Never>] = [:]
    /// What each session's transcript says, read while its terminal runs.
    /// Observed per session, so one session's turn doesn't re-run the views
    /// showing another's.
    @ObservationIgnored let transcripts = PerSession<SessionTranscript>()
    @ObservationIgnored var readers: [UUID: any TranscriptParsing] = [:]
    @ObservationIgnored var transcriptFiles: [UUID: URL] = [:]
    @ObservationIgnored var readingTranscript: Set<UUID> = []
    @ObservationIgnored private var transcriptWaiters: [UUID: [() -> Void]] = [:]
    /// Each session's PRs, watched in the background so failing checks and
    /// new reviews flag it like a question would.
    /// Observed per session, so a tab or pane showing one session's PRs doesn't
    /// re-run when another's checks change.
    @ObservationIgnored let pullRequestInfo = PerSession<[SessionPullRequest]>()
    /// Why a session's PRs couldn't be read. A read that works clears it, so
    /// `PerSession` ignoring an equal write keeps that from re-running the PRs
    /// pane each time.
    @ObservationIgnored let pullRequestErrors = PerSession<String>()
    /// The URLs of each session's PRs its branch search found last time,
    /// which needn't be looked up by URL as well.
    @ObservationIgnored var foundBySearch: [UUID: Set<URL>] = [:]
    /// When each session's PRs were last read, and the PR URLs it had then, so
    /// showing its tab again soon after doesn't read them again
    /// (`refreshPullRequests(_:unlessReadWithin:)`).
    @ObservationIgnored var lastPullRequestRead: [UUID: (urls: [URL], at: Date)] = [:]
    /// What each session's PRs looked like at the last full look, and when,
    /// for `sessionsDue` to compare the next cheap probe with.
    @ObservationIgnored var lastFullPullRequestLook: [UUID: (fingerprints: Set<String>, at: Date)] = [:]
    /// Why the last probe of the watched sessions' PRs failed, nil once one works.
    @ObservationIgnored var pullRequestProbeError: String?
    @ObservationIgnored var watchingPullRequests: Task<Void, Never>?
    /// GitHub, once signed in; set by the app.
    @ObservationIgnored var api: () -> GitHubAPI? = { nil }
    /// The signed-in login, so a session's own feedback on a PR it isn't
    /// the author of (reviewing someone else's) doesn't notify; set by the app.
    @ObservationIgnored var viewerLogin: () -> String? = { nil }
    /// Called once a review is on GitHub, with its PR and kind (`APPROVE`, `REQUEST_CHANGES`,
    /// `COMMENT`), so the workload drops the viewer from the PR's requested reviewers; set by the app.
    @ObservationIgnored var onReviewPosted: (PullRequestReference, String) -> Void = { _, _ in }
    /// Reviews being posted (`submitReview`), so a second post of the same one waits its turn
    /// and finds the first on GitHub instead of posting it twice.
    @ObservationIgnored var postingReviews: Set<UUID> = []
    /// Sessions a phone is finishing (`remoteFinish(_:as:)`). Removing worktrees takes a while,
    /// and a second finish meanwhile would remove them again under the first.
    @ObservationIgnored var remoteFinishing: Set<UUID> = []
    /// The PR as fetched for a phone's preview of posting (`reviewPostPlan`), so dismissing a
    /// finding rebuilds the preview without fetching again. Posting always fetches afresh.
    @ObservationIgnored var reviewPostFetches: [UUID: ReviewPostFetch] = [:]
    /// The extra pair reviewers turned on for a session's project; set by
    /// the app, from the user's own settings.
    @ObservationIgnored var extraReviewers: (CodeSession) -> [ExtraReviewer] = { _ in [] }
    /// Rounds of a workflow's local review in progress, by session
    /// (`LocalReviewSession.swift`).
    @ObservationIgnored var localRounds: [UUID: LocalRoundInProgress] = [:]
    /// Every `gate-requests` token read, by session, so a request is handled
    /// once however often its file is read again.
    @ObservationIgnored var localSeenTokens: [UUID: Set<String>] = [:]
    /// The requests read while a round was running or being looked up, by
    /// session, in the order they came. Each is handled when that round ends
    /// (`localReviewNext`): none is dropped unanswered.
    @ObservationIgnored var localQueued: [UUID: [LocalReviewGate.Request]] = [:]
    /// The commit a round's clear verdict is being written to `gate-clear` for,
    /// by session: Stop and Push Anyway wait it out (`SessionStore.cancelLocalReview`).
    @ObservationIgnored var localRecording: [UUID: String] = [:]
    /// What a Push Anyway has in flight, by session: a commit, or `elsewhere-`
    /// and a commit, so a second press doesn't write and tell the session again.
    /// Observed: the Local review section shows it and disables its buttons.
    var localOverriding: [UUID: Set<String>] = [:]
    /// The sessions with a request whose repository is being looked up and no
    /// round yet, which the Local review section shows with a Stop. Observed,
    /// unlike `localRounds`, which the view can't watch.
    var localResolving: Set<UUID> = []
    /// Told the text `sendPendingPrompt` is about to submit, which a test
    /// can't read from a terminal it hasn't got.
    @ObservationIgnored var pendingPromptSent: ((UUID, String) -> Void)?
    /// Names the repository a request's directory is in (git, off the main
    /// actor: `SessionStore.repositoryTop`); replaced in tests.
    @ObservationIgnored var localReviewTop: @Sendable (String) async -> SessionStore.RepositoryTop = { await SessionStore.repositoryTop(of: $0) }
    /// The harness as the user configured it (with its branch) for an org and
    /// repo, nil if it isn't configured; set by the app. A harness read from a
    /// branch other than the default has an index only under that branch.
    @ObservationIgnored var harnessSetup: (String, String) -> HarnessConfig? = { _, _ in nil }
    /// Told every session change as `update` makes it, once, with the session
    /// as it is after; a test's way to see what changed together.
    @ObservationIgnored var sessionChanged: ((UUID, CodeSession) -> Void)?
    /// How a round's scripts run; a test's own.
    @ObservationIgnored var localReviewRunner: LocalReviewRunner.Runner = LocalReviewRunner.onThisMac
    /// Runs a script that stops what a round started (`LocalReviewRunner.cancelScripts`).
    /// Blocks until the script is done; replaced in tests.
    @ObservationIgnored var localReviewCancel: @Sendable (String) -> Void = { _ = ScriptRunner.run($0, place: .local) }
    /// Writes a commit to `gate-clear` in a session's folder off the main
    /// actor: nil when it did, else why it couldn't. Replaced in tests.
    @ObservationIgnored var localReviewRecord: @Sendable (String, URL) async -> String? = { await SessionStore.record(clear: $0, in: $1) }
    /// Runs a script that stops what a round started and left running when
    /// Gannin died (`LocalReviewRunner.recoveryScript`). Replaced in tests.
    @ObservationIgnored var localReviewRecover: @Sendable (String) async -> Void = { script in
        await Task.detached { _ = ScriptRunner.run(script, place: .local) }.value
    }
    /// Stopping what rounds left running at the last launch, which a new
    /// round waits for before it starts.
    @ObservationIgnored var localRecovery: Task<Void, Never>?
    /// A project's agent workflows: the team's, from its harness's team
    /// data (with what's pending on top), and the user's own; set by the app.
    @ObservationIgnored var agentWorkflows: (String, HarnessConfig) -> WorkflowLibrary = { _, _ in WorkflowLibrary() }
    /// The user's own specialists in an org, by lower-cased reference; set
    /// by the app.
    @ObservationIgnored var personalSpecialists: (String) -> [String: HarnessSpecialist] = { _ in [:] }
    /// The budget is low or GitHub has refused: background PR checks wait.
    @ObservationIgnored var holdsOff: () -> Bool = { false }
    /// Gannin's view of an org as files (`OrgContext`), for an Ask session
    /// in a harness; set by the app, which has the stores.
    @ObservationIgnored var orgContext: (_ org: String, _ harness: String) -> [String: Data] = { _, _ in [:] }
    /// Reviews Gannin started or asked to look again by itself, until
    /// their result arrives (`AutoReview.swift`).
    @ObservationIgnored var automaticRuns: Set<UUID> = []
    /// When each automatic run was started, for counting it before its
    /// claude is running (`automaticReviewsRunning`).
    @ObservationIgnored var automaticStartedAt: [UUID: Date] = [:]
    /// What to tell claude once it has started (a review asked to look
    /// again while it wasn't running).
    @ObservationIgnored var pendingPrompts: [UUID: String] = [:]
    /// Why Review Now couldn't start a round, by working session, for its panel.
    var pairReviewProblems: [UUID: String] = [:]
    /// New PR feedback waiting for claude's turn to end, each part with the keys
    /// to mark sent once it's pasted. Dropped if claude exits first.
    @ObservationIgnored var pendingFeedback: [UUID: [(prompt: String, keys: [String])]] = [:]
    /// What happened on reviewed PRs, for the Inbox's catch-up.
    let activity = ReviewActivity()
    /// Routines and their runs, for naming and watching scheduled runs
    /// (`Routines/`); set by the app.
    @ObservationIgnored var routines: RoutineStore?
    /// Whether an automatic review of the org's PR may start now or waits
    /// for a review window (`ReviewGate`); set by the app.
    @ObservationIgnored var reviewGate: (String) -> ReviewGate.Decision = { _ in .start(limit: AutoReview.maxRunning) }
    /// Scheduled runs' sessions seen working since launch, so one waiting
    /// for its first prompt isn't taken for finished.
    @ObservationIgnored var routineSessionsWorked: Set<UUID> = []
    /// Scheduled runs being stopped at their limit.
    @ObservationIgnored var stoppingRoutineSessions: Set<UUID> = []
    /// Every session at once instead of a tab.
    var showingOverview = false
    /// New plans being set up, by their tab's ID: a tab of their own until
    /// Start Planning makes the session in its place. Not kept across
    /// launches.
    var planningDrafts: [UUID: PlanningDraft] = [:]
    /// What's been entered in New Quick Change tabs not showing, by tab.
    var quickChangeForms: [UUID: QuickChangeForm] = [:]
    /// How Start is going in New Quick Change tabs, by tab.
    var quickChangeProgress: [UUID: QuickChangeProgress] = [:]
    /// A second tab shown beside the selected one.
    var besideTab: UUID?
    /// The session whose tab is closing, asked first whether to wrap it up
    /// (`WrapUp.swift`).
    var wrappingUp: UUID?
    /// Each server's home folder, for paths an editor opens there.
    @ObservationIgnored var remoteHomes: [String: String] = [:]
    @ObservationIgnored var notificationCategories: [String: UNNotificationCategory] = [:]
    @ObservationIgnored private let harness: HarnessStore

    var harnessStore: HarnessStore { harness }

    @ObservationIgnored private let directory: URL
    @ObservationIgnored private let saveDelay: Duration
    @ObservationIgnored private let defaults: UserDefaults
    /// Writes `Sessions.json`, and removes the folders of sessions forgotten.
    @ObservationIgnored private let files: AsyncFileWriter

    init(harness: HarnessStore, directory: URL = SessionStore.baseDirectory, saveDelay: Duration = .milliseconds(500), defaults: UserDefaults = .standard) {
        self.harness = harness
        self.directory = directory
        files = AsyncFileWriter(directory: directory, fileURL: { _ in directory.appending(path: "Sessions.json") })
        self.saveDelay = saveDelay
        self.defaults = defaults
        // The tags of rounds that were running when Gannin last stopped, or
        // whose recovery was cut short by another stop, by session.
        var interruptedRounds: [(id: UUID, tags: [String])] = []
        if let data = try? Data(contentsOf: directory.appending(path: "Sessions.json")),
           let saved = try? JSONDecoder().decode([CodeSession].self, from: data) {
            for var session in saved {
                _ = session.pairing?.abandonRunningExtras("Gannin quit while it was running.")
                // Its round died with the app. The request it was started for
                // is still on disk, and the agent is waiting on the round's
                // message, so forgetting the token lets that request run again,
                // as the round it never finished.
                if session.localReview?.status == .running {
                    session.localReview?.interrupt()
                    session.localReview?.requestToken = nil
                }
                // The scripts of a round that was running may still be. Its tag
                // moves to `pendingRecovery`, where it stays until they have been
                // stopped: a second crash before then must not lose it.
                if var run = session.localReview, run.roundTag != nil || !run.pendingRecovery.isEmpty {
                    run.pendingRecovery += run.roundTag.map { [$0] } ?? []
                    run.roundTag = nil
                    session.localReview = run
                    interruptedRounds.append((session.id, run.pendingRecovery))
                }
                if !session.isRemote, !session.hasNoIssue, let worktree = Self.worktree(for: session), !FileManager.default.fileExists(atPath: worktree.path) {
                    session.branch = Self.branchName(session.issue)
                }
                put(session, for: session.id)
            }
        }
        for session in sessions.values { Self.noteFolder(of: session) }
        // What the local review owed an agent and hadn't sent (a round's
        // message, or that its round was stopped) when Gannin last stopped
        // stays in `LocalReviewRun.owed`; a ready claude is told it
        // (`owesLocalReview`).
        // What those rounds' scripts started may still be running (Gannin
        // crashed or was killed, so nothing stopped them): stop it before a
        // round runs the same commands again, and only then forget the tags.
        if !interruptedRounds.isEmpty {
            localRecovery = Task { [interruptedRounds] in
                let recover = self.localReviewRecover
                for (id, tags) in interruptedRounds {
                    for tag in tags {
                        await recover(LocalReviewRunner.recoveryScript(tagPrefix: tag))
                        self.update(id) { $0.localReview?.pendingRecovery.removeAll { $0 == tag } }
                    }
                }
            }
        }
        SandboxCredentials.removeStoredSubscriptionToken()
        noteSandboxedHarnesses()
        reviewDrafts = Dictionary(uniqueKeysWithValues: sessions.values.compactMap { session in session.reviewDraft.map { (session.id, $0) } })
        // A helper's tab, saved before helpers were shown in their
        // session's, is its session's.
        var saved: [UUID] = []
        for id in (defaults.stringArray(forKey: Self.tabsKey) ?? []).compactMap(UUID.init(uuidString:)) {
            guard sessions[id] != nil else { continue }
            let tab = tabOwner(id)
            if !saved.contains(tab) { saved.append(tab) }
        }
        tabs = saved.filter { !isReviewTab($0) } + saved.filter { isReviewTab($0) }
        selectedTab = tabs.first
        // A round claude had answered while an extra reviewer was still out
        // can finish now that the extra has been given up on.
        let ready = sessions.values.filter { $0.pairing?.phase == .reviewing && $0.pairing?.isRoundComplete == true }.map(\.id)
        if !ready.isEmpty {
            Task { for id in ready { finishRoundIfReady(id) } }
        }
    }

    // MARK: Tabs

    /// The tab a session shows in: a helper's is the session it helps, so
    /// the work and its review are one tab.
    func tabOwner(_ id: UUID) -> UUID {
        guard let parent = parentID(of: id), sessions.keys.contains(parent) else { return id }
        return parent
    }

    /// Whether the tab is a PR review's, not a helper's: a helper shows in
    /// its owner's tab, so it is in the owner's group. Drafts are work.
    func isReviewTab(_ tab: UUID) -> Bool {
        reviewIDs.contains(tabOwner(tab))
    }

    /// The latest result is posted, as comments, requested changes or an approval, so nothing is left for the reviewer to post.
    func awaitsAuthor(_ session: CodeSession) -> Bool {
        (reviewDrafts[session.id] ?? session.reviewDraft)?.postedLatest ?? false
    }

    /// The tabs as two groups, each in `tabs` order: everything that isn't a
    /// review, then reviews.
    var tabGroups: (work: [UUID], reviews: [UUID]) {
        (tabs.filter { !isReviewTab($0) }, tabs.filter { isReviewTab($0) })
    }

    /// The tabs in the order they are shown.
    var displayedTabs: [UUID] {
        let groups = tabGroups
        return groups.work + groups.reviews
    }

    /// Where a new tab goes: after `anchor` if that tab is in the new tab's
    /// group, else at the end of the group.
    private func insertionIndex(for tab: UUID, after anchor: UUID?) -> Int {
        let review = isReviewTab(tab)
        if let anchor, let index = tabs.firstIndex(of: anchor), isReviewTab(anchor) == review { return index + 1 }
        if let last = tabs.lastIndex(where: { isReviewTab($0) == review }) { return last + 1 }
        return review ? tabs.endIndex : 0
    }

    /// Shows the session, adding its tab after the one showing if it isn't
    /// open. A helper shows in its session's tab; a session's own id shows
    /// its reviewer instead when that is waiting for input (`opening`).
    func reveal(_ id: UUID) {
        guard sessions[id] != nil else { return }
        let tab = tabOwner(id)
        Self.log.debug("reveal \(id.uuidString, privacy: .public) tab=\(tab.uuidString, privacy: .public)")
        if !tabs.contains(tab) {
            tabs.insert(tab, at: insertionIndex(for: tab, after: selectedTab.map(tabOwner)))
            saveTabs()
        }
        selectedTab = id == tab ? opening(tab) : id
    }

    /// Adds the session's tab after `neighbour`'s (else at the end of its
    /// group) without showing it: a helper started in the background, whose
    /// tab is its session's.
    func addTab(_ id: UUID, after neighbour: UUID?) {
        guard sessions[id] != nil else { return }
        let tab = tabOwner(id)
        guard !tabs.contains(tab) else { return }
        tabs.insert(tab, at: insertionIndex(for: tab, after: neighbour))
        saveTabs()
    }

    /// Closes the tab; claude keeps running, as when a window closed.
    /// A new plan's tab, after the one showing, selected.
    @discardableResult
    func openDraft(_ draft: PlanningDraft) -> UUID {
        let id = UUID()
        planningDrafts[id] = draft
        tabs.insert(id, at: insertionIndex(for: id, after: selectedTab.map(tabOwner)))
        showingOverview = false
        selectedTab = id
        return id
    }

    /// The session started from a draft, in the draft's tab.
    func replaceDraft(_ draftID: UUID, with id: UUID) {
        planningDrafts[draftID] = nil
        quickChangeForms[draftID] = nil
        quickChangeProgress[draftID] = nil
        tabs.removeAll { $0 == id }
        if let index = tabs.firstIndex(of: draftID) {
            tabs[index] = id
        } else {
            tabs.insert(id, at: insertionIndex(for: id, after: selectedTab.map(tabOwner)))
        }
        selectedTab = id
        saveTabs()
    }

    func closeTab(_ id: UUID) {
        planningDrafts[id] = nil
        quickChangeForms[id] = nil
        quickChangeProgress[id] = nil
        guard let index = tabs.firstIndex(of: id) else {
            // A helper showing in its session's tab: back to the work.
            if selectedTab == id, let parent = sessions[id]?.parentID { selectedTab = parent }
            return
        }
        tabs.remove(at: index)
        if let selectedTab, tabOwner(selectedTab) == id {
            self.selectedTab = tabs.isEmpty ? nil : tabs[min(index, tabs.count - 1)]
        }
        saveTabs()
    }

    /// Names a session's tab, as it's listed everywhere; empty goes back
    /// to its own title. An Ask's name is its title.
    func renameTab(_ id: UUID, to name: String) {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        if sessions[id]?.isAsk == true {
            renameAsk(id, to: name)
        } else {
            update(id) { $0.name = name.isEmpty ? nil : name }
        }
    }

    func moveTab(_ id: UUID, to target: UUID) {
        guard id != target, isReviewTab(id) == isReviewTab(target),
              let from = tabs.firstIndex(of: id), let to = tabs.firstIndex(of: target) else { return }
        tabs.move(fromOffsets: [from], toOffset: to > from ? to + 1 : to)
        saveTabs()
    }

    /// The tab `offset` along from the one showing, in the order shown,
    /// wrapping round.
    func selectTab(offset: Int) {
        let shown = displayedTabs
        guard !shown.isEmpty else { return }
        let index = selectedTab.flatMap { shown.firstIndex(of: tabOwner($0)) } ?? 0
        selectedTab = opening(shown[((index + offset) % shown.count + shown.count) % shown.count])
    }

    /// What opening the tab shows: the tab's own session when it is waiting
    /// on a question or permission prompt, else its reviewer when that is,
    /// else the tab's own session.
    func opening(_ tab: UUID) -> UUID {
        opening(tab) { SessionQuestionCard.isAsking($0, in: self) }
    }

    func opening(_ tab: UUID, asking: (CodeSession) -> Bool) -> UUID {
        if let own = sessions[tab], asking(own) { return tab }
        return helpers(of: tab).first { $0.isReviewer && asking($0) }?.id ?? tab
    }

    private func saveTabs() {
        // Drafts aren't kept: they're gone at the next launch.
        defaults.set(tabs.filter { planningDrafts[$0] == nil }.map(\.uuidString), forKey: Self.tabsKey)
    }

    /// Every session of the org, archived or not, newest first.
    func sessions(for org: String) -> [CodeSession] {
        sessions(in: [activeIDs[org], archivedIDs[org]])
    }

    /// The org's sessions that aren't archived, newest first.
    func activeSessions(for org: String) -> [CodeSession] {
        sessions(in: [activeIDs[org]])
    }

    /// The org's archived sessions, newest first.
    func archivedSessions(for org: String) -> [CodeSession] {
        sessions(in: [archivedIDs[org]])
    }

    /// Every org's sessions that are neither archived nor helpers, in no order.
    var activeNonHelpers: [CodeSession] {
        activeIDs.values.joined().filter { parentID(of: $0) == nil }.compactMap { sessions[$0] }
    }

    private func sessions(in idSets: [Set<UUID>?]) -> [CodeSession] {
        idSets.flatMap { $0 ?? [] }.compactMap { sessions[$0] }.sorted { $0.createdAt > $1.createdAt }
    }

    /// Changes a session in place, without saving it.
    private func amend(_ id: UUID, _ change: (inout CodeSession) -> Void) {
        guard var session = sessions[id] else { return }
        change(&session)
        put(session, for: id)
    }

    /// Sets or removes (nil) the session kept under `id`, and keeps the ID
    /// indexes in step. An index is written only when it changes, as a write
    /// re-runs every view that read it.
    private func put(_ session: CodeSession?, for id: UUID) {
        let old = sessions[id]
        sessions.set(session, for: id)

        move(id, from: old?.parentID, to: session?.parentID, in: helperSets)
        parents[id] = session?.parentID
        move(id, from: old.flatMap(Self.ownIssueID), to: session.flatMap(Self.ownIssueID), in: issueSessions)
        move(id, from: old.flatMap(Self.plannedIssueID), to: session.flatMap(Self.plannedIssueID), in: issuePlans)
        move(id, from: old?.reviewOf?.id, to: session?.reviewOf?.id, in: pullRequestReviews)
        let isReview = session.map { $0.isPullRequestReview && !$0.isHelper } ?? false
        if reviewIDs.contains(id) != isReview {
            if isReview { reviewIDs.insert(id) } else { reviewIDs.remove(id) }
        }

        let oldKey = old.map { ($0.org, $0.archivedAt != nil) }
        let newKey = session.map { ($0.org, $0.archivedAt != nil) }
        guard oldKey?.0 != newKey?.0 || oldKey?.1 != newKey?.1 else { return }
        if let (org, archived) = oldKey {
            if archived { archivedIDs[org]?.remove(id) } else { activeIDs[org]?.remove(id) }
            if archivedIDs[org]?.isEmpty == true { archivedIDs[org] = nil }
            if activeIDs[org]?.isEmpty == true { activeIDs[org] = nil }
        }
        if let (org, archived) = newKey {
            if archived { archivedIDs[org, default: []].insert(id) } else { activeIDs[org, default: []].insert(id) }
        }
    }

    /// Moves `id` from one key's set to another's. An equal pair writes nothing.
    private func move<Key: Hashable>(_ id: UUID, from old: Key?, to new: Key?, in index: PerKey<Key, Set<UUID>>) {
        guard old != new else { return }
        if let old {
            let rest = (index[old] ?? []).subtracting([id])
            index[old] = rest.isEmpty ? nil : rest
        }
        if let new { index[new] = (index[new] ?? []).union([id]) }
    }

    /// The issue a session is the own session of: not a helper's, a review's
    /// or a plan's.
    private static func ownIssueID(_ session: CodeSession) -> String? {
        session.isHelper || session.isPullRequestReview || session.planning != nil ? nil : session.issue.id
    }

    /// The issue a plan that hasn't ended is about.
    private static func plannedIssueID(_ session: CodeSession) -> String? {
        session.archivedAt == nil ? session.planning?.issue?.id : nil
    }

    private func newest(of ids: Set<UUID>?) -> CodeSession? {
        (ids ?? []).compactMap { sessions[$0] }.max { $0.createdAt < $1.createdAt }
    }

    /// The issue's own session, not a helper's or a review's.
    func session(forIssue id: String) -> CodeSession? { newest(of: issueSessions[id]) }

    /// The issue's planning session, unless it has ended.
    func planningSession(forIssue id: String) -> CodeSession? { newest(of: issuePlans[id]) }

    /// The review of a PR, by its node ID.
    func review(of pullRequestID: String) -> CodeSession? { newest(of: pullRequestReviews[pullRequestID]) }

    /// Every review of a PR, finished ones too.
    func reviews(of pullRequestID: String) -> [CodeSession] {
        (pullRequestReviews[pullRequestID] ?? []).compactMap { sessions[$0] }
    }

    /// Changes a session as kept, and saves.
    func update(_ id: UUID, _ change: (inout CodeSession) -> Void) {
        guard var session = sessions[id] else { return }
        change(&session)
        put(session, for: id)
        sessionChanged?(id, session)
        save()
    }

    /// Adds a session made elsewhere (a helper), and saves.
    func add(_ session: CodeSession) {
        var session = session
        if session.provider == nil { session.provider = Self.provider }
        Self.noteFolder(of: session)
        put(session, for: session.id)
        noteSandboxedHarnesses()
        saveNow()
    }

    func helpers(of id: UUID) -> [CodeSession] {
        helperIDs(of: id).compactMap { sessions[$0] }.sorted { $0.createdAt < $1.createdAt }
    }

    func state(_ id: UUID) -> SessionState { states[id] ?? .stopped }

    /// The issue's session, made in the harness checkout at `harnessPath` if
    /// it has none, with its brief written afresh from what Gannin knows now.
    /// A new one runs the coding workflow routed for `subject`, or
    /// `workflow` when one was picked.
    func start(_ issue: IssueReference, harness: HarnessConfig, harnessPath: String, instructions: String? = nil, placement: SandboxPlacement = .host(nil),
               subject: WorkflowSubject? = nil, workflow: AgentWorkflow? = nil, brief: (CodeSession) -> String) -> CodeSession {
        let session = session(forIssue: issue.id) ?? {
            let id = UUID()
            var made = CodeSession(
                id: id, issue: issue, repo: harness.repo, branch: Self.branchName(issue), createdAt: .now,
                connect: Self.connectCommand, harnessRepo: harness.repo, harnessPath: harnessPath, instructions: instructions,
                sandbox: placement.isSandboxed ? SandboxPlacement.containerName(for: id) : nil, hostReason: placement.reason
            )
            self.applyWorkflow(.work, to: &made, org: issue.org, setup: harness, subject: subject ?? WorkflowSubject(repo: issue.repo), workflow: workflow)
            return made
        }()
        put(session, for: session.id)
        noteSandboxedHarnesses()
        saveNow()
        let directory = Self.directory(for: session.id)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try? Data(brief(session).utf8).write(to: directory.appending(path: "brief.md"))
        return session
    }

    // MARK: In the harness

    /// `sessions/<repo>-<number>`, by the issue's repo, whose number it is.
    static func harnessFolder(for issue: IssueReference) -> String {
        let name = issue.repo.split(separator: "/").last.map(String.init) ?? issue.repo
        return "sessions/\(name)-\(issue.number)"
    }

    /// The session's folder there: its issue's, or for a quick change with
    /// none, `sessions/quick-<slug>`.
    static func harnessFolder(for session: CodeSession) -> String {
        session.hasNoIssue ? "sessions/\(session.branch)" : harnessFolder(for: session.issue)
    }

    /// Commits the session's brief and `session.json` to the harness's
    /// default branch, so its checkout on any box has them. Confirmed by the
    /// caller. The session keeps where they went, so its PR is added later
    /// and a server session reads its brief from the harness.
    func record(_ id: UUID, startedBy: String?) async {
        guard let session = sessions[id], let repo = session.harnessRepo else { return }
        let folder = Self.harnessFolder(for: session)
        let brief = (try? String(contentsOf: Self.directory(for: id).appending(path: "brief.md"), encoding: .utf8)) ?? ""
        let record = SessionRecord(
            issue: session.hasNoIssue ? nil : session.issue.reference, title: session.issue.title, url: session.issue.url,
            repos: session.hasNoIssue ? [session.issue.repo] : session.isInHarness ? [] : [session.repo], branch: session.branch, startedBy: startedBy, startedAt: session.createdAt,
            box: session.connect ?? (Host.current().localizedName ?? "Mac"), pullRequests: session.pullRequests
        )
        do {
            try await harness.commit(org: session.org, setup: HarnessConfig(repo: repo), refreshing: false) { _ in
                HarnessChange(
                    message: session.hasNoIssue
                        ? "Gannin: quick change in \(session.issue.repo)\n\n\(session.issue.title), on \(session.branch)."
                        : "Gannin: session on \(session.issue.reference)\n\n\(session.issue.title), on \(session.branch).",
                    files: ["\(folder)/brief.md": brief, "\(folder)/session.json": record.json]
                )
            }
            amend(id) { $0.harnessFolder = folder }
            recordErrors[id] = nil
            saveNow()
        } catch {
            recordErrors[id] = error.localizedDescription
        }
    }

    /// Adds the PR claude opened to the session's `session.json`, on top of
    /// whatever the harness has now.
    private func recordPullRequest(_ url: URL, for id: UUID) {
        guard let session = sessions[id], let repo = session.harnessRepo, let folder = session.harnessFolder else { return }
        let setup = HarnessConfig(repo: repo)
        let path = "\(folder)/session.json"
        Task {
            do {
                try await harness.commit(org: session.org, setup: setup, refreshing: false) { head in
                    let text = try await self.harness.files(setup: setup, at: head, paths: [path])[path] ?? nil
                    guard let text, var record = try? SessionRecord.decoder.decode(SessionRecord.self, from: Data(text.utf8)) else { return nil }
                    guard !record.pullRequests.contains(url) else { return nil }
                    record.pullRequests.append(url)
                    return HarnessChange(message: "Gannin: \(session.longReference) has a pull request\n\n\(url.absoluteString)", files: [path: record.json])
                }
                recordErrors[id] = nil
            } catch {
                recordErrors[id] = error.localizedDescription
            }
        }
    }

    // MARK: Terminals

    /// The view the session's terminal draws in, launching it if nothing is
    /// running. Call from an event or `onAppear`, not from a view's body.
    func open(_ session: CodeSession) -> NSView {
        let terminal = terminals[session.id] ?? SessionTerminal { [weak self] in
            self?.terminated(session.id)
        } onSignal: { [weak self] signal in
            self?.received(signal, for: session.id)
        }
        terminal.onOutput = { [weak self] in self?.screenChanged(session.id) }
        terminals[session.id] = terminal
        // Not while one is on its way (a sandbox's stop or secrets first).
        if !terminal.isRunning, !launching.contains(session.id) {
            Self.log.debug("open \(session.id.uuidString, privacy: .public): not running, launching")
            launch(session, in: terminal)
        }
        return terminal.container
    }

    /// The session's terminal, if it has been opened since launch.
    func terminal(_ id: UUID) -> SessionTerminal? { terminals[id] }

    /// A font picked after some terminals were already running (Settings >
    /// General): pushed onto each so it takes hold without relaunching.
    func applyEditorFont(_ font: NSFont) {
        for terminal in terminals.values { terminal.applyFont(font) }
    }

    /// The session's Changes pane, created the first time it's shown. Call
    /// from an event or `onAppear`, not from a view's body.
    func changes(for session: CodeSession) -> SessionChanges {
        if let existing = changesPanes[session.id] { return existing }
        let changes = SessionChanges()
        changesPanes[session.id] = changes
        return changes
    }

    /// An Ask session's Files pane, created the first time it's shown.
    func files(for session: CodeSession) -> SessionFiles {
        if let existing = filesPanes[session.id] { return existing }
        let files = SessionFiles()
        filesPanes[session.id] = files
        return files
    }

    func isRunning(_ id: UUID) -> Bool { terminals[id]?.isRunning == true }

    /// Sessions with a terminal running, which quitting would end.
    var running: [CodeSession] {
        terminals.filter(\.value.isRunning).compactMap { sessions[$0.key] }.sorted { $0.createdAt < $1.createdAt }
    }

    /// Ends claude and the shell it runs in, and stops a local review round
    /// under way, which nothing is left to answer. The worktree stays. The
    /// agent was told to wait for that round's message, so it is told the round
    /// was stopped when it next starts, not left waiting. The note is kept with
    /// the session (`LocalReviewRun.owedMessage`), so quitting before that
    /// start doesn't lose it.
    func end(_ id: UUID) {
        let stopped = cancelLocalReview(id, notify: false)
        terminals[id]?.terminate()
        if let stopped {
            queueLocalReview("Gannin stopped its local review of \(stopped.prefix(7)) when this session ended. Push again to have it checked.", for: id)
        }
    }

    /// Ends the shell left after claude exited and starts claude again,
    /// resuming its conversation.
    func restart(_ session: CodeSession) {
        terminals[session.id]?.terminate()
        _ = open(session)
    }

    /// Ends the session and forgets it. The clone and worktree stay on disk.
    func remove(_ id: UUID) {
        // A run's lead going ends the run, so its helpers going below don't
        // start more; a step's helper going marks its step, while it still
        // says whose it is.
        if sessions[id]?.reviewRun.map({ $0.finishedAt == nil }) ?? false {
            update(id) { $0.reviewRun?.finishedAt = .now }
        }
        if sessions[id]?.reviewStep != nil { stepClosed(id) }
        // Helpers work in its folder, so they go with it.
        for helper in helpers(of: id) { remove(helper.id) }
        // A helper showing in its session's tab goes back to the work.
        if let parent = sessions[id]?.parentID {
            if selectedTab == id { selectedTab = parent }
            if besideTab == id { besideTab = parent }
        }
        if let session = sessions[id] {
            cancelRunningExtras(of: session.pairing)
            cancelLocalReview(session.id, notify: false)
            cancelRunSteps(of: session)
            deleteSandbox(of: session)
            deleteAttachmentsOnBox((session.attachments ?? []).map(\.name), of: session)
        }
        changesPanes[id] = nil
        filesPanes[id] = nil
        localSeenTokens[id] = nil
        localQueued[id] = nil
        unflag(id)
        put(nil, for: id)
        // After the session is gone, so ending the terminal doesn't stop the
        // sandbox `deleteSandbox` is deleting (`stopSandboxIfIdle` needs it).
        terminals[id]?.terminate()
        terminals[id] = nil
        unwatchHooks(id)
        noteSandboxedHarnesses()
        states[id] = nil
        drafts[id] = nil
        messageDrafts[id] = nil
        stagedAttachments[id] = nil
        attachmentErrors[id] = nil
        attachmentNotices[id] = nil
        sandboxStatus[id] = nil
        transcripts[id] = nil
        readers[id] = nil
        contextWindows[id] = nil
        transcriptFiles[id] = nil
        pullRequestInfo[id] = nil
        lastPullRequestRead[id] = nil
        reviewPostFetches[id] = nil
        // A Design and Refine page and its web content process.
        RefinePages.forget(id)
        if besideTab == id { besideTab = nil }
        closeTab(id)
        saveNow()
        // Queued behind the save above, so a kill before the folder goes
        // leaves a folder nothing refers to, never a session without one.
        files.removeFolder(Self.directory(for: id))
    }

    /// The `settings.json` text a session started on this Mac gets, `directory`
    /// being its folder as a shell expression. The gate's hook goes in only for
    /// a session that wants the gate, and the session keeps whether it did
    /// (`gateInstalled`): `gatesPushes` reads that, so a session started
    /// without the hook (a routine's, handed back to you while claude runs)
    /// isn't treated as gated.
    func localSettings(for session: CodeSession, directory local: String, rules: SessionRules) -> String {
        let gated = wantsGate(session)
        if session.gateInstalled != gated { update(session.id) { $0.gateInstalled = gated } }
        // A sandbox's statusLine can't run the user's own command, which is on the Mac.
        return session.agent.settings(directory: local, isRemote: session.isSandboxed, allowing: Self.allowedCommands(session), rules: rules.hookCommand(directory: local, branch: session.branch), sandboxed: session.isSandboxed, concise: session.isReviewer, remoteControl: !session.isReviewer, gate: gated ? LocalReviewGate.hookCommand(directory: local) : nil)
    }

    func launch(_ session: CodeSession, in terminal: SessionTerminal) {
        let launchCalledAt = Date.now
        Self.log.info("launch \(session.id.uuidString, privacy: .public) called")
        let directory = Self.directory(for: session.id)
        let fm = FileManager.default
        try? fm.createDirectory(at: directory, withIntermediateDirectories: true)
        try? Data(SessionState.starting.rawValue.utf8).write(to: directory.appending(path: "state"))
        setState(.starting, for: session.id)
        // An issue's session from before sandboxing was on says why it isn't in one.
        if SandboxCredentials.isEnabled, !session.isSandboxed, session.hostReason == nil, !session.isHelper,
           !session.isPullRequestReview, session.planning == nil, session.ask == nil, session.refine == nil, session.isInHarness {
            update(session.id) { $0.hostReason = SandboxPlacement.startedBefore }
        }
        // A new claude there may have auto mode after all.
        autoUnavailableBoxes.remove(modeBox(session.id))
        askToNotify()
        // Fresh org data on every start and resume, which the script copies
        // into its folder.
        if session.isAsk { writeAskContext(session) }

        // What the login shell runs: the script here, or the Connect with
        // command carrying it to the server.
        let command: String
        // Read on every start and resume, so a changed rule applies from
        // the next one.
        let rules = SessionRules.current
        /// A sandbox on a server gets its credentials over ssh before the
        /// terminal starts; none found there removes any left from before.
        var remoteSecrets: (runner: Shell.Runner, directory: String, org: String)?
        /// A sandbox on this Mac gets its credentials written to the file
        /// before the terminal starts; none found removes any left from before.
        var localSecrets: (org: String, file: URL)?
        /// A quick change's screenshots, sent to a server the same way.
        var remoteAttachments: (runner: Shell.Runner, directory: String, files: [URL])?
        if let connect = session.connect {
            let remoteDirectory = Self.remoteDirectory(for: session)
            // A brief in the harness comes with its pull; only one that
            // isn't travels in the command.
            let brief = session.harnessFolder == nil ? (try? String(contentsOf: directory.appending(path: "brief.md"), encoding: .utf8)) ?? "" : nil
            let remote = SessionScript.remoteCommand(
                directory: remoteDirectory,
                script: SessionScript.start(session, root: SessionScript.shellPath(session.harnessPath ?? session.remoteWorkspace ?? Self.defaultWorkspace), directory: remoteDirectory),
                brief: brief,
                settings: session.agent.settings(directory: remoteDirectory, isRemote: true, allowing: Self.allowedCommands(session), rules: rules.hookCommand(directory: remoteDirectory, branch: session.branch), sandboxed: session.isSandboxed, concise: session.isReviewer, remoteControl: !session.isReviewer, gate: nil),
                files: session.agent.hookScripts.merging(session.isSandboxed ? ["inner.sh": SandboxLaunch.innerScript(session)] : [:]) { $1 }
            )
            command = SessionScript.connecting(connect, to: remote)
            if let names = session.quickChange?.attachments, !names.isEmpty, let arguments = Shell.sshArguments(connect) {
                let folder = directory.appending(path: Self.attachmentsFolder, directoryHint: .isDirectory)
                remoteAttachments = (.ssh(arguments), remoteDirectory, names.map { folder.appending(path: $0) })
            }
            if session.isSandboxed, let arguments = Shell.sshArguments(connect) {
                remoteSecrets = (.ssh(arguments), remoteDirectory, session.org)
            }
        } else {
            let root = session.harnessPath.map(Self.expanded) ?? Self.workspaceRoot
            // The harness is cloned into it, when it isn't there yet.
            try? fm.createDirectory(at: session.harnessPath == nil ? root : root.deletingLastPathComponent(), withIntermediateDirectories: true)
            // A sandbox mounts the folder at its real path, which the hooks
            // write to from inside.
            let real = session.isSandboxed ? URL(filePath: SandboxGitGuard.realPath(directory.path), directoryHint: .isDirectory) : directory
            let local = SessionScript.quoted(real.path)
            if session.isSandboxed {
                prepareSandbox(session, directory: real)
                localSecrets = (session.org, real.appending(path: "secrets.env"))
            }
            try? Data(localSettings(for: session, directory: local, rules: rules).utf8).write(to: directory.appending(path: "settings.json"))
            for (name, text) in session.agent.hookScripts {
                // Atomic, so a hook never runs a half-written script.
                try? Data(text.utf8).write(to: directory.appending(path: name), options: .atomic)
            }
            let script = directory.appending(path: "start.sh")
            try? Data(SessionScript.start(session, root: SessionScript.quoted(root.path), directory: local).utf8).write(to: script)
            command = "bash \(SessionScript.quoted(script.path))"
        }

        var environment = ProcessInfo.processInfo.environment
        environment["TERM"] = "xterm-256color"
        environment["COLORTERM"] = "truecolor"
        environment["LANG"] = environment["LANG"] ?? "en_US.UTF-8"
        // Gannin started from inside a Claude Code session (a build and run,
        // say) inherits its markers, and claude then won't save transcripts,
        // so there'd be nothing to resume.
        for key in environment.keys where key == "CLAUDECODE" || key.hasPrefix("CLAUDE_CODE_") {
            environment[key] = nil
        }
        // Your login, interactive shell, so the PATH, ssh config and tools
        // are yours.
        let shell = environment["SHELL"].flatMap { $0.isEmpty ? nil : $0 } ?? "/bin/zsh"
        let id = session.id
        let start = { [weak self] in
            self?.launching.remove(id)
            terminal.launch(
                executable: shell,
                args: ["-l", "-i", "-c", command],
                environment: environment.map { "\($0.key)=\($0.value)" },
                directory: session.isRemote || session.harnessPath != nil ? FileManager.default.homeDirectoryForCurrentUser.path : Self.workspaceRoot.path
            )
            self?.watchHooks(id)
            // Files already on disk raise no event, and the poll may be asleep.
            self?.refreshLocal(id)
            self?.startPolling(wake: session.isRemote || session.isSandboxed)
            Self.log.info("launch \(id.uuidString, privacy: .public) shell started, \(Date.now.timeIntervalSince(launchCalledAt), format: .fixed(precision: 2), privacy: .public)s after launch() was called")
        }
        // A stop of its sandbox still on its way would land after the start
        // script found it running: wait for it, so the script starts afresh.
        let stopping = session.sandbox.flatMap { stoppingSandboxes[$0] }
        guard remoteSecrets != nil || localSecrets != nil || remoteAttachments != nil || stopping != nil else { return start() }
        launching.insert(id)
        var waitingOn: [String] = []
        if stopping != nil { waitingOn.append("sandbox stop") }
        if localSecrets != nil { waitingOn.append("local secrets") }
        if remoteSecrets != nil { waitingOn.append("remote secrets") }
        if remoteAttachments != nil { waitingOn.append("remote attachments") }
        Self.log.debug("launch \(id.uuidString, privacy: .public) waiting on \(waitingOn.joined(separator: ", "), privacy: .public) before starting")
        Task {
            await stopping?.value
            if let localSecrets {
                let credentials = await Self.loadCredentials(org: localSecrets.org)
                if let credentials {
                    try? SandboxLaunch.writeSecrets(SandboxLaunch.secretsFile(credentials), to: localSecrets.file)
                } else {
                    try? FileManager.default.removeItem(at: localSecrets.file)
                }
            }
            if let remoteSecrets {
                // Over the shared connection, on standard input, so no secret
                // is on a command line on either box. The start script says
                // if they didn't arrive.
                let text = await Self.loadCredentials(org: remoteSecrets.org).map(SandboxLaunch.secretsFile)
                let script = SandboxLaunch.remoteSecretsScript(directory: remoteSecrets.directory, writing: text != nil)
                let input = text.map { Data($0.utf8) }
                let result = await Task.detached { Shell.run(script, remoteSecrets.runner, input: input) }.value
                Self.log.debug("launch \(id.uuidString, privacy: .public) sent remote secrets, ok=\(result.ok, privacy: .public)")
            }
            if let remoteAttachments {
                // Those not there yet, one file a call, on standard input.
                // The start script warns about any that didn't arrive.
                let listing = Self.remoteAttachmentListScript(directory: remoteAttachments.directory)
                let present = await Task.detached { Shell.run(listing, remoteAttachments.runner) }.value
                let there = Set(present.output.split(separator: "\n").map(String.init))
                for file in remoteAttachments.files where !there.contains(file.lastPathComponent) {
                    guard let data = try? Data(contentsOf: file) else { continue }
                    let script = Self.remoteAttachmentScript(directory: remoteAttachments.directory, name: file.lastPathComponent)
                    _ = await Task.detached { Shell.run(script, remoteAttachments.runner, input: data) }.value
                }
                Self.log.debug("launch \(id.uuidString, privacy: .public) sent \(remoteAttachments.files.count, privacy: .public) remote attachments")
            }
            Self.log.debug("launch \(id.uuidString, privacy: .public) done waiting, \(Date.now.timeIntervalSince(launchCalledAt), format: .fixed(precision: 2), privacy: .public)s after launch() was called")
            start()
        }
    }

    /// Lists a quick change's screenshots already in its session's folder on
    /// a server, one name a line.
    static func remoteAttachmentListScript(directory: String) -> String {
        "d=\(directory)\nls -1 \"$d/\(attachmentsFolder)\" 2>/dev/null || true"
    }

    /// Writes one of a quick change's screenshots, from standard input, into
    /// its session's folder on a server: to a part file first, so one cut
    /// short isn't taken as there next time.
    static func remoteAttachmentScript(directory: String, name: String) -> String {
        let file = "\"$d/\(attachmentsFolder)\"/" + SessionScript.quoted(name)
        let part = "\"$d/\(attachmentsFolder)\"/" + SessionScript.quoted(".\(name).part")
        return "d=\(directory)\nmkdir -p \"$d/\(attachmentsFolder)\" && cat > \(part) && mv \(part) \(file)"
    }

    /// Sessions whose terminal is about to start, once a stop or their
    /// secrets are done: not launched again meanwhile.
    private var launching: Set<UUID> = []

    /// Sandboxes being stopped, by name, for a start to wait on.
    private var stoppingSandboxes: [String: Task<Void, Never>] = [:]

    /// The script a sandboxed session on this Mac runs inside. Its credentials
    /// (`secrets.env`, removed inside once read; without them the start
    /// script says what's missing) are written by `launch` before the
    /// terminal starts.
    private func prepareSandbox(_ session: CodeSession, directory: URL) {
        try? Data(SandboxLaunch.innerScript(session).utf8).write(to: directory.appending(path: "inner.sh"))
    }

    /// A sandbox's credentials for the org, or nil when any is missing.
    private static func loadCredentials(org: String) async -> SandboxLaunch.Credentials? {
        try? await SandboxLaunch.credentials(org: org).get()
    }

    /// What a session's claude runs without asking: the pair review's script,
    /// unless the session has none (`CodeSession.gateReplacesPairReview`).
    private static func allowedCommands(_ session: CodeSession) -> [String] {
        session.canPairReview && !session.gateReplacesPairReview ? [session.readyForReviewScript, "./" + session.readyForReviewScript] : []
    }

    func changeCount(_ id: UUID) -> Int { changeCounts[id] ?? 0 }

    func noteChange(for id: UUID) {
        changeCounts[id] = changeCount(id) + 1
    }

    // MARK: Attention

    /// Notify when a session needs you or has finished its turn.
    static let notifiesKey = "sessionsNotify"

    /// The session waiting on you longest.
    var nextWaiting: UUID? {
        sessions.keys
            .compactMap { id in attention[id].map { (id, $0) } }
            .min { $0.1 < $1.1 }?.0
    }

    private func setState(_ state: SessionState, for id: UUID) {
        let old = states[id]
        guard old != state else { return }
        states[id] = state
        // Feedback queued for a claude that's gone may be dealt with by the
        // time it's back; the PRs pane still offers it.
        if state == .exited || state == .stopped { pendingFeedback[id] = nil }
        // Its folder on the box is there once claude is: copy what couldn't
        // be copied before it was, or before a relaunch.
        if old == nil || old == .starting, [.working, .idle, .needsYou].contains(state) { retryAttachments(id) }
        if [.needsYou, .idle, .exited].contains(state), sessions[id] != nil {
            amend(id) { $0.lastActiveAt = .now }
            save()
        }
        switch state {
        case .needsYou:
            let asking = transcripts[id]?.question != nil
            flag(id, title: "Claude needs you", body: asking ? (transcripts[id]?.question?.items.first?.question ?? "") : "It's asking for permission to go on.", replies: true)
        case .idle where pendingPrompts[id] != nil || pendingFeedback[id] != nil || owesLocalReview(id):
            sendPendingPrompt(id)
            sendPendingFeedback(id)
        case .idle where old == .working:
            if let pr = sessions[id]?.reviewOf, readyForApproval(pr.id, whileBusy: true) != nil {
                noticeApproval(id)
            } else if !isQuietForPairReview(id) {
                // A finished turn always counts as waiting, except a review's:
                // that counts only once it has a result you haven't posted,
                // since a review that is still being looked at or already
                // posted needs nothing from you. Otherwise it's a
                // notification alone.
                let counts = sessions[id].map { session in
                    !session.isPullRequestReview
                        || (session.archivedAt == nil && !awaitsAuthor(session)
                            && currentReview(of: id) != nil)
                } ?? false
                flag(id, title: "Your turn", body: transcripts[id]?.lastReply.map { String($0.prefix(180)) } ?? "Claude has finished what it was doing.", replies: false, counts: counts)
            }
        case .working, .starting, .stopped:
            unflag(id)
        default:
            break
        }
    }

    /// Marks the session as waiting on you and, unless you're looking at
    /// it, notifies: with quick replies when claude is asking something.
    /// With `counts` false it only notifies, leaving the session out of the
    /// waiting count and the Dock badge.
    func flag(_ id: UUID, title: String, body: String, replies: Bool, counts: Bool = true) {
        // Already in front of you.
        if windowIsKey, selectedTab == id, NSApp.isActive { return }
        if counts {
            attention[id] = attention[id] ?? .now
            updateBadge()
        }
        guard UserDefaults.standard.object(forKey: Self.notifiesKey) as? Bool ?? true, let session = sessions[id] else { return }
        let content = UNMutableNotificationContent()
        content.title = title
        content.subtitle = "\(session.shortReference) \(session.title)"
        content.body = body
        content.sound = .default
        content.threadIdentifier = id.uuidString
        content.userInfo = ["session": id.uuidString]
        if replies {
            content.categoryIdentifier = registerReplies(for: id)
        }
        // One per session: a newer one replaces it.
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: id.uuidString, content: content, trigger: nil))
    }

    /// The quick replies a notification offers, as keys to send: the
    /// options of the question claude is asking, else a permission
    /// prompt's own choices and Deny. Categories are app-wide, so one per
    /// session; registered once the prompt's choices are there to read
    /// off the terminal (up to a second, as the card itself waits), so
    /// the notification doesn't offer a plain Allow when the real prompt
    /// has more useful choices.
    private func registerReplies(for id: UUID) -> String {
        let identifier = "session.\(id.uuidString)"
        Task {
            var tries = 0
            while transcripts[id]?.question == nil, permissionChoices(for: id).isEmpty, state(id) == .needsYou, tries < 6 {
                tries += 1
                try? await Task.sleep(for: .milliseconds(150))
            }
            let actions: [UNNotificationAction] = quickReplies(for: id).prefix(Self.maxQuickReplies).map { reply in
                UNNotificationAction(identifier: "keys:" + reply.keys, title: reply.title, options: reply.isDestructive ? [.destructive] : [])
            }
            notificationCategories[identifier] = UNNotificationCategory(identifier: identifier, actions: actions, intentIdentifiers: [])
            // Categories are app-wide: keep the review watch's.
            let ours = Set(notificationCategories.values)
            let center = UNUserNotificationCenter.current()
            let others = await center.notificationCategories().filter { !$0.identifier.hasPrefix("session.") }
            center.setNotificationCategories(others.union(ours))
        }
        return identifier
    }

    func unflag(_ id: UUID) {
        guard attention[id] != nil else { return }
        attention[id] = nil
        updateBadge()
        UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: [id.uuidString])
    }

    /// The tab showing in the key window has been seen.
    private func looked() {
        if windowIsKey, let selectedTab {
            unflag(selectedTab)
            activity.markSeen(session: selectedTab)
        }
    }

    private func updateBadge() {
        let count = waitingCount
        NSApp.dockTile.badgeLabel = count == 0 ? nil : "\(count)"
    }

    private static var askedToNotify = false

    private func askToNotify() {
        guard !Self.askedToNotify else { return }
        Self.askedToNotify = true
        Task { _ = try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) }
    }

    // MARK: Talking to claude

    /// Types the text into claude's prompt as a paste and submits it. Claude
    /// queues it if it's in the middle of something. False when the
    /// terminal isn't running.
    @discardableResult
    func submit(_ text: String, to id: UUID) -> Bool {
        guard let terminal = terminals[id], terminal.isRunning else { return false }
        terminal.submit(text)
        return true
    }

    func addDraft(_ comment: DiffComment, to id: UUID) {
        drafts[id, default: []].append(comment)
    }

    func removeDraft(_ comment: DiffComment.ID, from id: UUID) {
        drafts[id]?.removeAll { $0.id == comment }
    }

    func clearDrafts(_ id: UUID) {
        drafts[id] = nil
    }

    func markSent(_ keys: some Sequence<String>, for id: UUID) {
        sent[id, default: []].formUnion(keys)
    }

    /// Lets a key be sent again, as when a conflict comes back after being resolved, and drops it from what's queued.
    func forgetSent(_ keys: Set<String>, for id: UUID) {
        guard !keys.isEmpty else { return }
        sent[id]?.subtract(keys)
        // Nor is it still to be said if it was queued behind claude's turn.
        guard let queued = pendingFeedback[id] else { return }
        let kept = queued.filter { part in !part.keys.contains(where: keys.contains) }
        pendingFeedback[id] = kept.isEmpty ? nil : kept
    }

    /// What a hook sent through the terminal: `state:working`, `pr:<url>`,
    /// `changed`.
    private func received(_ signal: String, for id: UUID) {
        if signal == "changed" {
            noteChange(for: id)
        } else if signal.hasPrefix("state:"), let state = SessionState(rawValue: String(signal.dropFirst(6))) {
            setState(state, for: id)
        } else if signal.hasPrefix("pr:"),
                  let url = URL(string: String(signal.dropFirst(3))), url.scheme == "https" {
            opened(url, for: id)
        }
    }

    /// Claude's `gh pr create`, spotted by a hook.
    private func opened(_ url: URL, for id: UUID) {
        guard sessions[id]?.pullRequests.contains(url) == false else { return }
        amend(id) { $0.pullRequests.append(url) }
        saveNow()
        recordPullRequest(url, for: id)
        runStepsAfter(url, for: id)
    }

    private func terminated(_ id: UUID) {
        unwatchHooks(id)
        setState(.stopped, for: id)
        stepEnded(id)
        // An automatic review's slot may be free now.
        if automaticRuns.contains(id) { advanceWaitingRuns() }
        stopSandboxIfIdle(id)
    }

    // MARK: Sandboxes

    /// What each sandboxed session's start script last said of its sandbox
    /// (`starting`, `running`, `failed: <why>`), or `stopped` once Gannin
    /// stopped it (R14).
    var sandboxStatus: [UUID: String] = [:]

    /// Stops the session's sandbox once no session using it is running: the
    /// issue's own and its helpers share one (R12). Its folders stay, and
    /// opening the session again starts it afresh.
    private func stopSandboxIfIdle(_ id: UUID) {
        guard let session = sessions[id], let name = session.sandbox, let runner = Self.sandboxRunner(session) else { return }
        let sharing = sessions.values.filter { $0.sandbox == name }
        guard !sharing.contains(where: { isRunning($0.id) }) else { return }
        for other in sharing { sandboxStatus[other.id] = "stopped" }
        let script = SandboxLaunch.stopScript([name])
        stoppingSandboxes[name] = Task { [weak self] in
            _ = await Task.detached { Shell.run(script, runner) }.value
            self?.stoppingSandboxes[name] = nil
        }
    }

    /// Where a session's sandbox is: this Mac, or its server over ssh.
    private static func sandboxRunner(_ session: CodeSession) -> Shell.Runner? {
        guard let connect = session.connect else { return .local }
        return Shell.sshArguments(connect).map(Shell.Runner.ssh)
    }

    /// Every sandbox on this Mac with a session's terminal running, stopped
    /// as Gannin quits (R12). Waits, so they're down before it goes.
    func stopSandboxesForQuit() {
        // By box: this Mac, and each server over its shared connection.
        let running = sessions.values.filter { $0.isSandboxed && isRunning($0.id) }
        for group in Dictionary(grouping: running, by: { $0.connect ?? "" }).values {
            guard let first = group.first, let runner = Self.sandboxRunner(first) else { continue }
            _ = Shell.run(SandboxLaunch.stopScript(Set(group.compactMap(\.sandbox)).sorted()), runner)
        }
    }

    /// Deletes the issue's sandbox once the issue's session is forgotten
    /// (finished or removed); its folders are the Mac's and stay or go
    /// with the session.
    private func deleteSandbox(of session: CodeSession) {
        guard let name = session.sandbox, !session.isHelper, let runner = Self.sandboxRunner(session) else { return }
        let script = SandboxLaunch.deleteScript(name)
        Task.detached { _ = Shell.run(script, runner) }
    }

    // MARK: Hook state

    /// What a session's hooks last wrote, as read from its folder.
    private func apply(state: String?, pullRequest: String?, changed: String?, contextWindow: String?, reviewRequest: String? = nil, gateRequests: [String] = [], for id: UUID) {
        if let state = state.flatMap(SessionState.init(rawValue:)) {
            setState(state, for: id)
        }
        for token in (pullRequest ?? "").split(whereSeparator: \.isWhitespace) {
            if let url = URL(string: String(token)), url.scheme == "https" {
                opened(url, for: id)
            }
        }
        if let changed, !changed.isEmpty, lastChanged[id] != changed {
            // The first read only learns where it was.
            if lastChanged[id] != nil { noteChange(for: id) }
            lastChanged[id] = changed
        }
        if let reviewRequest, !reviewRequest.isEmpty {
            reviewRequestRead(reviewRequest, for: id)
        }
        for text in gateRequests where !text.isEmpty {
            localReviewRequestRead(text, for: id)
        }
        if let contextWindow, let limit = SessionTranscript.contextLimit(from: contextWindow) {
            contextWindows[id] = limit
            if var summary = transcripts[id], summary.contextLimit != limit {
                summary.contextLimit = limit
                transcripts[id] = summary
            }
        }
    }

    /// The most of a transcript read at once; a read that fills it may have
    /// more behind it.
    nonisolated private static let transcriptChunk = 4_000_000

    /// The server session's state, PR, last change, statusline and review
    /// request, one line each, then
    /// its transcript's size and whatever's been added to it since the last
    /// read: one call over the shared connection.
    private func readRemote(_ session: CodeSession) {
        guard !readingRemote.contains(session.id), let connect = session.connect,
              let arguments = Shell.sshArguments(connect) else { return }
        readingRemote.insert(session.id)
        let reader = readers[session.id] ?? session.agent.transcriptReader()
        let homes = session.agent.remoteTranscripts(for: session, sandboxDirectory: session.isSandboxed ? Self.remoteIssueDirectory(for: session) : nil)
        let script = "d=" + Self.remoteDirectory(for: session) + "\n"
            + #"printf '%s\n' "$(cat "$d/state" 2>/dev/null)" "$(tr '\n' ' ' < "$d/pr" 2>/dev/null)" "$(cat "$d/changed" 2>/dev/null)" "$(cat "$d/statusline" 2>/dev/null)" "$(head -n 1 "$d/review-request" 2>/dev/null)" "$(cat "$d/sandbox" 2>/dev/null)""# + "\n"
            + "f=$(ls " + homes + #" 2>/dev/null | head -n 1)"# + "\n"
            + #"if [ -n "$f" ]; then s=$(wc -c < "$f" | tr -d ' '); echo "$s"; [ "$s" -gt "# + "\(reader.offset)"
            + #" ] && tail -c +"# + "\(reader.offset + 1)" + #" "$f" | head -c "# + "\(Self.transcriptChunk)" + #"; else echo -1; fi; exit 0"#
        let id = session.id
        Task {
            let result = await Task.detached { () -> (Shell.Result, (any TranscriptParsing)?, Bool) in
                let result = Shell.run(script, .ssh(arguments))
                // After seven lines (state, PR, change, statusline, review
                // request, sandbox, size), the new bytes.
                var newlines = 0
                var index = result.data.startIndex
                while newlines < 7, let next = result.data[index...].firstIndex(of: 10) {
                    newlines += 1
                    index = result.data.index(after: next)
                }
                guard newlines == 7, result.data.count > index else { return (result, nil, false) }
                var reader = reader
                reader.consume(result.data[index...])
                return (result, reader, result.data[index...].count >= Self.transcriptChunk)
            }.value
            readingRemote.remove(id)
            // Ended while it was read: the terminal's end is the truth.
            guard result.0.ok, terminals[id]?.isRunning == true, sessions[id] != nil else { return }
            if let reader = result.1 { store(reader, for: id, moreToRead: result.2) }
            let lines = result.0.data.prefix(8192).split(separator: 10, maxSplits: 7, omittingEmptySubsequences: false)
                .prefix(6).map { String(decoding: $0, as: UTF8.self).trimmingCharacters(in: .whitespaces) }
            func line(_ index: Int) -> String? { index < lines.count && !lines[index].isEmpty ? lines[index] : nil }
            if let sandbox = line(5), sessions[id]?.isSandboxed == true, sandboxStatus[id] != sandbox { sandboxStatus[id] = sandbox }
            apply(state: line(0), pullRequest: line(1), changed: line(2), contextWindow: line(3), reviewRequest: line(4), for: id)
        }
    }

    /// Reads what's been added to a local session's transcript, off the
    /// main thread.
    private func readLocalTranscript(_ id: UUID, then done: (() -> Void)? = nil) {
        guard let session = sessions[id] else { return }
        guard !readingTranscript.contains(id) else {
            // Run once the read in flight lands, so a state change waiting on it isn't dropped.
            if let done { transcriptWaiters[id, default: []].append(done) }
            return
        }
        if transcriptFiles[id] == nil {
            // A sandbox's agent keeps its transcripts in the session's
            // config folder. Helpers share their issue's.
            let home = session.isSandboxed ? session.agent.sandbox.map { Self.directory(for: session.parentID ?? id).appending(path: "\($0.homeFolder)/projects", directoryHint: .isDirectory) } : nil
            transcriptFiles[id] = session.agent.transcript(for: session, home: home)
        }
        guard let file = transcriptFiles[id] else {
            done?()
            return
        }
        readingTranscript.insert(id)
        let reader = readers[id] ?? session.agent.transcriptReader()
        Task {
            let read = await Task.detached { () -> ((any TranscriptParsing), Bool)? in
                guard let handle = try? FileHandle(forReadingFrom: file) else { return nil }
                defer { try? handle.close() }
                try? handle.seek(toOffset: UInt64(reader.offset))
                guard let data = try? handle.read(upToCount: Self.transcriptChunk), !data.isEmpty else { return nil }
                var reader = reader
                reader.consume(data)
                return (reader, data.count >= Self.transcriptChunk)
            }.value
            readingTranscript.remove(id)
            if let (updated, moreToRead) = read, sessions[id] != nil { store(updated, for: id, moreToRead: moreToRead) }
            done?()
            for waiter in transcriptWaiters.removeValue(forKey: id) ?? [] { waiter() }
        }
    }

    /// `moreToRead`: the read filled its chunk, so the file goes on. A
    /// review result found part-way through a long transcript can be an
    /// earlier round's, so it's left until the last chunk: replacing the
    /// kept result with it and back would count as two new results.
    private func store(_ reader: any TranscriptParsing, for id: UUID, moreToRead: Bool) {
        readers[id] = reader
        var summary = reader.summary
        if let limit = contextWindows[id] { summary.contextLimit = limit }
        if transcripts[id] != summary { transcripts[id] = summary }
        // A step of a review workflow's run: its round goes to the run,
        // which makes the review once every step has finished.
        if let session = sessions[id], session.reviewStep != nil || (session.reviewRun.map { $0.finishedAt == nil } ?? false) {
            if !moreToRead, let review = reader.summary.review { stepResult(review, from: id) }
            pairRoundRead(id)
            return
        }
        if !moreToRead, let review = reader.summary.review { keepReview(review, for: id) }
        pairRoundRead(id)
    }

    /// The review to show and act on: the transcript's latest, else the kept
    /// one. A finished workflow run's lead transcript still holds the lead's
    /// own round, which would hide the merged result the run kept, so the
    /// kept result stands for it; a later review (Look Again) is not a round
    /// and wins.
    func currentReview(of id: UUID) -> SessionTranscript.ReviewResult? {
        let kept = sessions[id]?.reviewResult
        guard let live = transcripts[id]?.review else { return kept }
        if kept != nil, ReviewRunMerge.isRound(live, ofFinishedRunLedBy: id, in: sessions[id]?.reviewRun) { return kept }
        return live
    }

    /// A review's result is kept with it, for the history. A finished
    /// run's merged result isn't replaced by the lead's own round read
    /// again; only a later review (Look Again) replaces it.
    func keepReview(_ review: SessionTranscript.ReviewResult, for id: UUID) {
        guard sessions[id]?.isPullRequestReview == true, sessions[id]?.reviewResult != review,
              !ReviewRunMerge.isRound(review, ofFinishedRunLedBy: id, in: sessions[id]?.reviewRun) else { return }
        setReviewResult(review, for: id)
        save()
        reviewFinished(id)
    }

    /// Keeps `result` as the review's and stamps `ReviewDraft.resultAt`,
    /// unless it would post what the previous result did: bumping it then
    /// would show an already posted review as "Not Posted" again. Doesn't save.
    func setReviewResult(_ result: SessionTranscript.ReviewResult, for id: UUID) {
        let previous = sessions[id]?.reviewResult
        amend(id) { $0.reviewResult = result }
        if previous?.postsSame(as: result) ?? false { return }
        reviewDrafts[id, default: sessions[id]?.reviewDraft ?? ReviewDraft()].resultAt = .now
    }

    /// `wake` restarts a loop that's asleep, for a session that needs a
    /// shorter wait than the loop's last choice (a server's or a sandbox's).
    private func startPolling(wake: Bool = false) {
        if polling != nil {
            guard wake else { return }
            polling?.cancel()
        }
        pollGeneration += 1
        let generation = pollGeneration
        polling = Task { [weak self] in
            while !Task.isCancelled {
                guard let self, let wait = self.poll() else { break }
                try? await Task.sleep(for: wait)
            }
            // Not a loop that was replaced: its end mustn't clear the new one.
            if let self, self.pollGeneration == generation { self.polling = nil }
        }
    }

    /// Reads what events don't reach, and says how long to wait before the
    /// next time; nil once nothing runs. A server's hook files are read over
    /// the shared ssh connection every two seconds. A sandbox's folder is
    /// mounted from the Mac but isn't known to raise file events, so those
    /// are read every second, as they were. Other local sessions are read when
    /// their files change (`HookFileWatcher`), with this as the safety net.
    private func poll() -> Duration? {
        let running = terminals.filter(\.value.isRunning).compactMap { sessions[$0.key] }
        guard !running.isEmpty else { return nil }
        pollTick += 1
        let interval = running.contains { $0.isSandboxed } ? 1 : running.contains { $0.isRemote } ? 2 : 10
        for session in running {
            if session.isRemote {
                if interval > 1 || pollTick % 2 == 0 { readRemote(session) }
            } else if session.isSandboxed || pollTick % (10 / interval) == 0 {
                hookWatchers[session.id]?.attach()
                refreshLocal(session.id)
            }
        }
        return .seconds(interval)
    }

    private func watchHooks(_ id: UUID) {
        guard hookWatchers[id] == nil, sessions[id]?.isRemote == false else { return }
        let directory = Self.directory(for: id)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        hookWatchers[id] = HookFileWatcher(directory: directory) { [weak self] in self?.refreshLocal(id) }
    }

    private func unwatchHooks(_ id: UUID) {
        hookWatchers[id]?.cancel()
        hookWatchers[id] = nil
        screenScans[id]?.cancel()
        screenScans[id] = nil
        promptSeen.remove(id)
    }

    /// Reads a local session's hook files off the main actor, then applies
    /// them.
    private func refreshLocal(_ id: UUID) {
        // A server session's files are on the server (`readRemote`).
        guard terminals[id]?.isRunning == true, sessions[id]?.isRemote == false else { return }
        guard !readingHooks.contains(id) else {
            rereadHooks.insert(id)
            return
        }
        readingHooks.insert(id)
        let directory = Self.directory(for: id)
        Task {
            let files = await Task.detached { HookFiles.read(in: directory) }.value
            readingHooks.remove(id)
            // Written again while it was read: what was read may be stale.
            if rereadHooks.remove(id) != nil { return refreshLocal(id) }
            guard terminals[id]?.isRunning == true, let session = sessions[id] else { return }
            apply(files, to: session)
        }
    }

    func apply(_ files: HookFiles, to session: CodeSession) {
        let id = session.id
        var state = files.state
        // Not every prompt fires the Notification hook (a command that
        // also trips a working-directory block, say), so a session
        // that reads as working while the terminal asks is waiting.
        // Seen on two looks running (`scanScreen`), since the state file can
        // still read working for a moment after an answer while the old
        // prompt clears.
        if state == SessionState.working.rawValue, promptSeen.contains(id) {
            if optimisticApprovals[id] == nil, showsPermissionPrompt(id) {
                state = SessionState.needsYou.rawValue
            } else {
                promptSeen.remove(id)
            }
        }
        if session.isSandboxed, let sandbox = files.sandbox, sandboxStatus[id] != sandbox { sandboxStatus[id] = sandbox }
        if state == SessionState.needsYou.rawValue, states[id] != .needsYou {
            // What it's asking is in the transcript: read it first, so
            // the notification can offer the answers.
            readLocalTranscript(id) { [weak self] in
                self?.apply(state: state, pullRequest: files.pullRequest, changed: files.changed, contextWindow: files.statusLine, reviewRequest: files.reviewRequest, gateRequests: files.gateRequests, for: id)
            }
            return
        }
        readLocalTranscript(id)
        apply(state: state, pullRequest: files.pullRequest, changed: files.changed, contextWindow: files.statusLine, reviewRequest: files.reviewRequest, gateRequests: files.gateRequests, for: id)
    }

    /// The session's screen changed: look at it once a second at most, so a
    /// spinner doesn't make it a read per frame.
    private func screenChanged(_ id: UUID) {
        guard screenScans[id] == nil else { return }
        screenScans[id] = Task { [weak self] in
            try? await Task.sleep(for: .seconds(1))
            guard !Task.isCancelled, let self else { return }
            self.screenScans[id] = nil
            self.scanScreen(id)
        }
    }

    /// Reads the footer's mode and, for a session that reads as working,
    /// whether the terminal is asking permission.
    private func scanScreen(_ id: UUID) {
        guard terminals[id]?.isRunning == true, let session = sessions[id] else { return }
        refreshMode(id)
        // Also while needsYou: the state file can still read working, and
        // `apply` keeps it needsYou only while the prompt is seen.
        guard !session.isRemote, states[id] == .working || states[id] == .needsYou, optimisticApprovals[id] == nil, showsPermissionPrompt(id) else {
            // A needsYou that came from the screen goes once the prompt does:
            // the state file, still working while the approved command runs,
            // wins again at once.
            if promptSeen.remove(id) != nil, states[id] == .needsYou, !session.isRemote { refreshLocal(id) }
            return
        }
        if promptSeen.insert(id).inserted {
            // A prompt draws once and then the screen is still: look again
            // after the delay without waiting for output.
            screenChanged(id)
        } else {
            refreshLocal(id)
        }
    }

    // MARK: Places

    static var workspaceRoot: URL {
        expanded(UserDefaults.standard.string(forKey: workspaceKey).flatMap { $0.isEmpty ? nil : $0 } ?? defaultWorkspace)
    }

    /// A folder as a path to keep: under your home as `~/Code/x`.
    static func tildePath(_ url: URL) -> String {
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        return url.path.hasPrefix(home) ? "~" + url.path.dropFirst(home.count) : url.path
    }

    static func expanded(_ path: String) -> URL {
        URL(filePath: (path as NSString).expandingTildeInPath, directoryHint: .isDirectory)
    }

    /// Where the session's work is on its box, as a path there: in the
    /// harness, the issue's folder `<harness>/.worktrees/<branch>`, holding a
    /// worktree per repo; before that, one repo's worktree beside its clone,
    /// `<workspace>/<owner>/<name>.worktrees/<branch>`.
    static func worktreePath(for session: CodeSession) -> String {
        if let harness = session.harnessPath {
            return "\(harness)/.worktrees/\(session.branch)"
        }
        let workspace = session.remoteWorkspace ?? (UserDefaults.standard.string(forKey: workspaceKey).flatMap { $0.isEmpty ? nil : $0 } ?? defaultWorkspace)
        return "\(workspace)/\(session.repo).worktrees/\(session.branch)"
    }

    /// The worktree on this Mac; nil for a session on a server.
    static func worktree(for session: CodeSession) -> URL? {
        session.isRemote ? nil : expanded(worktreePath(for: session))
    }

    /// `123-short-title`, from the issue's number and title.
    static func branchName(_ issue: IssueReference) -> String {
        let words = String(issue.title.lowercased().map { $0.isASCII && ($0.isLetter || $0.isNumber) ? $0 : " " })
            .split(separator: " ")
        var slug = ""
        for word in words {
            let next = slug.isEmpty ? String(word) : "\(slug)-\(word)"
            if next.count > 40 { break }
            slug = next
        }
        return slug.isEmpty ? "issue-\(issue.number)" : "\(issue.number)-\(slug)"
    }

    /// Gannin's own folder, so the unsandboxed app doesn't write loose into
    /// the shared Application Support.
    private static var baseDirectory: URL {
        AppPaths.own
            .appending(path: "Sessions", directoryHint: .isDirectory)
    }

    static func directory(for id: UUID) -> URL {
        if let parent = sandboxHelperParents[id] {
            return directory(for: parent).appending(path: "helpers/\(id.uuidString)", directoryHint: .isDirectory)
        }
        return baseDirectory.appending(path: id.uuidString, directoryHint: .isDirectory)
    }

    /// Helpers sharing an issue's sandbox, by their issue's session: their
    /// folders are inside its folder, which the sandbox mounts.
    private(set) static var sandboxHelperParents: [UUID: UUID] = [:]

    /// The session's folder on its server, as a shell expression: a
    /// sandboxed helper's inside its issue's, as on this Mac.
    static func remoteDirectory(for session: CodeSession) -> String {
        let base = #""$HOME"/.gannin/sessions/"#
        if session.isSandboxed, let parent = session.parentID { return base + parent.uuidString + "/helpers/" + session.id.uuidString }
        return base + session.id.uuidString
    }

    /// The issue's own session folder on its server, which its sandbox mounts.
    static func remoteIssueDirectory(for session: CodeSession) -> String {
        #""$HOME"/.gannin/sessions/"# + (session.parentID ?? session.id).uuidString
    }

    /// Notes where a sandboxed helper's folder is, before it's first used.
    static func noteFolder(of session: CodeSession) {
        if session.isSandboxed, let parent = session.parentID { sandboxHelperParents[session.id] = parent }
    }

    /// Tells the git guard which harnesses here have sandboxed sessions.
    private func noteSandboxedHarnesses() {
        SandboxGitGuard.setRoots(sessions.values.filter { $0.isSandboxed && !$0.isRemote }.compactMap(\.harnessPath))
    }

    /// Saves every session shortly: calls close together (a poll updating
    /// several sessions, a review's rounds) share one write of the whole file.
    func save() {
        guard pendingSave == nil else { return }
        pendingSave = Task {
            try? await Task.sleep(for: saveDelay)
            guard !Task.isCancelled else { return }
            // Not `flushSave`: that waits for the disk.
            saveNow()
        }
    }

    /// Hands the file to the writer now, for a session added, removed or
    /// started: one a kill a moment later must not lose, as the relaunch
    /// script's `kill -9` can. The write lands within milliseconds, off the
    /// main actor; `flushSave` waits for it.
    func saveNow() {
        pendingSave?.cancel()
        pendingSave = nil
        writeSessions()
    }

    /// Hands over a save that is waiting, then blocks until the writer has
    /// written everything handed to it; at quit, so nothing is lost.
    func flushSave() {
        if pendingSave != nil { saveNow() }
        files.flush()
    }

    @ObservationIgnored private var pendingSave: Task<Void, Never>?

    /// Encodes here, as `CodeSession` is main-actor, and leaves the disk to
    /// the writer.
    private func writeSessions() {
        let ordered = sessions.values.sorted { $0.createdAt < $1.createdAt }
        guard let data = try? JSONEncoder().encode(ordered) else { return }
        files.save("Sessions") { data }
    }
}

/// A terminal view that says when its screen changes, so the store reads
/// the screen only then.
final class OutputReportingTerminalView: LocalProcessTerminalView {
    var onOutput: (() -> Void)?

    // SwiftTerm calls this on the main queue.
    nonisolated override func rangeChanged(source: TerminalView, startY: Int, endY: Int) {
        MainActor.assumeIsolated {
            super.rangeChanged(source: source, startY: startY, endY: endY)
            onOutput?()
        }
    }
}

/// One session's terminal: a container that stays put while the terminal
/// view inside it is replaced on each launch.
final class SessionTerminal: NSObject, LocalProcessTerminalViewDelegate {
    let container = NSView()
    /// Called on the main queue whenever the screen changes.
    var onOutput: (() -> Void)?
    private(set) var view: LocalProcessTerminalView?
    private(set) var isRunning = false
    private let onTerminate: () -> Void
    private let onSignal: (String) -> Void

    init(onTerminate: @escaping () -> Void, onSignal: @escaping (String) -> Void) {
        self.onTerminate = onTerminate
        self.onSignal = onSignal
    }

    func launch(executable: String, args: [String], environment: [String], directory: String) {
        let view = makeView()
        if NetworkGate.isSealed {
            view.feed(text: NetworkGate.Sealed.process + "\r\n")
            return
        }
        isRunning = true
        view.startProcess(executable: executable, args: args, environment: environment, execName: "zsh", currentDirectory: directory)
        focus()
    }

    #if DEMO
    private var draw: ((Int) -> String)?
    private var drawnColumns = 0
    private var resized: NSObjectProtocol?

    /// The demo build's terminal (`DemoSessions`): the screen claude would
    /// have drawn at this width, fed in with no process behind it and drawn
    /// again when the width changes, since SwiftTerm reports no resize
    /// without a process. Counts as running, so opening its tab doesn't
    /// launch one.
    func replay(_ draw: @escaping (Int) -> String) {
        let view = makeView()
        isRunning = true
        self.draw = draw
        drawnColumns = 0
        redraw()
        view.postsFrameChangedNotifications = true
        resized = NotificationCenter.default.addObserver(forName: NSView.frameDidChangeNotification, object: view, queue: .main) { [weak self] _ in
            // After SwiftTerm has taken the new size.
            Task { @MainActor in self?.redraw() }
        }
    }

    private func redraw() {
        guard let view, let draw else { return }
        let columns = view.getTerminal().cols
        guard columns != drawnColumns else { return }
        drawnColumns = columns
        // Clear, home, hide the cursor (the screen draws claude's own).
        view.feed(text: "\u{1B}[2J\u{1B}[3J\u{1B}[H\u{1B}[?25l" + draw(columns))
    }
    #endif

    /// A new terminal view in the container, replacing the last.
    private func makeView() -> LocalProcessTerminalView {
        view?.removeFromSuperview()
        // Launched with no tab showing it (an automatic review): a usual
        // size, so claude doesn't lay out for a terminal of no columns.
        if container.bounds.isEmpty { container.frame = NSRect(x: 0, y: 0, width: 960, height: 640) }
        let view = OutputReportingTerminalView(frame: container.bounds)
        view.onOutput = { [weak self] in self?.onOutput?() }
        view.autoresizingMask = [.width, .height]
        view.font = EditorFontStore.shared.font
        view.nativeBackgroundColor = .textBackgroundColor
        view.nativeForegroundColor = .textColor
        view.processDelegate = self
        // The hooks' state, sent as an escape code so it reaches here from
        // a server too. SwiftTerm parses on the main queue.
        let onSignal = onSignal
        view.terminal.registerOscHandler(code: SessionScript.signalCode) { data in
            let text = String(decoding: data, as: UTF8.self)
            MainActor.assumeIsolated { onSignal(text) }
        }
        container.addSubview(view)
        self.view = view
        return view
    }

    func terminate() {
        guard isRunning else { return }
        view?.terminate()
        // SwiftTerm doesn't report the end of a process it was told to
        // terminate, so the end is recorded here. `processTerminated` ignores
        // a late report from this view.
        isRunning = false
        onTerminate()
    }

    /// A font picked after this terminal was launched (Settings > General).
    func applyFont(_ font: NSFont) {
        view?.font = font
    }

    /// The screen's own last rows as plain text, bottom row last: for
    /// reading claude's own rendered permission or plan prompt, which
    /// hooks can't see since they run with no terminal attached.
    func screenLines(last count: Int) -> [String] {
        guard let view, let terminal = view.terminal else { return [] }
        return (max(0, terminal.rows - count)..<terminal.rows).map {
            terminal.getLine(row: $0)?.translateToString(trimRight: true) ?? ""
        }
    }

    /// Pastes the text at claude's prompt and presses Return: bracketed, so
    /// its lines stay one prompt, then Return a moment later, once the
    /// paste has landed.
    func submit(_ text: String) {
        guard let view else { return }
        let clean = text.replacingOccurrences(of: "\u{1B}", with: "")
        if view.terminal.bracketedPasteMode {
            view.send(txt: "\u{1B}[200~" + clean + "\u{1B}[201~")
        } else {
            view.send(txt: clean.replacingOccurrences(of: "\n", with: " "))
        }
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: .milliseconds(150))
            self?.press("\r")
        }
        focus()
    }

    /// Keys as a key press would send them, encoded for the kitty keyboard
    /// protocol when Claude Code has turned it on (`TerminalKeys.encode`).
    func press(_ keys: String) {
        guard let view else { return }
        let flags = view.terminal.keyboardEnhancementFlags
        view.send(txt: TerminalKeys.encode(keys, kitty: !flags.isEmpty, reportAllKeys: flags.contains(.reportAllKeys)))
    }

    /// Puts the keyboard in the terminal.
    func focus() {
        guard let view else { return }
        Task { @MainActor in view.window?.makeFirstResponder(view) }
    }

    // SwiftTerm calls these on the main queue.

    nonisolated func processTerminated(source: TerminalView, exitCode: Int32?) {
        let ended = ObjectIdentifier(source)
        MainActor.assumeIsolated {
            // Only the current launch's end counts.
            guard view.map(ObjectIdentifier.init) == ended else { return }
            isRunning = false
            onTerminate()
        }
    }

    nonisolated func sizeChanged(source: LocalProcessTerminalView, newCols: Int, newRows: Int) {}
    nonisolated func setTerminalTitle(source: LocalProcessTerminalView, title: String) {}
    nonisolated func hostCurrentDirectoryUpdate(source: TerminalView, directory: String?) {}
}

#if DEMO
extension SessionStore {
    /// A fixture session (`DemoSessions`), shown as if its claude ran: its
    /// tab, state, transcript and screen, with nothing started and nothing
    /// polled.
    func showFixture(_ session: CodeSession, state: SessionState, waitingSince: Date?, transcript: SessionTranscript, screen: @escaping (Int) -> String) {
        put(session, for: session.id)
        if !tabs.contains(session.id) { tabs.insert(session.id, at: insertionIndex(for: session.id, after: tabs.last)) }
        states[session.id] = state
        if let waitingSince { attention[session.id] = waitingSince }
        transcripts[session.id] = transcript
        let terminal = SessionTerminal(onTerminate: {}, onSignal: { _ in })
        terminal.replay(screen)
        terminals[session.id] = terminal
        updateBadge()
    }
}
#endif
