import Foundation

/// What a local session's hooks last wrote in its folder, each trimmed.
nonisolated struct HookFiles: Sendable {
    static let names = ["state", "pr", "changed", "statusline", "review-request", "sandbox"]

    var state, pullRequest, changed, statusLine, reviewRequest, sandbox: String?
    /// The local review gate's requests (`LocalReviewGate`), one text for each
    /// file in its folder, oldest name first. A file still being written (its
    /// name starts with a dot) is left out.
    var gateRequests: [String] = []

    static func read(in directory: URL) -> HookFiles {
        func read(_ name: String) -> String? {
            (try? String(contentsOf: directory.appending(path: name), encoding: .utf8))?.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        let requests = directory.appending(path: LocalReviewGate.requestsFolder, directoryHint: .isDirectory)
        let gate = ((try? FileManager.default.contentsOfDirectory(atPath: requests.path)) ?? []).filter { !$0.hasPrefix(".") }.sorted()
            .compactMap { try? String(contentsOf: requests.appending(path: $0), encoding: .utf8) }
        return HookFiles(state: read("state"), pullRequest: read("pr"), changed: read("changed"), statusLine: read("statusline"),
                         reviewRequest: read("review-request"), sandbox: read("sandbox"), gateRequests: gate)
    }
}

/// Calls `onChange` once, shortly after a session's hook files change.
/// Hooks write with `>`, which rewrites a file that exists in place, so the
/// folder's own events miss it: each file is watched too, and the folder's
/// events pick up files created later.
final class HookFileWatcher {
    private let directory: URL
    private let onChange: () -> Void
    private var folder: DispatchSourceFileSystemObject?
    private var files: [String: DispatchSourceFileSystemObject] = [:]
    /// The local review gate's folder of requests: each is a new file moved
    /// into it, which is an event of the folder, never a write to a file.
    private var requests: DispatchSourceFileSystemObject?
    private var pending: Task<Void, Never>?

    init(directory: URL, onChange: @escaping () -> Void) {
        self.directory = directory
        self.onChange = onChange
        attach()
    }

    // A source that's resumed and never cancelled stays alive with its
    // descriptor open, whatever releases the watcher.
    isolated deinit {
        cancel()
    }

    /// Watches whatever isn't watched yet: the folder and files that didn't
    /// exist at the last attempt.
    func attach() {
        if folder == nil { folder = source(directory.path, mask: .write, name: nil) }
        if requests == nil { requests = source(directory.appending(path: LocalReviewGate.requestsFolder).path, mask: .write, name: nil) }
        for name in HookFiles.names where files[name] == nil {
            files[name] = source(directory.appending(path: name).path, mask: [.write, .extend, .delete, .rename], name: name)
        }
    }

    func cancel() {
        pending?.cancel()
        folder?.cancel()
        folder = nil
        requests?.cancel()
        requests = nil
        for source in files.values { source.cancel() }
        files = [:]
    }

    private func source(_ path: String, mask: DispatchSource.FileSystemEvent, name: String?) -> DispatchSourceFileSystemObject? {
        let descriptor = open(path, O_EVTONLY)
        guard descriptor >= 0 else { return nil }
        let source = DispatchSource.makeFileSystemObjectSource(fileDescriptor: descriptor, eventMask: mask, queue: .main)
        source.setEventHandler { [weak self] in
            MainActor.assumeIsolated { self?.changed(name) }
        }
        source.setCancelHandler { close(descriptor) }
        source.resume()
        return source
    }

    private func changed(_ name: String?) {
        // A deleted or replaced file's descriptor points at the old one.
        if let name, let source = files[name], !source.data.isDisjoint(with: [.delete, .rename]) {
            source.cancel()
            files[name] = nil
        }
        attach()
        // A hook can write several files in a burst.
        pending?.cancel()
        pending = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(50))
            guard !Task.isCancelled else { return }
            self?.onChange()
        }
    }
}
