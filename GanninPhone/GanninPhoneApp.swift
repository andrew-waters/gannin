import SwiftUI

@main
struct GanninPhoneApp: App {
    @State private var lock = AppLock()
    @State private var macs = PairedMacs()
    @State private var browser = MacBrowser()
    /// Above `RootView`, so the Mac and session open outlast the lock replacing the screen.
    @State private var place = OpenPlace()
    @Environment(\.scenePhase) private var scenePhase

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(lock)
                .environment(macs)
                .environment(browser)
                .environment(place)
                .onChange(of: scenePhase) { _, phase in
                    switch phase {
                    case .background:
                        lock.wentToBackground()
                        place.client?.wentToBackground()
                    case .active:
                        lock.becameActive()
                        place.client?.becameActive()
                    default: break
                    }
                }
        }
    }
}
