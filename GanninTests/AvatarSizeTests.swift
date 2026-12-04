import Foundation
import Testing
@testable import Gannin

struct AvatarSizeTests {
    @Test func aGitHubAvatarIsAskedForTwiceItsDisplayedSize() {
        let url = URL(string: "https://avatars.githubusercontent.com/u/123?v=4")
        #expect(Avatar.sized(url, points: 18)?.absoluteString == "https://avatars.githubusercontent.com/u/123?v=4&s=36")
    }

    @Test func theOlderNumberedHostsAreSizedToo() {
        let url = URL(string: "https://avatars2.githubusercontent.com/u/123?v=4")
        #expect(Avatar.sized(url, points: 18)?.absoluteString == "https://avatars2.githubusercontent.com/u/123?v=4&s=36")
        let lookalike = URL(string: "https://avatarsx.githubusercontent.com/u/123?v=4")
        #expect(Avatar.sized(lookalike, points: 18) == lookalike)
    }

    @Test func anExistingSizeIsReplaced() {
        let url = URL(string: "https://avatars.githubusercontent.com/u/123?s=460&v=4")
        #expect(Avatar.sized(url, points: 22)?.absoluteString == "https://avatars.githubusercontent.com/u/123?v=4&s=44")
    }

    @Test func otherHostsAndNoURLAreLeftAlone() {
        let other = URL(string: "https://github.com/octocat.png?size=64")
        #expect(Avatar.sized(other, points: 18) == other)
        #expect(Avatar.sized(nil, points: 18) == nil)
    }
}
