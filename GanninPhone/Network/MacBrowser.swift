import Foundation
import GanninRemote
import Network
import Observation

/// Looks for Macs advertising Gannin on the local network.
@MainActor
@Observable
final class MacBrowser {
    /// Advertised name to where to reach it.
    private(set) var endpoints: [String: NWEndpoint] = [:]
    /// Set while the system won't let the app browse, usually Local Network being off.
    private(set) var problem: String?
    @ObservationIgnored private var browser: NWBrowser?
    /// Whether the current browse has reported what it found, which a browse that finds nothing may never do.
    @ObservationIgnored private var reported = false

    /// How long a refresh waits for Macs to answer. Bonjour on a local network answers well within it.
    static let refreshSeconds = 2

    func start() {
        guard browser == nil else { return }
        reported = false
        let browser = NWBrowser(for: .bonjour(type: RemoteProtocol.serviceType, domain: nil), using: .tcp)
        browser.stateUpdateHandler = { [weak self] state in
            Task { @MainActor in
                switch state {
                case .ready:
                    self?.problem = nil
                case .waiting, .failed:
                    self?.problem = "Can't look for Macs. Check that Local Network is allowed for Gannin Remote in Settings."
                default:
                    break
                }
            }
        }
        let identity = ObjectIdentifier(browser)
        browser.browseResultsChangedHandler = { [weak self] results, _ in
            var found: [(String, NWEndpoint)] = []
            for result in results {
                if case let .service(name, _, _, _) = result.endpoint { found.append((name, result.endpoint)) }
            }
            let endpoints = Dictionary(found, uniquingKeysWith: { first, _ in first })
            Task { @MainActor in
                // A result from a browse that a refresh has since replaced is out of date.
                guard let self, self.browser.map(ObjectIdentifier.init) == identity else { return }
                self.endpoints = endpoints
                self.reported = true
            }
        }
        browser.start(queue: .main)
        self.browser = browser
    }

    func stop() {
        browser?.cancel()
        browser = nil
        endpoints = [:]
    }

    /// Looks again from scratch, for pull to refresh. The Macs found so far stay listed while it
    /// looks; once `refreshSeconds` is up, a browse that has found nothing clears them, so a Mac
    /// that left without saying so stops showing as on this network.
    func refresh() async {
        browser?.cancel()
        browser = nil
        start()
        let current = browser
        try? await Task.sleep(for: .seconds(Self.refreshSeconds))
        if browser === current, !reported { endpoints = [:] }
    }

    func endpoint(for name: String) -> NWEndpoint? { endpoints[name] }
}
