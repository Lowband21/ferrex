import AVFoundation
import Foundation
import FerrexFoundation
import FerrexRemoteCoreFfi

/// Keep a single clock-mapping and drift controller for both library
/// sources. Never ask the ordinary owner's idle player for catalog samples.
@MainActor
private struct RoomRenderer {
    let ordinary: any PlaybackOwnerPort
    let video: CatalogPlayer?

    var player: AVPlayer {
        if let video { return video.engine }
        return ordinary.player
    }
    var engine: NativePlaybackEngine? {
        guard let video else { return ordinary.engine }
        return video.videoDecoder == nil ? .primary : .local
    }
    var phase: NativePlaybackState.Phase {
        guard let video else { return ordinary.phase }
        guard video.partyReady else { return .loading }
        if video.videoDecoder == nil && video.engine.timeControlStatus == .waitingToPlayAtSpecifiedRate { return .buffering }
        return video.playing ? .playing : .paused
    }
    var rate: Float { video?.partyRate ?? ordinary.rate }
    var localClock: LocalPlaybackClock? {
        guard let video else { return ordinary.localClock }
        guard let sample = video.videoDecoder?.synchronizationObservation else { return nil }
        // VLC counts the time of a segment from its beginning.
        if let duration = video.playback.durationMs, sample.positionUS / 1_000 >= duration { return nil }
        return LocalPlaybackClock(observedUS: sample.observedAtContinuousUS, positionUS: sample.positionUS,
                                  playing: sample.playing, rate: sample.rate, uncertaintyUS: sample.timingUncertaintyUS)
    }
    func setRate(_ rate: Float) {
        if let video { video.setPartyRate(rate) } else { ordinary.setRate(rate) }
    }
    func setSynchronizationGain(_ gain: Float) {
        if let video { video.setPartyGain(gain) } else { ordinary.setSynchronizationGain(gain) }
    }
    func resume() {
        if let video { video.play() } else { ordinary.resume() }
    }
    func pause() {
        if let video { video.pause() } else { ordinary.pause() }
    }
    func seekForSynchronization(seconds: Double) {
        if let video { video.seek(seconds) } else { ordinary.seekForSynchronization(seconds: seconds) }
    }
}

/// One native installation, even when two launches play the same file.
/// Only the measured output ever supplies a position to the Rust follower.
@MainActor
final class WatchPartyOutput {
    private weak var player: PlayerController?
    private let generation: Int
    private let request: NativePlaybackRequest?
    private weak var catalog: CatalogPlayer?
    private var renderer: RoomRenderer? {
        guard let player, request != nil || catalog != nil else { return nil }
        return RoomRenderer(ordinary: player.owner, video: catalog)
    }
    private let started: UInt64
    private var follower: PartyFollowerHandle?
    private var engine: NativePlaybackEngine?
    private var lastServer: UInt64 = 0
    private var lastLocal: UInt64 = 0
    private var ordinaryRate: Float?
    private enum Attenuation { case muted, fading(from: UInt64) }
    private var attenuation: Attenuation?
    private var observed = false

    init?(_ player: PlayerController, media: PartyMedia, now: UInt64) {
        if let video = player.party?.catalog, video.partyTarget == media.partyTarget {
            catalog = video
            request = nil
        } else {
            guard let source = player.partySource, source.partyTarget == media.partyTarget else { return nil }
            request = source
        }
        self.player = player
        generation = player.playbackGeneration
        started = now
    }

    var current: Bool {
        guard let player else { return false }
        guard player.playbackGeneration == generation else { return false }
        if let request { return player.partySource == request }
        guard let catalog else { return false }
        return player.party?.catalog === catalog && !catalog.stopped
    }

    var settled: Bool { attenuation == nil && observed && engine == renderer?.engine }

    func failed(_ time: UInt64) -> Bool {
        !current || (!observed && time >= started + 45_000_000)
    }

    func retarget(_ target: PlaybackTimeline) {
        if target.ratePpm == 0 && current && renderer?.phase != .paused { renderer?.pause() }
        follower?.retarget(target: target)
    }

    func resync() { follower?.resync() }

    func release(pause: Bool, reconnecting: Bool = false) {
        follower = nil
        if let owner = renderer, current {
            if pause { owner.pause() }
            if let ordinaryRate, owner.engine == engine {
                owner.setRate(reconnecting && !pause ? 1 : ordinaryRate)
                owner.setSynchronizationGain(1)
            }
        }
        lastServer = 0
        attenuation = nil
        if !reconnecting {
            engine = nil
            lastLocal = 0
            ordinaryRate = nil
        }
    }

    static func microseconds(_ seconds: Double) -> UInt64? {
        let value = seconds * 1_000_000
        guard value.isFinite, value >= 0, value < Double(UInt64.max) else { return nil }
        return UInt64(value)
    }

    /// Poll AVPlayer's presentation clock directly. For VLCKit consume a
    /// native event once, at its original time, even if several ticks pass.
    private func sample(_ owner: RoomRenderer, now: UInt64, link: WatchPartyLink)
        -> (now: UInt64, sample: Sample, buffered: UInt64?)? {
        let time: UInt64
        let position: UInt64
        let rendering: Rendering
        let speed: Double
        let uncertainty: UInt64
        var buffered: UInt64?
        if engine == .primary {
            guard let item = owner.player.currentItem, item.status == .readyToPlay,
                  let us = Self.microseconds(item.currentTime().seconds) else { return nil }
            position = us
            // A later disjoint range cannot carry playback across a gap.
            for value in item.loadedTimeRanges {
                let range = value.timeRangeValue
                if let start = Self.microseconds(range.start.seconds), start <= position,
                   let end = Self.microseconds(range.end.seconds), position <= end {
                    buffered = end - position
                    break
                }
            }
            time = now
            switch owner.player.timeControlStatus {
            case .playing: rendering = .playing
            case .paused: rendering = .paused
            default: rendering = .buffering
            }
            speed = Double(owner.player.rate)
            uncertainty = owner.player.isExternalPlaybackActive ? 250_000 : 0
        } else {
            guard let fact = owner.localClock, fact.observedUS > lastLocal, fact.observedUS <= now else { return nil }
            time = fact.observedUS
            position = fact.positionUS
            rendering = fact.playing ? .playing : (owner.phase == .buffering ? .buffering : .paused)
            speed = fact.rate
            // VLCTime rounds the decoder clock to milliseconds. Its timed
            // callback does not certify physical speaker or panel latency.
            uncertainty = fact.uncertaintyUS
        }
        guard speed.isFinite, abs(speed) < 100 else { return nil }
        let rate = rendering == .playing ? Int32((speed * 1_000_000).rounded()) : 0
        guard let clock = link.sample(observedUS: time, nowUS: now, positionUS: position, ratePPM: rate) else { return nil }
        if engine == .local { lastLocal = time }
        observed = true
        let sample = Sample(requestedUs: clock.requestedUs, serverUs: clock.observedUs, positionUs: position,
                            rendering: rendering, ratePpm: rate,
                            uncertaintyUs: clock.uncertaintyUs + min(uncertainty, .max - clock.uncertaintyUs))
        return (clock.nowUs, sample, buffered)
    }

    func advance(_ time: UInt64, room: PartySnapshot, link: WatchPartyLink) -> PartyHealth? {
        guard current, let owner = renderer, let actual = owner.engine, owner.phase != .loading else { return nil }
        if actual != engine {
            release(pause: false)
            engine = actual
            ordinaryRate = owner.rate
            if owner.rate != 1 { owner.setRate(1) }
        }
        if follower == nil {
            let seed = Lead(startUs: 300_000, seekUs: 200_000, settleUs: 1_000_000, rateGainPpm: 1_000_000,
                            startMeasured: false, seekMeasured: false, rateMeasured: false)
            follower = PartyFollowerHandle(target: room.timeline, lead: seed, fine: true)
        }
        guard let follower else { return nil }
        if case .fading(let start) = attenuation {
            let amount = min(1, Float(time - min(time, start)) / 300_000)
            owner.setSynchronizationGain(amount)
            if amount == 1 { attenuation = nil }
        }
        let read = sample(owner, now: time, link: link)
        guard let server = read?.now ?? link.estimate(time)?.serverUs else { return nil }
        lastServer = max(server, lastServer)
        let output = read == nil && owner.phase == .buffering
            ? follower.buffering(nowUs: lastServer, requestedUs: server)
            : follower.advance(nowUs: lastServer, sample: read?.sample, bufferedUs: read?.buffered)
        for action in output.actions {
            // A player operation can synchronously report an audio refusal,
            // releasing this follower before the next operation.
            guard self.follower === follower, current, owner.engine == actual else { return nil }
            switch action {
            case .pause:
                // Reporting an already paused occurrence should not revoke
                // its hold. A seek, new target or real command still does.
                if player?.story.showing != true || owner.phase != .paused { owner.pause() }
            case .play: owner.resume()
            case .seek(let us): owner.seekForSynchronization(seconds: Double(us) / 1_000_000)
            case .rate(let ppm): owner.setRate(Float(ppm) / 1_000_000)
            // Only for a screen that was told of another one near it. Whether AVPlayer takes so small a
            // speed without a break in the sound has to be heard on a phone first.
            case .pace: break
            case .mute:
                attenuation = .muted
                owner.setSynchronizationGain(0)
            case .unmute:
                if case .muted = attenuation { attenuation = .fading(from: time) }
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

extension StoryRoom {
    static func snapshot(_ room: PartySnapshot, paused: Bool) -> StoryRoom? {
        guard let programme = room.programme, !programme.blocked, programme.channel == nil,
              let occurrence = programme.occurrence.flatMap({ UUID(uuidString: $0) }),
              let media = room.media, let file = UUID(uuidString: media.file),
              let id = UUID(uuidString: room.room), let clock = UUID(uuidString: room.timeline.clockId),
              room.members.filter(\.yours).count == 1 else { return nil }
        let members = Set(room.members.compactMap { UUID(uuidString: $0.id) })
        guard members.count == room.members.count else { return nil }
        let ready = paused && !room.waiting && room.timeline.ratePpm == 0 && members.count >= 2
            && room.members.allSatisfy { $0.health == .ready || $0.health == .bestEffort }
        return StoryRoom(id: id, revision: room.revision, clock: clock, occurrence: occurrence,
                         file: file, positionMS: room.timeline.positionUs / 1_000, members: members, ready: ready)
    }
}
