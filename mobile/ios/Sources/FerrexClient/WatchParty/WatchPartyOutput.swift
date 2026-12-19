import AVFoundation
import Foundation
import FerrexFoundation
import FerrexRemoteCoreFfi

/// One native installation, even when two launches play the same file.
/// Only the measured output ever supplies a position to the Rust follower.
@MainActor
final class WatchPartyOutput {
    private weak var player: PlayerController?
    private let generation: Int
    private let request: NativePlaybackRequest
    private let started: UInt64
    private var follower: PartyFollowerHandle?
    private var engine: NativePlaybackEngine?
    private var lastServer: UInt64 = 0
    private var lastLocal: UInt64 = 0
    private var volume: Float?
    private var fading: UInt64?
    private var changedSpeed = false
    private var observed = false

    init?(_ player: PlayerController, media: PartyMedia, now: UInt64) {
        guard let source = player.partySource, source.partyTarget == media.partyTarget else { return nil }
        self.player = player
        generation = player.playbackGeneration
        request = source
        started = now
    }

    var current: Bool {
        guard let player else { return false }
        return player.playbackGeneration == generation && player.partySource == request
    }

    func failed(_ time: UInt64) -> Bool {
        !current || (!observed && time >= started + 45_000_000)
    }

    func retarget(_ target: PlaybackTimeline) {
        if target.ratePpm == 0 && current && player?.owner.phase != .paused { player?.owner.pause() }
        follower?.retarget(target: target)
    }

    func resync() { follower?.resync() }

    func release(pause: Bool) {
        follower = nil
        engine = nil
        lastServer = 0
        lastLocal = 0
        if let player, current {
            let owner = player.owner
            if pause { owner.pause() }
            if changedSpeed && owner.player.rate > 0 { owner.player.rate = 1 }
            if let volume { owner.player.volume = volume }
        }
        changedSpeed = false
        volume = nil
        fading = nil
    }

    static func microseconds(_ seconds: Double) -> UInt64? {
        let value = seconds * 1_000_000
        guard value.isFinite, value >= 0, value < Double(UInt64.max) else { return nil }
        return UInt64(value)
    }

    /// AVPlayer exposes its presentation clock. The local decoder publishes
    /// dated observations at 10 Hz. Never give an old VLC read a new timestamp.
    private func sample(_ owner: any PlaybackOwnerPort, now: UInt64, link: WatchPartyLink) -> Sample? {
        let time: UInt64
        let position: UInt64
        let rendering: Rendering
        let rate: Int32
        var outputUncertainty: UInt64 = 0
        if engine == .primary, let item = owner.player.currentItem {
            guard item.status == .readyToPlay, let us = Self.microseconds(item.currentTime().seconds) else { return nil }
            position = us
            time = now
            switch owner.player.timeControlStatus {
            case .playing: rendering = .playing
            case .paused: rendering = .paused
            default: rendering = .buffering
            }
            rate = rendering == .playing ? Int32((Double(owner.player.rate) * 1_000_000).rounded()) : 0
            if owner.player.isExternalPlaybackActive { outputUncertainty = 250_000 }
        } else if let live = owner as? LivePlaybackOwner {
            guard engine == .local, let fact = live.owner.localSynchronizationObservation,
                  fact.observedAtContinuousUS > lastLocal, fact.observedAtContinuousUS <= now else { return nil }
            lastLocal = fact.observedAtContinuousUS
            time = lastLocal
            position = fact.positionUS
            rendering = owner.phase == .buffering ? .buffering : (fact.playing ? .playing : .paused)
            rate = fact.playing ? 1_000_000 : 0
            outputUncertainty = 100_000
        } else {
            guard let fact = owner.position, let us = Self.microseconds(fact.seconds) else { return nil }
            position = us
            time = now
            rendering = owner.phase == .buffering ? .buffering : (fact.playing ? .playing : .paused)
            rate = fact.playing ? 1_000_000 : 0
        }
        guard let clock = link.estimate(time) else { return nil }
        observed = true
        return Sample(requestedUs: clock.serverUs, serverUs: clock.serverUs, positionUs: position,
                      rendering: rendering, ratePpm: rate,
                      uncertaintyUs: clock.uncertaintyUs + min(outputUncertainty, .max - clock.uncertaintyUs))
    }

    func advance(_ time: UInt64, room: PartySnapshot, link: WatchPartyLink) -> PartyHealth? {
        guard current, let owner = player?.owner, let actual = owner.engine,
              owner.phase != .loading, let now = link.estimate(time) else { return nil }
        if actual != engine || follower == nil {
            release(pause: false)
            engine = actual
            let seed = Lead(startUs: 300_000, seekUs: 200_000, settleUs: 1_000_000, rateGainPpm: 1_000_000,
                            startMeasured: false, seekMeasured: false, rateMeasured: false)
            follower = PartyFollowerHandle(target: room.timeline, lead: seed, fine: actual == .primary)
        }
        guard let follower else { return nil }
        if let fading, let volume {
            let amount = min(1, Float(time - min(time, fading)) / 300_000)
            owner.player.volume = amount * volume
            if amount == 1 { self.fading = nil; self.volume = nil }
        }
        lastServer = max(now.serverUs, lastServer)
        let output = follower.advance(nowUs: lastServer, sample: sample(owner, now: time, link: link))
        for action in output.actions {
            // A player operation can synchronously report an audio refusal,
            // releasing this follower before the next operation.
            guard self.follower === follower, current, owner.engine == actual else { return nil }
            switch action {
            case .pause: owner.pause()
            case .play: owner.resume()
            case .seek(let us):
                let seconds = Double(us) / 1_000_000
                if let live = owner as? LivePlaybackOwner { live.owner.seekForSynchronization(seconds: seconds) }
                else { owner.seek(seconds: seconds) }
            case .rate(let ppm):
                // Setting a non-zero rate also starts AVPlayer. Never undo
                // a system pause, parked item or refused audio activation.
                if actual == .primary && owner.player.rate > 0 && owner.phase != .paused {
                    changedSpeed = ppm != 1_000_000
                    owner.player.rate = Float(ppm) / 1_000_000
                }
            case .mute:
                if volume == nil { volume = owner.player.volume }
                fading = nil
                owner.player.volume = 0
            case .unmute: fading = time
            case .done: break
            }
        }
        return self.follower === follower ? output.report : nil
    }
}

extension NativePlaybackRequest {
    var partyTarget: PartyTarget {
        PartyTarget(item: logical.uuidString.lowercased(), file: file.uuidString.lowercased(), episode: kind == .episode)
    }
}

extension PartyMedia {
    var partyTarget: PartyTarget { PartyTarget(item: item, file: file, episode: episode) }
}
