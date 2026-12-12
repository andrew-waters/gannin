import SwiftUI

/// A screen pushed in the one-column layout.
enum PhoneRoute: Hashable {
    case mac(String)
    case session(String)
}

/// The Macs this phone can control, their sessions and the session open.
///
/// On a wide screen (an unfolded or landscape phone) the three sit side by side; on a narrow one
/// each is pushed over the last. Which Mac and session are open, and the connection to the Mac,
/// are kept here rather than in either layout, so folding or turning the phone keeps the place.
struct MacsView: View {
    @Environment(PairedMacs.self) private var macs
    @Environment(MacBrowser.self) private var browser
    @Environment(\.phoneServices) private var services
    @Environment(\.horizontalSizeClass) private var sizeClass
    @State private var adding = false
    @State private var addressing: PairedMac?
    @State private var macID: String?
    @State private var sessionID: String?
    @State private var client: RemoteClient?
    /// The Mac open when the app was last left, reopened at launch; empty for the list of Macs.
    /// Not the session: it may have ended on the Mac since.
    @AppStorage("phone.openMac") private var lastMacID = ""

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
            if macID == nil, macs.mac(id: lastMacID) != nil { macID = lastMacID }
        }
        .onChange(of: macID) { _, id in
            lastMacID = id ?? ""
            connect(to: id)
        }
        .onChange(of: macs.macs) { _, list in
            // A Mac removed while open closes with it.
            if let macID, !list.contains(where: { $0.id == macID }) { self.macID = nil }
        }
        .onDisappear {
            client?.stop()
            client = nil
        }
    }

    // MARK: Layouts

    private var columns: some View {
        NavigationSplitView {
            List(selection: $macID) {
                macRows { mac in MacRow(mac: mac, reach: reach(mac)).tag(mac.id) }
            }
            .modifier(MacListChrome(adding: $adding))
        } content: {
            if let client {
                SessionList(client: client, selection: $sessionID) { sessionID = $0 }
                    .navigationTitle(client.mac.name)
            } else {
                ContentUnavailableView("Choose a Mac", systemImage: "desktopcomputer")
            }
        } detail: {
            NavigationStack {
                if let client, let sessionID {
                    SessionView(client: client, sessionID: sessionID) { self.sessionID = nil }
                        // A new session starts on its own screen, not on whatever the last one had pushed.
                        .id(sessionID)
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
                switch route {
                case .mac:
                    if let client {
                        // Opening a session pushes it, as the path follows `sessionID`.
                        SessionList(client: client, selection: nil) { sessionID = $0 }
                            .navigationTitle(client.mac.name)
                    }
                case .session(let id):
                    if let client { SessionView(client: client, sessionID: id) { sessionID = nil } }
                }
            }
        }
    }

    /// The one-column layout's screens, read from and written to the open Mac and session.
    private var path: Binding<[PhoneRoute]> {
        Binding {
            guard let macID else { return [] }
            return [.mac(macID)] + (sessionID.map { [.session($0)] } ?? [])
        } set: { routes in
            var mac: String?
            var session: String?
            for route in routes {
                switch route {
                case .mac(let id): mac = id
                case .session(let id): session = id
                }
            }
            macID = mac
            sessionID = mac == nil ? nil : session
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
    private func connect(to id: String?) {
        sessionID = nil
        client?.stop()
        client = nil
        guard let id, let mac = macs.mac(id: id) else { return }
        // On the same network Bonjour finds it; elsewhere, its address. Read each time, so an
        // address set or changed while connecting is used on the next try.
        let made = RemoteClient(mac: mac, security: services.security, endpoint: { [browser, macs] in
            browser.endpoint(for: mac.name) ?? macs.mac(id: mac.id)?.addressEndpoint
        })
        client = made
        made.start()
    }

    /// How the phone will reach the Mac: Bonjour sees it, else by its address, if it has one.
    private func reach(_ mac: PairedMac) -> String {
        if browser.endpoint(for: mac.name) != nil { return "On this network" }
        if let address = mac.addressLabel { return "By address, \(address)" }
        return "Not on this network"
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
