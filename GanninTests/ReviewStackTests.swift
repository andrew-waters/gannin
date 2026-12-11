import Foundation
import Testing
@testable import Gannin

struct ReviewStackTests {
    /// PRs by key; stacked parents and dependents are found as GitHub's searches would.
    private struct Fake: StackSource {
        let all: [StackPullRequest]

        func pullRequest(_ key: PRKey) async throws -> StackPullRequest? { all.first { $0.key == key } }

        func stackedParents(of pr: StackPullRequest) async throws -> [StackPullRequest] {
            all.filter { $0.key.repo == pr.key.repo && $0.headRef == pr.baseRef && $0.headRef != $0.baseRef && !$0.isFork && $0.isOpen }
        }

        var incomplete = false

        func dependents(of pr: StackPullRequest) async throws -> StackSearch {
            StackSearch(pullRequests: all.filter { other in
                other.key != pr.key
                    && ((other.baseRef == pr.headRef && other.key.repo == pr.key.repo && pr.headRef != nil) || other.written.contains(pr.key))
            }, incomplete: incomplete)
        }
    }

    private func pr(_ number: Int, repo: String = "acme/app", head: String? = nil, base: String = "main", needs: [PRKey] = [], state: String = "OPEN", fork: Bool = false) -> StackPullRequest {
        StackPullRequest(
            id: "id\(repo)\(number)", key: PRKey(repo: repo, number: number), repo: repo, number: number, title: "PR \(number)",
            url: URL(string: "https://github.com/\(repo)/pull/\(number)")!, state: state, headRef: head ?? "b\(number)", baseRef: base,
            isFork: fork, written: needs
        )
    }

    private func numbers(_ stack: ReviewStack) -> [Int] { stack.members.map(\.pullRequest.number) }

    @Test func aStackIsWalkedBothWaysAndOrderedForMerging() async throws {
        let all = [
            pr(1, head: "one"),
            pr(2, head: "two", base: "one"),
            pr(3, head: "three", base: "two"),
        ]
        let stack = try await ReviewStack.walk(from: all[1], source: Fake(all: all))
        #expect(numbers(stack) == [1, 2, 3])
        #expect(stack.members.map(\.role) == [.needed, .start, .needing])
    }

    @Test func siblingsThatOnlyBranchOffAnAncestorAreLeftOut() async throws {
        let all = [
            pr(1, head: "one"),
            pr(2, head: "two", base: "one"),
            pr(3, head: "three", base: "one"),
        ]
        let stack = try await ReviewStack.walk(from: all[1], source: Fake(all: all))
        #expect(numbers(stack) == [1, 2])
    }

    @Test func writtenLinksAreFollowedAcrossReposInBothDirections() async throws {
        let api = pr(7, repo: "acme/api")
        let app = pr(5, needs: [api.key])
        let web = pr(9, repo: "acme/web", needs: [app.key])
        let stack = try await ReviewStack.walk(from: app, source: Fake(all: [api, app, web]))
        #expect(stack.members.map(\.pullRequest.reference) == ["acme/api#7", "acme/app#5", "acme/web#9"])
    }

    @Test func aMergedPRIsShownButNotWalkedPast() async throws {
        let all = [
            pr(1, head: "one", state: "MERGED"),
            pr(2, head: "two", base: "one", needs: [PRKey(repo: "acme/app", number: 1)]),
            pr(3, head: "three", base: "two"),
        ]
        let older = pr(0, needs: [], state: "MERGED")
        let withOlder = [all[0], all[1], all[2], older]
        // 1 names nothing, so the walk ends there; it is shown.
        let stack = try await ReviewStack.walk(from: all[2], source: Fake(all: withOlder))
        #expect(numbers(stack) == [1, 2, 3])
        #expect(stack.members.first { $0.pullRequest.number == 1 }?.pullRequest.isOpen == false)
        // A merged PR that names another doesn't lead the walk to it.
        let merged = pr(10, needs: [PRKey(repo: "acme/app", number: 11)], state: "MERGED")
        let behind = pr(11)
        let top = pr(12, needs: [merged.key])
        let blocked = try await ReviewStack.walk(from: top, source: Fake(all: [merged, behind, top]))
        #expect(numbers(blocked) == [10, 12])
    }

    @Test func aCycleIsWalkedOnceAndKeepsEveryPR() async throws {
        let a = pr(1, needs: [PRKey(repo: "acme/app", number: 2)])
        let b = pr(2, needs: [PRKey(repo: "acme/app", number: 1)])
        let stack = try await ReviewStack.walk(from: a, source: Fake(all: [a, b]))
        #expect(Set(numbers(stack)) == [1, 2])
        #expect(stack.members.count == 2)
    }

    @Test func unrelatedDependentsComeOutInTheOrderTheyWereFound() async throws {
        let start = pr(1)
        let dependents = (2...9).map { pr($0, needs: [start.key]) }
        for _ in 0..<5 {
            let stack = try await ReviewStack.walk(from: start, source: Fake(all: [start] + dependents))
            #expect(numbers(stack) == Array(1...9))
        }
    }

    @Test func anIncompleteSearchIsReported() async throws {
        let start = pr(1)
        let stack = try await ReviewStack.walk(from: start, source: Fake(all: [start], incomplete: true))
        #expect(stack.incomplete)
    }

    @Test func aPRWithNoStackIsAloneInIt() async throws {
        let only = pr(1)
        let stack = try await ReviewStack.walk(from: only, source: Fake(all: [only, pr(2)]))
        #expect(numbers(stack) == [1])
    }

    @Test func aLongStackStopsAtTheLimitAndSaysSo() async throws {
        var all = [pr(1, head: "h1")]
        for number in 2...10 { all.append(pr(number, head: "h\(number)", base: "h\(number - 1)")) }
        let stack = try await ReviewStack.walk(from: all[0], source: Fake(all: all), limit: 4)
        #expect(stack.members.count == 4)
        #expect(stack.truncated)
    }

    @Test func theBriefListsTheStackAndOnlyTheFindingsAboveThePR() {
        let one = pr(1, head: "one"), two = pr(2, head: "two", base: "one"), three = pr(3, head: "three", base: "two")
        let members = [one, two, three]
        let findings: [PRKey: [SessionTranscript.Finding]] = [
            one.key: [.init(path: "A.swift", line: 4, comment: "Null case\nis missed", severity: "major")],
            three.key: [.init(path: "C.swift", line: 1, comment: "Below it")],
        ]
        let brief = ReviewStack.brief(for: two, in: members, findings: findings)
        #expect(brief.contains("1. acme/app#1 PR 1"))
        #expect(brief.contains("2. acme/app#2 PR 2  <- this PR"))
        #expect(brief.contains("- `A.swift:4` [major] Null case is missed"))
        #expect(!brief.contains("Below it"))
        let first = ReviewStack.brief(for: one, in: members, findings: findings)
        #expect(first.contains("Nothing in the stack comes before it"))
        #expect(!first.contains("Findings already raised"))
    }
}
