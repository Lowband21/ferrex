#if os(iOS)
import Foundation
import UIKit
import VLCKit

/// The sample-buffer renderer creates and owns its PiP window. Bind it
/// to the drawable for just this installation. Its AVKit callbacks are
/// delivered on the main queue, like the display view's attachment.
final class LocalPlayerDrawable: UIView, @preconcurrency VLCPictureInPictureDrawable,
                                 @preconcurrency VLCPictureInPictureMediaControlling {
    weak var decoder: VLCMediaPlayer?
    private weak var picture: (any VLCPictureInPictureWindowControlling)?
    var command: ((NativeMediaSession.RemoteCommand) -> Void)?
    private var position: Int64 = 0
    private var duration: Int64 = 0
    private var playing = false
    private var pendingSeek: (target: Int64, until: ContinuousClock.Instant, finish: CheckedContinuation<Void, Never>)?

    var available: Bool { command != nil && picture != nil && duration > 0 }

    func start() {
        guard available else { return }
        picture?.invalidatePlaybackState()
        picture?.startPictureInPicture()
    }

    func stop() {
        finishSeek()
        picture?.stopPictureInPicture()
    }

    func retire() {
        command = nil
        stop()
        picture = nil
        decoder = nil
    }

    func observe(positionUS: UInt64, durationUS: UInt64?, playing: Bool) {
        let next = Int64(positionUS / 1_000)
        let length = Int64((durationUS ?? 0) / 1_000)
        let changed = playing != self.playing || duration != length || abs(next - position) > 800
        position = next
        duration = length
        self.playing = playing
        if let pendingSeek, abs(next - pendingSeek.target) < 800 || ContinuousClock.now >= pendingSeek.until {
            finishSeek()
        }
        if changed { picture?.invalidatePlaybackState() }
    }

    // A background transition alone must not open a window, especially
    // while a watch party controls playback.
    @objc func canStartPictureInPictureAutomaticallyFromInline() -> Bool { false }
    func mediaController() -> (any VLCPictureInPictureMediaControlling)! { self }
    func pictureInPictureReady() -> (((any VLCPictureInPictureWindowControlling)?) -> Void)! {
        { [weak self] controller in
            guard let self, self.command != nil else { return }
            self.picture = controller
        }
    }

    func play() { command?(.play) }
    func pause() { command?(.pause) }
    func mediaTime() -> Int64 { position }
    func mediaLength() -> Int64 { duration }
    func isMediaPlaying() -> Bool { playing }
    func isMediaSeekable() -> Bool { decoder?.isSeekable == true }

    func seek(by offset: Int64) async {
        finishSeek()
        guard let command, isMediaSeekable() else { return }
        let target = min(duration, max(0, position + min(offset, duration)))
        await withCheckedContinuation { completion in
            pendingSeek = (target, ContinuousClock.now.advanced(by: .seconds(2)), completion)
            command(.skip(seconds: Double(offset) / 1_000))
        }
    }

    private func finishSeek() {
        let completion = pendingSeek?.finish
        pendingSeek = nil
        completion?.resume()
    }
}
#endif
