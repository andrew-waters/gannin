import Foundation
import Testing
@testable import Gannin

struct BackgroundValueTests {
    @Test func buildsOffTheMainThread() async {
        let value = BackgroundValue<Int, Bool>()
        value.update(1) { Thread.isMainThread }
        await value.task?.value
        #expect(value.value == false)
    }

    @Test func inputsThatArriveDuringABuildEndOnTheNewest() async {
        let value = BackgroundValue<Int, Int>()
        let release = DispatchSemaphore(value: 0)
        value.update(1) { release.wait(); return 1 }
        // The first build has started once the main actor has been given up.
        await Task.yield()
        value.update(2) { Issue.record("A superseded build ran"); return 2 }
        value.update(3) { 3 }
        release.signal()
        await value.task?.value
        #expect(value.value == 3)
        #expect(value.key == 3)
    }

    @Test func theSameInputsAreBuiltOnce() async {
        let value = BackgroundValue<Int, Int>()
        value.update(1) { 1 }
        value.update(1) { Issue.record("Built twice"); return 2 }
        await value.task?.value
        value.update(1) { Issue.record("Built twice"); return 3 }
        #expect(value.task == nil)
        #expect(value.value == 1)
    }
}
