import FerrexConnectFfi
import XCTest
@testable import FerrexFoundation

/// What this app tells the server about an iPhone. Portable, so the Linux host tests run it too.
final class FilmDeviceReportTests: XCTestCase {
    private func players(hdr: Bool, av1: Bool) throws -> (av: FilmPlayer, vlc: FilmPlayer) {
        let device = FilmDevice(FilmDeviceFacts(width: 2532, height: 1170, channels: 2, hdr: hdr, av1: av1))
        func named(_ engine: NativePlaybackEngine) throws -> FilmPlayer { try XCTUnwrap(device.players.first { NativePlaybackEngine(playerName: $0.name) == engine }) }
        return try (named(.primary), named(.local))
    }

    /// AVPlayer refuses an HDR stream on a screen without HDR, and VLC can turn it into an ordinary picture there.
    func testHDRGoesToAVPlayerOnlyWhereTheScreenShowsIt() throws {
        let plain = try players(hdr: false, av1: false), bright = try players(hdr: true, av1: false)
        XCTAssertEqual(plain.av.hdr, [])
        XCTAssertTrue(plain.av.video.allSatisfy { $0.dolbyVision.isEmpty })
        XCTAssertEqual(Set(bright.av.hdr), [.hdr10, .hlg, .dolbyVision])
        XCTAssertTrue(bright.av.video.contains { $0.codec == "hevc" && $0.dolbyVision == Data([5, 8]) })
        XCTAssertEqual(plain.vlc.hdr, [])
        XCTAssertTrue(plain.vlc.toneMaps.contains(.hdr10))
    }

    /// The server leaves a film as it is for VLC when its kind is named here, so the app has to open that kind.
    func testVLCGetsOnlyFileKindsTheAppOpens() throws {
        let starts: [String: (bytes: [UInt8], kind: LocalMediaContainer)] = [
            "matroska": ([0x1a, 0x45, 0xdf, 0xa3], .matroska),
            "mp4": ([0, 0, 0, 0x20] + Array("ftypisom".utf8), .mp4),
            "avi": (Array("RIFF".utf8) + [0, 0, 0, 0] + Array("AVI LIST".utf8), .avi),
            "flv": (Array("FLV".utf8) + [1, 5], .flv),
        ]
        XCTAssertEqual(try Set(players(hdr: false, av1: false).vlc.containers), Set(starts.keys))
        for (name, start) in starts { XCTAssertEqual(try LocalMediaContainer.detect(Data(start.bytes)), start.kind, name) }
        XCTAssertThrowsError(try LocalMediaContainer.detect(Data("#EXTM3U\n#EXT-X-VERSION:7\n".utf8)))
    }

    /// Without a chip for AV1 AVPlayer shows nothing. VLC decodes it on the processor, up to HD.
    func testAV1NeedsItsChipInAVPlayer() throws {
        for av1 in [false, true] {
            let (av, vlc) = try players(hdr: true, av1: av1)
            XCTAssertEqual(av.video.contains { $0.codec == "av1" }, av1)
            XCTAssertEqual(av.stream?.video.contains("av1"), av1)
            XCTAssertEqual(av.video.first { $0.codec == "av1" }?.dolbyVision, av1 ? Data([10]) : nil)
            XCTAssertTrue(vlc.video.filter { $0.codec == "av1" }.allSatisfy { $0.maxHeight < 2160 })
        }
    }
}
