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
}
