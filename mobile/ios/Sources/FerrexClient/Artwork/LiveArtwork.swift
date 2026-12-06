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
///
/// It follows the session as `LiveClientData` does:
/// - Ready binds the account's partition; a renewal of the same grant changes
///   nothing. Another account, server or grant starts over, and the previous
///   account's blobs are purged.
/// - A trip through a not-ready state keeps everything: what is cached stays
///   on screen, and when the manifest cannot be read the cached copy is shown.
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
         now: @escaping @MainActor () -> ContinuousClock.Instant = { ContinuousClock.now }) {
        self.transport = transport
        self.disk = disk
        self.policy = policy
        self.now = now
        memory = ArtworkMemoryCache(costLimit: policy.budget.memoryBytes)
        fetchGate = ArtworkGate(limit: policy.fetchLimit)
        batcher = ArtworkManifestBatcher(
            window: policy.manifestWindow,
            fetch: { [weak self] keys in
                guard let self else { return .failure(.unavailable("Artwork is not available")) }
                return try await self.transport.manifest(keys)
            },
            deliver: { [weak self] key, status in self?.remember(status, for: key) })
        warning = MemoryWarningObserver { [weak self] in self?.memory.removeAll() }
    }

    /// The live artwork over `session`'s request seam, cached under Caches.
    static func over(_ session: SessionModel) -> LiveArtwork {
        LiveArtwork(transport: NativeArtworkTransport(send: { [weak session] request in
            guard let session else { throw NativeRequestError.notReady }
            return try await session.send(request)
        }), disk: ArtworkDiskCache(directory: ArtworkDiskCache.defaultDirectory))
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
        if let hit = memory.image(for: key, covering: target) { return Self.image(hit, scale: scale) }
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

    private enum Resolution {
        case token(String)
        /// The manifest could not be read: an outage, so a cached copy may show.
        case outage(ArtworkFailure)
        case failed(ArtworkFailure)
        case cancelled
    }

    private enum Attempt {
        case loaded(ArtworkDecoded)
        case failed(ArtworkFailure)
        case cancelled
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
        let token: String
        var cached: ArtworkDiskCache.Entry?
        var offline = false
        switch await resolve(key, generation: generation) {
        case .token(let resolved):
            token = resolved
        case .outage(let failure):
            offline = true
            // Offline: what this account cached under this grant still shows.
            await diskOrder?.value
            guard current(generation) else { return .cancelled }
            guard let entry = await disk.entry(for: key, in: partition) else { return .failed(failure) }
            cached = entry
            token = entry.token
        case .failed(let failure):
            return .failed(failure)
        case .cancelled:
            return .cancelled
        }
        guard current(generation) else { return .cancelled }

        if cached == nil {
            await diskOrder?.value
            guard current(generation) else { return .cancelled }
            if let entry = await disk.entry(for: key, in: partition), entry.token == token { cached = entry }
        }
        if let cached {
            guard current(generation) else { return .cancelled }
            if let decoded = await decode(cached.bytes, for: key, covering: target, generation: generation) {
                return .loaded(decoded)
            }
            guard current(generation) else { return .cancelled }
            // A cached copy that no longer decodes is dropped, and read again
            // when the manifest named its token.
            await disk.remove(key, in: partition)
            guard !offline else { return .failed(.invalid("Cached image no longer decodes")) }
        }

        let blobKey = BlobKey(generation: generation, token: token, category: key.category)
        let budget = policy.budget.blobBytes(for: key.category)
        guard let fetched = await blobs.value(for: blobKey, work: { [weak self] in
            await self?.fetch(token, budget: budget) ?? nil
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
        await disk.store(blob.bytes, token: token, for: key, in: partition)
        return .loaded(decoded)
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

    private func fetch(_ token: String, budget: Int) async -> Result<ArtworkBlob, ArtworkFailure>? {
        guard await fetchGate.enter() else { return nil }
        defer { fetchGate.leave() }
        do { return try await transport.blob(token, budget: budget) } catch { return nil }
    }

    /// Decodes off the main actor and keeps the pixels when still current.
    private func decode(_ bytes: Data, for key: ArtworkKey, covering target: ArtworkTarget,
                        generation: UInt64) async -> ArtworkDecoded? {
        guard ArtworkFormat.sniff(bytes) != nil,
              let decoded = try? await decoder.decode(bytes, covering: target, maximumPixels: policy.budget.sourcePixels),
              current(generation) else { return nil }
        memory.insert(decoded, for: key)
        return decoded
    }

    private func remember(_ status: ArtworkManifestStatus, for key: ArtworkKey) {
        guard case .ready(let token) = status else { return }
        if tokens.count >= policy.memoLimit { tokens.removeAll(keepingCapacity: true) }
        tokens[key] = token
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
