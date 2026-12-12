import Foundation
import UIKit
import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

/// The live artwork pipeline on the fake server: resolution, decoding,
/// caching, demand and cancellation, and the session's scope rules. No
/// network or Keychain; the disk is in memory unless a test says otherwise.
final class LiveArtworkTests: XCTestCase {
    private typealias F = ArtworkFixtures

    // MARK: Resolution and caching

    /// A card's poster: one manifest request, one blob read, decoded to cover
    /// Browse's poster size, kept in memory and on disk; asking again reads nothing.
    @MainActor
    func testAPosterIsResolvedReadDecodedAndKept() async throws {
        let capture = PlaybackProbeCapture()
        capture.start()
        defer { capture.stop() }
        let harness = ArtworkHarness()
        await harness.bind()
        let loaded = await harness.poster(1)
        let image = try XCTUnwrap(loaded)
        XCTAssertEqual(image.cgImage?.width, 640, "1000 × 1500 covering 640 × 960")
        XCTAssertEqual(image.cgImage?.height, 960)
        XCTAssertEqual(harness.server.manifestKeys, [[F.key(1)]])
        XCTAssertEqual(harness.server.blobRequests.map(\.path), ["api/v1/images/blob/" + F.token(for: F.key(1))])
        XCTAssertEqual(harness.server.requests.map(\.maximumResponseBytes),
                       [ArtworkBudget.standard.manifestBytes, ArtworkBudget.standard.posterBytes], "Each read's budget is its limit")
        let stored = await harness.disk.measures()
        XCTAssertEqual(stored.files, 1)

        let again = await harness.poster(1)
        XCTAssertTrue(again?.cgImage === image.cgImage, "Served from memory")
        XCTAssertEqual(harness.server.requests.count, 2)
        XCTAssertEqual(capture.events.map(\.phase), [.artworkManifest, .artworkResolve, .artworkDiskRead,
                                                    .artworkQueue, .artworkFetch, .artworkDecode,
                                                    .artworkDiskWrite, .artworkMemory])
        XCTAssertEqual(capture.events.last?.outcome, .cached)
        let json = String(decoding: try JSONEncoder().encode(capture.events), as: UTF8.self)
        for value in [F.token(for: F.key(1)), LibraryFixtures.id(1), "api/v1", "blob/"] {
            XCTAssertFalse(json.localizedCaseInsensitiveContains(value))
        }
    }

    /// A detail slot passes its size: the backdrop is decoded for it at the
    /// display scale, and a smaller slot for the same artwork is served from it.
    @MainActor
    func testDetailArtworkIsDecodedForItsSlot() async throws {
        let harness = ArtworkHarness()
        harness.server.defaultBlob = F.image(width: 1_920, height: 1_080)
        await harness.bind()
        let ref = DetailImageRef(key: LibraryFixtures.id(2), role: .backdrop)
        let loaded = await harness.artwork.image(for: ref, size: CGSize(width: 390, height: 220), scale: 3)
        let image = try XCTUnwrap(loaded)
        XCTAssertEqual(image.scale, 3)
        let pixels = try XCTUnwrap(image.cgImage)
        XCTAssertGreaterThanOrEqual(pixels.width, 1_170)
        XCTAssertGreaterThanOrEqual(pixels.height, 660)
        XCTAssertLessThan(pixels.width, 1_920, "Downsampled")
        let smaller = await harness.artwork.image(for: ref, size: CGSize(width: 100, height: 56), scale: 3)
        XCTAssertTrue(smaller?.cgImage === pixels)
        XCTAssertEqual(harness.server.requests.count, 2)

        let still = DetailImageRef(key: LibraryFixtures.id(3), role: .still)
        _ = await harness.artwork.image(for: still, size: CGSize(width: 160, height: 90), scale: 2)
        XCTAssertEqual(harness.server.manifestKeys.last, [F.key(3, .episode)], "A still is the manifest's episode category")
    }

    /// Slots that ask together share one manifest request; two slots showing
    /// the same artwork share one blob read.
    @MainActor
    func testSlotsThatAskTogetherShareRequests() async throws {
        let harness = ArtworkHarness()
        await harness.bind()
        let artwork = harness.artwork
        let numbers = [1, 2, 3, 4, 5, 1]
        let loads = numbers.map { number in
            Task { await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(number), category: .poster)) != nil }
        }
        for load in loads {
            let shown = await load.value
            XCTAssertTrue(shown)
        }
        XCTAssertEqual(harness.server.manifestKeys.count, 1)
        XCTAssertEqual(Set(harness.server.manifestKeys.first ?? []), Set((1...5).map { F.key($0) }))
        XCTAssertEqual(harness.server.blobRequests.count, 5)
    }

    /// The server is still preparing the image: the slot asks again after the
    /// server's delay until it is ready.
    @MainActor
    func testPendingArtworkIsAskedForAgainUntilReady() async throws {
        let harness = ArtworkHarness()
        harness.server.pendingRounds[F.key(1)] = 2
        await harness.bind()
        let image = await harness.poster(1)
        XCTAssertNotNil(image)
        XCTAssertEqual(harness.server.manifestKeys, [[F.key(1)], [F.key(1)], [F.key(1)]])
    }

    /// Still pending (a cold cache after a scan): the slot keeps asking for as
    /// long as it is on screen, as Android asks again for every visible key,
    /// and stops when it leaves, remembering no failure.
    @MainActor
    func testPendingArtworkIsAskedForAgainWhileTheSlotIsOnScreen() async throws {
        let harness = ArtworkHarness()
        harness.server.pendingRounds[F.key(1)] = 1_000_000
        await harness.bind()
        let artwork = harness.artwork
        let slot = Task { await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(1), category: .poster)) != nil }
        await F.eventually { harness.server.manifestKeys.count >= 12 }
        XCTAssertGreaterThanOrEqual(harness.server.manifestKeys.count, 12, "No limit on the rounds")
        slot.cancel()
        let shown = await slot.value
        XCTAssertFalse(shown)
        await F.eventually { artwork.runningLoads == 0 }
        XCTAssertEqual(artwork.runningLoads, 0)
        let asked = harness.server.manifestKeys.count
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(harness.server.manifestKeys.count, asked, "Nothing is asked once the slot left")

        harness.server.pendingRounds[F.key(1)] = 0
        let ready = await harness.poster(1)
        XCTAssertNotNil(ready, "Asked again at once when the slot comes back")
    }

    /// The item has no such artwork: the placeholder, not asked for again
    /// until the failure memory passes.
    @MainActor
    func testMissingArtworkIsNotAskedForAgainAtOnce() async throws {
        let harness = ArtworkHarness()
        harness.server.statuses[F.key(1)] = .failed(reason: "Image not found")
        await harness.bind()
        let missing = await harness.poster(1)
        XCTAssertNil(missing)
        let again = await harness.poster(1)
        XCTAssertNil(again)
        XCTAssertEqual(harness.server.requests.count, 1)
        harness.clock.advance(.seconds(31))
        _ = await harness.poster(1)
        XCTAssertEqual(harness.server.requests.count, 2)
    }

    /// A slot that asked during an outage (a reconnect, a network blip) tries
    /// again for as long as it is on screen and shows its artwork once answers
    /// resume, however long the outage lasted; a slot that leaves stops trying.
    @MainActor
    func testAnOutageIsTriedAgainWhileTheSlotIsOnScreen() async throws {
        let harness = ArtworkHarness()
        await harness.bind()
        harness.server.outages = 2
        let image = await harness.poster(1)
        XCTAssertNotNil(image)
        XCTAssertEqual(harness.server.manifestKeys.count, 3, "Two outages, then the answer")

        let artwork = harness.artwork
        harness.server.failure = .unreachable
        let lasting = Task { await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(2), category: .poster)) != nil }
        await F.eventually { harness.server.manifestKeys.count >= 3 + 10 }
        XCTAssertGreaterThanOrEqual(harness.server.manifestKeys.count, 3 + 10, "No limit on the tries")
        harness.server.failure = nil
        let shown = await lasting.value
        XCTAssertTrue(shown, "Shown once answers resume")

        harness.server.failure = .unreachable
        let leaving = Task { await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(3), category: .poster)) != nil }
        let before = harness.server.manifestKeys.count
        await F.eventually { harness.server.manifestKeys.count >= before + 2 }
        leaving.cancel()
        let left = await leaving.value
        XCTAssertFalse(left)
        await F.eventually { artwork.runningLoads == 0 }
        XCTAssertEqual(artwork.runningLoads, 0)
        let asked = harness.server.manifestKeys.count
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(harness.server.manifestKeys.count, asked, "A slot that left stops trying")
    }

    /// A blob that is gone (the server replaced it) drops its token, so the
    /// next try asks the manifest again and reads the new blob.
    @MainActor
    func testABlobThatIsGoneIsResolvedAgain() async throws {
        let harness = ArtworkHarness()
        let key = F.key(1)
        harness.server.blobs[F.token(for: key)] = NativeResponse(status: 404)
        await harness.bind()
        let gone = await harness.poster(1)
        XCTAssertNil(gone)
        XCTAssertEqual(harness.artwork.rememberedTokens, 0)
        harness.server.statuses[key] = .ready(token: F.token(for: key, revision: 1))
        harness.clock.advance(.seconds(31))
        let replaced = await harness.poster(1)
        XCTAssertNotNil(replaced)
        XCTAssertEqual(harness.server.manifestKeys.count, 2)
        XCTAssertEqual(harness.server.blobRequests.last?.path, "api/v1/images/blob/" + F.token(for: key, revision: 1))
    }

    /// Answers that fail the transport's checks, or do not decode, show the
    /// placeholder and keep nothing.
    @MainActor
    func testBlobsThatFailTheirChecksShowThePlaceholderAndAreNotKept() async throws {
        var policy = ArtworkHarness.testPolicy
        policy.budget.posterBytes = 200_000
        let harness = ArtworkHarness(policy: policy)
        harness.server.blobs[F.token(for: F.key(1))] = F.jpegResponse(Data("<html>".utf8), contentType: "text/html")
        harness.server.blobs[F.token(for: F.key(2))] = F.jpegResponse(contentType: "image/png")
        harness.server.blobs[F.token(for: F.key(3))] = F.jpegResponse(F.poster + Data(repeating: 0, count: 250_000))
        harness.server.blobs[F.token(for: F.key(4))] = F.jpegResponse(Data([0xFF, 0xD8, 0xFF]) + Data(repeating: 0, count: 64))
        await harness.bind()
        for number in 1...4 {
            let image = await harness.poster(number)
            XCTAssertNil(image, "Key \(number)")
        }
        XCTAssertEqual(harness.server.blobRequests.count, 4)
        let stored = await harness.disk.measures()
        XCTAssertEqual(stored.files, 0)
        XCTAssertEqual(harness.artwork.memoryMeasures.images, 0)
    }

    @MainActor
    func testNothingIsAskedForBeforeReadyOrForKeysThatAreNotImageIds() async throws {
        let harness = ArtworkHarness()
        let early = await harness.poster(1)
        XCTAssertNil(early, "No account is bound")
        await harness.bind()
        let fixtureKey = await harness.artwork.image(for: BrowseImageKey(iid: "movie-poster", category: .poster))
        XCTAssertNil(fixtureKey)
        let zeroSize = await harness.artwork.image(for: DetailImageRef(key: LibraryFixtures.id(1), role: .poster), size: .zero, scale: 3)
        XCTAssertNil(zeroSize)
        XCTAssertEqual(harness.server.requests, [])
    }

    // MARK: Sized backdrops

    /// A Home card's backdrop is read at the tier that covers its pixel width,
    /// through the manifest's JSON leg. Each tier and the detail page's unsized
    /// backdrop are resolved, read and kept (in memory and on disk) on their own.
    @MainActor
    func testACardBackdropIsReadAtTheTierThatCoversIt() async throws {
        let directory = F.temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let harness = ArtworkHarness(directory: directory)
        harness.server.defaultBlob = F.image(width: 780, height: 439)
        await harness.bind()
        let card = BrowseImageKey(iid: LibraryFixtures.id(1), category: .backdrop)
        let continueCard = await harness.artwork.image(for: card, pixelWidth: 744)
        let shown = try XCTUnwrap(continueCard)
        let sized = F.key(1, .backdrop, .w780)
        XCTAssertEqual(harness.server.manifestKeys, [[sized]])
        XCTAssertEqual(harness.server.manifestRequests.map(\.accept), [.json])
        XCTAssertEqual(harness.server.blobRequests.map(\.path), ["api/v1/images/blob/" + F.token(for: sized)])

        let unknownWidth = await harness.artwork.image(for: card)
        XCTAssertTrue(unknownWidth?.cgImage === shown.cgImage, "w780 again, from memory")
        let wider = await harness.artwork.image(for: card, pixelWidth: 1_170)
        XCTAssertNotNil(wider)
        let detail = await harness.artwork.image(for: DetailImageRef(key: LibraryFixtures.id(1), role: .backdrop),
                                                 size: CGSize(width: 390, height: 220), scale: 3)
        XCTAssertNotNil(detail)
        XCTAssertEqual(harness.server.manifestKeys, [[sized], [F.key(1, .backdrop, .w1280)], [F.key(1, .backdrop)]])
        XCTAssertEqual(harness.server.manifestRequests.map(\.accept), [.json, .json, .flatBuffers])
        XCTAssertEqual(harness.server.blobRequests.count, 3)
        XCTAssertEqual(Set(harness.server.blobRequests.map(\.maximumResponseBytes)), [ArtworkBudget.standard.backdropBytes])
        XCTAssertEqual(harness.artwork.memoryMeasures.images, 3)
        XCTAssertEqual(F.storedFiles(directory).count, 3)
    }

    /// Posters and sized backdrops that ask together go in separate requests,
    /// so a JSON leg that fails leaves the posters shown.
    @MainActor
    func testASizedLegThatFailsLeavesThePostersShown() async throws {
        var policy = ArtworkHarness.testPolicy
        policy.manifestWindow = .milliseconds(200)
        let harness = ArtworkHarness(policy: policy)
        harness.server.sizedManifestOverride = NativeResponse(status: 400)
        await harness.bind()
        let artwork = harness.artwork
        let poster = Task { await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(1), category: .poster)) != nil }
        let backdrop = Task {
            await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(2), category: .backdrop), pixelWidth: 600) != nil
        }
        let posterShown = await poster.value
        let backdropShown = await backdrop.value
        XCTAssertTrue(posterShown)
        XCTAssertFalse(backdropShown)
        XCTAssertEqual(harness.server.manifestKeys.count, 2, "One window, two requests")
        XCTAssertEqual(Set(harness.server.manifestKeys), [[F.key(1)], [F.key(2, .backdrop, .w780)]])
    }

    // MARK: Demand and cancellation

    /// A slot that leaves the screen cancels its read when no other slot waits on it.
    @MainActor
    func testAnOffScreenSlotCancelsItsBlobRead() async throws {
        let capture = PlaybackProbeCapture()
        capture.start()
        defer { capture.stop() }
        let harness = ArtworkHarness()
        harness.server.holdBlobs = true
        await harness.bind()
        let artwork = harness.artwork
        let slot = Task { await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(1), category: .poster)) != nil }
        await F.eventually { harness.server.waitingCount == 1 }
        slot.cancel()
        let shown = await slot.value
        XCTAssertFalse(shown)
        await F.eventually { harness.server.cancelled.count == 1 }
        XCTAssertEqual(harness.server.cancelled, ["api/v1/images/blob/" + F.token(for: F.key(1))])
        await F.eventually { capture.events.contains { $0.phase == .artworkFetch } }
        XCTAssertEqual(capture.events.filter { $0.phase == .artworkFetch }.map(\.outcome), [.cancelled])
        XCTAssertFalse(capture.events.contains { $0.phase == .artworkDecode })
        await F.eventually { artwork.runningLoads == 0 }
        XCTAssertEqual(artwork.runningLoads, 0)
        XCTAssertEqual(artwork.memoryMeasures.images, 0)
    }

    /// A queued read can receive its permit in the same actor turn that
    /// withdraws access. The task has not resumed to consume it yet.
    @MainActor
    func testSignOutAfterPermitHandoffCancelsTheBlobBeforeSending() async throws {
        let server = FakeArtworkServer()
        let policy = ArtworkHarness.testPolicy
        let disk = ArtworkDiskCache(directory: nil, budget: policy.budget.diskBytes)
        let gate = ArtworkGate(limit: 1)
        let artwork = LiveArtwork(transport: server.transport(), disk: disk, policy: policy, fetchGate: gate)
        artwork.follow(.ready(F.identity()))
        await artwork.diskSettled()
        let reserved = await gate.enter()
        XCTAssertTrue(reserved)
        let slot = Task { await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(1), category: .poster)) != nil }
        await F.eventually { gate.waitingCount == 1 }
        XCTAssertEqual(gate.waitingCount, 1)

        gate.leave()
        artwork.follow(.noServer(nil))
        let capture = PlaybackProbeCapture()
        capture.start()
        defer { capture.stop() }
        let shown = await slot.value
        XCTAssertFalse(shown)
        await F.eventually { gate.running == 0 }
        XCTAssertEqual(gate.running, 0)
        XCTAssertTrue(server.blobRequests.isEmpty)
        XCTAssertTrue(capture.events.isEmpty)
    }

    /// Another slot still waiting keeps the shared read alive.
    @MainActor
    func testASlotStillWaitingKeepsASharedReadAlive() async throws {
        let harness = ArtworkHarness()
        harness.server.holdBlobs = true
        await harness.bind()
        let artwork = harness.artwork
        let key = BrowseImageKey(iid: LibraryFixtures.id(1), category: .poster)
        let leaving = Task { await artwork.image(for: key) != nil }
        let staying = Task { await artwork.image(for: key) != nil }
        await F.eventually { harness.server.waitingCount == 1 }
        leaving.cancel()
        let left = await leaving.value
        XCTAssertFalse(left)
        for _ in 0..<50 { await Task.yield() }
        XCTAssertEqual(harness.server.cancelled, [], "The other slot still waits")
        harness.server.release()
        let shown = await staying.value
        XCTAssertTrue(shown)
        XCTAssertEqual(harness.server.blobRequests.count, 1)
    }

    /// A slot cancelled while its key waits for the manifest batch is not sent.
    @MainActor
    func testAKeyWhoseSlotLeftBeforeTheBatchIsNotSent() async throws {
        var policy = ArtworkHarness.testPolicy
        policy.manifestWindow = .milliseconds(200)
        let harness = ArtworkHarness(policy: policy)
        await harness.bind()
        let artwork = harness.artwork
        let leaving = Task { await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(1), category: .poster)) != nil }
        let staying = Task { await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(2), category: .poster)) != nil }
        for _ in 0..<50 { await Task.yield() }
        leaving.cancel()
        let left = await leaving.value
        XCTAssertFalse(left)
        let shown = await staying.value
        XCTAssertTrue(shown)
        XCTAssertEqual(harness.server.manifestKeys, [[F.key(2)]])
    }

    // MARK: Disk reuse and offline

    /// After a relaunch the manifest names the same token: the cached blob is
    /// decoded and nothing is read; a new token reads the new blob.
    @MainActor
    func testACachedBlobIsReusedWhileTheManifestNamesItsToken() async throws {
        let directory = F.temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let first = ArtworkHarness(directory: directory)
        await first.bind()
        _ = await first.poster(1)
        _ = await first.poster(2)

        let second = ArtworkHarness(directory: directory)
        second.server.statuses[F.key(2)] = .ready(token: F.token(for: F.key(2), revision: 1))
        await second.bind()
        let reused = await second.poster(1)
        XCTAssertNotNil(reused)
        let replaced = await second.poster(2)
        XCTAssertNotNil(replaced)
        XCTAssertEqual(second.server.blobRequests.map(\.path), ["api/v1/images/blob/" + F.token(for: F.key(2), revision: 1)])
        let stored = await second.disk.measures()
        XCTAssertEqual(stored.files, 2)
    }

    /// Offline (no answer, or the session not ready): the signed-in account's
    /// cached copy still shows. A refusal shows nothing.
    @MainActor
    func testOfflineTheCachedCopyShowsButARefusalDoesNot() async throws {
        let directory = F.temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let first = ArtworkHarness(directory: directory)
        await first.bind()
        _ = await first.poster(1)

        let offline = ArtworkHarness(directory: directory)
        offline.server.failure = .unreachable
        await offline.bind()
        let image = await offline.poster(1)
        XCTAssertNotNil(image)
        XCTAssertEqual(offline.server.blobRequests.count, 0)
        // Nothing cached: the slot keeps trying until it leaves.
        let offlineArtwork = offline.artwork
        let uncached = Task {
            await offlineArtwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(2), category: .poster)) != nil
        }
        await F.eventually { offline.server.manifestKeys.count >= 3 }
        XCTAssertGreaterThanOrEqual(offline.server.manifestKeys.count, 3)
        uncached.cancel()
        let shownUncached = await uncached.value
        XCTAssertFalse(shownUncached)

        // The session not ready, thrown from inside FerrexClient (the inert runtime).
        let runtime = InertSessionRuntime()
        let notReady = LiveArtwork(transport: NativeArtworkTransport(send: { request in try await runtime.send(request) }),
                                   disk: ArtworkDiskCache(directory: directory), policy: ArtworkHarness.testPolicy)
        notReady.follow(.ready(F.identity()))
        await notReady.diskSettled()
        let cached = await notReady.image(for: BrowseImageKey(iid: LibraryFixtures.id(1), category: .poster))
        XCTAssertNotNil(cached)

        let refused = ArtworkHarness(directory: directory)
        refused.server.manifestOverride = NativeResponse(status: 403)
        await refused.bind()
        let none = await refused.poster(1)
        XCTAssertNil(none, "Android shows no stale copy after 401, 403 or 404")
    }

    /// The network goes down while the session still reads ready: the
    /// manifest request would wait for connectivity, so a slot with a cached
    /// copy shows it at once and the request goes on; a slot with nothing
    /// cached keeps waiting. Already down, nothing is asked for a cached key.
    @MainActor
    func testWhenTheNetworkGoesDownACachedCopyShowsWithoutWaitingForTheManifest() async throws {
        let directory = F.temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let first = ArtworkHarness(directory: directory)
        await first.bind()
        _ = await first.poster(1)

        let harness = ArtworkHarness(directory: directory)
        harness.server.holdManifest = true
        await harness.bind()
        let artwork = harness.artwork
        let cached = Task { await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(1), category: .poster)) != nil }
        let uncached = Task { await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(2), category: .poster)) != nil }
        await F.eventually { harness.server.waitingCount == 1 }
        XCTAssertEqual(harness.server.waitingCount, 1, "Online, both slots wait for the manifest")
        XCTAssertEqual(artwork.runningLoads, 2)
        artwork.networkChanged(available: false)
        let shown = await cached.value
        XCTAssertTrue(shown, "The cached copy shows once the network is down")
        XCTAssertEqual(harness.server.blobRequests.count, 0)
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(artwork.runningLoads, 1, "Nothing cached: still waiting for the manifest")
        XCTAssertEqual(harness.server.cancelled, [], "The request already sent goes on")
        uncached.cancel()
        let shownUncached = await uncached.value
        XCTAssertFalse(shownUncached)
        harness.server.release()
        await F.eventually { artwork.rememberedTokens == 2 }
        XCTAssertEqual(artwork.rememberedTokens, 2, "The late answer is still heard")

        let down = ArtworkHarness(directory: directory)
        await down.bind()
        down.artwork.networkChanged(available: false)
        let offline = await down.poster(1)
        XCTAssertNotNil(offline)
        XCTAssertEqual(down.server.requests, [], "Nothing is asked for a cached key while the network is down")
        down.artwork.networkChanged(available: true)
        _ = await down.poster(2)
        XCTAssertEqual(down.server.manifestKeys, [[F.key(2)]])
    }

    /// The network goes down and comes back before the waiting slots see it:
    /// the slot with a cached copy shows it, and the slot with none keeps
    /// waiting for the request still on its way, then shows its answer.
    @MainActor
    func testANetworkFlapLeavesASlotWithNothingCachedWaiting() async throws {
        let directory = F.temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let first = ArtworkHarness(directory: directory)
        await first.bind()
        _ = await first.poster(1)

        let harness = ArtworkHarness(directory: directory)
        harness.server.holdManifest = true
        await harness.bind()
        let artwork = harness.artwork
        let cached = Task { await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(1), category: .poster)) != nil }
        let uncached = Task { await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(2), category: .poster)) != nil }
        await F.eventually { harness.server.waitingCount == 1 }
        artwork.networkChanged(available: false)
        artwork.networkChanged(available: true)
        let shown = await cached.value
        XCTAssertTrue(shown)
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(artwork.runningLoads, 1, "The slot with nothing cached still waits")
        harness.server.release()
        let shownUncached = await uncached.value
        XCTAssertTrue(shownUncached, "Shown once the request on its way answers")
        XCTAssertEqual(harness.server.manifestKeys.count, 1)
    }

    /// A manifest answer that arrives after a copy showed offline corrects it:
    /// another token drops the copy so the next ask reads the new blob, and a
    /// Failed status drops it from memory, keeping its blob on disk.
    @MainActor
    func testAManifestAnswerAfterACopyShowedOfflineCorrectsIt() async throws {
        let directory = F.temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let first = ArtworkHarness(directory: directory)
        await first.bind()
        _ = await first.poster(1)
        _ = await first.poster(2)
        _ = await first.poster(3)

        let harness = ArtworkHarness(directory: directory)
        let replaced = F.token(for: F.key(1), revision: 1)
        harness.server.statuses[F.key(1)] = .ready(token: replaced)
        harness.server.statuses[F.key(2)] = .failed(reason: "Image not found")
        harness.server.holdManifest = true
        await harness.bind()
        let artwork = harness.artwork
        let slots = (1...3).map { number in
            Task { await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(number), category: .poster)) != nil }
        }
        await F.eventually { harness.server.waitingCount == 1 }
        artwork.networkChanged(available: false)
        for slot in slots {
            let shown = await slot.value
            XCTAssertTrue(shown)
        }
        XCTAssertEqual(artwork.memoryMeasures.images, 3)

        artwork.networkChanged(available: true)
        harness.server.release()
        await F.eventually { artwork.memoryMeasures.images == 1 }
        XCTAssertEqual(artwork.memoryMeasures.images, 1, "Only the copy the manifest confirmed stays")
        await artwork.diskSettled()
        let partition = try XCTUnwrap(artwork.partition)
        let kept = await harness.disk.entry(for: F.key(2), in: partition)
        XCTAssertNotNil(kept, "Failed may be transient: the blob stays on disk")
        let confirmed = await harness.disk.entry(for: F.key(3), in: partition)
        XCTAssertNotNil(confirmed)

        let fresh = await harness.poster(1)
        XCTAssertNotNil(fresh)
        XCTAssertEqual(harness.server.blobRequests.map(\.path), ["api/v1/images/blob/" + replaced])
        XCTAssertEqual(harness.server.manifestKeys.count, 1, "The token the late answer named was remembered")
    }

    /// A manifest answer that comes while copies are still being read after
    /// the network went down counts as if it had come first: the replaced
    /// copy is not kept and its new blob is read once, the refused copy is
    /// dropped from memory (its blob stays on disk), and the confirmed copy
    /// stays. (Whichever of the answer and the reads finishes first, the end
    /// state is the same.)
    @MainActor
    func testAManifestAnswerWhileOfflineCopiesAreReadIsApplied() async throws {
        let directory = F.temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let first = ArtworkHarness(directory: directory)
        await first.bind()
        _ = await first.poster(1)
        _ = await first.poster(2)
        _ = await first.poster(3)

        let harness = ArtworkHarness(directory: directory)
        let replaced = F.token(for: F.key(1), revision: 1)
        harness.server.statuses[F.key(1)] = .ready(token: replaced)
        harness.server.statuses[F.key(2)] = .failed(reason: "Image not found")
        harness.server.holdManifest = true
        await harness.bind()
        let artwork = harness.artwork
        let slots = (1...3).map { number in
            Task { await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(number), category: .poster)) != nil }
        }
        await F.eventually { harness.server.waitingCount == 1 }
        artwork.networkChanged(available: false)
        harness.server.holdManifest = false
        harness.server.release()
        for slot in slots { _ = await slot.value }
        await F.eventually { artwork.rememberedTokens == 2 }
        XCTAssertEqual(artwork.rememberedTokens, 2)

        let fresh = await harness.poster(1)
        XCTAssertNotNil(fresh)
        XCTAssertEqual(harness.server.blobRequests.map(\.path), ["api/v1/images/blob/" + replaced],
                       "The replaced copy was not kept: its new blob is read, once")
        XCTAssertEqual(harness.server.manifestKeys.count, 1)
        XCTAssertEqual(artwork.memoryMeasures.images, 2, "The new blob and the confirmed copy")
        await artwork.diskSettled()
        let partition = try XCTUnwrap(artwork.partition)
        let refused = await harness.disk.entry(for: F.key(2), in: partition)
        XCTAssertNotNil(refused, "Failed may be transient: the blob stays on disk")
        let confirmed = await harness.disk.entry(for: F.key(3), in: partition)
        XCTAssertNotNil(confirmed)
        let stored = await harness.disk.entry(for: F.key(1), in: partition)
        XCTAssertEqual(stored?.token, replaced)
        // Online, the refused key shows nothing: remembered as failed, or
        // asked again and still Failed.
        artwork.networkChanged(available: true)
        let shownAgain = await harness.poster(2)
        XCTAssertNil(shownAgain)
    }

    /// A Failed answer may be transient (the server answers "Image lookup
    /// failed" for a whole batch when its query errors): a copy shown offline
    /// that it does not confirm leaves memory, but its blob stays on disk, so
    /// the copy shows again the next time the network is down.
    @MainActor
    func testATransientFailedAnswerKeepsTheCachedBlob() async throws {
        let directory = F.temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let first = ArtworkHarness(directory: directory)
        await first.bind()
        _ = await first.poster(1)

        let harness = ArtworkHarness(directory: directory)
        harness.server.statuses[F.key(1)] = .failed(reason: "Image lookup failed")
        harness.server.holdManifest = true
        await harness.bind()
        let artwork = harness.artwork
        let slot = Task { await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(1), category: .poster)) != nil }
        await F.eventually { harness.server.waitingCount == 1 }
        artwork.networkChanged(available: false)
        let shown = await slot.value
        XCTAssertTrue(shown, "The cached copy shows once the network is down")

        artwork.networkChanged(available: true)
        harness.server.release()
        await F.eventually { artwork.memoryMeasures.images == 0 }
        XCTAssertEqual(artwork.memoryMeasures.images, 0, "Not confirmed: dropped from memory")
        await artwork.diskSettled()
        let partition = try XCTUnwrap(artwork.partition)
        let kept = await harness.disk.entry(for: F.key(1), in: partition)
        XCTAssertNotNil(kept, "The blob stays on disk")

        artwork.networkChanged(available: false)
        let again = await harness.poster(1)
        XCTAssertNotNil(again, "Offline again, the kept copy shows")
        XCTAssertEqual(harness.server.manifestKeys.count, 1, "Nothing is asked while the network is down")
        XCTAssertEqual(harness.server.blobRequests.count, 0)
    }

    /// Offline, only the bound partition's copy can show: a new grant's slot
    /// finds nothing of the old grant's and waits for the manifest, and a slot
    /// whose account changed while it waited shows nothing.
    @MainActor
    func testOfflineOnlyTheBoundPartitionsCopyShows() async throws {
        let directory = F.temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let harness = ArtworkHarness(directory: directory)
        await harness.bind(policy: 1)
        _ = await harness.poster(1)
        await harness.bind(policy: 2)
        harness.artwork.networkChanged(available: false)
        harness.server.holdManifest = true
        let artwork = harness.artwork
        let newGrant = Task { await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(1), category: .poster)) != nil }
        await F.eventually { harness.server.waitingCount == 1 }
        XCTAssertEqual(harness.server.waitingCount, 1, "Nothing of the old grant's to show: the slot waits")
        harness.server.release()
        let shown = await newGrant.value
        XCTAssertTrue(shown)
        XCTAssertEqual(harness.server.blobRequests.count, 2, "Read again under the new grant")

        harness.artwork.networkChanged(available: true)
        let other = ArtworkHarness(directory: directory)
        other.server.holdManifest = true
        await other.bind(policy: 2)
        let otherArtwork = other.artwork
        let leaving = Task { await otherArtwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(1), category: .poster)) != nil }
        await F.eventually { other.server.waitingCount == 1 }
        // The network stops the wait and the account changes before the slot
        // reads its copy: alice's copy is not shown.
        otherArtwork.networkChanged(available: false)
        await other.bind("bob")
        let shownToBob = await leaving.value
        XCTAssertFalse(shownToBob, "The binding changed while the slot waited")
        XCTAssertEqual(otherArtwork.memoryMeasures.images, 0)
    }

    /// A cached copy that no longer decodes is dropped and read again.
    @MainActor
    func testACachedCopyThatNoLongerDecodesIsReadAgain() async throws {
        let directory = F.temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let first = ArtworkHarness(directory: directory)
        await first.bind()
        _ = await first.poster(1)
        let file = try XCTUnwrap(F.storedFiles(directory).first)
        var bytes = try Data(contentsOf: file)
        bytes.replaceSubrange((ArtworkDiskCache.tag.count + 64)..<bytes.count, with: Data([0xFF, 0xD8, 0xFF, 0, 0, 0]))
        try bytes.write(to: file)

        let second = ArtworkHarness(directory: directory)
        await second.bind()
        let image = await second.poster(1)
        XCTAssertNotNil(image)
        XCTAssertEqual(second.server.blobRequests.count, 1)
    }

    // MARK: Session scope

    /// A renewal of the same grant keeps everything: no flush, no new requests.
    @MainActor
    func testARenewalOfTheSameGrantKeepsEverything() async throws {
        let harness = ArtworkHarness()
        await harness.bind()
        _ = await harness.poster(1)
        harness.artwork.follow(.ready(F.identity(verifiedAt: "2026-12-05T00:00:30Z")))
        harness.artwork.follow(.connecting(server: F.server))
        harness.artwork.follow(.ready(F.identity(verifiedAt: "2026-12-05T00:01:00Z")))
        XCTAssertEqual(harness.artwork.memoryMeasures.images, 1)
        _ = await harness.poster(1)
        XCTAssertEqual(harness.server.requests.count, 2)
    }

    /// Another account never sees the first account's artwork: its blobs are
    /// purged when the second account binds, and nothing is served from them.
    @MainActor
    func testAnotherAccountNeverSeesTheFirstAccountsArtwork() async throws {
        let directory = F.temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let harness = ArtworkHarness(directory: directory)
        await harness.bind("alice")
        _ = await harness.poster(1)
        XCTAssertEqual(F.storedFiles(directory).count, 1)

        await harness.bind("bob")
        XCTAssertEqual(F.storedFiles(directory).count, 0, "Alice's blobs are purged")
        XCTAssertEqual(harness.artwork.memoryMeasures.images, 0)
        harness.server.failure = .unreachable
        let artwork = harness.artwork
        let asked = harness.server.manifestKeys.count
        let offline = Task { await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(1), category: .poster)) != nil }
        await F.eventually { harness.server.manifestKeys.count >= asked + 3 }
        XCTAssertGreaterThanOrEqual(harness.server.manifestKeys.count, asked + 3,
                                    "Nothing of alice's to fall back on: the slot is still trying")
        XCTAssertEqual(artwork.memoryMeasures.images, 0)
        offline.cancel()
        let shownOffline = await offline.value
        XCTAssertFalse(shownOffline)
        harness.server.failure = nil
        let online = await harness.poster(1)
        XCTAssertNotNil(online)
        XCTAssertEqual(harness.server.blobRequests.count, 2, "Bob reads it himself")
    }

    /// A new grant (a policy change) starts over: decodes and tokens are
    /// dropped and the older grant's blobs removed.
    @MainActor
    func testANewGrantStartsOver() async throws {
        let harness = ArtworkHarness()
        await harness.bind(policy: 1)
        _ = await harness.poster(1)
        await harness.bind(policy: 2)
        XCTAssertEqual(harness.artwork.memoryMeasures.images, 0)
        XCTAssertEqual(harness.artwork.rememberedTokens, 0)
        _ = await harness.poster(1)
        XCTAssertEqual(harness.server.blobRequests.count, 2)
    }

    /// Sign-out purges the server's blobs and serves nothing; a later launch
    /// that starts signed out purges what an earlier one left.
    @MainActor
    func testSignOutPurgesTheServersArtwork() async throws {
        let directory = F.temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let harness = ArtworkHarness(directory: directory)
        await harness.bind()
        _ = await harness.poster(1)
        harness.artwork.follow(.signedOut(server: F.server, reason: .signedOut))
        await harness.artwork.diskSettled()
        XCTAssertEqual(F.storedFiles(directory).count, 0)
        XCTAssertEqual(harness.artwork.memoryMeasures.images, 0)
        XCTAssertNil(harness.artwork.partition)
        let after = await harness.poster(1)
        XCTAssertNil(after)
        XCTAssertEqual(harness.server.requests.count, 2)

        let earlier = ArtworkHarness(directory: directory)
        await earlier.bind()
        _ = await earlier.poster(1)
        XCTAssertEqual(F.storedFiles(directory).count, 1)
        let later = ArtworkHarness(directory: directory)
        later.artwork.follow(.expired(server: F.server))
        await later.artwork.diskSettled()
        XCTAssertEqual(F.storedFiles(directory).count, 0, "Purged without this process ever seeing the account ready")
    }

    /// Withdrawn content access serves nothing (and reads nothing) until the
    /// same scope is ready again; the blobs stay for then.
    @MainActor
    func testWithdrawnAccessServesNothingUntilReadyAgain() async throws {
        let harness = ArtworkHarness()
        await harness.bind()
        _ = await harness.poster(1)
        harness.artwork.follow(.failed(.accessRejected(server: F.server, refusal: .forbidden)))
        XCTAssertTrue(harness.artwork.withdrawn)
        let withdrawn = await harness.poster(1)
        XCTAssertNil(withdrawn)
        XCTAssertEqual(harness.server.requests.count, 2)

        await harness.bind()
        let restored = await harness.poster(1)
        XCTAssertNotNil(restored)
        XCTAssertEqual(harness.server.blobRequests.count, 1, "The blob stayed on disk")

        harness.artwork.follow(.failed(.unavailable(server: F.server, cause: .unreachable, cachedContent: true, retryAtUS: nil)))
        XCTAssertFalse(harness.artwork.withdrawn, "An outage the grant still covers keeps what is shown")
    }

    /// The owner's Clear cache purges the bound account's blobs and decodes;
    /// the account stays bound and reads them again.
    @MainActor
    func testClearCachesPurgesTheBoundAccountsArtwork() async throws {
        let directory = F.temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let harness = ArtworkHarness(directory: directory)
        await harness.bind()
        _ = await harness.poster(1)
        harness.artwork.clearCaches(server: F.server, account: "alice")
        await harness.artwork.diskSettled()
        XCTAssertEqual(F.storedFiles(directory).count, 0)
        XCTAssertEqual(harness.artwork.memoryMeasures.images, 0)
        let again = await harness.poster(1)
        XCTAssertNotNil(again)
        XCTAssertEqual(harness.server.blobRequests.count, 2)
        XCTAssertEqual(F.storedFiles(directory).count, 1, "Kept again under the same partition")
    }

    /// A read still in flight when the account changes is dropped: the new
    /// account never gets the old account's pixels.
    @MainActor
    func testAnAnswerForAnAccountThatLeftIsDropped() async throws {
        let harness = ArtworkHarness()
        harness.server.holdBlobs = true
        await harness.bind("alice")
        let artwork = harness.artwork
        let slot = Task { await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(1), category: .poster)) != nil }
        await F.eventually { harness.server.waitingCount == 1 }
        await harness.bind("bob")
        let shown = await slot.value
        XCTAssertFalse(shown)
        harness.server.release()
        for _ in 0..<50 { await Task.yield() }
        XCTAssertEqual(artwork.memoryMeasures.images, 0)
        let stored = await harness.disk.measures()
        XCTAssertEqual(stored.files, 0)
    }

    @MainActor
    func testAMemoryWarningDropsDecodedImages() async throws {
        let harness = ArtworkHarness()
        await harness.bind()
        _ = await harness.poster(1)
        XCTAssertEqual(harness.artwork.memoryMeasures.images, 1)
        NotificationCenter.default.post(name: UIApplication.didReceiveMemoryWarningNotification, object: nil)
        await F.eventually { harness.artwork.memoryMeasures.images == 0 }
        XCTAssertEqual(harness.artwork.memoryMeasures.images, 0)
        _ = await harness.poster(1)
        XCTAssertEqual(harness.server.blobRequests.count, 1, "Decoded again from disk")
    }

    // MARK: Composition

    /// The live composition supplies artwork to Browse and Detail, follows the
    /// session through it after the library data, and stays inert.
    @MainActor
    func testTheLiveCompositionSuppliesArtworkAndStaysInert() async throws {
        let runtime = FakeSessionRuntime()
        let data = ClientComposition.live().makeData(SessionModel(runtime: runtime))
        let artwork = try XCTUnwrap(data.browseImages as? LiveArtwork)
        XCTAssertTrue(data.detailImages === artwork)
        let sessions = try XCTUnwrap(data.session as? ClientDataSessions)
        XCTAssertEqual(sessions.members.count, 2)
        XCTAssertTrue(sessions.members.first is LiveClientData)
        XCTAssertTrue(sessions.members.last === artwork)
        XCTAssertNil(artwork.partition)
        XCTAssertFalse(artwork.watchesNetwork, "The network path is watched only once an account is ready")
        for _ in 0..<20 { await Task.yield() }
        XCTAssertEqual(runtime.calls, [])
    }

    /// The composed app: the session's ready state binds the artwork Browse
    /// renders with, the owner's cache clear reaches it, and sign-out unbinds it.
    @MainActor
    func testTheComposedAppFollowsTheSessionIntoArtwork() async throws {
        let fixture = LiveDataFixture()
        let harness = ArtworkHarness()
        let runtime = FakeSessionRuntime(state: .ready(fixture.identity()))
        let data = fixture.data.makeClientData().withArtwork(harness.artwork)
        let app = ClientAppModel(composition: ClientComposition(
            kind: .live, makeRuntime: { runtime }, clock: HostPresentationClock(), shellStore: nil, restoreReader: nil,
            preferences: UserDefaultsPreferenceStore(suiteName: "ferrex.artwork.tests.\(UUID().uuidString)"),
            makeData: { _ in data }))
        app.start()
        let browse = try XCTUnwrap(app.browse)
        XCTAssertTrue(browse.images === harness.artwork)
        XCTAssertEqual(harness.artwork.partition, LibraryScope(fixture.identity()).partition)
        await harness.artwork.diskSettled()
        let image = await harness.artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(1), category: .poster))
        XCTAssertNotNil(image)

        runtime.emit(.clearCaches(server: LibraryFixtures.server, account: nil))
        XCTAssertEqual(harness.artwork.memoryMeasures.images, 0)

        runtime.publish(.signedOut(server: LibraryFixtures.server, reason: .signedOut))
        XCTAssertNil(harness.artwork.partition)
        XCTAssertNil(fixture.data.scope)
    }
}
