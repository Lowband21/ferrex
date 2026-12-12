import Foundation
import XCTest
@testable import FerrexFoundation

final class PlaybackDiagnosticsTests: XCTestCase {
    func testSpansAreRelativeClampedAndDistinguishFirstUseFromRepeatedWork() throws {
        let input = DiagnosticInput()
        let probes = PlaybackDiagnostics(now: { input.instant }, sink: { input.accept($0) })
        let first = try XCTUnwrap(probes.begin(.home, classifyUse: true))
        input.advance(by: .microseconds(45_999))
        first.finish()
        let next = try XCTUnwrap(probes.begin(.home, classifyUse: true))
        input.advance(by: .seconds(90_000))
        next.finish(.failed)
        XCTAssertEqual(input.events.map(\.elapsedMS), [45, 600_000])
        XCTAssertEqual(input.events.map(\.use), [.first, .repeatUse])
        XCTAssertEqual(input.events.map(\.outcome), [.completed, .failed])
        XCTAssertEqual(PlaybackDiagnostics.milliseconds(.seconds(-1)), 0)
    }

    func testNoCallbacksAfterDetachOrAcrossReplacement() throws {
        let input = DiagnosticInput()
        let probes = PlaybackDiagnostics()
        XCTAssertNil(probes.begin(.ticket))
        probes.replace { input.accept($0) }
        let ticket = try XCTUnwrap(probes.begin(.ticket))
        probes.replace(with: nil)
        ticket.finish()
        probes.replace { input.accept($0) }
        ticket.finish(.failed)
        XCTAssertTrue(input.events.isEmpty)
    }

    func testArtworkFloodDoesNotCrowdOutPlaybackAndBudgetRecovers() {
        let input = DiagnosticInput()
        let probes = PlaybackDiagnostics(now: { input.instant }, sink: { input.accept($0) })
        let phases: [PlaybackDiagnostic.Phase] = [.artworkManifest, .artworkResolve, .artworkQueue, .artworkFetch,
                                                  .artworkDecode, .artworkMemory, .artworkDiskRead, .artworkDiskWrite]
        for phase in phases {
            for _ in 0..<1_250 { probes.begin(phase)?.finish() }
        }
        for phase in phases {
            XCTAssertEqual(input.events.filter { $0.phase == phase }.count, 4)
        }
        probes.begin(.ticket, engine: .primary)?.finish()
        probes.report(.sound, engine: .local, sound: PlaybackSound())
        XCTAssertEqual(input.events.count, 34)
        XCTAssertEqual(input.events.suffix(2).map(\.engine), [.primary, .local])
        input.advance(by: .seconds(1))
        probes.begin(.artworkDecode)?.finish()
        XCTAssertEqual(input.events.last?.phase, .artworkDecode)
    }

    @MainActor
    func testCancelledTaskNeverReportsSuccessfulWork() async {
        let input = DiagnosticInput()
        let probes = PlaybackDiagnostics(sink: { input.accept($0) })
        await Task {
            let span = probes.begin(.progressLookup)
            withUnsafeCurrentTask { $0?.cancel() }
            span?.finish()
        }.value
        XCTAssertEqual(input.events.map(\.outcome), [.cancelled])
    }

    func testConcurrentWorkersRespectOneBudgetAndCanDetachFromTheCallback() throws {
        let input = DiagnosticInput()
        let probes = PlaybackDiagnostics(now: { input.instant }, sink: { input.accept($0) })
        DispatchQueue.concurrentPerform(iterations: 64) { _ in
            for _ in 0..<32 {
                probes.begin(.directReuse)?.finish()
                probes.begin(.artworkManifest)?.finish()
                probes.begin(.librarySync)?.finish()
                probes.begin(.ticket)?.finish()
            }
        }
        let events = input.events
        XCTAssertEqual(events.filter { $0.phase == .directReuse }.count, 4)
        XCTAssertEqual(events.filter { $0.phase == .artworkManifest }.count, 4)
        XCTAssertEqual(events.filter { $0.phase == .librarySync }.count, 12)
        XCTAssertEqual(events.filter { $0.phase == .ticket }.count, 32)

        let old = try XCTUnwrap(probes.begin(.ticket))
        probes.replace { [weak probes] value in
            input.accept(value)
            probes?.replace(with: nil)
        }
        let next = try XCTUnwrap(probes.begin(.home))
        next.finish()
        XCTAssertNil(probes.begin(.ticket))
        old.finish()
        XCTAssertEqual(input.events.count, events.count + 1)
        XCTAssertEqual(input.events.last?.phase, .home)
    }

    func testEncoderOnlyExposesClosedKeysAndFitsRecorderLimit() throws {
        let facts = PlaybackSound(session: .configurationFailed, outputPresent: false, outputVolumeZero: false,
                                  muted: false, playerVolumeZero: false, tracks: .inspectionFailed,
                                  selection: .unsupported, itemTrackEnabled: false, recovery: .confirmed,
                                  decoded: .advancing, playedBuffers: .unchanged)
        let encoder = JSONEncoder()
        for phase in PlaybackDiagnostic.Phase.allCases {
            // Fill even mutually exclusive optional fields, with deliberately
            // long spellings, to exercise a larger value than we can emit.
            let event = PlaybackDiagnostic(phase: phase, outcome: .unsupported, engine: .primary,
                                           elapsedMS: 600_000, use: .repeatUse,
                                           rangeBody: .through64KiB, sound: facts)
            let data = try encoder.encode(event)
            XCTAssertLessThanOrEqual(data.count, 512)
            let object = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
            XCTAssertEqual(Set(object.keys), ["phase", "outcome", "engine", "elapsedMS", "use", "rangeBody", "sound"])
            let sound = try XCTUnwrap(object["sound"] as? [String: Any])
            XCTAssertEqual(Set(sound.keys), ["session", "outputPresent", "outputVolumeZero", "muted",
                                             "playerVolumeZero", "tracks", "selection", "itemTrackEnabled",
                                             "recovery", "decoded", "playedBuffers"])
        }
        let minimal = PlaybackDiagnostic(phase: .home, outcome: .cancelled, engine: nil,
                                         elapsedMS: 80, use: .first, rangeBody: nil, sound: nil)
        encoder.outputFormatting = [.sortedKeys]
        XCTAssertEqual(String(decoding: try encoder.encode(minimal), as: UTF8.self),
                       #"{"elapsedMS":80,"outcome":"cancelled","phase":"home","use":"first"}"#)
    }

    func testUnavailableLocalOutputDoesNotBecomeMutedOrZero() {
        var sound = PlaybackSound(outputPresent: true, outputVolumeZero: false)
        sound.sampleLocalLevel(volume: 0, isMuted: false)
        XCTAssertEqual(sound.playerVolumeZero, true)
        XCTAssertEqual(sound.muted, false)
        sound.sampleLocalLevel(volume: 75, isMuted: true)
        XCTAssertEqual(sound.playerVolumeZero, false)
        XCTAssertEqual(sound.muted, true)
        func unavailableMute() -> Bool {
            XCTFail("An unavailable output was queried for mute")
            return true
        }
        for level in [-1, nil] {
            sound.sampleLocalLevel(volume: level, isMuted: unavailableMute())
            XCTAssertNil(sound.muted)
            XCTAssertNil(sound.playerVolumeZero)
            XCTAssertEqual(sound.outputPresent, true)
            XCTAssertEqual(sound.outputVolumeZero, false)
        }
    }

    func testReplacementOrFailedInspectionDoesNotReuseEarlierTrackFacts() {
        for failed in [true, false] {
            var sound = PlaybackSound(session: .activated, outputPresent: true, outputVolumeZero: false,
                                      muted: true, playerVolumeZero: false, tracks: .playable,
                                      selection: .selected, itemTrackEnabled: true, recovery: .confirmed,
                                      decoded: .advancing, playedBuffers: .advancing)
            sound.resetTrackEvidence(inspectionFailed: failed)
            XCTAssertEqual(sound, PlaybackSound(session: .activated, outputPresent: true, outputVolumeZero: false,
                                                muted: true, playerVolumeZero: false,
                                                tracks: failed ? .inspectionFailed : .unknown))
        }
    }

    func testSoundDoesNotInferAudioFromSelectionOrFromMissingCounters() {
        var facts = PlaybackSound()
        facts.tracks = .playable
        facts.selection = .selected
        XCTAssertEqual(facts.decoded, .unknown)
        XCTAssertEqual(facts.playedBuffers, .unknown)
        XCTAssertEqual(PlaybackSound.Counter.reading(nil, after: 14), .unknown)
        XCTAssertEqual(PlaybackSound.Counter.reading(0, after: nil), .zero)
        XCTAssertEqual(PlaybackSound.Counter.reading(5, after: nil), .positive)
        XCTAssertEqual(PlaybackSound.Counter.reading(13, after: 5), .advancing)
        XCTAssertEqual(PlaybackSound.Counter.reading(13, after: 13), .unchanged)
        XCTAssertEqual(PlaybackSound.Counter.reading(0, after: 13), .reset)
    }

}

final class DiagnosticInput: @unchecked Sendable {
    private let lock = NSLock()
    private var time = ContinuousClock.now
    private var storage: [PlaybackDiagnostic] = []
    var instant: ContinuousClock.Instant { lock.withLock { time } }
    var events: [PlaybackDiagnostic] { lock.withLock { storage } }
    func advance(by duration: Duration) { lock.withLock { time = time.advanced(by: duration) } }
    func accept(_ event: PlaybackDiagnostic) { lock.withLock { storage.append(event) } }
}
