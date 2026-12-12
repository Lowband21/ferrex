import Foundation

/// One initial recovery per admitted item. Native track identities never leave
/// the player. A selection request is not a successful selection until an
/// engine observation confirms that exact option.
struct AudioSelectionRecovery {
    private var requested: String?
    private var until: ContinuousClock.Instant?
    private(set) var status: PlaybackSound.Recovery = .none
    private var finished = false

    mutating func inspect(tracks: PlaybackSound.Tracks, selection: PlaybackSound.Selection,
                          selectedID: String?, now: ContinuousClock.Instant,
                          candidate: () -> String?, select: (String) throws -> Void) {
        guard !finished else { return }
        if let requested {
            if selectedID == requested, selection == .selected {
                status = .confirmed
                finished = true
            } else if let until, now >= until {
                status = .failed
                finished = true
            }
            return
        }
        // A default, a user choice or a plain enabled audio track wins. Never
        // select in response to a zero volume, missing counters or silence.
        if selection == .selected || selection == .disabled {
            finished = true
            return
        }
        guard selection == .unselected || selection == .unsupported,
              tracks == .playable || tracks == .present else { return }
        guard let id = candidate() else {
            status = .failed
            finished = true
            return
        }
        do {
            try select(id)
            requested = id
            until = now.advanced(by: .seconds(2))
            status = .requested
        } catch {
            status = .failed
            finished = true
        }
    }
}

/// The statistics are optional. A missing statistics object must not become
/// zero decoded audio. Rebase after preroll, a pause or a seek.
struct AudioCounterSample {
    let decoded: UInt64?
    let played: UInt64?

    func apply(after previous: Self?, to sound: inout PlaybackSound) {
        sound.decoded = .reading(decoded, after: previous?.decoded)
        sound.playedBuffers = .reading(played, after: previous?.played)
    }
}
