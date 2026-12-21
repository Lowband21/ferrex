#if canImport(AVFoundation) && canImport(Network)
import AVFoundation
import Foundation
import XCTest
import FerrexFoundation

/// The full compatibility run supplies a hash-checked matrix. The ordinary
/// engineering gate has no archive, so generate matched AAC controls in the
/// test host. Each Matroska copy reuses the MP4's compressed packets verbatim.
@MainActor
struct MatchedAudioFixture {
    enum Signal { case stereoTones, silence }

    let mp4: Data
    let mkv: Data

    private static var cached: Self?
    private static var generated: Data?

    static func syntheticMovie() async throws -> Data {
        if let generated { return generated }
        let bytes = try await AuthenticatedPlaybackFixture.movie(durationSeconds: 18, soundtrack: .stereoTones)
        generated = bytes
        return bytes
    }

    static func load() async throws -> Self {
        if let cached { return cached }
        #if SWIFT_PACKAGE
        let bundle = Bundle.module
        #else
        let bundle = Bundle(for: AuthenticatedPlaybackFixture.self)
        #endif
        let pair: Self
        if let root = bundle.url(forResource: "GeneratedCorpus", withExtension: nil) {
            // A staged archive must be intact. Never replace a missing case.
            let matrix = root.appendingPathComponent("matrix")
            pair = try Self(mp4: Data(contentsOf: matrix.appendingPathComponent("direct-aac.mp4")),
                            mkv: Data(contentsOf: matrix.appendingPathComponent("remux-aac.mkv")))
        } else {
            let mp4 = try await syntheticMovie()
            pair = try await Self(mp4: mp4, mkv: matroska(from: mp4))
        }
        cached = pair
        return pair
    }

    /// Check the decoded AAC level before feeding the exact same packets
    /// to VLCKit. The control is generated in the test host only.
    static func silentMatroska() async throws -> Data {
        let mp4 = try await AuthenticatedPlaybackFixture.movie(durationSeconds: 18, soundtrack: .silence)
        return try await matroska(from: mp4, verifySilence: true)
    }

    /// Spread the same packets over many authenticated ranges. EBML Void
    /// elements add transport load without changing the codec workload.
    static func multiRangeMatroska() async throws -> Data {
        try await matroska(from: syntheticMovie(), padding: 64 * 1024)
    }

    /// Keep the full 18-second duration in the segment header, but end
    /// both tracks at 13 seconds. The transport still serves the whole file.
    static func earlyEndMatroska() async throws -> Data {
        try await matroska(from: syntheticMovie(), packetEndMS: 13_000)
    }

    private static func matroska(from mp4: Data, verifySilence: Bool = false, padding: Int = 0,
                                 packetEndMS: Int? = nil) async throws -> Data {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".mp4")
        defer { try? FileManager.default.removeItem(at: file) }
        try mp4.write(to: file)
        let asset = AVURLAsset(url: file)
        if verifySilence { try await verifyAudio(asset, signal: .silence) }
        return try await remux(asset, padding: padding, packetEndMS: packetEndMS)
    }

    enum Failure: Error {
        case audioFormat, audioStorage, audioBuffer, missingTrack, compressedOutput
        case decodeSetup, decodeCopy, noDecodedSamples, shortDecode(frames: Int)
        case missingData, packetFlags, packetSize, packetCopy, packetTimestamp, missingAVCConfiguration
        case incompleteTrack(video: Bool, count: Int)
        case packetLength(video: Bool, expected: Int, received: Int)
    }

    /// One tenth of a second per video frame. For the tone control, encode
    /// 440 Hz on the left and 880 Hz on the right. The other input is all zeros.
    static func samples(frame: Int, signal: Signal) throws -> CMSampleBuffer {
        let frames = 4_800
        guard let pcm = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 48_000,
                                      channels: 2, interleaved: true) else { throw Failure.audioFormat }
        var samples = [Int16](repeating: 0, count: frames * 2)
        if signal == .stereoTones {
            for i in 0..<frames {
                let angle = 2 * Double.pi * 440 * Double(i) / 48_000
                samples[2 * i] = Int16(2_621 * sin(angle))
                samples[2 * i + 1] = Int16(2_621 * sin(2 * angle))
            }
        }
        var block: CMBlockBuffer?
        let size = samples.count * MemoryLayout<Int16>.stride
        guard CMBlockBufferCreateWithMemoryBlock(allocator: nil, memoryBlock: nil, blockLength: size,
                                                 blockAllocator: nil, customBlockSource: nil, offsetToData: 0,
                                                 dataLength: size, flags: kCMBlockBufferAssureMemoryNowFlag,
                                                 blockBufferOut: &block) == noErr,
              let block else { throw Failure.audioStorage }
        let status = samples.withUnsafeBytes {
            CMBlockBufferReplaceDataBytes(with: $0.baseAddress!, blockBuffer: block, offsetIntoDestination: 0,
                                          dataLength: size)
        }
        var buffer: CMSampleBuffer?
        let start = CMTime(value: Int64(frame * frames), timescale: 48_000)
        guard status == noErr,
              CMAudioSampleBufferCreateReadyWithPacketDescriptions(
                allocator: nil, dataBuffer: block, formatDescription: pcm.formatDescription, sampleCount: frames,
                presentationTimeStamp: start, packetDescriptions: nil, sampleBufferOut: &buffer) == noErr,
              let buffer else { throw Failure.audioBuffer }
        return buffer
    }

    /// Check the encoded source before copying its packets. A nonempty AAC
    /// track can still contain silence. Read steady state past encoder delay.
    static func verifyAudio(_ movie: AVURLAsset, signal: Signal) async throws {
        guard let track = try await movie.loadTracks(withMediaType: .audio).first else { throw Failure.missingTrack }
        let reader = try AVAssetReader(asset: movie)
        let output = AVAssetReaderTrackOutput(track: track, outputSettings: [
            AVFormatIDKey: kAudioFormatLinearPCM, AVLinearPCMBitDepthKey: 16,
            AVLinearPCMIsBigEndianKey: false, AVLinearPCMIsFloatKey: false, AVLinearPCMIsNonInterleaved: false
        ])
        guard reader.canAdd(output) else { throw Failure.decodeSetup }
        reader.add(output)
        let two = CMTime(value: 2, timescale: 1)
        reader.timeRange = CMTimeRange(start: two, duration: two)
        guard reader.startReading() else { throw reader.error ?? Failure.audioBuffer }
        var frames = 0
        var previous: [Int16] = [0, 0]
        var crossings = [0, 0]
        var energy = [0.0, 0.0]
        while let sample = output.copyNextSampleBuffer() {
            if sample.numSamples == 0 { continue }
            guard let block = sample.dataBuffer else { throw Failure.noDecodedSamples }
            let size = CMBlockBufferGetDataLength(block)
            guard size > 0, size == sample.numSamples * 4 else { throw Failure.audioFormat }
            var samples = [Int16](repeating: 0, count: sample.numSamples * 2)
            let status = samples.withUnsafeMutableBytes { buffer in
                CMBlockBufferCopyDataBytes(block, atOffset: 0, dataLength: size, destination: buffer.baseAddress!)
            }
            guard status == noErr else { throw Failure.decodeCopy }
            for (index, value) in samples.enumerated() {
                let channel = index % 2
                if previous[channel] <= 0, value > 0 { crossings[channel] += 1 }
                previous[channel] = value
                energy[channel] += Double(value) * Double(value)
            }
            frames += sample.numSamples
        }
        guard reader.status == .completed, frames >= 48_000 else {
            throw reader.error ?? Failure.shortDecode(frames: frames)
        }
        for (channel, hz) in [440.0, 880.0].enumerated() {
            let level = sqrt(energy[channel] / Double(frames)) / 32_768
            if signal == .silence {
                XCTAssertLessThan(level, 1.0 / 32_768, "Expected silent AAC on channel \(channel)")
                continue
            }
            let frequency = Double(crossings[channel]) * 48_000 / Double(frames)
            XCTAssertEqual(level, 0.06, accuracy: 0.02, "RMS of generated channel \(channel)")
            XCTAssertEqual(frequency, hz, accuracy: 12, "Frequency of generated channel \(channel)")
        }
    }

    private static func remux(_ movie: AVURLAsset, padding: Int, packetEndMS: Int?) async throws -> Data {
        var avc: Data?
        var packets = [FixtureMatroska.Packet]()
        for kind in [AVMediaType.video, .audio] {
            let video = kind == .video
            guard let track = try await movie.loadTracks(withMediaType: kind).first else { throw Failure.missingTrack }
            let reader = try AVAssetReader(asset: movie)
            let output = AVAssetReaderTrackOutput(track: track, outputSettings: nil)
            guard reader.canAdd(output) else { throw Failure.compressedOutput }
            reader.add(output)
            guard reader.startReading() else { throw reader.error ?? Failure.compressedOutput }
            var count = 0
            while let sample = output.copyNextSampleBuffer() {
                // Asset readers can also emit an empty edit marker.
                if sample.numSamples == 0 { continue }
                guard let block = sample.dataBuffer else { throw Failure.missingData }
                if video, avc == nil, let format = sample.formatDescription {
                    let key = kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms
                    let atoms = CMFormatDescriptionGetExtension(format, extensionKey: key) as? [String: Any]
                    avc = atoms?["avcC"] as? Data
                }
                let flags = video ? CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false)
                    as? [[String: Any]] : nil
                guard flags == nil || flags?.count == sample.numSamples else { throw Failure.packetFlags }
                var offset = 0
                for i in 0..<sample.numSamples {
                    let size = sample.sampleSize(at: i)
                    guard size > 0 else { throw Failure.packetSize }
                    var data = Data(count: size)
                    let status = data.withUnsafeMutableBytes { (buffer: UnsafeMutableRawBufferPointer) in
                        CMBlockBufferCopyDataBytes(block, atOffset: offset, dataLength: size, destination: buffer.baseAddress!)
                    }
                    guard status == noErr else { throw Failure.packetCopy }
                    offset += size
                    let stamp = try sample.sampleTimingInfo(at: i).presentationTimeStamp.seconds
                    guard stamp.isFinite, (-1...19).contains(stamp) else { throw Failure.packetTimestamp }
                    let sync = flags?[i][kCMSampleAttachmentKey_NotSync as String] as? Bool != true
                    packets.append(.init(video: video, key: !video || sync,
                                         ms: max(0, Int((stamp * 1_000).rounded())), data: data))
                    count += 1
                }
                let length = CMBlockBufferGetDataLength(block)
                guard offset == length else { throw Failure.packetLength(video: video, expected: length, received: offset) }
            }
            guard reader.status == .completed, count >= (video ? 170 : 800) else {
                throw reader.error ?? Failure.incompleteTrack(video: video, count: count)
            }
        }
        guard let avc else { throw Failure.missingAVCConfiguration }
        if let packetEndMS { packets.removeAll { $0.ms >= packetEndMS } }
        return FixtureMatroska.make(avc: avc, packets: packets, padding: padding)
    }
}

/// Check the controls independently so an encoding failure is distinguishable
/// from a player that cannot open valid media.
@MainActor
final class SyntheticAudioFixtureTests: XCTestCase {
    func testGeneratedMP4DecodesDifferentTonesOnTheTwoChannels() async throws {
        let mp4 = try await MatchedAudioFixture.syntheticMovie()
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".mp4")
        defer { try? FileManager.default.removeItem(at: file) }
        try mp4.write(to: file)
        try await MatchedAudioFixture.verifyAudio(AVURLAsset(url: file), signal: .stereoTones)
    }

    func testLocalPreflightDistinguishesTheMatchedContainers() async throws {
        let pair = try await MatchedAudioFixture.load()
        XCTAssertEqual(try LocalMediaContainer.detect(pair.mp4), .mp4)
        XCTAssertEqual(try LocalMediaContainer.detect(pair.mkv), .matroska)
        XCTAssertNotNil(pair.mkv.range(of: Data("A_AAC".utf8)))
        XCTAssertNotNil(pair.mkv.range(of: Data("V_MPEG4/ISO/AVC".utf8)))
    }
}

/// Tiny writer for the 18 s, 320 x 180, 10 fps H.264 and 48 kHz stereo
/// AAC-LC test pattern only. See the Matroska element and codec mappings
/// at https://www.matroska.org/technical/. No user files are parsed.
enum FixtureMatroska {
    struct Packet {
        let video: Bool
        let key: Bool
        let ms: Int
        let data: Data
    }

    private static func bytes<T: FixedWidthInteger>(_ number: T) -> Data {
        withUnsafeBytes(of: number.bigEndian) { Data($0) }
    }

    // Fixed four-byte EBML length field. Every element here is under 16 MiB.
    private static func element(_ id: UInt32, _ payload: Data) -> Data {
        Data(bytes(id).drop(while: { $0 == 0 })) + bytes(0x1000_0000 | UInt32(payload.count)) + payload
    }

    static func make(avc: Data, packets: [Packet], padding: Int) -> Data {
        let name = Data("Ferrex tests".utf8)
        let header = element(0x4282, Data("matroska".utf8)) + element(0x4287, Data([4])) + element(0x4285, Data([2]))
        let info = element(0x2AD7B1, bytes(UInt32(1_000_000))) + element(0x4489, bytes(18_000.0.bitPattern))
            + element(0x4D80, name) + element(0x5741, name)
        func track(_ number: UInt8, _ codec: String, _ config: Data, _ details: Data) -> Data {
            let id = Data([number])
            let identity = element(0xD7, id) + element(0x73C5, id) + element(0x83, id)
            return element(0xAE, identity + element(0x86, Data(codec.utf8)) + element(0x63A2, config) + details)
        }
        let picture = element(0xE0, element(0xB0, bytes(UInt16(320))) + element(0xBA, bytes(UInt16(180))))
        let video = track(1, "V_MPEG4/ISO/AVC", avc, element(0x23E383, bytes(UInt32(100_000_000))) + picture)
        let sound = element(0xE1, element(0xB5, bytes(48_000.0.bitPattern)) + element(0x9F, Data([2])))
        let audio = track(2, "A_AAC", Data([0x11, 0x90]), sound)
        var segment = element(0x1549A966, info) + element(0x1654AE6B, video + audio)
        var cues = Data()
        var cluster = Data()
        var start = 0
        let filler = padding == 0 ? Data() : element(0xEC, Data(count: padding))
        for packet in packets.sorted(by: { $0.ms < $1.ms }) {
            if cluster.isEmpty || (packet.video && packet.key && packet.ms > start) {
                if !cluster.isEmpty { segment += element(0x1F43B675, cluster) }
                start = packet.ms
                let time = bytes(UInt32(start))
                let point = element(0xF7, Data([1])) + element(0xF1, bytes(UInt32(segment.count)))
                cues += element(0xBB, element(0xB3, time) + element(0xB7, point))
                cluster = element(0xE7, time)
            }
            var block = Data([packet.video ? 0x81 : 0x82])
            block += bytes(Int16(packet.ms - start))
            block.append(packet.key ? 0x80 : 0)
            block += packet.data
            cluster += element(0xA3, block)
            if packet.video { cluster += filler }
        }
        segment += element(0x1F43B675, cluster)
        segment += element(0x1C53BB6B, cues)
        return element(0x1A45DFA3, header) + element(0x18538067, segment)
    }
}
#endif
