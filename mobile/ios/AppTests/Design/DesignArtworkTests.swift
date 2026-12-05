import CoreGraphics
import Foundation
import XCTest
@testable import FerrexDesign

final class DesignArtworkTests: XCTestCase {
    /// Each image-layer resolution becomes the matching artwork phase, and a
    /// slot without a request is missing without asking the source.
    @MainActor
    func testArtworkModelMapsEachResolutionToAPhase() async throws {
        let image = FerrexDecodedImage(cgImage: try makeImage(), scale: 2)
        let request = FerrexArtworkRequest(key: "poster:1", kind: .poster)
        let cases: [(FerrexImageResolution, FerrexArtworkPhase)] = [
            (.ready(image, stale: false), .loaded(image, stale: false)),
            (.ready(image, stale: true), .loaded(image, stale: true)),
            (.pending(stale: false), .pending(stale: false)),
            (.failed(reason: "Server error", stale: true), .failed(reason: "Server error", stale: true)),
            (.missing(reason: nil), .missing(reason: nil)),
        ]
        for (resolution, phase) in cases {
            let model = FerrexArtworkModel(request: request)
            XCTAssertEqual(model.phase, .loading)
            await model.load(request, from: FixedSource(resolution: resolution))
            XCTAssertEqual(model.phase, phase)
            XCTAssertEqual(model.request, request)
        }
        let empty = FerrexArtworkModel()
        let counting = FixedSource(resolution: .pending(stale: false))
        await empty.load(nil, from: counting)
        XCTAssertEqual(empty.phase, .missing(reason: nil))
        XCTAssertEqual(counting.calls, 0)
    }

    /// A result for a request the slot no longer shows is dropped, whatever
    /// order the image layer answers in.
    @MainActor
    func testArtworkModelDropsAResultForASupersededRequest() async throws {
        let model = FerrexArtworkModel()
        let source = GatedSource()
        let first = FerrexArtworkRequest(key: "a", kind: .poster)
        let second = FerrexArtworkRequest(key: "b", kind: .backdrop)

        let firstLoad = Task { await model.load(first, from: source) }
        try await waitUntil { source.requestedKeys == ["a"] }
        XCTAssertEqual(model.phase, .loading)
        let secondLoad = Task { await model.load(second, from: source) }
        try await waitUntil { source.requestedKeys == ["a", "b"] }

        let stale = FerrexDecodedImage(cgImage: try makeImage())
        XCTAssertTrue(source.complete("a", with: .ready(stale, stale: false)))
        await firstLoad.value
        XCTAssertEqual(model.phase, .loading, "the superseded poster must not show")
        XCTAssertEqual(model.request, second)

        XCTAssertTrue(source.complete("b", with: .failed(reason: "Decode failed", stale: false)))
        await secondLoad.value
        XCTAssertEqual(model.phase, .failed(reason: "Decode failed", stale: false))
    }

    /// A current image is kept when its slot asks for the same request again
    /// (views reappearing); `reload` and stale copies resolve again.
    @MainActor
    func testArtworkModelKeepsACurrentImageForTheSameRequest() async throws {
        let image = FerrexDecodedImage(cgImage: try makeImage())
        let request = FerrexArtworkRequest(key: "still:9", kind: .still)
        let model = FerrexArtworkModel(request: request)
        await model.load(request, from: FixedSource(resolution: .ready(image, stale: false)))
        let failing = FixedSource(resolution: .failed(reason: "Offline", stale: false))
        await model.load(request, from: failing)
        XCTAssertEqual(failing.calls, 0)
        XCTAssertEqual(model.phase, .loaded(image, stale: false))
        await model.reload(request, from: failing)
        XCTAssertEqual(failing.calls, 1)
        XCTAssertEqual(model.phase, .failed(reason: "Offline", stale: false))
    }

    /// A source scoped to another account resolves the same request again
    /// and clears the old pixels at once; the same scope keeps the image.
    @MainActor
    func testArtworkResolvesAgainWhenTheSourceScopeChanges() async throws {
        let image = FerrexDecodedImage(cgImage: try makeImage())
        let request = FerrexArtworkRequest(key: "poster:7", kind: .poster)
        let model = FerrexArtworkModel(request: request)
        await model.load(request, from: ScopedSource(scope: "alice", resolution: .ready(image, stale: false)))
        XCTAssertEqual(model.phase, .loaded(image, stale: false))
        await model.load(request, from: ScopedSource(scope: "alice", resolution: .missing(reason: "unused")))
        XCTAssertEqual(model.phase, .loaded(image, stale: false), "the same scope keeps the current image")

        let gated = GatedSource()
        let swap = Task { await model.load(request, from: gated) }
        try await waitUntil { gated.requestedKeys == ["poster:7"] }
        XCTAssertEqual(model.phase, .loading, "another source's scope must not keep the previous account's pixels")
        XCTAssertTrue(gated.complete("poster:7", with: .missing(reason: nil)))
        await swap.value
        XCTAssertEqual(model.phase, .missing(reason: nil))
    }

    /// Resolving the same request again keeps what the slot shows (a stale
    /// offline copy, a placeholder) until the new answer arrives.
    @MainActor
    func testResolvingAgainKeepsTheShownArtworkUntilTheAnswer() async throws {
        let image = FerrexDecodedImage(cgImage: try makeImage())
        let request = FerrexArtworkRequest(key: "a", kind: .poster)
        let model = FerrexArtworkModel(request: request)
        let source = GatedSource()
        let first = Task { await model.load(request, from: source) }
        try await waitUntil { source.requestedKeys == ["a"] }
        XCTAssertTrue(source.complete("a", with: .ready(image, stale: true)))
        await first.value
        XCTAssertEqual(model.phase, .loaded(image, stale: true))

        let again = Task { await model.load(request, from: source) }
        try await waitUntil { source.requestedKeys == ["a", "a"] }
        XCTAssertEqual(model.phase, .loaded(image, stale: true), "the stale copy stays while the source answers")
        XCTAssertTrue(source.complete("a", with: .failed(reason: "Offline", stale: true)))
        await again.value
        XCTAssertEqual(model.phase, .failed(reason: "Offline", stale: true))
    }

    /// Placeholders carry Android's copy: the item's fallback for missing art,
    /// "Image pending", the failure reason, an offline prefix for stale state;
    /// loading is a plain fill and a loaded image needs none.
    func testPlaceholderCopyFollowsThePhase() throws {
        let fallback = "No poster"
        XCTAssertEqual(FerrexArtworkPhase.missing(reason: nil).placeholder(fallbackLabel: fallback),
                       FerrexArtworkPlaceholder(icon: .image, label: fallback))
        XCTAssertEqual(FerrexArtworkPhase.missing(reason: "Images unavailable").placeholder(fallbackLabel: fallback)?.label,
                       "Images unavailable")
        XCTAssertEqual(FerrexArtworkPhase.pending(stale: true).placeholder(fallbackLabel: fallback)?.label,
                       "Offline image. Image pending")
        XCTAssertEqual(FerrexArtworkPhase.failed(reason: "Server error", stale: false).placeholder(fallbackLabel: fallback),
                       FerrexArtworkPlaceholder(icon: .warning, label: "Server error"))
        XCTAssertEqual(FerrexArtworkPhase.loading.placeholder(fallbackLabel: fallback), FerrexArtworkPlaceholder(icon: nil, label: nil))
        let image = FerrexDecodedImage(cgImage: try makeImage())
        XCTAssertNil(FerrexArtworkPhase.loaded(image, stale: true).placeholder(fallbackLabel: fallback))
        XCTAssertEqual(FerrexArtworkPhase.loaded(image, stale: true).statusLabels, ["Stale/offline"])
        XCTAssertEqual(FerrexArtworkPhase.loaded(image, stale: false).statusLabels, [])
        XCTAssertEqual(FerrexArtworkPhase.failed(reason: "x", stale: true).statusLabels, ["Failed", "Stale/offline"])
    }

    /// Until the data layer installs a source, artwork resolves to the
    /// explicit "Images unavailable" seam, never to fake art.
    func testDefaultImageSourceIsTheUnavailableSeam() async {
        let resolution = await FerrexNoImageSource().resolve(FerrexArtworkRequest(key: "any", kind: .poster))
        XCTAssertEqual(resolution, .missing(reason: "Images unavailable"))
        XCTAssertEqual(FerrexArtworkKind.poster.aspectRatio, 2.0 / 3.0, accuracy: 0.0001)
        XCTAssertFalse(FerrexArtworkKind.poster.fillsFrame)
        XCTAssertTrue(FerrexArtworkKind.backdrop.fillsFrame)
    }

    private func makeImage() throws -> CGImage {
        let context = try XCTUnwrap(CGContext(data: nil, width: 2, height: 3, bitsPerComponent: 8, bytesPerRow: 0,
                                              space: CGColorSpaceCreateDeviceRGB(),
                                              bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.setFillColor(CGColor(red: 0.5, green: 0.7, blue: 0.8, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: 2, height: 3))
        return try XCTUnwrap(context.makeImage())
    }

    /// Polls a condition another thread makes true, failing after about two seconds.
    @MainActor
    private func waitUntil(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        for _ in 0..<2_000 {
            if condition() { return }
            try await Task.sleep(for: .milliseconds(1))
        }
        XCTFail("condition never held", file: file, line: line)
    }
}

/// Answers every request with one resolution and counts calls.
private final class FixedSource: FerrexImageSource, @unchecked Sendable {
    private let resolution: FerrexImageResolution
    private let lock = NSLock()
    private var count = 0

    init(resolution: FerrexImageResolution) {
        self.resolution = resolution
    }

    var calls: Int { lock.withLock { count } }

    func resolve(_ request: FerrexArtworkRequest) async -> FerrexImageResolution {
        lock.withLock { count += 1 }
        return resolution
    }
}

/// A source with an explicit account scope.
private struct ScopedSource: FerrexImageSource {
    let name: String
    let resolution: FerrexImageResolution

    init(scope: String, resolution: FerrexImageResolution) {
        name = scope
        self.resolution = resolution
    }

    var scope: AnyHashable { AnyHashable(name) }

    func resolve(_ request: FerrexArtworkRequest) async -> FerrexImageResolution { resolution }
}

/// Holds each request until the test completes it.
private final class GatedSource: FerrexImageSource, @unchecked Sendable {
    private let lock = NSLock()
    private var waiting: [String: CheckedContinuation<FerrexImageResolution, Never>] = [:]
    private var requested: [String] = []

    var requestedKeys: [String] { lock.withLock { requested } }

    func resolve(_ request: FerrexArtworkRequest) async -> FerrexImageResolution {
        await withCheckedContinuation { continuation in
            lock.withLock {
                waiting[request.key] = continuation
                requested.append(request.key)
            }
        }
    }

    func complete(_ key: String, with resolution: FerrexImageResolution) -> Bool {
        guard let continuation = lock.withLock({ waiting.removeValue(forKey: key) }) else { return false }
        continuation.resume(returning: resolution)
        return true
    }
}
