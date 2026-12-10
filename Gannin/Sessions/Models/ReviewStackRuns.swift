import Foundation

extension SessionStore {
    /// How long a stack's next review waits for the one before it to give a result.
    static let stackReviewWait: Duration = .seconds(30 * 60)

    /// Starts a review for each of `picked`, in merge order, each briefed with
    /// the stack and the findings the reviews before it gave. A review starts
    /// only once the one before it has a result, since its findings are part
    /// of its brief; one that is already open for a PR is used as it is and
    /// isn't started again. Only the first is revealed. Returns at once: the
    /// rest start in the background, and a second call for a stack that is
    /// still starting does nothing.
    /// Nothing here writes to GitHub.
    func startStackReviews(_ stack: ReviewStack, picked: Set<String>, org: String, harness setup: HarnessConfig, harnessPath: String) {
        let members = stack.members.map(\.pullRequest)
        let chosen = members.filter { picked.contains($0.id) }
        guard let first = chosen.first, stackReviewRuns[first.id] == nil else { return }
        stackReviewRuns[first.id] = Task { [weak self] in
            defer { self?.stackReviewRuns[first.id] = nil }
            for (index, pr) in chosen.enumerated() {
                guard let self, !Task.isCancelled else { return }
                var findings: [PRKey: [SessionTranscript.Finding]] = [:]
                for earlier in members.prefix(while: { $0.key != pr.key }) {
                    if let result = self.review(of: earlier.id)?.reviewResult { findings[earlier.key] = result.findings }
                }
                let reference = PullRequestReference(org: org, id: pr.id, number: pr.number, title: pr.title, repo: pr.repo, url: pr.url)
                let session = await self.startReview(
                    of: reference, harness: setup, harnessPath: harnessPath, reveals: index == 0,
                    stack: ReviewStack.brief(for: pr, in: members, findings: findings)
                )
                if index < chosen.count - 1 { await self.waitForReviewResult(session.id) }
            }
        }
    }

    /// Returns when the review has a result, or is gone, or after `stackReviewWait`.
    private func waitForReviewResult(_ id: UUID) async {
        let deadline = ContinuousClock.now + Self.stackReviewWait
        while !Task.isCancelled, ContinuousClock.now < deadline {
            guard let session = sessions[id], session.reviewResult == nil else { return }
            try? await Task.sleep(for: .seconds(3))
        }
    }
}
