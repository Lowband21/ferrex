import Foundation

/// Container selection uses source bytes, never a credential-bearing URL suffix.
/// Restrict the local demuxer to media containers rather than network playlists.
/// The raw values are VLC's names for its demuxers.
public enum LocalMediaContainer: String, Sendable {
    case matroska = "mkv", mp4, avi, mpegts = "ts", flv = "avformat"

    /// The blocking byte source is read off the main actor. Cancelling the
    /// task must also wake the synchronous URLSession waiter for this source.
    static func sniff(_ source: any MediaByteSource, diagnostics: PlaybackDiagnostics = .shared) async throws -> Self {
        let probe = diagnostics.begin(.preflight, engine: .local, classifyUse: true)
        do {
            let container = try await withTaskCancellationHandler {
                try Task.checkCancellation()
                let header = try source.read(offset: 0, count: 4096)
                try Task.checkCancellation()
                return try detect(header)
            } onCancel: { source.invalidate() }
            probe?.finish()
            return container
        } catch {
            probe?.finish(error is CancellationError || (error as? LocalMediaError) == .revoked ? .cancelled : .failed)
            throw error
        }
    }

    public static func detect(_ header: Data) throws -> Self {
        let bytes = [UInt8](header.prefix(4096))
        if bytes.starts(with: [0x1a, 0x45, 0xdf, 0xa3]) { return .matroska }
        if bytes.count >= 12, bytes[0..<4].elementsEqual(Array("RIFF".utf8)),
           bytes[8..<12].elementsEqual(Array("AVI ".utf8)) { return .avi }
        if bytes.count > 376, bytes[0] == 0x47, bytes[188] == 0x47, bytes[376] == 0x47 { return .mpegts }
        if bytes.starts(with: Array("FLV".utf8)) { return .flv }
        if bytes.count >= 8 {
            let kind = String(decoding: bytes[4..<8], as: UTF8.self)
            if ["ftyp", "moov", "mdat", "wide", "free"].contains(kind) { return .mp4 }
        }
        throw LocalMediaError.invalidResponse
    }
}
