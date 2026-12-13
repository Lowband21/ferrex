import Foundation
import FerrexPresentationCore

/// A location to resolve after login. No account, URL, display text or
/// action can be supplied. All IDs are canonical before crossing UniFFI.
public struct NativeContentLink: Equatable, Sendable, CustomStringConvertible {
    public enum Target: Equatable, Sendable {
        case media(ItemKey)
        case collection(String)
    }
    public let serverID: UUID
    public let target: Target
    public var description: String { "NativeContentLink(redacted)" }

    public init?(_ raw: String) {
        if let fields = nativeLinkQuery(raw, prefix: "ferrex://collection?", keys: ["version", "server_id", "collection_id"]),
           fields["version"] == "1", let serverID = UUID(deviceWire: fields["server_id"] ?? ""),
           let id = UUID(deviceWire: fields["collection_id"] ?? "") {
            self.serverID = serverID
            self.target = .collection(id.deviceWireID)
            return
        }

        guard let fields = nativeLinkQuery(raw, prefix: "ferrex://media?",
                                          keys: ["version", "server_id", "kind", "media_id"],
                                          optional: ["library_id", "series_id"]),
              fields["version"] == "1", let serverID = UUID(deviceWire: fields["server_id"] ?? ""),
              let media = UUID(deviceWire: fields["media_id"] ?? "") else { return nil }
        let kind: ItemKind
        switch fields["kind"] {
        case "movie": kind = .movie
        case "series": kind = .series
        case "season": kind = .season
        case "episode": kind = .episode
        default: return nil
        }
        let library = fields["library_id"]
        let series = fields["series_id"]
        if let library, UUID(deviceWire: library) == nil { return nil }
        if let series {
            guard kind == .season || kind == .episode, let parent = UUID(deviceWire: series), parent != media else { return nil }
        }
        self.serverID = serverID
        target = .media(ItemKey(kind: kind, media: media.deviceWireID, series: series, library: library))
    }
}
