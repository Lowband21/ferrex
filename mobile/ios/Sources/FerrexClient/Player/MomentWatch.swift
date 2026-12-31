import FerrexFoundation
import Foundation

/// Looks at the screen while a film plays and keeps a few of its pictures. Nothing is written or sent: they live as
/// long as the player does.
@MainActor
final class MomentWatch {
    let file: UUID
    private(set) var reel = WatchedReel()
    private(set) var durationMS: UInt64?
    /// Nobody comes back for an opening, the credits or a recap.
    private(set) var asides: [WatchedAside] = []
    /// Where the film was at the last look.
    private(set) var placeMS: UInt64?
    /// The file of the title that was on the screen, if not its own.
    private var otherFile: String?
    /// Where the viewer has sent it. It may say for a moment that it is still where it was.
    private var sent: (toMS: UInt64, looks: Int)?
    private weak var owner: (any PlaybackOwnerPort)?
    private let interval: Duration
    private var looking: Task<Void, Never>?
    private var before: (look: MomentLook, positionMS: UInt64)?
    /// Kept once the next picture shows the same shot.
    private var candidate: WatchedReel.Take?

    init(file: UUID, owner: any PlaybackOwnerPort, interval: Duration) {
        self.file = file
        self.owner = owner
        self.interval = interval
    }

    var isLooking: Bool { looking != nil }

    func play() {
        guard looking == nil else { return }
        looking = Task { @MainActor [weak self, interval] in
            while (await self?.look()) != nil {
                do { try await Task.sleep(for: interval) } catch { return }
            }
        }
    }

    func pause() {
        looking?.cancel()
        looking = nil
        forgetShot()
    }

    /// It has played to its end.
    func finish() {
        pause()
        reel.ended(durationMS: durationMS)
    }

    var moments: [WatchedMoment] { reel.moments(durationMS: durationMS, leavingOut: asides) }

    /// False for a stream that broke off long before the end of the film. Who jumps there has reached it.
    var reachedEnd: Bool {
        guard let durationMS, let place = sent?.toMS ?? placeMS else { return true }
        return place + max(10_000, durationMS / 50) >= durationMS
    }

    func jumped(to seconds: Double) { sent = (UInt64(min(max(0, seconds), 604_800) * 1_000), 0) }

    private func forgetShot() {
        before = nil
        candidate = nil
    }

    private func look() async {
        guard let owner, let position = owner.position, position.playing, (0..<604_800).contains(position.seconds) else {
            return forgetShot()
        }
        if otherFile != owner.otherFile {
            // It can be another cut, where every place is another one.
            otherFile = owner.otherFile
            reel = WatchedReel()
            asides = []
            sent = nil
            forgetShot()
        }
        let now = UInt64(position.seconds * 1_000)
        placeMS = now
        if let going = sent {
            let arrived = max(now, going.toMS) - min(now, going.toMS) < 5_000
            sent = arrived || going.looks >= 3 ? nil : (going.toMS, going.looks + 1)
        }
        if let duration = position.duration, duration > 0, duration < 604_800 { durationMS = UInt64(duration * 1_000) }
        let markers = owner.episodeMarkers.filter { ["opening", "ending", "recap"].contains($0.kind) }
        if !markers.isEmpty { asides = markers.map { WatchedAside(startMS: $0.startMs, endMS: $0.endMs) } }
        reel.played(at: now, seconds: Double(HostClock.sample().continuousUS) / 1_000_000, rate: Double(owner.rate))
        // A picture counts with the one before it and the one after it. Between those that are wanted nobody looks, nor
        // when the phone is hot.
        guard candidate != nil || reel.wants(now + 1_000, durationMS: durationMS),
              ProcessInfo.processInfo.thermalState.rawValue < ProcessInfo.ThermalState.serious.rawValue,
              let frame = owner.displayedFrame() else { return forgetShot() }
        let wanted = candidate == nil && before != nil && reel.wants(frame.positionMS, durationMS: durationMS)
        let seen = await Self.read(frame, after: before?.look, picture: wanted)
        guard !Task.isCancelled else { return }
        guard let look = seen.look else { return forgetShot() }
        let follows = before.map { frame.positionMS > $0.positionMS && frame.positionMS - $0.positionMS < 2_600 } ?? false
        if let candidate, follows, look.isSameShot(as: candidate.look) { reel.keep(candidate) }
        candidate = follows ? seen.take : nil
        before = (look, frame.positionMS)
    }

    struct Seen: Sendable {
        var look: MomentLook?
        var take: WatchedReel.Take?
    }

    /// Away from the main actor. `picture`: worth keeping, if it shows the same shot as the one before.
    nonisolated static func read(_ frame: PlaybackFrame, after before: MomentLook?, picture: Bool) async -> Seen {
        await Task.detached(priority: .utility) {
            let look = MomentLook(points: frame.points(width: MomentLook.width, height: MomentLook.height))
            guard picture, let look, look.detail > WatchedReel.plain, before.map(look.isSameShot) == true, frame.aspect > 0,
                  let data = frame.picture(width: 960) else { return Seen(look: look) }
            return Seen(look: look, take: .init(positionMS: frame.positionMS, look: look, picture: data, aspect: frame.aspect))
        }.value
    }
}
