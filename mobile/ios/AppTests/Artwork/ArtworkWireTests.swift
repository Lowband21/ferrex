import CoreGraphics
import Foundation
import XCTest
import FerrexFoundation
@testable import FerrexClient

/// The manifest wire and the checks every blob passes before it is decoded.
final class ArtworkWireTests: XCTestCase {
    private typealias F = ArtworkFixtures

    func testTheManifestRequestNamesEveryKeyWithItsCategory() throws {
        let keys = [F.key(1, .poster), F.key(2, .backdrop), F.key(3, .profile), F.key(4, .episode)]
        XCTAssertEqual(try F.requestedKeys(ArtworkWire.manifestRequest(keys)), keys)
    }

    /// Entries are matched by image id and category; the first entry for a key
    /// wins; status and category bytes are read as sent, so a newer server's
    /// status is a failure (the generated accessor would read it as Ready) and
    /// its category matches nothing.
    func testManifestStatusesAreMatchedToTheRequestedKeys() throws {
        let ready = F.key(1), pending = F.key(2, .backdrop), failed = F.key(3, .profile), tokenless = F.key(4)
        let badToken = F.key(5), newerStatus = F.key(6), absent = F.key(7), unasked = F.key(8)
        let token = F.token(for: ready)
        var newerCategory = F.Entry.ready(ready, token: F.token(for: ready, revision: 9))
        newerCategory.category = 9
        var unknownStatus = F.Entry.ready(newerStatus, token: token)
        unknownStatus.status = 7
        let body = F.manifest([
            newerCategory,
            .ready(ready, token: token),
            .ready(ready, token: F.token(for: ready, revision: 1)),
            .entry(pending, .pending(retryAfterMilliseconds: 1_500)),
            .entry(failed, .failed(reason: "  No profile  ")),
            F.Entry(iid: tokenless.iid, status: 0),
            .ready(badToken, token: String(token.uppercased())),
            unknownStatus,
            .ready(unasked, token: token),
        ])
        let statuses = try ArtworkWire.manifest(body, requested: [ready, pending, failed, tokenless, badToken, newerStatus, absent],
                                                budget: 1 << 20)
        XCTAssertEqual(statuses[ready], .ready(token: token))
        XCTAssertEqual(statuses[pending], .pending(retryAfterMilliseconds: 1_500))
        XCTAssertEqual(statuses[failed], .failed(reason: "No profile"))
        XCTAssertEqual(statuses[tokenless], .failed(reason: "Ready manifest entry did not include a valid blob token"))
        XCTAssertEqual(statuses[badToken], .failed(reason: "Ready manifest entry did not include a valid blob token"))
        XCTAssertEqual(statuses[newerStatus], .failed(reason: "Unknown image manifest status 7"))
        XCTAssertNil(statuses[absent], "Not mentioned")
        XCTAssertNil(statuses[unasked], "Not asked for")
        XCTAssertEqual(statuses.count, 6)
    }

    func testAManifestThatDoesNotVerifyOrFitIsRefused() {
        let keys = [F.key(1)]
        XCTAssertThrowsError(try ArtworkWire.manifest(Data(repeating: 0xAB, count: 64), requested: keys, budget: 1 << 20)) {
            guard case ArtworkFailure.invalid = $0 else { return XCTFail("Expected invalid, got \($0)") }
        }
        XCTAssertThrowsError(try ArtworkWire.manifest(Data([1, 2, 3]), requested: keys, budget: 1 << 20)) {
            guard case ArtworkFailure.invalid = $0 else { return XCTFail("Expected invalid, got \($0)") }
        }
        let body = F.manifest([.ready(F.key(1), token: F.token(for: F.key(1)))])
        XCTAssertThrowsError(try ArtworkWire.manifest(body, requested: keys, budget: body.count - 1)) {
            XCTAssertEqual($0 as? ArtworkFailure, .oversized(bytes: body.count, budget: body.count - 1))
        }
    }

    func testKeysAreUUIDsAndCategoriesFollowTheirSlots() {
        XCTAssertNil(ArtworkKey(BrowseImageKey(iid: "movie-poster", category: .poster)), "Fixture keys are never sent")
        let id = LibraryFixtures.id(9)
        XCTAssertEqual(ArtworkKey(BrowseImageKey(iid: id.uppercased(), category: .episode))?.iid, id)
        XCTAssertEqual(ArtworkKey(BrowseImageKey(iid: id, category: .episode))?.category, .episode)
        XCTAssertEqual(ArtworkKey(DetailImageRef(key: id, role: .still))?.category, .episode)
        XCTAssertEqual(ArtworkKey(DetailImageRef(key: id, role: .profile))?.category, .profile)
        XCTAssertEqual(ArtworkKey(DetailImageRef(key: id, role: .backdrop))?.cacheKey, "\(id)-backdrop")
        XCTAssertTrue(ArtworkToken.isValid(String(repeating: "0a", count: 32)))
        XCTAssertFalse(ArtworkToken.isValid(String(repeating: "0A", count: 32)))
        XCTAssertFalse(ArtworkToken.isValid("../" + String(repeating: "a", count: 61)))
    }

    /// Browse and Home backdrops are read at the smallest tier that covers the
    /// card's pixel width (Android `BackdropImageSize.forWidth`), and the tier
    /// is part of the key; detail backdrops stay unsized.
    func testBackdropTiersFollowTheCardsPixelWidth() {
        XCTAssertEqual(([0, 300, 300.5, 744, 780, 781, 1_170, 4_000] as [CGFloat]).map(ArtworkBackdropSize.covering),
                       [.w300, .w300, .w780, .w780, .w780, .w1280, .w1280, .w1280])
        let id = LibraryFixtures.id(9)
        let card = BrowseImageKey(iid: id, category: .backdrop)
        XCTAssertEqual(ArtworkKey(card, pixelWidth: 744)?.cacheKey, "\(id)-backdrop-w780", "A 248 pt card at 3x")
        XCTAssertEqual(ArtworkKey(card, pixelWidth: 1_170)?.backdropSize, .w1280)
        XCTAssertEqual(ArtworkKey(card)?.backdropSize, .w780, "A card whose width is not known")
        XCTAssertEqual(ArtworkKey(BrowseImageKey(iid: id, category: .poster), pixelWidth: 744)?.cacheKey, "\(id)-poster")
        XCTAssertNil(ArtworkKey(DetailImageRef(key: id, role: .backdrop))?.backdropSize, "Detail backdrops stay unsized")
        XCTAssertNil(ArtworkKey(iid: id, category: .episode, backdropSize: .w300)?.backdropSize, "Only backdrops have tiers")
        XCTAssertNotEqual(ArtworkKey(card, pixelWidth: 744), ArtworkKey(DetailImageRef(key: id, role: .backdrop)))
    }

    /// The JSON leg's request is the server's `ImageManifestRequest` as serde
    /// reads it; the FlatBuffers leg cannot name a tier and leaves sized keys out.
    func testTheSizedManifestRequestIsTheServersJSON() throws {
        let keys = [F.key(1, .backdrop, .w300), F.key(2, .backdrop, .w1280), F.key(3)]
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: ArtworkSizedWire.request(keys)) as? NSDictionary)
        let requests: [[String: Any]] = [["iid": keys[0].iid, "imz": ["Backdrop": "W300"]],
                                         ["iid": keys[1].iid, "imz": ["Backdrop": "W1280"]]]
        XCTAssertEqual(object, ["requests": requests] as NSDictionary)
        XCTAssertEqual(try F.requestedKeys(ArtworkWire.manifestRequest(keys)), [F.key(3)])
    }

    /// Results are matched by image id and tier, the first for a key wins, and
    /// a status that is not exactly one known case is a failure.
    func testSizedManifestStatusesAreMatchedByImageAndTier() throws {
        let ready = F.key(1, .backdrop, .w780), pending = F.key(2, .backdrop, .w300), missing = F.key(3, .backdrop, .w1280)
        let blank = F.key(4, .backdrop, .w780), badToken = F.key(5, .backdrop, .w780), unknown = F.key(6, .backdrop, .w780)
        let twoCases = F.key(7, .backdrop, .w780), badDelay = F.key(8, .backdrop, .w780), absent = F.key(9, .backdrop, .w780)
        let token = F.token(for: ready)
        func result(_ key: ArtworkKey, imz: Any? = nil, _ status: Any) -> [String: Any] {
            ["iid": key.iid, "imz": imz ?? ["Backdrop": key.backdropSize?.wireName ?? ""], "status": status]
        }
        let results: [[String: Any]] = [
            result(ready, imz: ["Backdrop": "W1280"], ["Ready": ["token": F.token(for: ready, revision: 9)]]),
            result(ready, imz: ["Backdrop": ["Original": NSNull()]], ["Ready": ["token": F.token(for: ready, revision: 8)]]),
            result(ready, imz: ["Poster": "W780"], ["Ready": ["token": F.token(for: ready, revision: 7)]]),
            result(ready, ["Ready": ["token": token, "byte_len": 1_234] as [String: Any]]),
            result(ready, ["Ready": ["token": F.token(for: ready, revision: 1)]]),
            result(pending, ["Pending": ["retry_after_ms": 1_500]]),
            result(missing, ["Missing": ["reason": "  Image not found  "]]),
            result(blank, ["Missing": ["reason": " "]]),
            result(badToken, ["Ready": ["token": token.uppercased()]]),
            result(unknown, ["Failed": ["reason": "Gone"]]),
            result(twoCases, ["Ready": ["token": token], "Pending": ["retry_after_ms": 1]] as [String: Any]),
            result(badDelay, ["Pending": ["retry_after_ms": -1]]),
            result(F.key(10, .backdrop, .w780), ["Ready": ["token": token]]),
        ]
        let body = try JSONSerialization.data(withJSONObject: ["results": results])
        let statuses = try ArtworkSizedWire.manifest(body, requested: [ready, pending, missing, blank, badToken, unknown,
                                                                       twoCases, badDelay, absent], budget: 1 << 20)
        XCTAssertEqual(statuses[ready], .ready(token: token), "Other tiers, sizes and later duplicates are not this key")
        XCTAssertEqual(statuses[pending], .pending(retryAfterMilliseconds: 1_500))
        XCTAssertEqual(statuses[missing], .failed(reason: "Image not found"))
        XCTAssertEqual(statuses[blank], .failed(reason: "Image is not available"))
        XCTAssertEqual(statuses[badToken], .failed(reason: "Ready manifest entry did not include a valid blob token"))
        XCTAssertEqual(statuses[unknown], .failed(reason: "Unknown image manifest status Failed"))
        XCTAssertEqual(statuses[twoCases], .failed(reason: "Unknown image manifest status"))
        XCTAssertEqual(statuses[badDelay], .failed(reason: "Pending manifest entry did not include a valid delay"))
        XCTAssertNil(statuses[absent], "Not mentioned")
        XCTAssertEqual(statuses.count, 8, "Nothing that was not asked for")
    }

    func testASizedManifestThatIsNotOneOrDoesNotFitIsRefused() throws {
        let key = F.key(1, .backdrop, .w780)
        for body in ["<html>", "", "{}", #"{"results": {}}"#, #"{"results": ["W780"]}"#] {
            XCTAssertThrowsError(try ArtworkSizedWire.manifest(Data(body.utf8), requested: [key], budget: 1 << 20), body) {
                XCTAssertEqual($0 as? ArtworkFailure, .invalid("Image manifest is not a sized image manifest"))
            }
        }
        let body = F.sizedManifest([(key, .ready(token: F.token(for: key)))])
        XCTAssertEqual(try ArtworkSizedWire.manifest(body, requested: [key], budget: body.count), [key: .ready(token: F.token(for: key))])
        XCTAssertThrowsError(try ArtworkSizedWire.manifest(body, requested: [key], budget: body.count - 1)) {
            XCTAssertEqual($0 as? ArtworkFailure, .oversized(bytes: body.count, budget: body.count - 1))
        }
    }

    func testMagicBytesNameTheFormatsTheServerSends() {
        XCTAssertEqual(ArtworkFormat.sniff(F.image(width: 8, height: 8, type: .jpeg)), .jpeg)
        XCTAssertEqual(ArtworkFormat.sniff(F.image(width: 8, height: 8, type: .png)), .png)
        XCTAssertEqual(ArtworkFormat.sniff(F.image(width: 8, height: 8, type: .gif)), .gif)
        XCTAssertEqual(ArtworkFormat.sniff(Data("RIFF\u{0}\u{0}\u{0}\u{0}WEBPVP8 ".utf8)), .webp)
        XCTAssertEqual(ArtworkFormat.sniff(Data([0, 0, 0, 0x1C]) + Data("ftypavif".utf8)), .avif)
        XCTAssertNil(ArtworkFormat.sniff(Data("<html><body>".utf8)))
        XCTAssertEqual(ArtworkFormat(mediaType: "IMAGE/JPEG; charset=binary"), .jpeg)
        XCTAssertNil(ArtworkFormat(mediaType: "application/octet-stream"))
        XCTAssertNil(ArtworkFormat(mediaType: "image/svg+xml"))
    }
}

/// The transport over the fake server: every blob check, every request's
/// evidence, and what the seam's failures mean.
final class ArtworkTransportTests: XCTestCase {
    private typealias F = ArtworkFixtures

    @MainActor
    func testRequestsAreContentReadsButNeverReachabilityEvidence() async throws {
        let server = FakeArtworkServer()
        let transport = server.transport()
        let key = F.key(1)
        let manifest = try await transport.manifest([key])
        XCTAssertEqual(try manifest.get(), [key: .ready(token: F.token(for: key))])
        let blob = try await transport.blob(F.token(for: key), budget: 8 << 20)
        XCTAssertEqual(try blob.get().format, .jpeg)
        XCTAssertEqual(server.requests.map(\.path), [ArtworkWire.manifestPath, "api/v1/images/blob/" + F.token(for: key)])
        XCTAssertEqual(server.requests.map(\.method), [.post, .get])
        XCTAssertEqual(server.requests.map(\.accept), [.flatBuffers, .mediaType("image/*")])
        XCTAssertEqual(server.requests.map(\.evidence), [[.accessRefusal], [.accessRefusal]])
    }

    /// A batch holding both legs asks the FlatBuffers leg first and the JSON
    /// leg (Accept JSON, a JSON body) only once that answered, as Android does;
    /// the first failure is the batch's.
    @MainActor
    func testAMixedBatchAsksTheFlatBuffersLegFirstAndStopsAtItsFailure() async throws {
        let server = FakeArtworkServer()
        let transport = server.transport()
        let poster = F.key(1), backdrop = F.key(1, .backdrop, .w780)
        let both = try await transport.manifest([backdrop, poster])
        XCTAssertEqual(try both.get(), [poster: .ready(token: F.token(for: poster)), backdrop: .ready(token: F.token(for: backdrop))])
        XCTAssertEqual(server.manifestRequests.map(\.accept), [.flatBuffers, .json])
        XCTAssertEqual(server.manifestRequests.map(\.method), [.post, .post])
        XCTAssertEqual(server.manifestRequests.map(\.evidence), [[.accessRefusal], [.accessRefusal]])
        XCTAssertEqual(server.manifestKeys, [[poster], [backdrop]])
        server.manifestOverride = NativeResponse(status: 403)
        let refused = try await transport.manifest([backdrop, poster])
        XCTAssertEqual(refused, .failure(.http(status: 403)))
        XCTAssertEqual(server.manifestRequests.count, 3, "The JSON leg is not sent once the first leg failed")
        server.manifestOverride = nil
        server.sizedManifestOverride = NativeResponse(status: 200, body: Data("not json".utf8))
        let garbage = try await transport.manifest([backdrop])
        XCTAssertEqual(garbage, .failure(.invalid("Image manifest is not a sized image manifest")))
    }

    /// Every request carries its budget as its limit, so the session refuses a
    /// larger answer before downloading it; that refusal is not an outage.
    @MainActor
    func testEveryRequestCarriesItsBudgetAsItsLimit() async throws {
        let server = FakeArtworkServer()
        let transport = server.transport(manifestBudget: 64 << 10)
        _ = try await transport.manifest([F.key(1), F.key(2, .backdrop, .w780)])
        _ = try await transport.blob(F.token(for: F.key(1)), budget: 4 << 20)
        XCTAssertEqual(server.requests.map(\.maximumResponseBytes), [64 << 10, 64 << 10, 4 << 20])
        XCTAssertEqual(NativeArtworkTransport.failure(.tooLarge), .invalid("The server's answer was larger than its budget"))
    }

    @MainActor
    func testABlobMustBeAnImageOfTheTypeItDeclares() async throws {
        let server = FakeArtworkServer()
        let transport = server.transport()
        let token = F.token(for: F.key(1))
        func answer(_ response: NativeResponse) async throws -> Result<ArtworkBlob, ArtworkFailure> {
            server.blobs[token] = response
            return try await transport.blob(token, budget: 8 << 20)
        }
        let png = F.image(width: 8, height: 8, type: .png)
        let declaredPng = try await answer(F.jpegResponse(png, contentType: "image/png"))
        XCTAssertEqual(declaredPng, .success(ArtworkBlob(bytes: png, format: .png)))
        let parameters = try await answer(F.jpegResponse(contentType: "image/jpeg; charset=binary"))
        XCTAssertEqual(parameters.map(\.format), .success(.jpeg))
        let html = try await answer(F.jpegResponse(Data("<html>".utf8), contentType: "text/html"))
        XCTAssertEqual(html, .failure(.unsupportedType("text/html")))
        let octets = try await answer(F.jpegResponse(contentType: "application/octet-stream"))
        XCTAssertEqual(octets, .failure(.unsupportedType("application/octet-stream")))
        let untyped = try await answer(F.jpegResponse(contentType: nil))
        XCTAssertEqual(untyped, .failure(.unsupportedType("(none)")))
        let mislabelled = try await answer(F.jpegResponse(contentType: "image/png"))
        XCTAssertEqual(mislabelled, .failure(.typeMismatch(declared: "image/png", actual: "image/jpeg")))
        let text = try await answer(F.jpegResponse(Data("not an image".utf8)))
        XCTAssertEqual(text, .failure(.typeMismatch(declared: "image/jpeg", actual: "unrecognized bytes")))
        let empty = try await answer(F.jpegResponse(Data()))
        XCTAssertEqual(empty, .failure(.invalid("Image is empty")))
    }

    @MainActor
    func testABlobOverItsBudgetOrNotOkIsRefused() async throws {
        let server = FakeArtworkServer()
        let transport = server.transport()
        let token = F.token(for: F.key(1))
        let budget = F.poster.count - 1
        let oversized = try await transport.blob(token, budget: budget)
        XCTAssertEqual(oversized, .failure(.oversized(bytes: F.poster.count, budget: budget)))
        server.blobs[token] = F.jpegResponse(headers: ["Content-Length": "999999999"])
        let declared = try await transport.blob(token, budget: 8 << 20)
        XCTAssertEqual(declared, .failure(.oversized(bytes: 999_999_999, budget: 8 << 20)))
        server.blobs[token] = NativeResponse(status: 404)
        let missing = try await transport.blob(token, budget: 8 << 20)
        XCTAssertEqual(missing, .failure(.missing("Image not found")))
        server.blobs[token] = NativeResponse(status: 503)
        let unavailable = try await transport.blob(token, budget: 8 << 20)
        XCTAssertEqual(unavailable, .failure(.http(status: 503)))
        server.blobs[token] = NativeResponse(status: 204, headers: ["Content-Type": "image/jpeg"], body: F.poster)
        let notOk = try await transport.blob(token, budget: 8 << 20)
        XCTAssertEqual(notOk, .failure(.http(status: 204)))
    }

    /// ImageIO decodes half a PNG without complaint, so an answer shorter (or
    /// longer) than its unencoded `Content-Length` is refused.
    @MainActor
    func testABlobMustCarryTheBytesItsLengthDeclares() async throws {
        let server = FakeArtworkServer()
        let transport = server.transport()
        let token = F.token(for: F.key(1))
        let png = F.image(width: 600, height: 900, type: .png)
        let half = png.prefix(png.count / 2)
        server.blobs[token] = F.jpegResponse(half, contentType: "image/png", headers: ["Content-Length": "\(png.count)"])
        let truncated = try await transport.blob(token, budget: 8 << 20)
        XCTAssertEqual(truncated, .failure(.invalid("Image answer is incomplete")))
        server.blobs[token] = F.jpegResponse(png, contentType: "image/png", headers: ["Content-Length": "\(png.count)"])
        let whole = try await transport.blob(token, budget: 8 << 20)
        XCTAssertEqual(whole.map(\.format), .success(.png))
        server.blobs[token] = F.jpegResponse(png, contentType: "image/png",
                                             headers: ["Content-Length": "100", "Content-Encoding": "gzip"])
        let encoded = try await transport.blob(token, budget: 8 << 20)
        XCTAssertEqual(encoded.map(\.format), .success(.png), "An encoded length counts other bytes")
    }

    @MainActor
    func testAnInvalidTokenIsNeverRequested() async throws {
        let server = FakeArtworkServer()
        let result = try await server.transport().blob("../../api/v1/users/me", budget: 8 << 20)
        XCTAssertEqual(result, .failure(.invalid("Invalid image token")))
        XCTAssertEqual(server.requests, [])
    }

    /// An outage (no answer, a session that is not ready, a 5xx) lets a cached
    /// copy show; a refusal does not. The inert runtime throws the seam's own
    /// not-ready error.
    @MainActor
    func testSeamFailuresAndRefusalsKeepTheirMeaning() async throws {
        let runtime = InertSessionRuntime()
        let inert = NativeArtworkTransport(send: { request in try await runtime.send(request) })
        let notReady = try await inert.manifest([F.key(1)])
        XCTAssertEqual(notReady, .failure(.unavailable("The session is not ready")))
        XCTAssertEqual(NativeArtworkTransport.failure(.stale), .unavailable("The session changed"))
        XCTAssertEqual(NativeArtworkTransport.failure(.http(status: 403)), .http(status: 403))
        XCTAssertEqual(NativeArtworkTransport.failure(.tooLarge).isOutage, false)

        let server = FakeArtworkServer()
        let transport = server.transport()
        server.failure = .unreachable
        let unreachable = try await transport.manifest([F.key(1)])
        XCTAssertEqual(unreachable.failureValue?.isOutage, true)
        server.failure = nil
        server.manifestOverride = NativeResponse(status: 403)
        let refused = try await transport.manifest([F.key(1)])
        XCTAssertEqual(refused, .failure(.http(status: 403)))
        XCTAssertEqual(refused.failureValue?.isOutage, false)
        server.manifestOverride = NativeResponse(status: 503)
        let outage = try await transport.manifest([F.key(1)])
        XCTAssertEqual(outage.failureValue?.isOutage, true)
        server.manifestOverride = NativeResponse(status: 200, body: Data(repeating: 7, count: 32))
        let garbage = try await transport.manifest([F.key(1)])
        XCTAssertEqual(garbage, .failure(.invalid("Image manifest failed FlatBuffers verification")))
    }

    @MainActor
    func testACancelledReadThrowsCancellation() async throws {
        let server = FakeArtworkServer()
        server.holdBlobs = true
        let transport = server.transport()
        let token = F.token(for: F.key(1))
        let read = Task { try await transport.blob(token, budget: 8 << 20) }
        await F.settle { server.waitingCount == 1 }
        read.cancel()
        do {
            _ = try await read.value
            XCTFail("Expected cancellation")
        } catch is CancellationError {}
        XCTAssertEqual(server.cancelled, ["api/v1/images/blob/" + token])
    }
}

private extension Result {
    var failureValue: Failure? {
        if case .failure(let failure) = self { return failure }
        return nil
    }
}
