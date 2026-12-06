import Foundation
import XCTest
import FerrexConnectFfi

/// ferrex-client-core's Home through the generated Swift API: the read the
/// server's capabilities choose, then the answer's rows and channel lists,
/// window by window. The bodies are the shapes the server's handlers write
/// (client-core's fixtures/home_* corpus holds the full renderings).
final class HomeHandleTests: XCTestCase {
    private func id(_ n: Int) -> String {
        let hex = String(n, radix: 16)
        return "00000000-0000-4000-8000-" + String(repeating: "0", count: 12 - hex.count) + hex
    }

    private let channelsDescriptor = #"{"version":1,"read_version":2,"layout_version":2,"summary_window_limit":20}"#

    /// The capabilities handler's answer.
    private func capabilities(descriptor: String? = nil) -> Data {
        let rowSources = #"{"version":1,"max_rows":34,"max_attached_collections":16,"channels":\#(descriptor ?? channelsDescriptor)}"#
        return Data((#"{"status":"success","data":{"artwork":{"version":1,"source_metadata_version":1},"#
            + #""schema_version":1,"server_id":"\#(id(0x5e))","home":{"version":1,"channel_resume_version":1,"#
            + #""row_sources":\#(rowSources)},"history":{"version":1,"import_version":1},"discovery_progress":null}}"#).utf8)
    }

    /// A source-aware Home: the Channels row first, then `rows` catalog rows
    /// of `items` movies each; `channels` channels, all saved and authorized.
    private func home(rows: Int, items: Int, channels: Int) -> Data {
        let channelIds = (0..<channels).map { "\"\(id(0xc000 + $0))\"" }.joined(separator: ",")
        let channelsRow = #"{"row_key":"channels","kind":"channels","title":"Channels","position":0,"pinned":false,"#
            + #""hidden":false,"state":"ready","items":[],"can_copy":false,"#
            + #""source":{"kind":"channels","version":1,"channel_ids":[\#(channelIds)]}}"#
        let catalogRows = (0..<rows).map { row -> String in
            let rowItems = (0..<items).map { n -> String in
                let media = id(0x1000 * (row + 1) + n)
                return #"{"id":"movie:\#(media)","media_id":{"Movie":"\#(media)"},"media_type":"movie","title":"Movie \#(n)","#
                    + #""watch":{"state":"in_progress","progress":0.25},"#
                    + #""playback":{"target_media_id":"\#(media)","target_media_type":"movie","hint":"resume"}}"#
            }
            return #"{"row_key":"row_\#(row)","kind":"collection","title":"Row \#(row)","position":\#(row + 1),"#
                + #""pinned":false,"hidden":false,"state":"ready","items":[\#(rowItems.joined(separator: ","))],"#
                + #""can_copy":true,"source":{"kind":"catalog","definition_revision":"lab-v1:row-\#(row)"}}"#
        }
        let data = #"{"schema_version":2,"server_id":"\#(id(0x5e))","authority":{"policy_revision":7,"corpus_revision":11},"#
            + #""catalog_status":"ready","catalog_revision":"lab-v1:catalog","layout_revision":4,"#
            + #""taste":{"supported":false,"enabled":false},"rows":[\#(([channelsRow] + catalogRows).joined(separator: ","))],"#
            + #""suggestions":{"version":1,"enrollment":"pending","recommended_row_keys":["row_0"]},"#
            + #""row_sources":{"version":1,"max_rows":34,"max_attached_collections":16,"channels":\#(channelsDescriptor)},"#
            + #""channels_config_v1":{"state":"configured","config":{"version":1,"channel_ids":[\#(channelIds)]}},"#
            + #""continue_channel_ids":["\#(id(0xc000))"]}"#
        return Data(#"{"status":"success","data":\#(data)}"#.utf8)
    }

    private func sourceAwareRead() throws -> HomeRead {
        try XCTUnwrap(decodeHomeCapabilities(status: 200, retryAfter: nil, body: capabilities()).read)
    }

    func testCapabilitiesChooseTheReadAndroidChooses() throws {
        let decoded = try decodeHomeCapabilities(status: 200, retryAfter: nil, body: capabilities())
        XCTAssertEqual(decoded.serverId, id(0x5e))
        let read = try XCTUnwrap(decoded.read)
        XCTAssertEqual(read.path, "/api/v1/home?include_hidden=true&limit=20&sources_version=2&channel_resume_version=1")
        XCTAssertEqual(read.sourcesVersion, 2)
        XCTAssertEqual(read.channelResumeVersion, 1)
        XCTAssertEqual(read.itemLimit, 20)
        // A channels descriptor with an unknown key is dropped, as Android drops it: the legacy read.
        let unknown = #"{"version":1,"read_version":2,"layout_version":2,"summary_window_limit":20,"added_later":1}"#
        let legacy = try XCTUnwrap(decodeHomeCapabilities(status: 200, retryAfter: nil, body: capabilities(descriptor: unknown)).read)
        XCTAssertEqual(legacy.path, "/api/v1/home?include_hidden=true&limit=20")
        XCTAssertEqual(legacy.sourcesVersion, 1)
        XCTAssertNil(legacy.channelResumeVersion)
    }

    func testRowsCrossWholeWithAtMost256Items() throws {
        let handle = try HomeHandle.decode(read: sourceAwareRead(), status: 200, retryAfter: nil,
                                           body: home(rows: 32, items: 20, channels: 300))
        let summary = handle.summary()
        XCTAssertEqual(summary.schemaVersion, 2)
        XCTAssertEqual(summary.serverId, id(0x5e))
        XCTAssertEqual(summary.policyRevision, 7)
        XCTAssertEqual(summary.rowCount, 33)
        XCTAssertEqual(summary.itemCount, 640)
        XCTAssertTrue(summary.channelsManageable)
        XCTAssertEqual(summary.channelsConfig, .configured(channelCount: 300))
        XCTAssertEqual(summary.suggestions, .v1(enrollment: .pending, recommendedRowKeys: ["row_0"]))
        var rows: [HomeRow] = []
        var shapes: [[UInt32]] = []
        var offset: UInt32 = 0
        while true {
            let window = handle.rows(offset: offset, limit: .max)
            let items = window.rows.reduce(0) { $0 + $1.items.count }
            XCTAssertLessThanOrEqual(items, 256)
            shapes.append([window.offset, UInt32(window.rows.count), UInt32(items)])
            rows += window.rows
            offset += UInt32(window.rows.count)
            if !window.hasMore { break }
        }
        // The Channels row and 12 rows of 20, then 12, then 8.
        XCTAssertEqual(shapes, [[0, 13, 240], [13, 12, 240], [25, 8, 160]])
        XCTAssertEqual(rows.map(\.position), (0..<33).map(UInt32.init))
        XCTAssertEqual(rows[0].rowType, .channels)
        XCTAssertEqual(rows[0].source, .channels(version: 1, channelCount: 300))
        let item = rows[1].items[0]
        XCTAssertEqual(item.id, "movie:" + id(0x1000))
        XCTAssertEqual(item.mediaKind, .movie)
        XCTAssertEqual(item.watch?.status, .inProgress)
        XCTAssertEqual(item.playback?.hint, .resume)
        XCTAssertEqual(rows[1].source, .catalog(definitionRevision: "lab-v1:row-0"))
        let saved = handle.channelIds(list: .saved, offset: 0, limit: .max)
        XCTAssertEqual([saved.total, UInt32(saved.channelIds.count)], [300, 256])
        XCTAssertTrue(saved.hasMore)
        let rest = handle.channelIds(list: .row, offset: 256, limit: .max)
        XCTAssertEqual(rest.channelIds.last, id(0xc000 + 299))
        XCTAssertFalse(rest.hasMore)
        XCTAssertEqual(handle.channelIds(list: .resume, offset: 0, limit: 10).channelIds, [id(0xc000)])
    }

    func testRefusalsAndMismatchesArriveTyped() throws {
        let read = try sourceAwareRead()
        let changed = Data(#"{"error":{"message":"home_authority_changed","status":409}}"#.utf8)
        do {
            _ = try HomeHandle.decode(read: read, status: 409, retryAfter: nil, body: changed)
            XCTFail("A refused Home decoded")
        } catch ResponseError.Conflict(let code) {
            XCTAssertEqual(code, "home_authority_changed")
        }
        // A legacy answer does not answer the source-aware read.
        let legacy = String(decoding: home(rows: 1, items: 1, channels: 1), as: UTF8.self)
            .replacingOccurrences(of: #""schema_version":2"#, with: #""schema_version":1"#)
        do {
            _ = try HomeHandle.decode(read: read, status: 200, retryAfter: nil, body: Data(legacy.utf8))
            XCTFail("A schema 1 answer decoded for the source-aware read")
        } catch ResponseError.Malformed {}
        // An unknown row state fails the read, as Android's enum does.
        let state = String(decoding: home(rows: 1, items: 1, channels: 1), as: UTF8.self)
            .replacingOccurrences(of: #""state":"ready","items":[{"#, with: #""state":"added_later","items":[{"#)
        do {
            _ = try HomeHandle.decode(read: read, status: 200, retryAfter: nil, body: Data(state.utf8))
            XCTFail("An unknown row state decoded")
        } catch ResponseError.Malformed {}
    }
}
