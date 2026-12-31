import Foundation
import Network
import Observation

/// A Mac this phone has paired with, known by the fingerprint of its key. `name` is the
/// name it advertises on the network, which is how it's found again.
nonisolated struct PairedMac: Codable, Identifiable, Hashable {
    static let defaultPort = 52417

    var fingerprint: String
    var name: String
    var pairedAt: Date
    /// Where to reach it when its Bonjour advert can't be seen, as over a VPN from a mobile
    /// network: a name or IP address the VPN gives it. Nil for a Mac found only on the network.
    var host: String?
    /// The Port in the Mac's Settings › Remote.
    var port: Int?

    var id: String { fingerprint }

    /// `host` and `port`, when a host is set. The connection is still pinned to this Mac's
    /// key, so an address that leads to another machine fails the handshake.
    var addressEndpoint: NWEndpoint? {
        guard let host = host?.trimmingCharacters(in: .whitespaces), !host.isEmpty,
              let port = NWEndpoint.Port(rawValue: UInt16(clamping: port ?? Self.defaultPort)) else { return nil }
        return .hostPort(host: NWEndpoint.Host(host), port: port)
    }

    var addressLabel: String? {
        guard let host = host?.trimmingCharacters(in: .whitespaces), !host.isEmpty else { return nil }
        return "\(host):\(port ?? Self.defaultPort)"
    }
}

/// The Macs this phone can control, kept on this phone only. A fingerprint is public, so
/// this isn't secret: what keeps another Mac out is the pinned key, not this list.
@MainActor
@Observable
final class PairedMacs {
    static let key = "phone.pairedMacs"

    private(set) var macs: [PairedMac]
    @ObservationIgnored private let defaults: UserDefaults

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        macs = defaults.data(forKey: Self.key).flatMap { try? JSONDecoder().decode([PairedMac].self, from: $0) } ?? []
    }

    func add(_ mac: PairedMac) {
        macs.removeAll { $0.id == mac.id }
        macs.append(mac)
        save()
    }

    /// Changes a paired Mac in place, keeping its place in the list.
    func update(_ mac: PairedMac) {
        guard let index = macs.firstIndex(where: { $0.id == mac.id }) else { return }
        macs[index] = mac
        save()
    }

    func mac(id: String) -> PairedMac? { macs.first { $0.id == id } }

    func remove(_ mac: PairedMac) {
        macs.removeAll { $0.id == mac.id }
        save()
    }

    private func save() {
        defaults.set(try? JSONEncoder().encode(macs), forKey: Self.key)
    }
}
