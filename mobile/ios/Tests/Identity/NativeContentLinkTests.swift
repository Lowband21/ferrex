import Foundation
import FerrexPresentationCore
import XCTest
@testable import FerrexFoundation

final class NativeContentLinkTests: XCTestCase {
    func testOnlyCanonicalTypedKeysAndNoCommandsAreAdmitted() throws {
        let server = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
        let library = UUID().deviceWireID
        let media = UUID().deviceWireID
        let series = UUID().deviceWireID
        let prefix = "ferrex://media?version=1&server_id=\(server)&media_id=\(media)&kind="
        for (name, kind) in [("movie", ItemKind.movie), ("series", .series), ("season", .season), ("episode", .episode)] {
            let parent = (kind == .episode || kind == .season) ? series : nil
            let raw = prefix + name + "&library_id=" + library + (parent.map { "&series_id=" + $0 } ?? "")
            let link = try XCTUnwrap(NativeContentLink(raw))
            XCTAssertEqual(link.serverID.deviceWireID, server)
            XCTAssertEqual(link.target, .media(ItemKey(kind: kind, media: media, series: parent, library: library)))
            XCTAssertFalse(String(reflecting: link).contains(media))
        }
        let collection = "ferrex://collection?version=1&server_id=\(server)&collection_id=\(media)"
        XCTAssertEqual(NativeContentLink(collection)?.target, .collection(media))
        for raw in [prefix, prefix + "title", prefix + "movie&series_id=" + series, prefix + "movie&library_id=",
                    prefix + "episode&series_id=" + media, prefix + "series&kind=episode", prefix + "movie&autoplay=true",
                    prefix + "movie&library_id=invalid", prefix + "movie#secret", prefix + "movie&server_id=" + server,
                    prefix + "movie&account_id=" + server, prefix + "movie&url=https://server.example",
                    prefix.replacingOccurrences(of: server, with: server.uppercased()) + "movie",
                    prefix.replacingOccurrences(of: server, with: "00000000-0000-0000-0000-000000000000") + "movie",
                    prefix.replacingOccurrences(of: "media_id", with: "media%5fid") + "movie",
                    collection + "&delete=1", collection + "&", collection + "#", collection + "\n"] {
            XCTAssertNil(NativeContentLink(raw))
        }
    }
}
