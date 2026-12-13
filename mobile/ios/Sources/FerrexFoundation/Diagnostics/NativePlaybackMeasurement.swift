import Foundation

/// The recorder only accepts the playback observer's closed value. Rebuild
/// its export from a reviewed set of fields. A future producer adding text,
/// identifiers or a new enum case cannot expand the archive by accident.
struct NativePlaybackMeasurement: Sendable, Equatable {
    let level: NativeDiagnosticEvent.Level
    let compact: Data

    init?(_ value: PlaybackDiagnostic) {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        guard let supplied = try? encoder.encode(value), let accepted = Self.checked(supplied) else { return nil }
        compact = accepted.bytes
        level = accepted.level
    }

    /// Verify the producer's compact, sorted JSON at the export boundary.
    /// Unknown fields, unrecognized values and unbounded facts fail closed.
    static func checked(_ supplied: Data) -> (bytes: Data, level: NativeDiagnosticEvent.Level)? {
        guard supplied.count <= 512,
              let facts = try? JSONDecoder().decode(Facts.self, from: supplied),
              (0...600_000).contains(facts.elapsedMS ?? 0) else { return nil }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        guard let rebuilt = try? encoder.encode(facts), rebuilt == supplied else { return nil }
        let level: NativeDiagnosticEvent.Level = switch facts.outcome {
        case .failed: .error
        case .timedOut, .unsupported: .warning
        default: .info
        }
        return (rebuilt, level)
    }

    private struct Facts: Codable {
        enum Phase: String, Codable {
            case connection, directConnect, directReconnect, directReuse
            case home, homeCapabilities, homeRows, homePlacement, libraryList, libraryVisible, libraryReady, librarySync, libraryPage
            case artworkManifest, artworkResolve, artworkQueue, artworkFetch, artworkDecode, artworkMemory, artworkDiskRead, artworkDiskWrite
            case playRequest, progressLookup, checkpointWait, ticket, renewal, rangeHeaders, firstMediaData, firstRangeBody, preflight, localPreroll
            case admission, playerReady, loadedRangeProxy, playing, displayReadyProxy, displayedPicture, bufferingProxy
            case seek, startSeek, seekPositionProxy, startSeekPositionProxy
            case audioActivation, audioInspection, sound, interruption, outputChange, mediaReset, playerFailure
        }
        enum Outcome: String, Codable { case completed, failed, cancelled, unsupported, cached, pending, timedOut }
        enum Engine: String, Codable { case primary, local }
        enum Use: String, Codable { case first, repeatUse }
        enum RangeBody: String, Codable { case through4KiB, through64KiB, below1MiB, oneMiB }
        let phase: Phase
        let outcome: Outcome
        let engine: Engine?
        let elapsedMS: Int?
        let use: Use?
        let rangeBody: RangeBody?
        let sound: Sound?
    }

    private struct Sound: Codable {
        enum Session: String, Codable { case idle, activated, configurationFailed, activationFailed, interrupted, reset }
        enum Tracks: String, Codable { case unknown, absent, present, playable, unsupported, inspectionFailed }
        enum Selection: String, Codable { case unknown, unselected, selected, disabled, unsupported }
        enum Recovery: String, Codable { case none, requested, confirmed, failed }
        enum Counter: String, Codable { case unknown, zero, positive, advancing, unchanged, reset }
        let session: Session
        let tracks: Tracks
        let selection: Selection
        let recovery: Recovery
        let decoded: Counter
        let playedBuffers: Counter
        let outputPresent: Bool?
        let outputVolumeZero: Bool?
        let muted: Bool?
        let playerVolumeZero: Bool?
        let itemTrackEnabled: Bool?
    }
}

enum NativePlaybackRecord: Sendable, Equatable {
    case transition(NativeDiagnosticEvent)
    case measurement(NativePlaybackMeasurement)

    var level: NativeDiagnosticEvent.Level {
        switch self {
        case .transition(let event): event.level
        case .measurement(let value): value.level
        }
    }

    var message: String {
        switch self {
        case .transition(let event): event.rawValue
        case .measurement(let value): "measurement " + String(decoding: value.compact, as: UTF8.self)
        }
    }
}
