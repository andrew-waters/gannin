import Testing
@testable import Gannin

struct PullRequestDependenciesTests {
    private func item(_ repo: String, _ number: Int, head: String? = nil, base: String? = "main", body: String? = nil, state: String = "OPEN", fork: Bool = false) -> PullRequestDependencies.Item {
        .init(key: PRKey(repo: repo, number: number), headRef: head, baseRef: base,
              written: PullRequestDependencies.written(in: body ?? "", repo: repo), isFork: fork, state: state)
    }

    private func keys(_ body: String, repo: String = "acme/app") -> [String] {
        PullRequestDependencies.written(in: body, repo: repo).map(\.text)
    }

    @Test func aBranchStackedOnAnotherPRsBranchWaitsForIt() {
        let order = PullRequestDependencies.order([
            item("acme/app", 2, head: "part-2", base: "part-1"),
            item("acme/app", 1, head: "part-1"),
        ])
        #expect(order.map(\.key.number) == [1, 2])
        #expect(order[1].waits.map(\.key.number) == [1])
        #expect(order[1].waits.first?.kind == .stacked)
    }

    @Test func aMatchingBranchNameInAnotherRepoIsNotAStack() {
        let order = PullRequestDependencies.order([
            item("acme/app", 2, head: "b", base: "a"),
            item("acme/api", 1, head: "a"),
        ])
        #expect(order.allSatisfy { $0.waits.isEmpty })
    }

    @Test func eachWrittenFormIsRead() {
        #expect(keys("Depends on acme/api#1630") == ["acme/api#1630"])
        #expect(keys("Blocked by #12") == ["acme/app#12"])
        #expect(keys("Needs api#15199") == ["acme/api#15199"])
        #expect(keys("**Depends on:** #3") == ["acme/app#3"])
        #expect(keys("- depends on https://github.com/acme/api/pull/9") == ["acme/api#9"])
        #expect(keys("Depends on #1 and acme/api#2") == ["acme/app#1", "acme/api#2"])
    }

    @Test func aListUnderADependenciesHeadingIsRead() {
        let body = """
        ## Summary
        Fixes #99.

        ## Dependencies
        - acme/api#4
        - [ ] #5

        ## Testing
        - #6
        """
        #expect(keys(body) == ["acme/api#4", "acme/app#5"])
    }

    @Test func aMentionAloneIsNotADependency() {
        #expect(keys("Follows up on #12. See acme/api#3. Closes #7.").isEmpty)
        #expect(keys("This doesn't depend on #12 at all, though it mentions it.").isEmpty)
        #expect(keys("```\nDepends on #4\n```").isEmpty)
    }

    @Test func onlyTheRunRightAfterTheKeywordCounts() {
        #expect(keys("Depends on #1, #2 and acme/api#3") == ["acme/app#1", "acme/app#2", "acme/api#3"])
        #expect(keys("Needs #4 & #5") == ["acme/app#4", "acme/app#5"])
        #expect(keys("Needs more tests, follow-up to #12").isEmpty)
        #expect(keys("Depends on the outcome of #12").isEmpty)
        #expect(keys("Needs review (see also #7)").isEmpty)
        #expect(keys("Depends on #3, see also #9") == ["acme/app#3"])
    }

    @Test func commentsAndTildeFencesAreNotRead() {
        #expect(keys("<!-- Depends on #123 -->").isEmpty)
        #expect(keys("<!--\nDepends on #123\n-->\nDepends on #4") == ["acme/app#4"])
        #expect(keys("~~~\nDepends on #4\n~~~").isEmpty)
    }

    @Test func aForkBranchNamedLikeTheBaseIsNotAStackParent() {
        let order = PullRequestDependencies.order([
            item("acme/app", 1, head: "main", base: "main", fork: true),
            item("acme/app", 2, head: "feature", base: "main"),
        ])
        #expect(order.allSatisfy { $0.waits.isEmpty })
        let sameNames = PullRequestDependencies.order([
            item("acme/app", 1, head: "main", base: "main"),
            item("acme/app", 2, head: "feature", base: "main"),
        ])
        #expect(sameNames.allSatisfy { $0.waits.isEmpty })
    }

    @Test func aPRNoLongerOpenIsNotAStackParent() {
        let order = PullRequestDependencies.order([
            item("acme/app", 1, head: "part-1", state: "MERGED"),
            item("acme/app", 2, head: "part-2", base: "part-1"),
        ])
        #expect(order.allSatisfy { $0.waits.isEmpty })
    }

    @Test func writtenDependenciesOrderPRsAcrossRepos() {
        let order = PullRequestDependencies.order([
            item("acme/app", 5, body: "Depends on acme/api#7"),
            item("acme/api", 7),
        ])
        #expect(order.map(\.key.text) == ["acme/api#7", "acme/app#5"])
        #expect(order[1].waits.first?.kind == .written)
    }

    @Test func aPRNamedButNotGivenIsKeptAsAnUnknownWait() {
        let order = PullRequestDependencies.order([item("acme/app", 1, body: "Needs acme/other#40")])
        #expect(order.count == 1)
        #expect(order[0].outstanding.map(\.key.text) == ["acme/other#40"])
        #expect(order[0].outstanding.first?.state == nil)
    }

    @Test func aMergedDependencyIsNotOutstanding() {
        let order = PullRequestDependencies.order([
            item("acme/app", 2, body: "Depends on #1"),
            item("acme/app", 1, state: "MERGED"),
        ])
        #expect(order[1].waits.count == 1)
        #expect(order[1].outstanding.isEmpty)
    }

    @Test func aCycleKeepsEveryPRAndDoesNotHang() {
        let order = PullRequestDependencies.order([
            item("acme/app", 1, body: "Depends on #2"),
            item("acme/app", 2, body: "Depends on #1"),
            item("acme/app", 3),
        ])
        #expect(order.map(\.key.number) == [3, 1, 2])
        #expect(order.map(\.inCycle) == [false, true, true])
    }

    @Test func aPRDoesNotWaitForItself() {
        let order = PullRequestDependencies.order([item("acme/app", 1, head: "x", base: "x", body: "Depends on #1")])
        #expect(order[0].waits.isEmpty)
    }

    @Test func prsWithNoOrderBetweenThemKeepTheOrderGiven() {
        let order = PullRequestDependencies.order([item("acme/app", 9), item("acme/app", 3), item("acme/app", 5)])
        #expect(order.map(\.key.number) == [9, 3, 5])
    }

    @Test func aStackedPairGetsANoteEach() {
        let notes = PullRequestDependencies.stackNotes([
            item("acme/app", 2, head: "part-2", base: "part-1"),
            item("acme/app", 1, head: "part-1"),
        ])
        #expect(notes[PRKey(repo: "acme/app", number: 2)] == "Merge after acme/app#1")
        #expect(notes[PRKey(repo: "acme/app", number: 1)] == "Needed by acme/app#2")
    }

    @Test func aMiddlePRSaysWhatItWaitsForAndWhatWaitsForIt() {
        let notes = PullRequestDependencies.stackNotes([
            item("acme/app", 3, head: "c", base: "b"),
            item("acme/app", 2, head: "b", base: "a"),
            item("acme/app", 1, head: "a"),
        ])
        #expect(notes[PRKey(repo: "acme/app", number: 2)] == "Merge after acme/app#1. Needed by acme/app#3")
    }

    @Test func aPRInNoStackHasNoNote() {
        let notes = PullRequestDependencies.stackNotes([item("acme/app", 1), item("acme/app", 2)])
        #expect(notes.isEmpty)
    }

    @Test func aPRNamedButNotGivenHasNoNoteForIt() {
        // Its state isn't known (it may have merged), so nothing is said.
        let notes = PullRequestDependencies.stackNotes([item("acme/app", 2, body: "Depends on acme/api#9")])
        #expect(notes.isEmpty)
    }

    @Test func aMergedPRIsNotWaitedFor() {
        let notes = PullRequestDependencies.stackNotes([
            item("acme/app", 2, body: "Depends on #1"),
            item("acme/app", 1, state: "MERGED"),
        ])
        #expect(notes.isEmpty)
    }

    @Test func aWrittenDependencyBetweenReposGetsANoteEach() {
        let notes = PullRequestDependencies.stackNotes([
            item("acme/app", 2, body: "Depends on acme/api#1"),
            item("acme/api", 1),
        ])
        #expect(notes[PRKey(repo: "acme/app", number: 2)] == "Merge after acme/api#1")
        #expect(notes[PRKey(repo: "acme/api", number: 1)] == "Needed by acme/app#2")
    }

    @Test func repoNamesCompareWithoutCase() {
        let order = PullRequestDependencies.order([
            item("Acme/App", 2, body: "Depends on acme/app#1"),
            item("acme/app", 1),
        ])
        #expect(order.map(\.key.number) == [1, 2])
    }
}
