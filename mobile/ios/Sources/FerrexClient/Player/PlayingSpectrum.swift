@preconcurrency import AVFoundation
import FerrexDesign
import FerrexPresentationFfi
import MediaToolbox
import SwiftUI

/// The audio render thread never waits for the screen, performs FFTs, or
/// modifies samples. Keep roughly a second of clocked mono windows so that
/// the view picks the one the listener hears, independent of read-ahead.
private final class ListeningTap: @unchecked Sendable {
    private let lock = NSLock()
    private let size = 1024
    private var ring = [Float](repeating: 0, count: 1024 * 48)
    private var times = [Double](repeating: -.infinity, count: 48)
    private var slot = 0
    private var used = 0
    private var rate: UInt32 = 0

    private static func buffer(_ tap: MTAudioProcessingTap) -> Unmanaged<ListeningTap> {
        Unmanaged<ListeningTap>.fromOpaque(MTAudioProcessingTapGetStorage(tap))
    }

    func makeTap() -> MTAudioProcessingTap? {
        let retained = Unmanaged.passRetained(self)
        var callbacks = MTAudioProcessingTapCallbacks(
            version: kMTAudioProcessingTapCallbacksVersion_0,
            clientInfo: retained.toOpaque(),
            init: { _, info, storage in storage.pointee = info },
            finalize: { tap in ListeningTap.buffer(tap).release() },
            prepare: { tap, _, description in
                ListeningTap.buffer(tap).takeUnretainedValue().prepare(description.pointee)
            }, unprepare: nil,
            process: { tap, frames, _, buffers, count, flags in
                var range = CMTimeRange.invalid
                guard MTAudioProcessingTapGetSourceAudio(tap, frames, buffers, flags, &range, count) == noErr
                else { count.pointee = 0; return }
                ListeningTap.buffer(tap).takeUnretainedValue().collect(
                    buffers, count: count.pointee, start: range.start.seconds)
            }
        )
        var tap: MTAudioProcessingTap?
        let status = MTAudioProcessingTapCreate(kCFAllocatorDefault, &callbacks,
                                                kMTAudioProcessingTapCreationFlag_PostEffects, &tap)
        guard status == noErr else { retained.release(); return nil }
        return tap
    }

    private func prepare(_ format: AudioStreamBasicDescription) {
        lock.lock()
        defer { lock.unlock() }
        rate = 0
        used = 0
        for i in times.indices { times[i] = -.infinity }
        guard format.mFormatID == kAudioFormatLinearPCM,
              format.mFormatFlags & kAudioFormatFlagIsFloat != 0,
              format.mBitsPerChannel == 32, (8000...384000).contains(format.mSampleRate) else { return }
        rate = UInt32(format.mSampleRate)
    }

    private func collect(_ buffers: UnsafeMutablePointer<AudioBufferList>, count: Int, start: Double) {
        guard start.isFinite, count > 0, lock.try() else { return }
        defer { lock.unlock() }
        guard rate > 0 else { return }
        let list = UnsafeMutableAudioBufferListPointer(buffers)
        var channels = 0
        for buffer in list {
            let width = Int(buffer.mNumberChannels)
            guard buffer.mData != nil, width > 0, width <= 32,
                  count <= Int(buffer.mDataByteSize) / (width * MemoryLayout<Float>.size) else { return }
            channels += width
        }
        guard channels > 0 else { return }
        for i in 0..<count {
            var sum: Float = 0
            for buffer in list {
                guard let data = buffer.mData?.assumingMemoryBound(to: Float.self) else { return }
                let width = Int(buffer.mNumberChannels)
                for channel in 0..<width { sum += data[i * width + channel] }
            }
            if used == 0 { times[slot] = -.infinity }
            ring[slot * size + used] = sum / Float(channels)
            used += 1
            if used == size {
                times[slot] = start + Double(i + 1) / Double(rate)
                used = 0
                slot = (slot + 1) % times.count
            }
        }
    }

    func levels(at time: Double) -> [Float] {
        var window = [Float](repeating: 0, count: size)
        let hz: UInt32 = lock.withLock {
            var best: Int?
            var stamp = time - 0.25
            for i in times.indices where times[i] <= time && times[i] >= stamp {
                best = i
                stamp = times[i]
            }
            guard let best else { return 0 }
            let index = best * size
            for i in 0..<size { window[i] = ring[index + i] }
            return rate
        }
        return hz > 0 ? catalogSpectrum(samples: window, rate: hz) : []
    }
}

struct PlayingSpectrum: View {
    let player: CatalogPlayer
    let active: Bool
    @State private var levels: [Float] = []
    @State private var missing = false

    var body: some View {
        Group {
            if missing {
                Text("Spectrum unavailable for this audio output")
            } else if levels.isEmpty {
                Text(player.playing ? "Waiting for audio…" : "Paused")
            } else {
                Canvas { context, size in
                    let step = size.width / CGFloat(levels.count)
                    for (index, value) in levels.enumerated() {
                        let height = size.height * (0.015 + CGFloat(min(1, max(0, value))) * 0.96)
                        let rect = CGRect(x: (CGFloat(index) + 0.12) * step, y: size.height - height,
                                          width: step * 0.76, height: height)
                        context.fill(Path(roundedRect: rect, cornerRadius: step * 0.24), with: .color(Color.ferrex(.accent)))
                    }
                }.accessibilityLabel("Audio spectrum")
            }
        }
        .task(id: active && player.ready ? player.playbackInstance : nil) {
            levels = []
            missing = false
            guard active, player.ready, let item = player.engine.currentItem else { return }
            let buffer = ListeningTap()
            guard item.audioMix == nil,
                  let track = try? await item.asset.loadTracks(withMediaType: .audio).first,
                  !Task.isCancelled, player.engine.currentItem === item,
                  let tap = buffer.makeTap() else {
                if !Task.isCancelled { missing = true }
                return
            }
            let input = AVMutableAudioMixInputParameters(track: track)
            input.audioTapProcessor = tap
            let mix = AVMutableAudioMix()
            mix.inputParameters = [input]
            item.audioMix = mix
            defer {
                if item.audioMix?.inputParameters.first?.audioTapProcessor === tap { item.audioMix = nil }
            }
            var misses = 0
            while !Task.isCancelled && player.engine.currentItem === item {
                if player.playing {
                    let next = buffer.levels(at: item.currentTime().seconds)
                    if next.isEmpty {
                        misses += 1
                        if misses > 45 { missing = true }
                    } else {
                        misses = 0
                        missing = false
                        levels = next
                    }
                }
                try? await Task.sleep(for: .milliseconds(33))
            }
        }
    }
}
