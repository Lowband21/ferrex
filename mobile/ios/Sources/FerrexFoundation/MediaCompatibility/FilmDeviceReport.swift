import Foundation
import FerrexConnectFfi

/// What sets one iPhone or iPad apart from another, for `FilmDevice`.
struct FilmDeviceFacts: Equatable, Sendable {
    /// The screen in pixels, wider than high.
    var width: UInt32
    var height: UInt32
    /// Sound channels the listener can tell apart.
    var channels: UInt16
    /// AVPlayer shows HDR on this screen.
    var hdr: Bool
    /// The chip decodes AV1. AVPlayer has no other decoder for it.
    var av1: Bool
}

extension NativePlaybackEngine {
    /// The name the server repeats in its answer.
    var playerName: String {
        switch self {
        case .primary: "avplayer"
        case .local: "vlckit"
        }
    }
    init?(playerName: String?) {
        switch playerName {
        case "avplayer": self = .primary
        case "vlckit": self = .local
        default: return nil
        }
    }
}

extension FilmDevice {
    /// AVPlayer first: where nothing else sets the two apart it is the one that shows HDR and spares the battery.
    init(_ facts: FilmDeviceFacts) {
        self.init(players: [.avPlayer(facts), .vlcKit], screen: FilmScreen(width: facts.width, height: facts.height),
                  audioChannels: facts.channels)
    }
}

private extension FilmPlayer {
    static func avPlayer(_ facts: FilmDeviceFacts) -> FilmPlayer {
        // Under any other name AVPlayer plays the sound of an HEVC file without its picture.
        let hevcNames = ["hvc1", "dvh1"]
        let av1: [FilmVideoSupport] = facts.av1 ? [.chip("av1", bitDepth: 10, dolbyVision: facts.hdr ? [10] : [])] : []
        return FilmPlayer(
            name: NativePlaybackEngine.primary.playerName, containers: ["mp4"],
            video: [.chip("h264", bitDepth: 8), .chip("hevc", bitDepth: 10, tags: hevcNames, dolbyVision: facts.hdr ? [5, 8] : [])] + av1,
            audio: ["aac", "ac3", "eac3", "alac", "flac", "mp3", "pcm_s16le", "pcm_s16be", "pcm_s24le", "pcm_s24be"].map(FilmAudioSupport.init(decodes:)),
            subtitles: ["mov_text"], subtitleFiles: [],
            hdr: facts.hdr ? [.hdr10, .hlg, .dolbyVision] : [], toneMaps: [], deinterlaces: false,
            stream: FilmStreamSupport(video: ["h264", "hevc"] + av1.map(\.codec), audio: ["aac", "ac3", "eac3"],
                                      audioTracks: true, subtitles: true, adaptive: true))
    }

    /// Its decoders take nearly everything. But through the app's own reader of bytes it finds neither the length nor
    /// the place in recordings and discs (MPEG, Blu-ray), cannot jump in Windows Media, and hardly starts Ogg.
    static let vlcKit = FilmPlayer(
        name: NativePlaybackEngine.local.playerName, containers: ["matroska", "mp4", "avi", "flv"],
        video: [.chip("h264", bitDepth: 8), .chip("hevc", bitDepth: 10)] + [
            "h264", "hevc", "av1", "vp9", "vp8", "mpeg2video", "mpeg1video", "mpeg4", "msmpeg4v3", "msmpeg4v2", "msmpeg4v1",
            "vc1", "wmv3", "wmv2", "wmv1", "h263", "flv1", "theora", "mjpeg", "rv40", "rv30", "dvvideo", "prores", "cinepak",
        ].map(FilmVideoSupport.processor),
        audio: [
            "aac", "ac3", "eac3", "dts", "truehd", "mlp", "flac", "alac", "opus", "vorbis", "mp3", "mp2", "mp1",
            "wmav2", "wmav1", "wmapro", "cook", "amr_nb", "amr_wb", "adpcm_ms", "adpcm_ima_wav",
            "pcm_s16le", "pcm_s16be", "pcm_s24le", "pcm_s24be", "pcm_s32le", "pcm_f32le", "pcm_u8", "pcm_bluray", "pcm_dvd",
        ].map(FilmAudioSupport.init(decodes:)),
        subtitles: ["subrip", "ass", "ssa", "webvtt", "mov_text", "text", "hdmv_pgs_subtitle", "dvd_subtitle", "dvb_subtitle"],
        subtitleFiles: [.ass, .srt], hdr: [], toneMaps: [.hdr10, .hlg], deinterlaces: true, stream: nil)
}

private extension FilmVideoSupport {
    /// Every chip since the A12 does this much.
    static func chip(_ codec: String, bitDepth: UInt8, tags: [String] = [], dolbyVision: [UInt8] = []) -> FilmVideoSupport {
        FilmVideoSupport(codec: codec, profiles: [], tags: tags, maxWidth: 4096, maxHeight: 2304, maxFrameRate: 60, maxBitRate: nil,
                         bitDepth: bitDepth, chroma: [.c420], dolbyVision: Data(dolbyVision))
    }
    static func processor(_ codec: String) -> FilmVideoSupport {
        FilmVideoSupport(codec: codec, profiles: [], tags: [], maxWidth: 2048, maxHeight: 1152, maxFrameRate: 60, maxBitRate: nil,
                         bitDepth: 12, chroma: [.c420, .c422, .c444], dolbyVision: Data())
    }
}

private extension FilmAudioSupport {
    init(decodes codec: String) { self.init(codec: codec, maxChannels: 8, passthrough: false) }
}

#if os(iOS)
import AVFoundation
import UIKit
import VideoToolbox

extension FilmDeviceFacts {
    @MainActor
    static var outputChannels: UInt16 {
        let outputs = AVAudioSession.sharedInstance().currentRoute.outputs
        // Headphones with spatial sound take two channels and let six be heard.
        let surround = AVAudioSession.sharedInstance().maximumOutputNumberOfChannels >= 6 || outputs.contains(where: \.isSpatialAudioEnabled)
        return surround ? 6 : 2
    }
    @MainActor
    static var current: FilmDeviceFacts {
        let screen = UIScreen.main.nativeBounds.size
        return FilmDeviceFacts(width: UInt32(max(screen.width, screen.height)), height: UInt32(min(screen.width, screen.height)),
                               channels: outputChannels, hdr: AVPlayer.eligibleForHDRPlayback,
                               av1: VTIsHardwareDecodeSupported(kCMVideoCodecType_AV1))
    }
}
#endif
