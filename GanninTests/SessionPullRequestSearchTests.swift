import Foundation
import Testing
@testable import Gannin

@Suite struct SessionPullRequestSearchTests {
    @Test func aSearchAsksForFiveUntilTheSessionHasFourPullRequests() {
        #expect(SessionPRLimits.searchResults(tracking: 0) == 5)
        #expect(SessionPRLimits.searchResults(tracking: 3) == 5)
        #expect(SessionPRLimits.searchResults(tracking: 4) == SessionPRLimits.largeSearchResults)
        #expect(SessionPRLimits.searchResults(tracking: 9) == SessionPRLimits.largeSearchResults)
        #expect(SessionPRLimits.largeSearchResults > SessionPRLimits.defaultSearchResults)
    }

    @Test func theProbeDecodesEachBranchSearchOfARequestIntoItsFingerprints() throws {
        let json = """
        {
          "s0_0": { "nodes": [ { "id": "A", "state": "OPEN" } ] },
          "s0_1": { "nodes": [ { "id": "B", "state": "OPEN" } ] },
          "u0_0": { "id": "C", "state": "OPEN" },
          "s1_0": { "nodes": [ { "id": "D", "state": "MERGED" } ] }
        }
        """
        let response = try JSONDecoder().decode(ProbeResponse.self, from: Data(json.utf8))
        #expect(response.fingerprints[0]?.count == 3)
        #expect(response.fingerprints[1]?.count == 1)
    }

    @Test func theFullReadKeepsTheNodesOfEveryBranchSearchAndEachUrl() throws {
        let json = """
        {
          "s0": { "nodes": [ { "id": "A", "number": 1 } ] },
          "s1": { "nodes": [ { "id": "B", "number": 2 }, { "id": "C", "number": 3 } ] },
          "u0": { "id": "D", "number": 4 }
        }
        """
        let response = try JSONDecoder().decode(SessionPRResponse.self, from: Data(json.utf8))
        // Both searches' nodes are in `searched`, which a URL's PR is not.
        #expect(Set(response.searched.compactMap(\.id)) == ["A", "B", "C"])
        #expect(Set(response.pullRequests.compactMap(\.id)) == ["A", "B", "C", "D"])
    }

    private func session(branch: String = "own") -> CodeSession {
        CodeSession(
            id: UUID(), issue: IssueReference(org: "acme", id: "I_7", number: 7, title: "Tidy", repo: "acme/api", url: URL(string: "https://github.com/acme/api/issues/7")!),
            repo: "acme/api", branch: branch, createdAt: .now
        )
    }

    @Test func aPushedBranchIsKeptOnceAndTheSessionsOwnAndDefaultNamesAreNot() {
        var made = session()
        let first = made.notePushedBranch("agent/x")
        let again = made.notePushedBranch("agent/x")
        let own = made.notePushedBranch("own")
        let defaults = [made.notePushedBranch("main"), made.notePushedBranch("master"), made.notePushedBranch("")]
        #expect(first)
        #expect(!again && !own && !defaults.contains(true))
        #expect(made.searchedBranches == ["own", "agent/x"])
    }

    @Test func onlyTheNewestPushedBranchesAreKeptSoTheLatestIsAlwaysSearched() {
        var made = session()
        for name in ["a", "b", "c", "d", "e", "f"] { made.notePushedBranch(name) }
        #expect(made.searchedBranches == ["own", "c", "d", "e", "f"])
        #expect(made.searchedBranches.count == SessionPRLimits.branches)
    }

    @Test func aBranchPushedAgainMovesToTheEndSoItIsNotTheNextToDrop() {
        var made = session()
        for name in ["a", "b", "c", "d"] { made.notePushedBranch(name) }
        let moved = made.notePushedBranch("a")
        let unchanged = made.notePushedBranch("a")
        made.notePushedBranch("e")
        #expect(moved && !unchanged)
        // `b`, the oldest, drops; `a`, pushed again, stays.
        #expect(made.searchedBranches == ["own", "c", "d", "a", "e"])
    }
}
