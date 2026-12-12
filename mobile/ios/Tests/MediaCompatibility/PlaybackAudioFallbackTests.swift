import XCTest
import FerrexPresentationCore
@testable import FerrexFoundation

/// Exercise the same Rust selector wired into both native adapters.
final class PlaybackAudioFallbackTests: XCTestCase {
    func testNoAutomaticSelectionWithoutAnEligibleTrack() {
        XCTAssertNil(fallbackAudioID([]))
        XCTAssertNil(fallbackAudioID([track("unsupported", playable: false, isDefault: true)]))
        XCTAssertNil(fallbackAudioID([track("")]))
    }

    func testRecoverWithPlayableProgramAudioAndConfirmOnlyTheActualOption() {
        let candidates = [
            track("unsupported", playable: false, isDefault: true),
            track("commentary", isDefault: true, role: .commentary),
            track("dialogue", role: .main)
        ]
        var recovery = AudioSelectionRecovery()
        var requests: [String] = []
        recovery.inspect(tracks: .playable, selection: .unsupported, selectedID: "unsupported", now: .now,
                         candidate: { fallbackAudioID(candidates) }, select: { requests.append($0) })
        XCTAssertEqual(requests, ["dialogue"])
        XCTAssertEqual(recovery.status, .requested)
        recovery.inspect(tracks: .playable, selection: .selected, selectedID: "dialogue", now: .now,
                         candidate: { nil }, select: { _ in XCTFail("unexpected reselection") })
        XCTAssertEqual(recovery.status, .confirmed)
    }

    private func track(_ id: String, playable: Bool = true, isDefault: Bool = false,
                       role: AudioTrackRole = .unknown) -> SelectionAudioTrack {
        SelectionAudioTrack(id: id, language: nil, channels: 2, isDefault: isDefault,
                            playable: playable, role: role, outputFit: .unknown)
    }
}
