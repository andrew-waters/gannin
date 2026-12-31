import SwiftUI

/// A screen pushed in the one-column layout.
enum PhoneRoute: Hashable {
    case mac(String)
    case session(String)
    /// Your pull requests on the open Mac.
    case pullRequests
    /// Your issues on the open Mac.
    case issues
    /// The open Mac's sessions waiting on you.
    case needsYou
}

/// A list shown in place of a session.
enum PhoneList: Hashable {
    case pullRequests
    case issues
    case needsYou

    var route: PhoneRoute {
        switch self {
        case .pullRequests: .pullRequests
        case .issues: .issues
        case .needsYou: .needsYou
        }
    }
}

/// Which Mac and session are open, and the connection to that Mac. Held by the app, above the
/// lock and both layouts: the lock replaces `MacsView` while it's up, so unlocking comes back to
/// the same place, and folding or turning the phone keeps it. The Mac is also kept across
/// launches; the session isn't, as it may have ended on the Mac since.
@MainActor
@Observable
final class OpenPlace {
    static let macKey = "phone.openMac"

    var macID: String? {
        didSet { UserDefaults.standard.set(macID ?? "", forKey: Self.macKey) }
    }
    /// The open session. Opening one closes Your pull requests, Your issues or Needs you, which take
    /// the same place.
    var sessionID: String? {
        didSet { if sessionID != nil { list = nil } }
    }
    /// Your pull requests, Your issues or Needs you, when one is open in place of a session.
    var list: PhoneList? {
        didSet { if list != nil { sessionID = nil } }
    }
    /// The connection to the open Mac, while `MacsView` is showing. Screens read it from here, not
    /// from a value captured when they were pushed: one pushed before the connection was made
    /// would otherwise stay empty.
    var client: RemoteClient?

    init() {
        let saved = UserDefaults.standard.string(forKey: Self.macKey) ?? ""
        macID = saved.isEmpty ? nil : saved
    }
}

/// The Macs this phone can control, their sessions and the session open.
///
/// On a wide screen (an unfolded or landscape phone) the three sit side by side; on a narrow one
/// each is pushed over the last. Which Mac and session are open, and the connection to the Mac,
/// are kept in `OpenPlace` rather than in either layout, so folding or turning the phone, or
/// locking it, keeps the place.
struct MacsView: View {
    @Environment(PairedMacs.self) private var macs
    @Environment(MacBrowser.self) private var browser
    @Environment(OpenPlace.self) private var place
    @Environment(\.phoneServices) private var services
    @Environment(\.horizontalSizeClass) private var sizeClass
    @State private var adding = false
    @State private var addressing: PairedMac?

    private var client: RemoteClient? { place.client }

    var body: some View {
        Group {
            if sizeClass == .regular {
                columns
            } else {
                stack
            }
        }
        .sheet(isPresented: $adding) { AddMacView() }
        .sheet(item: $addressing) { mac in MacAddressView(mac: mac) }
        .onAppear {
            browser.start()
            if let id = place.macID, macs.mac(id: id) == nil { place.macID = nil }
            // Back from the lock or a launch: the Mac and session open before, reconnected.
            if place.client == nil { connect(to: place.macID, keepingSession: true) }
        }
        .onChange(of: place.macID) { _, id in
            connect(to: id, keepingSession: false)
        }
        .onChange(of: macs.macs) { _, list in
            // A Mac removed while open closes with it.
            if let macID = place.macID, !list.contains(where: { $0.id == macID }) { place.macID = nil }
        }
        .onDisappear {
            place.client?.stop()
            place.client = nil
        }
    }

    // MARK: Layouts

    private var columns: some View {
        @Bindable var place = place
        return NavigationSplitView {
            List(selection: $place.macID) {
                macRows { mac in MacRow(mac: mac, reach: reach(mac)).tag(mac.id) }
            }
            .modifier(MacListChrome(adding: $adding))
        } content: {
            if let client {
                SessionList(client: client, selection: $place.sessionID) { place.sessionID = $0 }
                    .navigationTitle(client.mac.name)
                    .modifier(ListButtons(place: place))
            } else {
                ContentUnavailableView("Choose a Mac", systemImage: "desktopcomputer")
            }
        } detail: {
            NavigationStack {
                if let client, let sessionID = place.sessionID {
                    SessionView(client: client, sessionID: sessionID) { place.sessionID = nil }
                        // A new session starts on its own screen, not on whatever the last one had pushed.
                        .id(sessionID)
                } else if let client, place.list == .pullRequests {
                    OwnPullRequestsView(client: client)
                } else if let client, place.list == .issues {
                    OwnIssuesView(client: client) { place.sessionID = $0 }
                } else if let client, place.list == .needsYou {
                    NeedsYouView(client: client) { place.sessionID = $0 }
                } else {
                    ContentUnavailableView("Choose a session", systemImage: "terminal")
                }
            }
        }
    }

    private var stack: some View {
        NavigationStack(path: path) {
            List {
                macRows { mac in
                    NavigationLink(value: PhoneRoute.mac(mac.id)) { MacRow(mac: mac, reach: reach(mac)) }
                }
            }
            .modifier(MacListChrome(adding: $adding))
            .navigationDestination(for: PhoneRoute.self) { route in
                RouteScreen(place: place, route: route)
            }
        }
    }

    /// The one-column layout's screens, read from and written to the open Mac and session.
    private var path: Binding<[PhoneRoute]> {
        Binding {
            guard let macID = place.macID else { return [] }
            if let list = place.list { return [.mac(macID), list.route] }
            return [.mac(macID)] + (place.sessionID.map { [.session($0)] } ?? [])
        } set: { routes in
            var mac: String?
            var session: String?
            var list: PhoneList?
            for route in routes {
                switch route {
                case .mac(let id): mac = id
                case .session(let id): session = id
                case .pullRequests: list = .pullRequests
                case .issues: list = .issues
                case .needsYou: list = .needsYou
                }
            }
            place.macID = mac
            place.sessionID = mac == nil ? nil : session
            if mac == nil || session != nil { place.list = nil } else { place.list = list }
        }
    }

    @ViewBuilder
    private func macRows<Row: View>(@ViewBuilder row: @escaping (PairedMac) -> Row) -> some View {
        if let problem = browser.problem {
            Section {
                Text(problem)
                Button("Open Settings") {
                    if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
                }
            }
        }
        if macs.macs.isEmpty {
            ContentUnavailableView("No Macs paired", systemImage: "desktopcomputer", description: Text("On your Mac, open Settings › Remote and choose Pair a Phone, then add it here."))
        }
        ForEach(macs.macs) { mac in
            row(mac)
                .swipeActions(edge: .leading) {
                    Button("Address", systemImage: "network") { addressing = mac }.tint(.blue)
                }
                .contextMenu {
                    Button("Address…", systemImage: "network") { addressing = mac }
                }
        }
        .onDelete { offsets in
            for index in offsets { macs.remove(macs.macs[index]) }
        }
    }

    // MARK: Connection

    /// One connection, to the Mac open now: a new one when another is chosen, none when none is.
    /// `keepingSession` keeps the session (or Your pull requests, Your issues or Needs you) open, when
    /// reconnecting to the same Mac.
    private func connect(to id: String?, keepingSession: Bool) {
        if !keepingSession {
            place.sessionID = nil
            place.list = nil
        }
        place.client?.stop()
        place.client = nil
        guard let id, let mac = macs.mac(id: id) else { return }
        // On the same network Bonjour finds it; elsewhere, its address. Read each time, so an
        // address set or changed while connecting is used on the next try.
        let made = RemoteClient(mac: mac, security: services.security, endpoint: { [browser, macs] in
            browser.endpoint(for: mac.name) ?? macs.mac(id: mac.id)?.addressEndpoint
        })
        place.client = made
        made.start()
    }

    /// How the phone will reach the Mac: Bonjour sees it, else by its address, if it has one.
    private func reach(_ mac: PairedMac) -> String {
        if browser.endpoint(for: mac.name) != nil { return "On this network" }
        if let address = mac.addressLabel { return "By address, \(address)" }
        return "Not on this network"
    }
}

/// A screen pushed in the one-column layout. It reads the connection from `place` in its own body,
/// so one pushed before the connection was made fills in once it is.
private struct RouteScreen: View {
    let place: OpenPlace
    let route: PhoneRoute

    var body: some View {
        if let client = place.client {
            switch route {
            case .mac:
                // Opening a session pushes it, as the path follows `sessionID`.
                SessionList(client: client, selection: nil) { place.sessionID = $0 }
                    .navigationTitle(client.mac.name)
                    .modifier(ListButtons(place: place))
            case .session(let id):
                SessionView(client: client, sessionID: id) { place.sessionID = nil }
            case .pullRequests:
                OwnPullRequestsView(client: client)
            case .issues:
                // A session opened from here replaces the list, as the path follows `sessionID`.
                OwnIssuesView(client: client) { place.sessionID = $0 }
            case .needsYou:
                // Opening a session from here replaces the list, as for Your issues.
                NeedsYouView(client: client) { place.sessionID = $0 }
            }
        } else {
            ProgressView("Connecting…")
        }
    }
}

/// Opens Needs you, Your pull requests or Your issues from the session list, in both layouts:
/// through `place`, so the one-column path and the wide layout's detail column both follow it.
private struct ListButtons: ViewModifier {
    let place: OpenPlace

    func body(content: Content) -> some View {
        content.toolbar {
            // Badged with the count from every tab, so a prompt under the tab not shown isn't missed.
            Button("Needs you", systemImage: "hand.raised") { place.list = .needsYou }
                .badge(place.client?.state.needsYou.count ?? 0)
            Button("Your pull requests", systemImage: "arrow.triangle.pull") { place.list = .pullRequests }
            Button("Your issues", systemImage: "smallcircle.filled.circle") { place.list = .issues }
        }
    }
}

/// The list of Macs' title, Add a Mac and pull to refresh, the same in both layouts.
private struct MacListChrome: ViewModifier {
    @Environment(MacBrowser.self) private var browser
    @Binding var adding: Bool

    func body(content: Content) -> some View {
        content
            .refreshable { await browser.refresh() }
            .navigationTitle("Macs")
            .toolbar {
                Button("Add a Mac", systemImage: "plus") { adding = true }
            }
    }
}

private struct MacRow: View {
    let mac: PairedMac
    let reach: String

    var body: some View {
        HStack {
            Image(systemName: "desktopcomputer")
            VStack(alignment: .leading) {
                Text(mac.name).font(.headline)
                Text(reach)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
    }
}

/// Where to reach a paired Mac when Bonjour can't see it: over a VPN from a mobile network, say.
private struct MacAddressView: View {
    @Environment(PairedMacs.self) private var macs
    @Environment(\.dismiss) private var dismiss
    let mac: PairedMac
    @State private var host = ""
    @State private var port = ""

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField("Host name or IP address", text: $host)
                        .textContentType(.URL)
                        .keyboardType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    TextField("Port", text: $port, prompt: Text(String(PairedMac.defaultPort)))
                        .keyboardType(.numberPad)
                } footer: {
                    Text("Used when \(mac.name) isn't on the same network as this phone. Give the name or address your VPN gives the Mac, and the Port shown in Settings › Remote on the Mac. On the same network the phone still finds it by itself.")
                }
                if !host.isEmpty, portNumber == nil {
                    Section { Text("The port is a number from 1024 to 65535.").foregroundStyle(.red) }
                }
            }
            .navigationTitle("Address of \(mac.name)")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save") {
                        var changed = mac
                        let trimmed = host.trimmingCharacters(in: .whitespaces)
                        changed.host = trimmed.isEmpty ? nil : trimmed
                        changed.port = trimmed.isEmpty ? nil : portNumber
                        macs.update(changed)
                        dismiss()
                    }
                    .disabled(!host.trimmingCharacters(in: .whitespaces).isEmpty && portNumber == nil)
                }
            }
            .onAppear {
                host = mac.host ?? ""
                port = mac.port.map(String.init) ?? ""
            }
        }
    }

    /// The typed port, the default when left empty, nil when it isn't a usable port.
    private var portNumber: Int? {
        let typed = port.trimmingCharacters(in: .whitespaces)
        guard !typed.isEmpty else { return PairedMac.defaultPort }
        guard let number = Int(typed), (1024...65535).contains(number) else { return nil }
        return number
    }
}
