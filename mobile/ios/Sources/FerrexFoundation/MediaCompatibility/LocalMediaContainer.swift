import Foundation

/// Container selection uses source bytes, never a credential-bearing URL suffix.
/// Restrict the local demuxer to media containers rather than network playlists.
public enum LocalMediaContainer: String, Sendable {
    case matroska = "mkv", mp4, avi, mpegts = "ts"

    public static func detect(_ header: Data) throws -> Self {
        let bytes = [UInt8](header.prefix(4096))
        if bytes.starts(with: [0x1a, 0x45, 0xdf, 0xa3]) { return .matroska }
        if bytes.count >= 12, bytes[0..<4].elementsEqual(Array("RIFF".utf8)),
           bytes[8..<12].elementsEqual(Array("AVI ".utf8)) { return .avi }
        if bytes.count > 376, bytes[0] == 0x47, bytes[188] == 0x47, bytes[376] == 0x47 { return .mpegts }
        if bytes.count >= 8 {
            let kind = String(decoding: bytes[4..<8], as: UTF8.self)
            if ["ftyp", "moov", "mdat", "wide", "free"].contains(kind) { return .mp4 }
        }
        throw LocalMediaError.invalidResponse
    }
}
