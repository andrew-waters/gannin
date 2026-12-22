import Foundation

/// Where one PR of a stack is reviewed: the org its repo belongs to and the
/// harness covering that repo, which differ between PRs of different repos.
struct StackReviewTarget {
    let org: String
    let setup: HarnessConfig
    let harnessPath: String
}

extension SessionStore {
    /// How long a stack's next review waits for the one before it to give a result.
    static let stackReviewWait: Duration = .seconds(30 * 60)

    /// Starts a review for each of `picked` that has a `targets` entry (by PR
    /// ID), in merge order, each briefed with the stack and the findings the
    /// reviews before it gave. A review starts only once the one before it has
    /// a result, since its findings are part of its brief. One already open
    /// for a PR is used as it is and isn't started again, and isn't waited
    /// for when its session isn't running. Only the first is revealed.
    /// Returns at once: the rest start in the background, and a second call
    /// for a stack that is still starting does nothing.
    /// Nothing here writes to GitHub.
    func startStackReviews(_ stack: ReviewStack, picked: Set<String>, targets: [String: StackReviewTarget]) {
        let members = stack.members.map(\.pullRequest)
        let chosen = members.filter { picked.contains($0.id) && targets[$0.id] != nil }
        guard let first = chosen.first, stackReviewRuns[first.id] == nil else { return }
        stackReviewRuns[first.id] = Task { [weak self] in
            defer { self?.stackReviewRuns[first.id] = nil }
            for (index, pr) in chosen.enumerated() {
                guard let self, !Task.isCancelled, let target = targets[pr.id] else { return }
                var findings: [PRKey: [SessionTranscript.Finding]] = [:]
                for earlier in members.prefix(while: { $0.key != pr.key }) {
                    if let result = self.review(of: earlier.id)?.reviewResult { findings[earlier.key] = result.findings }
                }
                let reference = PullRequestReference(org: target.org, id: pr.id, number: pr.number, title: pr.title, repo: pr.repo, url: pr.url)
                let existed = self.review(of: pr.id) != nil
                let session = await self.startReview(
                    of: reference, harness: target.setup, harnessPath: target.harnessPath, reveals: index == 0,
                    stack: ReviewStack.brief(for: pr, in: members, findings: findings)
                )
                if index < chosen.count - 1 { await self.waitForReviewResult(session.id, endsWhenStopped: existed) }
            }
        }
    }

    /// Returns when the review has a result or is gone, after `stackReviewWait`,
    /// or, for a review that was already open, as soon as its session isn't
    /// running: nothing is going to give it a result, and a fresh one has no
    /// terminal until its tab is shown, so it can't be judged that way.
    private func waitForReviewResult(_ id: UUID, endsWhenStopped: Bool) async {
        let deadline = ContinuousClock.now + Self.stackReviewWait
        while !Task.isCancelled, ContinuousClock.now < deadline {
            guard let session = sessions[id], session.reviewResult == nil else { return }
            if endsWhenStopped, !isRunning(id), session.reviewRun == nil { return }
            try? await Task.sleep(for: .seconds(3))
        }
    }
}
