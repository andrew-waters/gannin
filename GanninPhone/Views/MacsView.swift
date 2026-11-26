import SwiftUI

/// The Macs this phone can control, and whether each is on the network now.
struct MacsView: View {
    @Environment(PairedMacs.self) private var macs
    @Environment(MacBrowser.self) private var browser
    @State private var adding = false
    @State private var addressing: PairedMac?
    @State private var path = NavigationPath()
    @State private var client: RemoteClient?

    var body: some View {
        NavigationStack(path: $path) {
            List {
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
                    NavigationLink(value: mac) {
                        HStack {
                            Image(systemName: "desktopcomputer")
                            VStack(alignment: .leading) {
                                Text(mac.name).font(.headline)
                                Text(reach(mac))
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }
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
            .refreshable { await browser.refresh() }
            .navigationTitle("Macs")
            .navigationDestination(for: PairedMac.self) { mac in
                SessionsView(mac: mac) { client = $0 }
            }
            .toolbar {
                Button("Add a Mac", systemImage: "plus") { adding = true }
            }
            .sheet(isPresented: $adding) { AddMacView() }
            .sheet(item: $addressing) { mac in MacAddressView(mac: mac) }
            .onAppear { browser.start() }
        }
        .onChange(of: path.count) { _, count in
            if count == 0 {
                client?.stop()
                client = nil
            }
        }
        .onDisappear {
            client?.stop()
            client = nil
        }
    }

    /// How the phone will reach the Mac: Bonjour sees it, else by its address, if it has one.
    private func reach(_ mac: PairedMac) -> String {
        if browser.endpoint(for: mac.name) != nil { return "On this network" }
        if let address = mac.addressLabel { return "By address, \(address)" }
        return "Not on this network"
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
