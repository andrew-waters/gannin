import AppKit
import Observation

// MARK: - Settings

/// Reviews Gannin starts and repeats by itself: a review request found by
/// `EngineerWatch` starts one, and a reviewed PR that changes is reviewed
/// again. Every setting here is the user's own, on this Mac.
enum AutoReview {
    /// Settings > General: start a review when a request is found.
    static let enabledKey = "autoReviewRequests"
    /// Settings > General: whether a finished review watches its PR, until
    /// changed on the review.
    static let watchKey = "watchReviewedPullRequests"
    /// Settings > General: post automatic reviews to GitHub as comments,
    /// never approving or requesting changes. Off, they wait for Post Review.
    static let postKey = "autoPostReviews"
    /// More than this many automatic reviews at once wait for a later check,
    /// when there are no review windows; inside one, its reviews at once.
    static let maxRunning = 2
    /// How long a review just started counts as running before its claude
    /// is, so the cap holds while its terminal comes up.
    static let launchGrace: TimeInterval = 120
    /// How long a watched PR must stay quiet before it's reviewed again, so
    /// a run of pushes or a conversation is one review rather than several.
    static let quietPeriod: TimeInterval = 120

    /// The org's own choice, overriding the default: `on`, `off`, or empty
    /// for the default. Settings > Harness.
    static func orgKey(_ org: String) -> String { "autoReviewRequests.\(org)" }

    /// The project's own choice, by its harness repo, overriding the
    /// default: `on`, `off`, or empty for the default. Settings > Harness.
    static func postOverrideKey(_ repo: String) -> String { "autoPostReviews.\(repo)" }

    static var isOnByDefault: Bool { UserDefaults.standard.bool(forKey: enabledKey) }
    static var watchesByDefault: Bool { UserDefaults.standard.object(forKey: watchKey) as? Bool ?? true }
    static var postsAutomatically: Bool { UserDefaults.standard.bool(forKey: postKey) }

    static func isOn(for org: String) -> Bool {
        switch UserDefaults.standard.string(forKey: orgKey(org)) {
        case "on": true
        case "off": false
        default: isOnByDefault
        }
    }

    /// Why a watched review looks again: "new commits have been pushed and 2
    /// new comments have been left".
    static func reasons(newCommits: Bool, newComments: Int) -> String {
        var reasons: [String] = []
        if newCommits { reasons.append("new commits have been pushed") }
        if newComments > 0 { reasons.append("\(newComments) new comment\(newComments == 1 ? " has" : "s have") been left") }
        return reasons.joined(separator: " and ")
    }

    /// Whether a finished review posts itself, for the project its session
    /// ran in (its harness repo), falling back to Settings' own choice.
    static func shouldPost(repo: String?) -> Bool {
        guard let repo else { return postsAutomatically }
        switch UserDefaults.standard.string(forKey: postOverrideKey(repo)) {
        case "on": return true
        case "off": return false
        default: return postsAutomatically
        }
    }
}

/// What asking for an automatic review of a request came to.
enum AutoReviewOutcome: Equatable {
    case started(UUID)
    /// Outside every review window: it waits in the review queue.
    case queued
    /// The review config says to leave it alone.
    case skipped
    /// Not now (off for the org, no harness, enough running): a later check
    /// tries again.
    case later
}

/// A reviewed PR being watched for new commits and comments, kept with its
/// review session.
struct ReviewWatch: Codable, Hashable {
    var isOn = true
    /// The head commit when last looked at; nil until the first look,
    /// which only notes what's there.
    var headSHA: String?
    /// Comments and reviews already seen, by node ID.
    var seen: Set<String> = []
    /// What's changed since the last review and not yet reviewed: when the
    /// latest change was seen, whether there are new commits, and how many
    /// new comments.
    var changedAt: Date?
    var hasNewCommits = false
    var newComments = 0
    /// Who opened the PR, as of the last look, for the look-again prompt.
    var author: String?
    /// When the PR was last looked at, by the background pass or Check for
    /// Changes, and its state on GitHub then. Optional so saves from before
    /// they existed still decode.
    var lastCheckedAt: Date?
    var lastState: String?

    /// What's changed since the review, as "new commits, 2 new comments";
    /// nil when nothing has.
    var changes: String? {
        var found: [String] = []
        if hasNewCommits { found.append("new commits") }
        if newComments > 0 { found.append("\(newComments) new comment\(newComments == 1 ? "" : "s")") }
        return found.isEmpty ? nil : found.joined(separator: ", ")
    }
}

// MARK: - What happened while you were away

/// Something on a reviewed or watched PR, for the Inbox's catch-up: a
/// comment or push from someone else, or a review Gannin ran by itself.
struct ReviewEvent: Codable, Identifiable, Hashable {
    enum Kind: String, Codable {
        case started, reviewed, posted, failed, comment, push, stopped
        /// Waiting in the review queue for a review window.
        case queued
    }

    /// The text of the `.stopped` event for a merged PR; the Inbox reads it to offer Finish Review.
    static let mergedText = "Merged"

    let id: String
    let pullRequest: PullRequestReference
    let session: UUID
    let kind: Kind
    let at: Date
    var author: String?
    var text: String?
    var url: URL?
    /// When you opened its review; nil while it's news.
    var seenAt: Date?
}

/// The catch-up log, newest 500, on disk beside the sessions.
@Observable
final class ReviewActivity {
    private(set) var events: [ReviewEvent] = []

    private static var fileURL: URL {
        AppPaths.own
            .appending(path: "Sessions", directoryHint: .isDirectory)
            .appending(path: "ReviewActivity.json")
    }

    init() {
        if let data = try? Data(contentsOf: Self.fileURL), let saved = try? JSONDecoder().decode([ReviewEvent].self, from: data) {
            events = saved
        }
    }

    func record(_ event: ReviewEvent) {
        guard !events.contains(where: { $0.id == event.id }) else { return }
        events.append(event)
        if events.count > 500 { events.removeFirst(events.count - 500) }
        save()
    }

    /// Everything on the review's PR is seen once you've opened it.
    func markSeen(session: UUID) {
        guard events.contains(where: { $0.session == session && $0.seenAt == nil }) else { return }
        for index in events.indices where events[index].session == session && events[index].seenAt == nil {
            events[index].seenAt = .now
        }
        save()
    }

    /// What you haven't seen in the org, by review, newest change first.
    func unseen(org: String) -> [(session: UUID, events: [ReviewEvent])] {
        let news = events.filter { $0.seenAt == nil && $0.pullRequest.org == org }
        let grouped: [UUID: [ReviewEvent]] = Dictionary(grouping: news) { $0.session }
        var reviews: [(session: UUID, events: [ReviewEvent])] = []
        for (session, events) in grouped {
            reviews.append((session: session, events: events.sorted { $0.at < $1.at }))
        }
        func latest(_ review: (session: UUID, events: [ReviewEvent])) -> Date { review.events.last?.at ?? .distantPast }
        return reviews.sorted { latest($0) > latest($1) }
    }

    /// One line for a PR's news: "2 comments, new commits, reviewed again".
    static func summary(_ events: [ReviewEvent]) -> String {
        var parts: [String] = []
        let comments = events.filter { $0.kind == .comment }.count
        if comments > 0 { parts.append("\(comments) comment\(comments == 1 ? "" : "s")") }
        if events.contains(where: { $0.kind == .push }) { parts.append("new commits") }
        if events.contains(where: { $0.kind == .reviewed }) { parts.append(events.contains { $0.kind == .posted } ? "reviewed and posted" : "reviewed") }
        if events.contains(where: { $0.kind == .failed }) { parts.append("couldn't post") }
        if let stopped = events.last(where: { $0.kind == .stopped }) { parts.append(stopped.text?.lowercased() ?? "stopped watching") }
        if parts.isEmpty, events.contains(where: { $0.kind == .started }) { parts.append("reviewing") }
        if parts.isEmpty, events.contains(where: { $0.kind == .queued }) { parts.append("waiting for a review window") }
        guard let first = parts.first else { return "" }
        return ([first.prefix(1).uppercased() + first.dropFirst()] + parts.dropFirst()).joined(separator: ", ")
    }

    private func save() {
        try? FileManager.default.createDirectory(at: Self.fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        if let data = try? JSONEncoder().encode(events) { try? data.write(to: Self.fileURL, options: .atomic) }
    }
}

// MARK: - Starting, watching and reviewing again

extension SessionStore {
    /// Automatic reviews whose claude is running, every org's, and those just
    /// started whose claude hasn't come up yet (`automaticStartedAt`), so a
    /// review between its start and its terminal still holds its place.
    /// A workflow run's step sessions count one each, as they're reviews
    /// running too.
    /// A run's lead counts only while its own step runs: once that's done
    /// it holds the run, not a slot, or two runs' leads could fill the cap
    /// and leave both waiting for ever.
    var automaticReviewsRunning: Int {
        let leads = automaticRuns.filter { id in
            guard isRunning(id) || automaticStartedAt[id].map({ Date.now.timeIntervalSince($0) < AutoReview.launchGrace }) ?? false else { return false }
            guard let run = sessions[id]?.reviewRun, run.finishedAt == nil else { return true }
            return run.steps.contains { $0.session == id && $0.state == .running }
        }.count
        // From when each starts, not once its claude runs, as for a review.
        let steps = automaticRuns.reduce(0) { count, lead in
            guard let run = sessions[lead]?.reviewRun, run.finishedAt == nil else { return count }
            return count + run.steps.filter { $0.state == .running && $0.session != lead }.count
        }
        return leads + steps
    }

    /// Auto review of a request found, when it's on for the PR's org: in the
    /// harness of the project with the PR's repo, unless the review config
    /// skips it. `gated`, it asks the review windows first and queues it
    /// outside them (R3); a queued one's turn (`startQueuedReview`) has asked.
    func autoReview(_ pr: PullRequestReference, configs: OrgConfigStore, gated: Bool = true, limit: Int = AutoReview.maxRunning) async -> AutoReviewOutcome {
        guard AutoReview.isOn(for: pr.org), let setup = configs.baseConfig(for: pr.org).harness(covering: [pr.repo]),
              let path = Self.harnessPath(org: pr.org, repo: setup.repo) else { return .later }
        if await reviewConfig(org: pr.org, harness: setup, repo: pr.repo).resolved.skips(title: pr.title) { return .skipped }
        var limit = limit
        if gated {
            switch reviewGate(pr.org) {
            case .queue:
                guard let routines else { break }
                // One already reviewed or being started (by hand, say) isn't
                // queued, as `startAutomaticReview` wouldn't start it.
                guard review(of: pr.id) == nil, startingReviews[pr.id] == nil else { return .later }
                routines.enqueueReview(QueuedReview(pullRequest: pr, queuedAt: .now))
                return .queued
            case .start(let room):
                limit = room
            case .unknown:
                // Not known yet, so a later check asks again.
                return .later
            }
        }
        return await startAutomaticReview(of: pr, harness: setup, harnessPath: path, limit: limit).map { .started($0) } ?? .later
    }

    /// A queued review whose turn has come (R5, R8): skipped if its PR was
    /// merged, closed or made a draft while it waited, or, for a request, no
    /// longer asks for you (R7); else started as Auto review or Look Again
    /// would. `requested` is every PR asking for your review as last seen,
    /// less those you've dismissed; nil if not looked yet.
    func startQueuedReview(_ queued: QueuedReview, configs: OrgConfigStore, requested: Set<String>?) async -> RoutineStart {
        let pr = queued.pullRequest
        // Failing to reach GitHub is likely to pass, so the review goes back
        // and the window backs off; a failure of the review's own (nothing to
        // run it in) won't, so it leaves the queue rather than hold it up.
        guard let api = api() else { return .failed("Gannin isn't signed in to GitHub.") }
        var facts = QueuedReviewCheck.Facts(requested: requested)
        do {
            facts.pullRequest = try await api.pullRequestStates(ids: [pr.id])[pr.id]
        } catch {
            return .failed("Couldn't look the PR up: \(error.localizedDescription)")
        }
        facts.hasReview = review(of: pr.id) != nil
        facts.isStarting = startingReviews[pr.id] != nil
        facts.autoReviewIsOn = AutoReview.isOn(for: pr.org)
        if let lookAgain = queued.lookAgain {
            facts.reviewIsWatching = sessions[lookAgain.session]?.watch?.isOn == true
            facts.reviewIsBusy = isBusyForLookAgain(lookAgain.session)
        }
        if let verdict = QueuedReviewCheck.verdict(queued, facts) { return verdict }
        if let lookAgain = queued.lookAgain {
            guard await reviewAgain(lookAgain.session, because: lookAgain.reasons) else {
                return .failed("Couldn't ask its review to look again: Claude Code isn't running in its tab.", retry: false)
            }
            return .started(session: lookAgain.session)
        }
        switch await autoReview(pr, configs: configs, gated: false, limit: .max) {
        case .started(let id): return .started(session: id)
        case .skipped: return .skipped("Its review config leaves it alone.")
        case .queued, .later:
            if startingReviews[pr.id] != nil { return .notYet("Its review was already being started.") }
            return .failed("Couldn't start its review: the project covering \(pr.repo) isn't checked out here.", retry: false)
        }
    }

    /// Whether a review's claude is busy, so asking it to look again waits.
    func isBusyForLookAgain(_ id: UUID) -> Bool {
        [.working, .starting, .needsYou].contains(state(id))
    }

    /// A review started by Gannin for a request it found, in the background:
    /// no tab is shown. Nil when the PR already has a review or `limit`
    /// automatic ones are running; a later check tries again.
    func startAutomaticReview(of pr: PullRequestReference, harness setup: HarnessConfig, harnessPath: String, limit: Int = AutoReview.maxRunning) async -> UUID? {
        // Also skip a PR whose review is still being started (`startingReviews`): a review
        // already being started by hand would join that in-flight task and come back as the
        // manual session, which shouldn't count as automatic or be posted on its own.
        // Leaving it be here means a later check finds it through `review(of:)` once that
        // task's added its session.
        guard review(of: pr.id) == nil, startingReviews[pr.id] == nil else { return nil }
        guard automaticReviewsRunning < limit else { return nil }
        let session = await startReview(of: pr, harness: setup, harnessPath: harnessPath, reveals: false, automatic: true)
        automaticRuns.insert(session.id)
        automaticStartedAt[session.id] = .now
        _ = open(session)
        note(session.id, .started, text: "Started reviewing it when your review was requested")
        return session.id
    }

    /// Turns watching the review's PR on or off. Turned on again, it starts
    /// afresh from what's there now.
    func setWatching(_ id: UUID, _ isOn: Bool) {
        update(id) { session in
            var watch = session.watch ?? ReviewWatch()
            watch.isOn = isOn
            if isOn, session.watch?.isOn != true { watch = ReviewWatch() }
            session.watch = watch
        }
    }

    /// A review's result arrived: the PR is watched if that's the default
    /// and nobody has said otherwise, and an automatic run is logged and,
    /// if that's wanted, posted.
    func reviewFinished(_ id: UUID) {
        guard let session = sessions[id] else { return }
        if session.watch == nil {
            update(id) { $0.watch = ReviewWatch(isOn: AutoReview.watchesByDefault) }
        }
        // Ready for you whether it started by itself or by hand.
        noticeApproval(id)
        automaticStartedAt[id] = nil
        let wasAutomatic = automaticRuns.remove(id) != nil
        // Its slot is free: a workflow run's step waiting for one can start.
        advanceWaitingRuns()
        guard wasAutomatic else { return }
        let verdict = switch session.reviewResult?.verdict {
        case "approve": "would approve"
        case "request_changes": "would request changes"
        default: "has comments"
        }
        let findings = session.reviewResult?.findings.count ?? 0
        note(id, .reviewed, text: "Claude \(verdict), with \(findings) finding\(findings == 1 ? "" : "s")")
        if AutoReview.shouldPost(repo: session.harnessRepo) { Task { await postAutomatically(id) } }
    }

    /// Posts the review as a comment: never an approval or a request for
    /// changes, which stay yours to give. One Claude would approve is held
    /// for you instead while it's ready for your approval.
    private func postAutomatically(_ id: UUID) async {
        guard let session = sessions[id], let pr = session.reviewOf, let review = session.reviewResult, let api = api() else { return }
        do {
            let draft = reviewDrafts[id] ?? ReviewDraft()
            let isReady = readyForApproval(pr.id, whileBusy: true) != nil
            if Self.holdsForApproval(review, draft: draft, isReady: isReady) {
                let held = Self.heldFindings(review, draft: draft)
                let findings = held == 0 ? "" : ", with \(held) finding\(held == 1 ? "" : "s") held to go up with your approval"
                let text = isReady
                    ? "Nothing posted: Claude would approve it\(findings), so it's waiting for you to look and approve"
                    : "Nothing posted: Claude would approve it with nothing to say, once the PR is ready"
                note(id, .reviewed, text: text)
                await resolveThreads(review.resolved ?? [], of: pr, for: id, api: api)
                await recordReview(id)
                return
            }
            var pull = try await api.reviewedPullRequest(repo: pr.repo, number: pr.number, lenientComments: true)
            pull.viewer = viewerLogin()
            let (inline, general, omitted) = pull.comments(for: review, draft: draft)
            let body = ReviewedPullRequest.body(summary: review.summary, general: general, approvalHeld: review.verdict == "approve")
            // A failed lookup doesn't block posting, as with the comment check.
            if let mine = try? await api.myReviews(repo: pr.repo, number: pr.number),
               let same = PostedReview.repeated(in: mine, event: "COMMENT", commit: pull.headSHA, body: body) {
                reviewDrafts[id, default: ReviewDraft()].posted = same.url ?? pr.url
                reviewDrafts[id, default: ReviewDraft()].postedAt = same.submittedAt
                reviewDrafts[id, default: ReviewDraft()].postedEvent = "COMMENT"
                note(id, .reviewed, text: "Nothing posted: you've already posted this review", url: same.url)
                await resolveThreads(review.resolved ?? [], of: pr, for: id, api: api)
                await recordReview(id)
                return
            }
            let url = try await api.postReview(repo: pr.repo, number: pr.number, commit: pull.headSHA, event: "COMMENT", body: body, comments: inline)
            reviewDrafts[id, default: ReviewDraft()].posted = url ?? pr.url
            reviewDrafts[id, default: ReviewDraft()].postedAt = .now
            reviewDrafts[id, default: ReviewDraft()].postedEvent = "COMMENT"
            var text = "Posted to GitHub as a comment"
            if !omitted.isEmpty {
                text += ", leaving out \(omitted.count) finding\(omitted.count == 1 ? "" : "s") already on the PR"
            }
            if let failure = pull.existingCommentsError {
                text += ". It couldn't check the PR for existing comments (\(failure)), so some may repeat"
            }
            note(id, .posted, text: text, url: url)
        } catch {
            note(id, .failed, text: "GitHub didn't take it: \(error.localizedDescription)")
            return
        }
        await resolveThreads(review.resolved ?? [], of: pr, for: id, api: api)
        await recordReview(id, posting: true, automatically: true)
    }

    /// Looks for a review of yours on GitHub that says what this review does
    /// and notes it as posted, so one posted from another Mac or on GitHub
    /// shows here. Returns whether it learned of a post it didn't have.
    func syncPostedReview(_ id: UUID) async -> Bool {
        guard let session = sessions[id], let pr = session.reviewOf, let review = session.reviewResult, let api = api(),
              let mine = try? await api.myReviews(repo: pr.repo, number: pr.number),
              let found = PostedReview.latest(in: mine, summary: review.summary),
              found.submittedAt > (reviewDrafts[id]?.postedAt ?? session.reviewDraft?.postedAt ?? .distantPast) else { return false }
        reviewDrafts[id, default: ReviewDraft()].posted = found.url ?? pr.url
        reviewDrafts[id, default: ReviewDraft()].postedAt = found.submittedAt
        reviewDrafts[id, default: ReviewDraft()].postedEvent = found.event
        return true
    }

    /// Resolves the threads of yours the review says are dealt with (only
    /// unresolved ones on this PR that you started), noting what was done.
    private func resolveThreads(_ ids: [String], of pr: PullRequestReference, for id: UUID, api: GitHubAPI) async {
        guard !ids.isEmpty else { return }
        let threads: [ReviewThread]
        do {
            threads = try await api.resolvableThreads(ids, pullRequest: pr.id)
        } catch {
            note(id, .failed, text: "Couldn't look up the threads to resolve: \(error.localizedDescription)")
            return
        }
        var resolved = 0
        for thread in threads {
            if (try? await api.resolveReviewThread(thread.id)) != nil { resolved += 1 }
        }
        if resolved > 0 {
            note(id, .posted, text: "Resolved \(resolved) thread\(resolved == 1 ? "" : "s") now dealt with")
        }
        if resolved < threads.count {
            let left = threads.count - resolved
            note(id, .failed, text: "GitHub didn't resolve \(left) thread\(left == 1 ? "" : "s") Claude says \(left == 1 ? "is" : "are") dealt with")
        }
    }

    /// Looks at every watched PR: new commits and others' comments are
    /// noted, and once it's been quiet a while it's reviewed again. A merged
    /// or closed PR stops being watched. `only` limits it to one review, and
    /// `reviewing` false (the tab's Check for Changes) only notes what
    /// changed, leaving the review to be asked for. Returns `only`'s PR
    /// state on GitHub (`OPEN`, `MERGED` or `CLOSED`), nil if it wasn't
    /// watched or couldn't be fetched.
    @discardableResult
    func checkWatchedReviews(only reviewID: UUID? = nil, reviewing: Bool = true) async -> String? {
        let watched = sessions.values.filter { $0.reviewOf != nil && $0.watch?.isOn == true && (reviewID == nil || $0.id == reviewID) }
        guard !watched.isEmpty, let api = api() else { return nil }
        guard let found = try? await api.watchedPullRequests(ids: watched.compactMap(\.reviewOf?.id)) else { return nil }
        var state: String?
        for session in watched {
            guard let id = session.reviewOf?.id, let now = found.pullRequests[id] else { continue }
            await look(at: now, for: session.id, me: found.login, reviewing: reviewing)
            if session.id == reviewID { state = now.state }
        }
        return state
    }

    private func look(at now: WatchedPullRequest, for id: UUID, me: String, reviewing: Bool) async {
        guard var watch = sessions[id]?.watch, watch.isOn else { return }
        defer { update(id) { $0.watch = watch } }
        watch.author = now.author
        watch.lastCheckedAt = .now
        watch.lastState = now.state
        // The first look notes what's there.
        guard let head = watch.headSHA else {
            watch.headSHA = now.headSHA
            watch.seen = Set(now.comments.map(\.id))
            return
        }
        guard now.state == "OPEN" else {
            watch.isOn = false
            note(id, .stopped, text: now.state == "MERGED" ? ReviewEvent.mergedText : "Closed")
            // How its findings landed, now it's done.
            Task { await recordReview(id) }
            return
        }
        var changed = false
        if now.headSHA != head {
            watch.headSHA = now.headSHA
            watch.hasNewCommits = true
            changed = true
            note(id, .push, eventID: "push-\(now.headSHA)", text: "New commits")
        }
        for comment in now.comments where !watch.seen.contains(comment.id) {
            watch.seen.insert(comment.id)
            // Yours (and so any review posted for you) and bots' aren't news.
            guard comment.author != me, !comment.isBot else { continue }
            watch.newComments += 1
            changed = true
            note(id, .comment, eventID: "comment-\(comment.id)", author: comment.author, text: String(comment.body.prefix(280)), url: comment.url, at: comment.createdAt)
        }
        if changed {
            watch.changedAt = .now
            return
        }
        guard reviewing, let since = watch.changedAt, Date.now.timeIntervalSince(since) >= AutoReview.quietPeriod,
              !isBusyForLookAgain(id) else { return }
        let reasons = AutoReview.reasons(newCommits: watch.hasNewCommits, newComments: watch.newComments)
        let decision = sessions[id]?.reviewOf.map { reviewGate($0.org) }
        // Windows not known yet: look again on a later pass.
        if decision == .unknown { return }
        // Outside every review window it waits its turn, with what's changed (R4).
        if let routines, let pr = sessions[id]?.reviewOf, decision == .queue {
            routines.enqueueReview(QueuedReview(
                pullRequest: pr, lookAgain: .init(session: id, hasNewCommits: watch.hasNewCommits, newComments: watch.newComments), queuedAt: .now
            ))
            note(id, .queued, text: "Waiting for a review window to look again: \(reasons)")
            watch.changedAt = nil
            watch.hasNewCommits = false
            watch.newComments = 0
            return
        }
        if await reviewAgain(id, because: reasons) {
            watch.changedAt = nil
            watch.hasNewCommits = false
            watch.newComments = 0
        }
    }

    /// What the author has seen decides the wording: a review that was never
    /// posted isn't one they can be told has "not changed".
    static func lookAgainPrompt(_ pr: PullRequestReference, because reasons: String, wasPosted: Bool, learned: String, author: String? = nil) -> String {
        let whose = author.map { "the PR author (@\($0))" } ?? "the PR author"
        let answerComments = "Answer what \(whose)'s comments ask of you. Answer other people's comments only if they disagree with your review or one of its findings, or you disagree with what they say; leave the rest alone."
        let opening: String
        let earlier: String
        if wasPosted {
            opening = "Since your last review of \(pr.repo)#\(pr.number), \(reasons). Fetch the PR again with its comments and review it as it is now."
            earlier = """
                \(answerComments) Leave out findings from your earlier review that still stand unchanged, and say in the \
                summary which of them are now dealt with, and list their threads in `resolved`.
                """
        } else {
            opening = "Review \(pr.repo)#\(pr.number) as it is now; \(reasons). Fetch the PR again with its comments."
            earlier = """
                Your earlier review was never posted, so the author hasn't seen it. Review the PR as if for the first time: keep the \
                findings that still stand and write a summary that stands alone. \(answerComments) Don't refer to your earlier review or \
                say that nothing has changed.
                """
        }
        return """
            \(opening) \
            \(earlier)\(learned)

            List the PR's review threads with the `gh api graphql` command from your first prompt, run exactly as written: no `--jq`, \
            pipes or other changes, which are blocked. Read the PR with `gh pr view --comments`, not a query of your own.

            End the same way with the fenced JSON block.
            """
    }

    /// Asks the reviewer to look again: now if it's waiting, else once
    /// it's started (resumed from the history if it was finished).
    func reviewAgain(_ id: UUID, because reasons: String) async -> Bool {
        guard let session = sessions[id], let pr = session.reviewOf else { return false }
        // The PR's diff may have grown since the review started, so the
        // learnings fixed into its first prompt may now fall short of
        // what covers it.
        let learnings = await reviewLearnings(org: pr.org, harnessRepo: session.harnessRepo, repo: pr.repo, number: pr.number)
        let learned = HarnessLearning.reviewInstructions(learnings).map { "\n\n\($0)" } ?? ""
        let wasPosted = (reviewDrafts[id] ?? session.reviewDraft)?.postedLatest ?? false
        let prompt = SessionStore.lookAgainPrompt(pr, because: reasons, wasPosted: wasPosted, learned: learned, author: session.watch?.author)
        if isRunning(id) {
            guard state(id) == .idle else {
                // Claude has exited and left its shell, where a paste would go to bash.
                note(id, .failed, text: "Couldn't review it again: Claude Code isn't running in its tab")
                return false
            }
            submit(prompt, to: id)
        } else {
            if session.archivedAt != nil { update(id) { $0.archivedAt = nil } }
            pendingPrompts[id] = prompt
            _ = open(session)
        }
        automaticRuns.insert(id)
        automaticStartedAt[id] = .now
        note(id, .started, text: "Reviewing it again: \(reasons)")
        return true
    }

    /// Whether Review Again can ask the review's claude now: it's waiting for a prompt, or its
    /// terminal isn't running (it's resumed). Not while it works or a prompt of its own waits,
    /// where the request would be typed into what's on screen, nor once claude has exited and
    /// left its shell, where it would go to bash.
    func canReviewAgain(_ id: UUID) -> Bool {
        guard sessions[id]?.reviewOf != nil else { return false }
        return !isRunning(id) || state(id) == .idle
    }

    /// Review Again, by hand (the review tab's button, or the phone): asks the reviewer to fetch
    /// the PR and review it afresh, with the learnings covering the PR now, as the diff may have
    /// grown since its first prompt. Its watch's counts are cleared, as it's looking at what
    /// changed. Unlike `reviewAgain` it doesn't make the round automatic, so nothing is posted by
    /// itself. False when claude can't be asked (`canReviewAgain`).
    @discardableResult
    func reviewAgainByHand(_ id: UUID) async -> Bool {
        guard canReviewAgain(id), let pr = sessions[id]?.reviewOf else { return false }
        let learnings = await reviewLearnings(org: pr.org, harnessRepo: sessions[id]?.harnessRepo, repo: pr.repo, number: pr.number)
        let learned = HarnessLearning.reviewInstructions(learnings).map { "\n\n\($0)" } ?? ""
        let prompt = "The PR may have changed. Fetch it again, review it afresh, and end the same way with the JSON block, listing in `resolved` the threads now dealt with.\(learned)"
        // Claude may have started on something while the learnings were fetched.
        guard canReviewAgain(id), let session = sessions[id] else { return false }
        if isRunning(id) {
            guard submit(prompt, to: id) else { return false }
        } else {
            if session.archivedAt != nil { update(id) { $0.archivedAt = nil } }
            pendingPrompts[id] = prompt
            _ = open(session)
        }
        update(id) { session in
            session.watch?.hasNewCommits = false
            session.watch?.newComments = 0
            session.watch?.changedAt = nil
            // Its last check described what's now being reviewed.
            session.watch?.lastCheckedAt = nil
        }
        return true
    }

    /// A prompt waiting for claude to start, sent now it's ready.
    func sendPendingPrompt(_ id: UUID) {
        // What the local review owes goes first, each piece taken by its id
        // once it is sent (`LocalReviewRun.owed`), so other writers to
        // `pendingPrompts` can neither duplicate it nor keep a stale piece.
        let owed = sessions[id]?.localReview?.owed ?? []
        guard let prompt = Self.prompt(pendingPrompts.removeValue(forKey: id), owing: owed.map(\.text)) else { return }
        if !owed.isEmpty { update(id) { $0.localReview?.owed.removeAll { piece in owed.contains { $0.id == piece.id } } } }
        pendingPromptSent?(id, prompt)
        submit(prompt, to: id)
    }

    /// Logs something for the catch-up; already seen if you're looking at
    /// its review, or `seen` (something you just did).
    func note(_ id: UUID, _ kind: ReviewEvent.Kind, eventID: String? = nil, author: String? = nil, text: String? = nil, url: URL? = nil, at: Date = .now, seen: Bool = false) {
        guard let pr = sessions[id]?.reviewOf else { return }
        let looking = seen || (windowIsKey && selectedTab == id && NSApp.isActive)
        activity.record(ReviewEvent(
            id: eventID.map { "\(id.uuidString)-\($0)" } ?? UUID().uuidString, pullRequest: pr, session: id, kind: kind,
            at: at, author: author, text: text, url: url, seenAt: looking ? .now : nil
        ))
    }
}

// MARK: - Watched PRs from GitHub

/// Whether a PR is still open and ready, for a queued review's turn.
struct PullRequestState {
    /// `OPEN`, `MERGED` or `CLOSED`.
    let state: String
    let isDraft: Bool
}

struct WatchedPullRequest {
    struct Comment {
        let id: String
        let author: String
        let isBot: Bool
        let body: String
        let url: URL?
        let createdAt: Date
    }

    let state: String
    let headSHA: String
    /// The login of whoever opened the PR; nil if their account is gone.
    let author: String?
    /// Conversation comments, reviews with words, and comments on lines.
    let comments: [Comment]
}

extension GitHubAPI {
    /// PRs' state and draft flag by node ID; one that's gone is left out.
    func pullRequestStates(ids: [String]) async throws -> [String: PullRequestState] {
        struct Node: Decodable { let id: String?; let state: String?; let isDraft: Bool? }
        struct Response: Decodable { let nodes: [Node?] }
        let response: Response = try await query("""
            query($ids: [ID!]!) {
              nodes(ids: $ids) { ... on PullRequest { id state isDraft } }
            }
            """, values: ["ids": ids])
        var found: [String: PullRequestState] = [:]
        for case let node? in response.nodes {
            guard let id = node.id, let state = node.state else { continue }
            found[id] = PullRequestState(state: state, isDraft: node.isDraft ?? false)
        }
        return found
    }

    /// Watched PRs by node ID, each one's latest comments and reviews, and
    /// who you are, so yours are left out.
    func watchedPullRequests(ids: [String]) async throws -> (login: String, pullRequests: [String: WatchedPullRequest]) {
        struct Author: Decodable { let __typename: String?; let login: String }
        struct Comment: Decodable { let id: String; let url: URL?; let body: String; let createdAt: Date; let author: Author? }
        struct Review: Decodable {
            let id: String
            let url: URL?
            let body: String
            let submittedAt: Date?
            let author: Author?
            let comments: Connection<Comment>
        }
        struct Node: Decodable {
            let id: String?
            let state: String?
            let headRefOid: String?
            let author: Author?
            let comments: Connection<Comment>?
            let reviews: Connection<Review>?
        }
        struct Viewer: Decodable { let login: String }
        struct Response: Decodable { let viewer: Viewer; let nodes: [Node?] }
        let response: Response = try await query("""
            query($ids: [ID!]!) {
              viewer { login }
              nodes(ids: $ids) {
                ... on PullRequest {
                  id state headRefOid author { __typename login }
                  comments(last: 30) { nodes { id url body createdAt author { __typename login } } }
                  reviews(last: 30) {
                    nodes {
                      id url body submittedAt author { __typename login }
                      comments(first: 30) { nodes { id url body createdAt author { __typename login } } }
                    }
                  }
                }
              }
            }
            """, values: ["ids": ids])
        func comment(_ id: String, _ author: Author?, _ body: String, _ url: URL?, _ at: Date) -> WatchedPullRequest.Comment {
            .init(id: id, author: author?.login ?? "ghost", isBot: author?.__typename == "Bot", body: body, url: url, createdAt: at)
        }
        var found: [String: WatchedPullRequest] = [:]
        for case let node? in response.nodes {
            guard let id = node.id, let state = node.state, let head = node.headRefOid else { continue }
            var comments = (node.comments?.nodes ?? []).map { comment($0.id, $0.author, $0.body, $0.url, $0.createdAt) }
            for review in node.reviews?.nodes ?? [] {
                // A review with no words is only its line comments.
                if !review.body.isEmpty {
                    comments.append(comment(review.id, review.author, review.body, review.url, review.submittedAt ?? .now))
                }
                comments += review.comments.nodes.map { comment($0.id, $0.author, $0.body, $0.url, $0.createdAt) }
            }
            found[id] = WatchedPullRequest(state: state, headSHA: head, author: node.author?.login, comments: comments)
        }
        return (response.viewer.login, found)
    }
}
