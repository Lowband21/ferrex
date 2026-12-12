import Foundation
import UIKit
import FerrexDesign
import FerrexFoundation
import FerrexPresentationCore

/// The live composition's artwork (report slice 8, IMG-01 and IMG-02): Browse
/// cards' and detail pages' images, read through the verified session's
/// request seam and kept in bounded caches scoped to the signed-in account.
///
/// - Resolve: a slot's (image id, category) is resolved through the image
///   manifest, batched across the slots that ask together; a Ready token is
///   remembered for the binding. Browse and Home backdrops are read at the
///   smallest sized tier that covers the card's own width (the manifest's
///   JSON leg, with Android's tier function and cache key; Android measures
///   the screen instead of the card); detail backdrops at the server's
///   original size. Pending is asked again after the server's delay (at least
///   `minimumPendingDelay`, at most `maximumPendingDelay`) for as long as the
///   slot is on screen, as Android asks again for every visible key.
/// - Read: a cached blob is used when the manifest names the same token;
///   otherwise the blob is read through `NativeArtworkTransport` (budget,
///   declared type, magic bytes), at most `fetchLimit` at once.
/// - Decode: off the main actor with ImageIO, downsampled to the slot's pixel
///   size (Detail passes it; Browse uses `ArtworkTarget.browse`).
/// - Keep: decoded pixels in `ArtworkMemoryCache` (cleared on a memory
///   warning), blobs in `ArtworkDiskCache` (per server, account and grant).
/// - Cancel: a slot that leaves the screen cancels its task; the read, retry
///   or decode it waited on is cancelled when no other slot waits on it. The
///   task's life bounds every retry: the delays below bound only their rate.
/// - Fail: an outage is tried again for as long as the slot is on screen,
///   first after `outageDelay`, doubling up to `maximumOutageDelay`. Any other
///   failure answers nil, so the slot shows its placeholder, and is remembered
///   (`failureMemory`) so a card scrolled back does not ask again at once. A
///   token whose blob failed is forgotten, so the manifest is asked again.
/// - Offline: when the manifest cannot be read (an outage), or the device's
///   network goes down while the slot waits for it (`networkChanged`), the
///   bound account's cached copy shows. Its request would otherwise wait for
///   connectivity until the session's request times out (120 s). The copy is
///   read only from the bound partition (`ArtworkDiskCache` admits no other)
///   once the disk has caught up with the session, and is shown only while
///   the binding that read it is current. A copy shown this way is not
///   confirmed: when a manifest answer that was already on its way later
///   names another token or says Failed, the copy is dropped from memory. An
///   answer that comes while the copy is still being read or decoded counts
///   as if it had come first: another token reads the new blob, and Failed
///   fails the slot. Failed never removes the blob from disk: the server also
///   answers Failed for transient errors, and isolation does not need it,
///   since a change of access is a new partition, whose admission purges
///   every other partition's blobs.
///
/// It follows the session as `LiveClientData` does:
/// - Ready binds the account's partition; a renewal of the same grant changes
///   nothing. Another account, server or grant starts over, and the previous
///   account's blobs are purged.
/// - A trip through a not-ready state keeps everything: what is cached stays
///   on screen, and when the manifest cannot be read the cached copy is shown.
/// - The network path is watched from the first ready state until sign-out.
/// - A refusal of content access (or an outage the last grant no longer
///   covers) serves nothing until the same scope is ready again; blobs stay.
/// - Sign-out, an expired login, another account or server, Reset connection
///   and Clear cache purge the affected blobs. Signed out or expired purges its
///   server's blobs even when this process never saw that account ready.
///
/// Nothing happens before the first ready state, so building it is inert.
@MainActor
final class LiveArtwork: BrowseImageSource, DetailImageSource, ClientDataSession {
    struct Policy: Sendable {
        var budget = ArtworkBudget.standard
        /// How long the manifest batch waits for more slots to ask.
        var manifestWindow: Duration = .milliseconds(16)
        var minimumPendingDelay: Duration = .milliseconds(250)
        var maximumPendingDelay: Duration = .seconds(5)
        /// How long a missing or unreadable image is not asked for again.
        var failureMemory: Duration = .seconds(30)
        /// After an outage a slot on screen tries again after `outageDelay`,
        /// doubling up to `maximumOutageDelay` (Android's 5 s retry).
        var outageDelay: Duration = .seconds(1)
        var maximumOutageDelay: Duration = .seconds(5)
        var fetchLimit = 4
        /// The most tokens and remembered failures kept for a binding; past it
        /// the oldest knowledge is dropped and asked for again when needed.
        var memoLimit = 20_000

        static let standard = Policy()
    }

    let policy: Policy
    private let transport: any ArtworkTransport
    private let disk: ArtworkDiskCache
    private let decoder = ArtworkDecoder()
    private let memory: ArtworkMemoryCache
    private let now: @MainActor () -> ContinuousClock.Instant
    private let fetchGate: ArtworkGate
    private let loads = ArtworkSharedWork<LoadKey, ArtworkDecoded?>()
    private let blobs = ArtworkSharedWork<BlobKey, Result<ArtworkBlob, ArtworkFailure>?>()
    private var batcher: ArtworkManifestBatcher!
    private var warning: MemoryWarningObserver?

    /// The bound account's partition; nil while signed out.
    private(set) var partition: LibraryPartition?
    /// The bound scope's content access was withdrawn: nothing is served.
    private(set) var withdrawn = false
    /// Moves forward whenever what may be served changes; work begun under an
    /// older value is dropped.
    private var generation: UInt64 = 0
    /// Ready tokens the manifest gave this binding.
    private var tokens: [ArtworkKey: String] = [:]
    /// Keys not asked for again until then.
    private var failures: [ArtworkKey: ContinuousClock.Instant] = [:]
    /// Tokens of cached copies shown offline, before a manifest answer named them.
    private var shownOffline: [ArtworkKey: String] = [:]
    /// What the manifest answered about a key, per attempt listening for it
    /// (`listen(for:)`): an attempt that may show a cached copy unconfirmed
    /// hears the answers that come while it reads or decodes the copy.
    private var heard: [ArtworkKey: [UInt64: Heard]] = [:]
    private var listenSerial: UInt64 = 0
    /// The device has no network path: the manifest cannot answer until it
    /// has one, since the session's requests wait for connectivity.
    private(set) var networkDown = false
    /// Manifest waits that stop when the network goes down, by serial.
    private var networkSensitive: [UInt64: Task<Resolution, Never>] = [:]
    /// Serials of the waits the network stopped (the network may be back by
    /// the time a wait sees it ended).
    private var stoppedByNetwork: Set<UInt64> = []
    private var networkSerial: UInt64 = 0
    /// The device's network path (`over(_:)` only; tests set it by hand),
    /// watched from the first ready state until sign-out, so building stays inert.
    private var network: NetworkPathObserver?
    private(set) var watchesNetwork = false
    /// The last disk admission or purge; disk work waits for it, so the disk
    /// always follows the session's order.
    private var diskOrder: Task<Void, Never>?

    private struct LoadKey: Hashable, Sendable {
        let generation: UInt64
        let key: ArtworkKey
        let target: ArtworkTarget
    }

    private struct BlobKey: Hashable, Sendable {
        let generation: UInt64
        let token: String
        let category: ArtworkCategory
    }

    init(transport: any ArtworkTransport, disk: ArtworkDiskCache, policy: Policy = .standard,
         fetchGate: ArtworkGate? = nil,
         now: @escaping @MainActor () -> ContinuousClock.Instant = { ContinuousClock.now }) {
        self.transport = transport
        self.disk = disk
        self.policy = policy
        self.now = now
        memory = ArtworkMemoryCache(costLimit: policy.budget.memoryBytes)
        self.fetchGate = fetchGate ?? ArtworkGate(limit: policy.fetchLimit)
        batcher = ArtworkManifestBatcher(
            window: policy.manifestWindow,
            fetch: { [weak self] keys in
                guard let self else { return .failure(.unavailable("Artwork is not available")) }
                try Task.checkCancellation()
                let generation = self.generation
                let probe = PlaybackDiagnostics.shared.begin(.artworkManifest, classifyUse: true)
                do {
                    let result = try await self.transport.manifest(keys)
                    if let probe, self.current(generation) {
                        switch result {
                        case .failure: probe.finish(.failed)
                        case .success(let statuses):
                            let pending = statuses.values.contains { if case .pending = $0 { true } else { false } }
                            probe.finish(pending ? .pending : .completed)
                        }
                    } else { probe?.finish(.cancelled) }
                    return result
                } catch {
                    probe?.finish(error is CancellationError || !self.current(generation) ? .cancelled : .failed)
                    throw error
                }
            },
            deliver: { [weak self] key, status in self?.remember(status, for: key) })
        warning = MemoryWarningObserver { [weak self] in self?.memory.removeAll() }
    }

    /// The live artwork over `session`'s request seam, cached under Caches,
    /// following the device's network path.
    static func over(_ session: SessionModel) -> LiveArtwork {
        let artwork = LiveArtwork(transport: NativeArtworkTransport(send: { [weak session] request in
            guard let session else { throw NativeRequestError.notReady }
            return try await session.send(request)
        }), disk: ArtworkDiskCache(directory: ArtworkDiskCache.defaultDirectory))
        artwork.network = NetworkPathObserver { [weak artwork] change in
            artwork?.networkChanged(available: change == .changed)
        }
        return artwork
    }

    // MARK: Sources

    func image(for key: BrowseImageKey) async -> UIImage? {
        guard let artwork = ArtworkKey(key) else { return nil }
        return await image(artwork, covering: .browse(artwork.category), scale: 1)
    }

    func image(for key: BrowseImageKey, pixelWidth: CGFloat) async -> UIImage? {
        guard let artwork = ArtworkKey(key, pixelWidth: pixelWidth) else { return nil }
        return await image(artwork, covering: .browse(artwork.category), scale: 1)
    }

    func image(for ref: DetailImageRef, size: CGSize, scale: CGFloat) async -> UIImage? {
        guard let artwork = ArtworkKey(ref), size.width > 0, size.height > 0 else { return nil }
        return await image(artwork, covering: ArtworkTarget(size: size, scale: scale), scale: max(scale, 1))
    }

    /// `key` decoded to cover `target`, or nil (the slot's placeholder).
    func image(_ key: ArtworkKey, covering target: ArtworkTarget, scale: CGFloat) async -> UIImage? {
        guard partition != nil, !withdrawn else { return nil }
        let memoryRead = PlaybackDiagnostics.shared.begin(.artworkMemory)
        if let hit = memory.image(for: key, covering: target) {
            memoryRead?.finish(.cached)
            return Self.image(hit, scale: scale)
        }
        if let until = failures[key] {
            guard now() >= until else { return nil }
            failures[key] = nil
        }
        let generation = self.generation
        let work = LoadKey(generation: generation, key: key, target: target)
        let loaded = await loads.value(for: work) { [weak self] in
            await self?.load(key, covering: target, generation: generation) ?? nil
        }
        guard let decoded = loaded ?? nil, current(generation) else { return nil }
        return Self.image(decoded, scale: scale)
    }

    private static func image(_ decoded: ArtworkDecoded, scale: CGFloat) -> UIImage {
        UIImage(cgImage: decoded.image.cgImage, scale: scale, orientation: .up)
    }

    // MARK: Loading

    private enum Resolution: Sendable {
        case token(String)
        /// The manifest could not be read: an outage, so a cached copy may show.
        case outage(ArtworkFailure)
        /// The network went down before the manifest answered, and this is the
        /// bound account's cached copy.
        case offline(ArtworkDiskCache.Entry)
        case failed(ArtworkFailure)
        case cancelled
    }

    private enum Attempt {
        case loaded(ArtworkDecoded)
        case failed(ArtworkFailure)
        /// The manifest named another token while a cached copy was read:
        /// tried again at once, with that token.
        case superseded
        case cancelled
    }

    private enum Heard {
        case nothing
        case ready(String)
        case failed(String)
    }

    /// Loads `key`, trying again after an outage (with a doubling delay, at
    /// most `maximumOutageDelay`) for as long as the slot is on screen, so a
    /// card that asked during a reconnect or a network blip shows its artwork
    /// once the server answers. The slot's task ends the loop: leaving the
    /// screen cancels it, and a new binding moves the generation.
    private func load(_ key: ArtworkKey, covering target: ArtworkTarget, generation: UInt64) async -> ArtworkDecoded? {
        var delay = policy.outageDelay
        while true {
            switch await attempt(key, covering: target, generation: generation) {
            case .loaded(let decoded):
                return decoded
            case .superseded:
                continue
            case .cancelled:
                return nil
            case .failed(let failure):
                guard failure.isOutage else {
                    fail(key, failure, generation: generation)
                    return nil
                }
                do { try await Task.sleep(for: delay) } catch { return nil }
                guard current(generation) else { return nil }
                delay = min(delay * 2, policy.maximumOutageDelay)
            }
        }
    }

    private func attempt(_ key: ArtworkKey, covering target: ArtworkTarget, generation: UInt64) async -> Attempt {
        guard let partition, current(generation) else { return .cancelled }
        // With no token remembered, a cached copy may show unconfirmed; from
        // here on the manifest's answers about `key` are heard, so one that
        // comes before the copy is shown is applied to it.
        let listener = tokens[key] == nil ? listen(for: key) : nil
        defer { if let listener { stopListening(listener, for: key) } }
        let token: String
        var cached: ArtworkDiskCache.Entry?
        // The outage a cached copy stands in for, when it shows unconfirmed.
        var offline: ArtworkFailure?
        let resolving = PlaybackDiagnostics.shared.begin(.artworkResolve)
        let remembered = listener == nil
        switch await resolveUnlessOffline(key, generation: generation, partition: partition) {
        case .token(let resolved):
            resolving?.finish(remembered ? .cached : .completed)
            token = resolved
        case .outage(let failure):
            resolving?.finish(.failed)
            // Offline: what this account cached under this grant still shows.
            guard let entry = await cachedCopy(of: key, in: partition, generation: generation) else {
                return current(generation) ? .failed(failure) : .cancelled
            }
            cached = entry
            token = entry.token
            offline = failure
        case .offline(let entry):
            resolving?.finish(.cached)
            cached = entry
            token = entry.token
            offline = .unavailable("Network unavailable")
        case .failed(let failure):
            resolving?.finish(.failed)
            return .failed(failure)
        case .cancelled:
            resolving?.finish(.cancelled)
            return .cancelled
        }
        guard current(generation) else { return .cancelled }

        if cached == nil {
            let diskRead = PlaybackDiagnostics.shared.begin(.artworkDiskRead)
            await diskOrder?.value
            guard current(generation) else { diskRead?.finish(.cancelled); return .cancelled }
            if let entry = await disk.entry(for: key, in: partition), entry.token == token { cached = entry }
            diskRead?.finish(current(generation) ? (cached == nil ? .completed : .cached) : .cancelled)
        }
        if let cached {
            guard current(generation) else { return .cancelled }
            if let decoded = await decode(cached.bytes, for: key, covering: target, generation: generation) {
                guard offline != nil else { return .loaded(decoded) }
                // Unconfirmed: an answer heard meanwhile counts as if it had
                // come first; with none, a later answer corrects the copy.
                switch heardVerdict(by: listener, about: key) {
                case .nothing:
                    showedOffline(cached.token, for: key)
                case .ready(let named) where named == cached.token:
                    break
                case .ready:
                    memory.remove(key)
                    return .superseded
                case .failed(let reason):
                    // The slot fails (and is remembered as failed); the blob
                    // stays on disk, since Failed may be transient.
                    memory.remove(key)
                    return .failed(.missing(reason))
                }
                return .loaded(decoded)
            }
            guard current(generation) else { return .cancelled }
            // A cached copy that no longer decodes is dropped, and read again
            // when the manifest named its token; offline, the slot tries again
            // as after any outage, with nothing cached to fall back on.
            await disk.remove(key, in: partition)
            if let offline { return .failed(offline) }
        }

        let blobKey = BlobKey(generation: generation, token: token, category: key.category)
        let budget = policy.budget.blobBytes(for: key.category)
        guard let fetched = await blobs.value(for: blobKey, work: { [weak self] in
            await self?.fetch(token, budget: budget, generation: generation) ?? nil
        }) ?? nil, current(generation) else { return .cancelled }
        let blob: ArtworkBlob
        switch fetched {
        case .success(let value): blob = value
        case .failure(let failure): return .failed(failure)
        }
        guard let decoded = await decode(blob.bytes, for: key, covering: target, generation: generation) else {
            return current(generation) ? .failed(.invalid("Image could not be decoded")) : .cancelled
        }
        guard current(generation) else { return .cancelled }
        let write = PlaybackDiagnostics.shared.begin(.artworkDiskWrite)
        let stored = await disk.store(blob.bytes, token: token, for: key, in: partition)
        write?.finish(current(generation) ? (stored ? .completed : .failed) : .cancelled)
        return .loaded(decoded)
    }

    /// `resolve`, unless the network goes down before the manifest answers
    /// and the bound account has a cached copy: then that copy (`.offline`).
    /// The request already sent goes on, and its answer is still heard
    /// (`remember`). With nothing cached the slot waits for the manifest, as
    /// it does online.
    private func resolveUnlessOffline(_ key: ArtworkKey, generation: UInt64,
                                      partition: LibraryPartition) async -> Resolution {
        if tokens[key] != nil { return await resolve(key, generation: generation) }
        if !networkDown {
            // The wait runs as its own task, which `networkChanged` cancels when
            // the network goes down; the slot's own cancellation reaches it too.
            networkSerial &+= 1
            let serial = networkSerial
            let wait = Task { await self.resolve(key, generation: generation) }
            networkSensitive[serial] = wait
            let answer = await withTaskCancellationHandler {
                await wait.value
            } onCancel: {
                wait.cancel()
            }
            networkSensitive[serial] = nil
            let stopped = stoppedByNetwork.remove(serial) != nil
            guard stopped, case .cancelled = answer, !Task.isCancelled, current(generation) else { return answer }
        }
        if let entry = await cachedCopy(of: key, in: partition, generation: generation) { return .offline(entry) }
        guard current(generation), !Task.isCancelled else { return .cancelled }
        return await resolve(key, generation: generation)
    }

    /// The bound account's cached blob for `key`, read once the disk has
    /// caught up with the session; nil when there is none or the binding
    /// changed meanwhile. The disk admits only the bound partition, so nothing
    /// cached for another server, account or grant is ever read here.
    private func cachedCopy(of key: ArtworkKey, in partition: LibraryPartition,
                            generation: UInt64) async -> ArtworkDiskCache.Entry? {
        await diskOrder?.value
        guard current(generation) else { return nil }
        let entry = await disk.entry(for: key, in: partition)
        return current(generation) ? entry : nil
    }

    /// The manifest's token for `key`: remembered for this binding, else asked
    /// for, again after each Pending delay until the slot's task ends.
    private func resolve(_ key: ArtworkKey, generation: UInt64) async -> Resolution {
        if let token = tokens[key] { return .token(token) }
        while true {
            guard let answer = await batcher.status(of: key), current(generation) else { return .cancelled }
            switch answer {
            case .success(.ready(let token)):
                return .token(token)
            case .success(.failed(let reason)):
                return .failed(.missing(reason))
            case .success(.pending(let milliseconds)):
                let delay = min(max(Duration.milliseconds(Int64(clamping: milliseconds)), policy.minimumPendingDelay),
                                policy.maximumPendingDelay)
                do { try await Task.sleep(for: delay) } catch { return .cancelled }
                guard current(generation) else { return .cancelled }
            case .failure(let failure):
                return failure.isOutage ? .outage(failure) : .failed(failure)
            }
        }
    }

    private func fetch(_ token: String, budget: Int, generation: UInt64) async -> Result<ArtworkBlob, ArtworkFailure>? {
        guard current(generation), !Task.isCancelled else { return nil }
        let queue = PlaybackDiagnostics.shared.begin(.artworkQueue)
        guard await fetchGate.enter() else { queue?.finish(.cancelled); return nil }
        defer { fetchGate.leave() }
        // A slot can be handed off just before the binding changes, while
        // this task is still waiting for its turn on the main actor.
        guard current(generation), !Task.isCancelled else { queue?.finish(.cancelled); return nil }
        queue?.finish()
        let fetch = PlaybackDiagnostics.shared.begin(.artworkFetch, classifyUse: true)
        do {
            let result = try await transport.blob(token, budget: budget)
            if !current(generation) { fetch?.finish(.cancelled) }
            else if case .success = result { fetch?.finish() }
            else { fetch?.finish(.failed) }
            return result
        } catch {
            fetch?.finish(error is CancellationError || !current(generation) ? .cancelled : .failed)
            return nil
        }
    }

    /// Decodes off the main actor and keeps the pixels when still current.
    private func decode(_ bytes: Data, for key: ArtworkKey, covering target: ArtworkTarget,
                        generation: UInt64) async -> ArtworkDecoded? {
        let probe = PlaybackDiagnostics.shared.begin(.artworkDecode, classifyUse: true)
        guard ArtworkFormat.sniff(bytes) != nil,
              let decoded = try? await decoder.decode(bytes, covering: target, maximumPixels: policy.budget.sourcePixels),
              current(generation) else {
            probe?.finish(current(generation) ? .failed : .cancelled)
            return nil
        }
        probe?.finish()
        memory.insert(decoded, for: key)
        return decoded
    }

    /// Every status a manifest answer brings, whether or not a slot still
    /// waits for it.
    private func remember(_ status: ArtworkManifestStatus, for key: ArtworkKey) {
        if let listeners = heard[key] {
            let verdict: Heard? = switch status {
            case .ready(let token): .ready(token)
            case .failed(let reason): .failed(reason)
            case .pending: nil
            }
            if let verdict { heard[key] = listeners.mapValues { _ in verdict } }
        }
        if let shown = shownOffline[key] {
            switch status {
            case .ready(let token):
                shownOffline[key] = nil
                // A copy shown offline that the manifest replaced is dropped,
                // so the next ask reads the blob the manifest names.
                if token != shown { memory.remove(key) }
            case .failed:
                // Not confirmed: the copy is dropped from memory. Its blob
                // stays on disk, since the server also answers Failed for
                // transient errors; a change of access is a new partition,
                // which purges the others' blobs when admitted.
                shownOffline[key] = nil
                memory.remove(key)
            case .pending:
                break
            }
        }
        guard case .ready(let token) = status else { return }
        if tokens.count >= policy.memoLimit { tokens.removeAll(keepingCapacity: true) }
        tokens[key] = token
    }

    /// Hears the manifest's answers about `key` until `stopListening`.
    private func listen(for key: ArtworkKey) -> UInt64 {
        listenSerial &+= 1
        heard[key, default: [:]][listenSerial] = .nothing
        return listenSerial
    }

    private func stopListening(_ listener: UInt64, for key: ArtworkKey) {
        heard[key]?[listener] = nil
        if heard[key]?.isEmpty == true { heard[key] = nil }
    }

    /// What `listener` has heard the manifest answer about `key` so far.
    private func heardVerdict(by listener: UInt64?, about key: ArtworkKey) -> Heard {
        guard let listener, let verdict = heard[key]?[listener] else { return .nothing }
        return verdict
    }

    /// Remembers that `key`'s copy of blob `token` showed before a manifest
    /// answer named it.
    private func showedOffline(_ token: String, for key: ArtworkKey) {
        if shownOffline.count >= policy.memoLimit { shownOffline.removeAll(keepingCapacity: true) }
        shownOffline[key] = token
    }

    /// Remembers a failure that trying again would not change (never an
    /// outage, which `load` keeps trying).
    private func fail(_ key: ArtworkKey, _ failure: ArtworkFailure, generation: UInt64) {
        guard current(generation) else { return }
        // A token whose blob is gone or unusable is asked for again next time:
        // the server may have replaced it.
        tokens[key] = nil
        let instant = now()
        if failures.count >= policy.memoLimit { failures = failures.filter { $0.value > instant } }
        if failures.count >= policy.memoLimit { failures.removeAll(keepingCapacity: true) }
        failures[key] = instant.advanced(by: policy.failureMemory)
    }

    private func current(_ generation: UInt64) -> Bool {
        generation == self.generation && partition != nil && !withdrawn
    }

    // MARK: Session

    /// The device's network path. While it is down, a slot with a cached copy
    /// shows it instead of waiting for the manifest (a hint only: it never
    /// changes what may be served).
    func networkChanged(available: Bool) {
        networkDown = !available
        guard networkDown else { return }
        let waiting = networkSensitive
        networkSensitive = [:]
        for (serial, wait) in waiting {
            stoppedByNetwork.insert(serial)
            wait.cancel()
        }
    }

    func follow(_ state: NativeSessionState) {
        switch state {
        case .ready(let identity):
            bind(LibraryScope(identity).partition)
        case .signedOut(let server, _), .expired(let server):
            signOut(purging: server)
        case .noServer:
            signOut(purging: nil)
        case .failed(let failure) where failure.withdrawsContent:
            withdraw()
        case .idle, .connecting, .authenticating, .failed:
            break
        }
    }

    func clearCaches(server: ServerKey, account: AccountKey?) {
        let bound = partition
        if let bound, bound.server == server, account == nil || bound.account == account { reset() }
        onDisk { disk in
            await disk.purge(server: server, account: account)
            // A bound account that was cleared starts over, signed in as it is.
            if let bound { await disk.admit(bound) }
        }
    }

    private func bind(_ next: LibraryPartition) {
        guard next != partition else {
            // A renewal changes nothing; access back under the same grant serves again.
            withdrawn = false
            return
        }
        let previous = partition
        reset()
        partition = next
        withdrawn = false
        if let network, !watchesNetwork {
            network.start()
            watchesNetwork = true
        }
        onDisk { disk in
            if let previous, previous.server != next.server || previous.account != next.account {
                await disk.purge(server: previous.server, account: previous.account)
            }
            await disk.admit(next)
        }
    }

    /// Nothing read under the bound scope is served until it is ready again;
    /// its blobs stay on disk for then.
    private func withdraw() {
        guard partition != nil, !withdrawn else { return }
        reset()
        withdrawn = true
    }

    /// Nothing stays bound; the bound account's blobs are purged, and with
    /// `server`, every account's on that server.
    private func signOut(purging server: ServerKey?) {
        let previous = partition
        reset()
        partition = nil
        withdrawn = false
        if watchesNetwork {
            network?.stop()
            watchesNetwork = false
            networkDown = false
        }
        onDisk { disk in
            if let previous { await disk.purge(server: previous.server, account: previous.account) }
            if let server { await disk.purge(server: server, account: nil) }
            await disk.revoke()
        }
    }

    /// Drops every decode, token and remembered failure and cancels the work
    /// in flight; work begun before is dropped when it ends.
    private func reset() {
        generation &+= 1
        loads.cancelAll()
        blobs.cancelAll()
        batcher.cancelAll()
        memory.removeAll()
        tokens.removeAll()
        failures.removeAll()
        shownOffline.removeAll()
        heard.removeAll()
    }

    /// Runs `step` on the disk after every earlier step.
    private func onDisk(_ step: @escaping @Sendable (ArtworkDiskCache) async -> Void) {
        let previous = diskOrder
        let disk = self.disk
        diskOrder = Task {
            await previous?.value
            await step(disk)
        }
    }

    /// Waits until the disk has caught up with the session (tests).
    func diskSettled() async {
        await diskOrder?.value
    }

    // MARK: Measures (tests and diagnostics)

    var memoryMeasures: (cost: Int, images: Int) { (memory.totalCost, memory.count) }
    var rememberedTokens: Int { tokens.count }
    var runningLoads: Int { loads.runningCount }
}

/// The memory warning, for as long as its owner lives.
private final class MemoryWarningObserver {
    private let token: any NSObjectProtocol

    @MainActor
    init(_ action: @escaping @MainActor @Sendable () -> Void) {
        token = NotificationCenter.default.addObserver(forName: UIApplication.didReceiveMemoryWarningNotification,
                                                       object: nil, queue: .main) { _ in
            MainActor.assumeIsolated { action() }
        }
    }

    deinit {
        NotificationCenter.default.removeObserver(token)
    }
}

/// Several data sources that follow the session, in order.
@MainActor
final class ClientDataSessions: ClientDataSession {
    let members: [any ClientDataSession]

    init(_ members: [any ClientDataSession]) {
        self.members = members
    }

    func follow(_ state: NativeSessionState) {
        for member in members { member.follow(state) }
    }

    func clearCaches(server: ServerKey, account: AccountKey?) {
        for member in members { member.clearCaches(server: server, account: account) }
    }
}

extension ClientData {
    /// This data with `artwork` for Browse cards and detail pages; the artwork
    /// follows the session after the data it was composed with.
    func withArtwork(_ artwork: LiveArtwork) -> ClientData {
        var data = self
        data.browseImages = artwork
        data.detailImages = artwork
        var sessions: [any ClientDataSession] = []
        if let session { sessions.append(session) }
        sessions.append(artwork)
        data.session = ClientDataSessions(sessions)
        return data
    }
}
