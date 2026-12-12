import XCTest
@testable import FerrexFoundation

final class AudioSelectionRecoveryTests: XCTestCase {
    func testSelectionIsOnlyConfirmedByTheRequestedTrackInThisAttempt() {
        var recovery = AudioSelectionRecovery()
        let instant = ContinuousClock.now
        var requests: [String] = []
        recovery.inspect(tracks: .playable, selection: .unselected, selectedID: nil, now: instant,
                         candidate: { "good" }, select: { requests.append($0) })
        XCTAssertEqual(recovery.status, .requested)
        recovery.inspect(tracks: .playable, selection: .selected, selectedID: "other", now: instant,
                         candidate: { "anything" }, select: { requests.append($0) })
        XCTAssertEqual(recovery.status, .requested)
        recovery.inspect(tracks: .playable, selection: .selected, selectedID: "good", now: instant,
                         candidate: { "anything" }, select: { requests.append($0) })
        XCTAssertEqual(recovery.status, .confirmed)
        recovery.inspect(tracks: .playable, selection: .unselected, selectedID: nil, now: instant,
                         candidate: { "anything" }, select: { requests.append($0) })
        XCTAssertEqual(requests, ["good"])
    }

    func testMissingAndUnsupportedAudioCannotStartSelectionOrReplaceAnExistingChoice() {
        for (tracks, selection): (PlaybackSound.Tracks, PlaybackSound.Selection) in [
            (.absent, .unselected), (.unsupported, .unsupported), (.inspectionFailed, .unknown),
            (.unknown, .unselected), (.playable, .selected), (.playable, .disabled)
        ] {
            var recovery = AudioSelectionRecovery()
            recovery.inspect(tracks: tracks, selection: selection, selectedID: nil, now: .now,
                             candidate: { "unexpected" }, select: { _ in XCTFail("unexpected selection") })
            XCTAssertEqual(recovery.status, .none)
        }
    }

    func testSelectionErrorOrUnconfirmedRequestIsTerminalAndDoesNotLoop() {
        struct Failed: Error {}
        for refused in [false, true] {
            var recovery = AudioSelectionRecovery()
            let instant = ContinuousClock.now
            var count = 0
            for offset in 0...10 {
                recovery.inspect(tracks: .present, selection: .unselected, selectedID: nil,
                                 now: instant.advanced(by: .seconds(offset)), candidate: { "track" },
                                 select: { _ in count += 1; if refused { throw Failed() } })
            }
            XCTAssertEqual(count, 1)
            XCTAssertEqual(recovery.status, .failed)
        }
    }

    func testDecodedAudioIsIndependentOfPlayedBuffersAndUnknownStats() {
        var sound = PlaybackSound()
        let baseline = AudioCounterSample(decoded: 10, played: 4)
        AudioCounterSample(decoded: 20, played: 4).apply(after: baseline, to: &sound)
        XCTAssertEqual(sound.decoded, .advancing)
        XCTAssertEqual(sound.playedBuffers, .unchanged)
        AudioCounterSample(decoded: nil, played: nil).apply(after: baseline, to: &sound)
        XCTAssertEqual(sound.decoded, .unknown)
        XCTAssertEqual(sound.playedBuffers, .unknown)
        AudioCounterSample(decoded: 20, played: 6).apply(after: nil, to: &sound)
        XCTAssertEqual(sound.decoded, .positive)
        XCTAssertEqual(sound.playedBuffers, .positive)
    }
}
