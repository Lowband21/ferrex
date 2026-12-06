import Foundation
import XCTest
import FerrexConnectFfi

/// ferrex-client-core's catalog index through the generated Swift API. The
/// largest-index case prints what decoding and reading every window cost on
/// this host (a `ferrex-crossing` line in the test log).
final class CatalogIndexHandleTests: XCTestCase {
    private func id(_ n: Int) -> String {
        let hex = String(n, radix: 16)
        return "00000000-0000-4000-8000-" + String(repeating: "0", count: 12 - hex.count) + hex
    }

    /// `count` keys alternating movie and series, as the server serialises them.
    private func index(_ count: Int) -> Data {
        let library = id(0xa1)
        let items = (0..<count).map { n in
            #"{"media_id":{"\#(n % 2 == 0 ? "Movie" : "Series")":"\#(id(n + 1))"},"library_id":"\#(library)"}"#
        }
        let movies = stride(from: 0, to: count, by: 2).map(String.init)
        let series = stride(from: 1, to: count, by: 2).map(String.init)
        let stamp = #"{"account_id":"\#(id(0xacc))","server_id":"\#(id(0x5e))","policy_revision":1,"#
            + #""corpus_revision":2,"catalog_sequence":3,"watch_sequence":4}"#
        let counts = #"{"movies":{"total":\#(movies.count),"matched":\#(movies.count)},"#
            + #""series":{"total":\#(series.count),"matched":\#(series.count)}}"#
        let data = #"{"schema_version":1,"request_id":"\#(id(0xbeef))","stamp":\#(stamp),"#
            + #""items":[\#(items.joined(separator: ","))],"movies":[\#(movies.joined(separator: ","))],"#
            + #""series":[\#(series.joined(separator: ","))],"counts":\#(counts),"complete":true,"#
            + #""normalized_query":null,"observation":null}"#
        return Data(#"{"status":"success","data":\#(data)}"#.utf8)
    }

    /// Every key, read window by window as a host would.
    private func readAll(_ handle: CatalogIndexHandle) -> (items: [CatalogIndexItem], windows: Int) {
        var items: [CatalogIndexItem] = []
        var windows = 0
        var offset: UInt32 = 0
        while true {
            let window = handle.window(offset: offset, limit: 256)
            windows += 1
            items += window.items
            offset += UInt32(window.items.count)
            if !window.hasMore { return (items, windows) }
        }
    }

    func testWindowsCrossAtMost256Keys() throws {
        let handle = try CatalogIndexHandle.decode(status: 200, retryAfter: nil, body: index(601))
        let summary = handle.summary()
        XCTAssertEqual(summary.total, 601)
        XCTAssertEqual(summary.requestId, id(0xbeef))
        XCTAssertEqual(summary.stamp.watchSequence, 4)
        XCTAssertEqual(summary.series.matched, 300)
        func shape(_ offset: UInt32, _ limit: UInt32) -> [UInt32] {
            let window = handle.window(offset: offset, limit: limit)
            XCTAssertEqual(window.total, 601)
            return [window.offset, UInt32(window.items.count), window.hasMore ? 1 : 0]
        }
        XCTAssertEqual(shape(0, 0), [0, 0, 1])
        XCTAssertEqual(shape(0, 1), [0, 1, 1])
        XCTAssertEqual(shape(0, 256), [0, 256, 1])
        XCTAssertEqual(shape(0, 257), [0, 256, 1])
        XCTAssertEqual(shape(0, .max), [0, 256, 1])
        XCTAssertEqual(shape(512, 256), [512, 89, 0])
        XCTAssertEqual(shape(.max, .max), [601, 0, 0])
        let read = readAll(handle)
        XCTAssertEqual(read.items.count, 601)
        XCTAssertEqual(read.windows, 3)
        XCTAssertEqual(read.items.first?.mediaId, id(1))
        XCTAssertEqual(read.items.first?.libraryId, id(0xa1))
        XCTAssertEqual(read.items.first?.kind, .movie)
        XCTAssertEqual(read.items[1].kind, .series)
        XCTAssertEqual(read.items.last?.mediaId, id(601))
    }

    func testErrorEnvelopesArriveTyped() throws {
        // The server's bytes, as its infra/errors.rs tests pin them.
        let preparing = Data(#"{"error":{"code":"catalog_index_preparing","message":"catalog_index_preparing","retry_after_seconds":1,"status":409}}"#.utf8)
        do {
            _ = try CatalogIndexHandle.decode(status: 409, retryAfter: "1", body: preparing)
            XCTFail("A preparing index decoded")
        } catch ResponseError.Preparing(let retryAfterSeconds) {
            XCTAssertEqual(retryAfterSeconds, 1)
        }
        // Without the server's Retry-After it is not the preparing answer, and its token does not cross.
        do {
            _ = try CatalogIndexHandle.decode(status: 409, retryAfter: nil, body: preparing)
            XCTFail("A preparing index without Retry-After decoded")
        } catch ResponseError.Conflict(let code) {
            XCTAssertNil(code)
        }
        let changed = Data(#"{"error":{"message":"index_changed","status":409}}"#.utf8)
        do {
            _ = try CatalogIndexHandle.decode(status: 409, retryAfter: nil, body: changed)
            XCTFail("A changed index decoded")
        } catch ResponseError.Conflict(let code) {
            XCTAssertEqual(code, "index_changed")
        }
        do {
            _ = try CatalogIndexHandle.decode(status: 404, retryAfter: nil, body: Data("Media not found".utf8))
            XCTFail("A missing index decoded")
        } catch ResponseError.NotFound(let code) {
            XCTAssertNil(code)
        }
        let season = String(decoding: index(3), as: UTF8.self).replacingOccurrences(of: "Series", with: "Season")
        do {
            _ = try CatalogIndexHandle.decode(status: 200, retryAfter: nil, body: Data(season.utf8))
            XCTFail("An index of seasons decoded")
        } catch ResponseError.Malformed {}
    }

    func testCapabilitiesDropWhatThisClientDoesNotOffer() throws {
        let body = Data((#"{"status":"success","data":{"schema_version":1,"all_libraries_v1":true,"#
            + #""library_scoped_indices_v1":true,"supported_sorts":["rating","zz_new_sort","title"],"#
            + #""supported_filter_modes":["genres_any","zz_new_mode","media_type"],"max_members":250000}}"#).utf8)
        let offered = try decodeCatalogIndexCapabilities(status: 200, retryAfter: nil, body: body)
        // Known entries in this client's order; more members than an all-libraries answer may carry.
        XCTAssertEqual(offered, CatalogIndexCapabilities(libraryReads: true, allLibraryReads: false,
                                                         sorts: [.title, .rating], filterModes: [.mediaType, .genresAny],
                                                         maxMembers: 100_000))
        do {
            _ = try decodeCatalogIndexCapabilities(status: 404, retryAfter: nil, body: Data())
            XCTFail("An older server's missing route decoded")
        } catch ResponseError.NotFound(let code) {
            XCTAssertNil(code)
        }
    }

    func testLargestIndexCrossingCost() throws {
        let body = index(100_000)
        let clock = ContinuousClock()
        var handle: CatalogIndexHandle?
        let decoded = try clock.measure { handle = try CatalogIndexHandle.decode(status: 200, retryAfter: nil, body: body) }
        let largest = try XCTUnwrap(handle)
        var read: (items: [CatalogIndexItem], windows: Int) = ([], 0)
        let swept = clock.measure { read = readAll(largest) }
        XCTAssertEqual(largest.summary().total, 100_000)
        XCTAssertEqual(read.items.count, 100_000)
        XCTAssertEqual(read.windows, 391)
        XCTAssertEqual(read.items.last?.mediaId, id(100_000))
        func ms(_ duration: Duration) -> Double {
            Double(duration.components.seconds) * 1e3 + Double(duration.components.attoseconds) / 1e15
        }
        // Unbuffered, as XCTest's own lines, so the hosted run's log keeps it.
        let line = "ferrex-crossing catalog_index bytes=\(body.count) decode_ms=\(ms(decoded)) windows=\(read.windows) "
            + "sweep_ms=\(ms(swept)) per_window_us=\(ms(swept) * 1e3 / Double(read.windows))\n"
        FileHandle.standardError.write(Data(line.utf8))
    }
}
