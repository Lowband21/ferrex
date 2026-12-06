import XCTest
import FerrexPresentationCore
import FerrexPresentationFfi

/// The engine rule crosses the real binding with the same matrix the Rust
/// crate tests (`crates/ferrex-presentation/tests/playback_engine.rs`), so a
/// binding change cannot silently reroute a file.
final class PlaybackEngineChoiceTests: XCTestCase {
    private struct Row {
        let name: String
        let video: String
        let audio: String?
        let transfer: String?
        let engine: EngineChoice
    }

    private let matrix: [Row] = [
        Row(name: "video.mp4", video: "h264", audio: nil, transfer: nil, engine: .primary),
        Row(name: "direct-aac.mp4", video: "h264", audio: "aac", transfer: nil, engine: .primary),
        Row(name: "text-subtitles.mp4", video: "h264", audio: "aac", transfer: nil, engine: .primary),
        Row(name: "surround-ac3.mp4", video: "h264", audio: "ac3", transfer: nil, engine: .primary),
        Row(name: "surround-eac3.mp4", video: "h264", audio: "eac3", transfer: nil, engine: .primary),
        Row(name: "surround-pcm.mov", video: "h264", audio: "pcm_s16le", transfer: nil, engine: .primary),
        Row(name: "hdr10.mp4", video: "hevc", audio: nil, transfer: "smpte2084", engine: .primary),
        Row(name: "hlg.mp4", video: "hevc", audio: nil, transfer: "arib-std-b67", engine: .primary),
        Row(name: "remux-aac.mkv", video: "h264", audio: "aac", transfer: nil, engine: .local),
        Row(name: "convert-flac.mkv", video: "h264", audio: "flac", transfer: nil, engine: .local),
        Row(name: "alternate-audio.mkv", video: "h264", audio: "flac", transfer: nil, engine: .local),
        Row(name: "surround-dts.mkv", video: "h264", audio: "dca", transfer: nil, engine: .local),
        Row(name: "surround-truehd.mkv", video: "h264", audio: "truehd", transfer: nil, engine: .local),
        Row(name: "text-subtitles.mkv", video: "h264", audio: "aac", transfer: nil, engine: .local),
        Row(name: "styled-subtitles.mkv", video: "h264", audio: "aac", transfer: nil, engine: .local),
    ]

    private func facts(_ row: Row, local: Bool = true, refused: Bool = false) -> EngineFacts {
        EngineFacts(fileExtension: (row.name as NSString).pathExtension, videoCodec: row.video,
                    audioCodec: row.audio, colorTransfer: row.transfer, localEngine: local, primaryRefused: refused)
    }

    func testTheMatrixRoutesThroughTheBindingAsInRust() {
        for row in matrix {
            let decision = choosePlaybackEngine(facts: facts(row))
            XCTAssertEqual(decision.engine, row.engine, row.name)
            XCTAssertEqual(decision.hdr, row.transfer != nil, row.name)
            XCTAssertEqual(decision.reason, row.name.hasSuffix(".mkv") ? .containerNeedsLocal : .primaryCompatible, row.name)
            XCTAssertEqual(decision.container, row.name.hasSuffix(".mkv") ? .matroska : .mp4Family, row.name)
        }
    }

    func testARefusedPrimaryRetriesLocalAndNeverPrimary() {
        for row in matrix {
            let retry = choosePlaybackEngine(facts: facts(row, refused: true))
            XCTAssertEqual(retry.engine, .local, row.name)
            XCTAssertEqual(retry.reason, .primaryRefused, row.name)
            let none = choosePlaybackEngine(facts: facts(row, local: false, refused: true))
            guard case .unplayable(let copy) = none.engine else {
                return XCTFail("\(row.name): played without an engine")
            }
            XCTAssertEqual(copy.key, "playback_engine.unplayable")
        }
    }

    func testMissingMetadataTriesPrimaryForMP4() {
        let mp4 = choosePlaybackEngine(facts: EngineFacts(fileExtension: "MP4", videoCodec: nil, audioCodec: nil,
                                                          colorTransfer: nil, localEngine: true, primaryRefused: false))
        XCTAssertEqual(mp4.engine, .primary)
        XCTAssertEqual(mp4.reason, .primaryUnverified)
        let unknown = choosePlaybackEngine(facts: EngineFacts(fileExtension: nil, videoCodec: nil, audioCodec: nil,
                                                              colorTransfer: nil, localEngine: true, primaryRefused: false))
        XCTAssertEqual(unknown.container, .unknown)
        guard case .unplayable = unknown.engine else { return XCTFail("an unknown container played") }
    }
}
