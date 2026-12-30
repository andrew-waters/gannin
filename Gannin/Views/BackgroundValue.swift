import Observation

/// A value built off the main actor from inputs that change, one build at a
/// time. Inputs that arrive during a build wait for it, and only the newest of
/// them is built next. Every build's result is published, so a store that
/// changes faster than a build finishes can't hold the value back for ever:
/// compare `key` to tell how current `value` is.
@Observable
final class BackgroundValue<Key: Equatable & Sendable, Value: Sendable> {
    private(set) var value: Value?
    /// What `value` was built from.
    private(set) var key: Key?
    @ObservationIgnored private var pending: (key: Key, build: @Sendable () -> Value)?
    @ObservationIgnored private var building: Key?
    /// The builds in flight, for tests to wait on.
    @ObservationIgnored private(set) var task: Task<Void, Never>?

    /// Asks for the value of `key`. `build` runs off the main actor, so it
    /// takes what it reads from the stores as captured values.
    func update(_ key: Key, build: @escaping @Sendable () -> Value) {
        guard key != (pending?.key ?? building ?? self.key) else { return }
        pending = (key, build)
        guard task == nil else { return }
        task = Task {
            while let next = pending {
                pending = nil
                building = next.key
                let built = await Task.detached(priority: .userInitiated, operation: next.build).value
                value = built
                self.key = next.key
                building = nil
            }
            task = nil
        }
    }
}
