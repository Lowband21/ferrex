import Foundation
import ImageIO
import XCTest
@testable import FerrexClient

/// Decoding with ImageIO: downsampled to cover the slot, oriented, and refused
/// when incomplete, unreadable or too large.
final class ArtworkDecoderTests: XCTestCase {
    private typealias F = ArtworkFixtures

    func testAnImageIsDownsampledToCoverItsSlot() throws {
        let decoded = try ArtworkDecoder.decode(F.image(width: 2_000, height: 3_000), covering: ArtworkTarget(width: 640, height: 960),
                                                maximumPixels: 40_000_000)
        XCTAssertEqual(decoded.image.cgImage.width, 640)
        XCTAssertEqual(decoded.image.cgImage.height, 960)
        XCTAssertFalse(decoded.fullResolution)
        XCTAssertEqual(decoded.cost, decoded.image.cgImage.bytesPerRow * 960)

        // A 16:9 image in a 2:3 slot still covers it: the height decides.
        let wide = try ArtworkDecoder.decode(F.image(width: 1_920, height: 1_080), covering: ArtworkTarget(width: 640, height: 960),
                                             maximumPixels: 40_000_000)
        XCTAssertEqual(wide.image.cgImage.width, 1_707)
        XCTAssertLessThanOrEqual(abs(wide.image.cgImage.height - 960), 1)
    }

    func testASmallSourceKeepsItsSizeAndServesAnySlot() throws {
        let decoded = try ArtworkDecoder.decode(F.image(width: 342, height: 513, type: .png),
                                                covering: ArtworkTarget(width: 640, height: 960), maximumPixels: 40_000_000)
        XCTAssertEqual(decoded.image.cgImage.width, 342)
        XCTAssertEqual(decoded.image.cgImage.height, 513)
        XCTAssertTrue(decoded.fullResolution)
        XCTAssertTrue(ArtworkMemoryCache.covers(decoded, ArtworkTarget(width: 2_048, height: 3_072)))
    }

    func testTheExifOrientationIsApplied() throws {
        let decoded = try ArtworkDecoder.decode(F.image(width: 400, height: 200, orientation: 6),
                                                covering: ArtworkTarget(width: 1_024, height: 1_024), maximumPixels: 40_000_000)
        XCTAssertEqual(decoded.image.cgImage.width, 200)
        XCTAssertEqual(decoded.image.cgImage.height, 400)
    }

    func testGifDecodesItsFirstFrame() throws {
        let decoded = try ArtworkDecoder.decode(F.image(width: 30, height: 20, type: .gif),
                                                covering: ArtworkTarget(width: 64, height: 64), maximumPixels: 40_000_000)
        XCTAssertEqual(decoded.image.cgImage.width, 30)
    }

    func testBytesThatAreNotACompleteImageDoNotDecode() {
        let target = ArtworkTarget(width: 640, height: 960)
        XCTAssertThrowsError(try ArtworkDecoder.decode(Data("<html>Not found</html>".utf8), covering: target, maximumPixels: 40_000_000)) {
            XCTAssertEqual($0 as? ArtworkDecodeError, .unreadable)
        }
        XCTAssertThrowsError(try ArtworkDecoder.decode(Data(), covering: target, maximumPixels: 40_000_000))
        let jpeg = F.image(width: 600, height: 900)
        XCTAssertThrowsError(try ArtworkDecoder.decode(jpeg.prefix(24), covering: target, maximumPixels: 40_000_000),
                             "A header alone")
    }

    func testASourceWithTooManyPixelsIsRefusedBeforeDecoding() {
        XCTAssertThrowsError(try ArtworkDecoder.decode(F.image(width: 100, height: 100), covering: ArtworkTarget(width: 64, height: 64),
                                                       maximumPixels: 9_999)) {
            XCTAssertEqual($0 as? ArtworkDecodeError, .tooManyPixels(width: 100, height: 100))
        }
    }

    func testTargetsAreBucketedAndBounded() {
        XCTAssertEqual(ArtworkTarget(width: 600, height: 900), ArtworkTarget(width: 640, height: 960))
        XCTAssertEqual(ArtworkTarget(size: CGSize(width: 115, height: 172.5), scale: 3), ArtworkTarget(width: 384, height: 576))
        XCTAssertEqual(ArtworkTarget(width: 0, height: 100_000), ArtworkTarget(width: 64, height: 4_096))
        XCTAssertEqual(ArtworkTarget.browse(.poster), ArtworkTarget(width: 640, height: 960))
        XCTAssertEqual(ArtworkTarget.browse(.episode), ArtworkTarget(width: 1_280, height: 768))
    }
}

/// The memory cache's exact cost bound and the disk cache's partitions,
/// budget and eviction order.
final class ArtworkCacheTests: XCTestCase {
    private typealias F = ArtworkFixtures

    private func decoded(_ width: Int, _ height: Int) throws -> ArtworkDecoded {
        try ArtworkDecoder.decode(F.image(width: width, height: height, type: .png),
                                  covering: ArtworkTarget(width: width, height: height), maximumPixels: 40_000_000)
    }

    @MainActor
    func testTheMemoryCacheKeepsItsCostLimitLeastRecentlyUsedFirst() throws {
        let image = try decoded(100, 100)
        let cache = ArtworkMemoryCache(costLimit: image.cost * 2)
        let target = ArtworkTarget(width: 64, height: 64)
        cache.insert(image, for: F.key(1))
        cache.insert(image, for: F.key(2))
        XCTAssertNotNil(cache.image(for: F.key(1), covering: target), "Key 1 is now the most recent")
        cache.insert(image, for: F.key(3))
        XCTAssertEqual(cache.count, 2)
        XCTAssertEqual(cache.totalCost, image.cost * 2)
        XCTAssertNil(cache.image(for: F.key(2), covering: target), "The least recently used went first")
        XCTAssertNotNil(cache.image(for: F.key(1), covering: target))
        XCTAssertNotNil(cache.image(for: F.key(3), covering: target))

        let large = try decoded(300, 300)
        cache.insert(large, for: F.key(4))
        XCTAssertNil(cache.image(for: F.key(4), covering: target), "Larger than the whole limit: not kept")
        XCTAssertEqual(cache.totalCost, image.cost * 2)
        cache.removeAll()
        XCTAssertEqual(cache.count, 0)
        XCTAssertEqual(cache.totalCost, 0)
    }

    @MainActor
    func testAKeptDecodeServesOnlySlotsItCovers() throws {
        let cache = ArtworkMemoryCache(costLimit: 64 << 20)
        let small = try ArtworkDecoder.decode(F.image(width: 1_000, height: 1_500), covering: ArtworkTarget(width: 320, height: 480),
                                              maximumPixels: 40_000_000)
        cache.insert(small, for: F.key(1))
        XCTAssertNotNil(cache.image(for: F.key(1), covering: ArtworkTarget(width: 256, height: 384)))
        XCTAssertNil(cache.image(for: F.key(1), covering: ArtworkTarget(width: 640, height: 960)), "Would upscale")

        let large = try ArtworkDecoder.decode(F.image(width: 1_000, height: 1_500), covering: ArtworkTarget(width: 640, height: 960),
                                              maximumPixels: 40_000_000)
        cache.insert(large, for: F.key(2))
        cache.insert(small, for: F.key(2))
        XCTAssertNotNil(cache.image(for: F.key(2), covering: ArtworkTarget(width: 640, height: 960)),
                        "A smaller decode that finished later keeps the larger one")
        cache.insert(large, for: F.key(1))
        XCTAssertNotNil(cache.image(for: F.key(1), covering: ArtworkTarget(width: 640, height: 960)), "A larger decode replaces a smaller one")
        XCTAssertEqual(cache.totalCost, large.cost * 2)
    }

    func testABlobIsKeptAndReadOnlyForTheAdmittedPartition() async {
        let disk = ArtworkDiskCache(directory: nil, budget: 1 << 20)
        let alice = LibraryFixtures.scope(account: "alice", permitted: []).partition
        let bob = LibraryFixtures.scope(account: "bob", permitted: []).partition
        let key = F.key(1), token = F.token(for: F.key(1))
        let refused = await disk.store(Data([1, 2, 3]), token: token, for: key, in: alice)
        XCTAssertFalse(refused, "Nothing is admitted yet")
        await disk.admit(alice)
        let kept = await disk.store(Data([1, 2, 3]), token: token, for: key, in: alice)
        XCTAssertTrue(kept)
        let read = await disk.entry(for: key, in: alice)
        XCTAssertEqual(read, ArtworkDiskCache.Entry(token: token, bytes: Data([1, 2, 3])))
        let other = await disk.entry(for: key, in: bob)
        XCTAssertNil(other, "Not the admitted partition")
        let invalidToken = await disk.store(Data([1]), token: "not-a-token", for: F.key(2), in: alice)
        XCTAssertFalse(invalidToken)

        await disk.admit(bob)
        await disk.admit(alice)
        let afterSwitch = await disk.entry(for: key, in: alice)
        XCTAssertNil(afterSwitch, "Admitting bob removed alice's partition")
    }

    func testAdmissionAndPurgesRemoveOtherAccountsFoldersFromDisk() async throws {
        let directory = F.temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let disk = ArtworkDiskCache(directory: directory, budget: 1 << 20)
        let alice = LibraryFixtures.scope(account: "alice", permitted: []).partition
        let bob = LibraryFixtures.scope(account: "bob", permitted: []).partition
        let newerGrant = LibraryFixtures.scope(account: "bob", policy: 2, permitted: []).partition
        await disk.admit(alice)
        await disk.store(Data([1, 2, 3]), token: F.token(for: F.key(1)), for: F.key(1), in: alice)
        XCTAssertEqual(F.storedFiles(directory).count, 1)

        await disk.admit(bob)
        XCTAssertEqual(F.storedFiles(directory).count, 0, "Another account's artwork is removed on admission")
        await disk.store(Data([4, 5]), token: F.token(for: F.key(2)), for: F.key(2), in: bob)
        await disk.admit(newerGrant)
        XCTAssertEqual(F.storedFiles(directory).count, 0, "An older grant's artwork is removed too")

        await disk.store(Data([6]), token: F.token(for: F.key(3)), for: F.key(3), in: newerGrant)
        await disk.purge(server: LibraryFixtures.server, account: "alice")
        XCTAssertEqual(F.storedFiles(directory).count, 1, "Another account's purge leaves bob's")
        await disk.purge(server: LibraryFixtures.server, account: nil)
        XCTAssertEqual(F.storedFiles(directory).count, 0)
        let read = await disk.entry(for: F.key(3), in: newerGrant)
        XCTAssertNil(read, "The purged partition is no longer admitted")
    }

    func testTheLeastRecentlyUsedBlobIsEvictedFirstAcrossRelaunches() async throws {
        let directory = F.temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let blob = Data(repeating: 0x5A, count: 1_000)
        let fileBytes = ArtworkDiskCache.tag.count + 64 + blob.count
        let partition = LibraryFixtures.scope(permitted: []).partition
        let first = ArtworkDiskCache(directory: directory, budget: fileBytes * 3)
        await first.admit(partition)
        for number in 1...3 {
            await first.store(blob, token: F.token(for: F.key(number)), for: F.key(number), in: partition)
            try await Task.sleep(for: .milliseconds(20))
        }
        _ = await first.entry(for: F.key(1), in: partition)
        try await Task.sleep(for: .milliseconds(20))
        let measures = await first.measures()
        XCTAssertEqual(measures.files, 3)
        XCTAssertEqual(measures.bytes, fileBytes * 3)

        // A later launch reads the order back from the files' dates.
        let second = ArtworkDiskCache(directory: directory, budget: fileBytes * 3)
        await second.admit(partition)
        await second.store(blob, token: F.token(for: F.key(4)), for: F.key(4), in: partition)
        let two = await second.entry(for: F.key(2), in: partition)
        XCTAssertNil(two, "Key 2 was used least recently")
        for number in [1, 3, 4] {
            let entry = await second.entry(for: F.key(number), in: partition)
            XCTAssertNotNil(entry, "Key \(number) stays")
        }
        let tooLarge = await second.store(Data(repeating: 1, count: fileBytes * 3), token: F.token(for: F.key(5)),
                                          for: F.key(5), in: partition)
        XCTAssertFalse(tooLarge, "A file larger than the whole budget is not kept")
        let after = await second.measures()
        XCTAssertEqual(after.files, 3)
    }

    func testAFileThatDoesNotParseIsDeleted() async throws {
        let directory = F.temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let disk = ArtworkDiskCache(directory: directory, budget: 1 << 20)
        let partition = LibraryFixtures.scope(permitted: []).partition
        await disk.admit(partition)
        await disk.store(Data([1, 2, 3]), token: F.token(for: F.key(1)), for: F.key(1), in: partition)
        let file = try XCTUnwrap(F.storedFiles(directory).first)
        try Data("garbage".utf8).write(to: file)
        let entry = await disk.entry(for: F.key(1), in: partition)
        XCTAssertNil(entry)
        XCTAssertEqual(F.storedFiles(directory).count, 0)
    }
}
