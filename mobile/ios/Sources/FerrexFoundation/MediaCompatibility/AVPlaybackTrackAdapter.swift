#if os(iOS)
import Foundation
import AVFoundation
import FerrexPresentationCore
import FerrexPresentationFfi

/// AVPlayer track facts and effects use the same Rust policy as local decoding.
/// This adapter owns no account, route, ticket, playback intent or audio session.
@MainActor
public final class AVPlaybackTrackAdapter {
    public typealias Track = NativePlaybackTrack
    private(set) var generation = UUID()
    private var item: AVPlayerItem?
    private var audible: AVMediaSelectionGroup?
    private var legible: AVMediaSelectionGroup?
    private var inspectedSubtitles = false
    /// What the file or the stream calls its tracks. A display name says more than that.
    private var titles: [AVMediaSelectionOption: String] = [:]
    private var plainAudio: PlaybackSound.Tracks = .unknown
    private var recovery = AudioSelectionRecovery()
    /// Where in the film the subtitles were chosen last, or a place after it.
    private var subtitlesSince = 0.0
    private var authorization: (@Sendable () -> Bool)?
    public init() {}

    public func prepare(item: AVPlayerItem, authorization: @escaping @Sendable () -> Bool) async throws {
        try await prepareAudio(item: item, authorization: authorization, inspectPlain: false)
        try await prepareSubtitles(for: item)
    }

    /// Subtitle enumeration is requested only when the menu opens. Keep
    /// the independent audio inspection and recovery state intact.
    func prepareSubtitles(for item: AVPlayerItem) async throws {
        guard self.item === item, let authorization, authorization() else { throw LocalMediaError.revoked }
        guard !inspectedSubtitles else { return }
        let attempt = generation
        do {
            let subtitles = try await item.asset.loadMediaSelectionGroup(for: .legible)
            let titles = await Self.titles(subtitles)
            try Task.checkCancellation()
            guard generation == attempt, authorization() else { throw LocalMediaError.revoked }
            legible = subtitles
            self.titles.merge(titles) { $1 }
            inspectedSubtitles = true
            // Those that show already were chosen before now.
            subtitlesSince = item.currentTime().seconds
        } catch {
            let revoked = generation != attempt || !authorization()
            if error is CancellationError { throw CancellationError() }
            throw revoked ? LocalMediaError.revoked : LocalMediaError.invalidResponse
        }
    }

    /// Run only after readyToPlay. This never holds up startup. A single
    /// soundtrack need not have an alternate media selection group.
    func prepareAudio(item: AVPlayerItem, authorization: @escaping @Sendable () -> Bool,
                      inspectPlain: Bool = true) async throws {
        invalidate()
        let attempt = generation
        self.item = item; self.authorization = authorization
        do {
            guard authorization() else { throw LocalMediaError.revoked }
            let audio = try await item.asset.loadMediaSelectionGroup(for: .audible)
            let titles = await Self.titles(audio)
            try Task.checkCancellation()
            guard generation == attempt, authorization() else { throw LocalMediaError.revoked }
            if inspectPlain, audio?.options.isEmpty != false {
                let tracks = try await item.asset.loadTracks(withMediaType: .audio)
                try Task.checkCancellation()
                guard generation == attempt, authorization() else { throw LocalMediaError.revoked }
                var evidence: PlaybackSound.Tracks = tracks.isEmpty ? .absent : .unsupported
                // Bound asynchronous capability probes even on pathological input.
                if tracks.count > 16 { evidence = .present }
                for track in tracks.prefix(16) {
                    let playable = try await track.load(.isPlayable)
                    try Task.checkCancellation()
                    guard generation == attempt, authorization() else { throw LocalMediaError.revoked }
                    if playable { evidence = .playable; break }
                }
                plainAudio = evidence
            }
            audible = audio
            self.titles = titles
        } catch {
            let revoked = generation != attempt || !authorization()
            if generation == attempt { invalidate() }
            if error is CancellationError { throw CancellationError() }
            // AVFoundation errors can contain a private direct-route URL.
            throw revoked ? LocalMediaError.revoked : LocalMediaError.invalidResponse
        }
    }
    public func invalidate() {
        generation = UUID(); item = nil; audible = nil; legible = nil; authorization = nil
        inspectedSubtitles = false
        subtitlesSince = 0
        titles = [:]
        plainAudio = .unknown
        recovery = AudioSelectionRecovery()
    }
    private static func titles(_ group: AVMediaSelectionGroup?) async -> [AVMediaSelectionOption: String] {
        var titles: [AVMediaSelectionOption: String] = [:]
        for option in group?.options ?? [] {
            let named = AVMetadataItem.metadataItems(from: option.commonMetadata, filteredByIdentifier: .commonIdentifierTitle).first
            titles[option] = try? await named?.load(.stringValue)
        }
        return titles
    }
    private func requireCurrent() throws -> AVPlayerItem {
        guard authorization?() == true, let item else { invalidate(); throw LocalMediaError.revoked }
        return item
    }
    private func id(_ index: Int, audio: Bool) -> String {
        "\(generation.uuidString):\(audio ? "audio" : "subtitle"):\(index)"
    }
    private func tracks(_ group: AVMediaSelectionGroup?, audio: Bool) -> [Track] {
        guard authorization?() == true, let item, let group else { return [] }
        let selected = item.currentMediaSelection.selectedMediaOption(in: group)
        return group.options.enumerated().compactMap { index, option in
            guard option.isPlayable else { return nil }
            let language = option.extendedLanguageTag ?? option.locale?.identifier
            let title = titles[option]
            // The server names a track without a title after its language.
            let spoken = title == language ? language.flatMap { Locale.current.localizedString(forIdentifier: $0) } : nil
            return Track(id: id(index, audio: audio), title: title, name: spoken ?? option.displayName,
                         selected: option == selected, language: language, channels: nil)
        }
    }
    public var canDisableSubtitles: Bool { legible?.allowsEmptySelection == true }
    public var audioTracks: [Track] { tracks(audible, audio: true) }
    public var subtitleTracks: [Track] { tracks(legible, audio: false) }
    /// Only use this prepared generation's supported options. A saved language
    /// never stores the device's transient option identifiers.
    public func applyDialogue(code: String) throws -> DialogueSelection? {
        _ = try requireCurrent()
        func candidates(_ group: AVMediaSelectionGroup?, audio: Bool) -> [DialogueTrack] {
            guard let group else { return [] }
            return group.options.enumerated().compactMap { index, option in
                guard option.isPlayable, !option.hasMediaCharacteristic(.describesVideoForAccessibility)
                else { return nil }
                return DialogueTrack(id: id(index, audio: audio),
                                     language: option.extendedLanguageTag ?? option.locale?.identifier,
                                     title: titles[option] ?? option.displayName,
                                     preferred: group.defaultOption == option,
                                     forced: option.hasMediaCharacteristic(.containsOnlyForcedSubtitles))
            }
        }
        let decision = selectDialogue(code: code, audio: candidates(audible, audio: true),
                                      subtitles: candidates(legible, audio: false))
        if let audio = decision?.audio { try selectAudio(id: audio) }
        if let decision, decision.subtitle != nil || canDisableSubtitles {
            try selectSubtitle(id: decision.subtitle)
        }
        return decision
    }

    public func selectAudio(id: String) throws { try select(id: id, audio: true) }
    public func selectSubtitle(id: String?) throws { try select(id: id, audio: false) }
    private func select(id: String?, audio: Bool) throws {
        let item = try requireCurrent()
        guard let group = audio ? audible : legible else {
            if id == nil { return }
            throw LocalMediaError.unavailableTrack
        }
        let option: AVMediaSelectionOption?
        if let id {
            guard let index = group.options.indices.first(where: { self.id($0, audio: audio) == id }),
                  group.options[index].isPlayable else { throw LocalMediaError.unavailableTrack }
            option = group.options[index]
        } else {
            guard group.allowsEmptySelection else { throw LocalMediaError.unavailableTrack }
            option = nil
        }
        item.select(option, in: group)
        if !audio { subtitlesSince = item.currentTime().seconds }
    }
    /// AVPlayer loads the subtitles of a stream from where they were chosen on.
    /// Going back to before that shows none until they are chosen again.
    public func wentBack(to seconds: Double) {
        guard authorization?() == true, let item, let legible, legible.allowsEmptySelection, seconds < subtitlesSince,
              let option = item.currentMediaSelection.selectedMediaOption(in: legible) else { return }
        item.select(nil, in: legible)
        item.select(option, in: legible)
        subtitlesSince = seconds
    }
    func sampleAudio(for current: AVPlayerItem, into sound: inout PlaybackSound) {
        guard authorization?() == true, item === current, current.status == .readyToPlay else { return }
        let itemTracks = current.tracks.filter { $0.assetTrack?.mediaType == .audio }
        sound.itemTrackEnabled = itemTracks.isEmpty ? nil : itemTracks.contains { $0.isEnabled }
        guard let audible, !audible.options.isEmpty else {
            sound.tracks = plainAudio
            switch sound.itemTrackEnabled {
            case true?: sound.selection = .selected
            case false?: sound.selection = .disabled
            case nil: sound.selection = .unknown
            }
            return
        }
        let selected = current.currentMediaSelection.selectedMediaOption(in: audible)
        sound.tracks = audible.options.contains { $0.isPlayable } ? .playable : .unsupported
        sound.selection = selected.map { $0.isPlayable ? .selected : .unsupported } ?? .unselected
        let selectedID = selected.flatMap { audible.options.firstIndex(of: $0) }.map { id($0, audio: true) }
        let attempt = generation
        var next = recovery
        next.inspect(tracks: sound.tracks, selection: sound.selection, selectedID: selectedID, now: .now,
                     candidate: { fallbackAudioID(self.selectionAudio([])) },
                     select: { try self.selectAudio(id: $0) })
        guard generation == attempt else { return }
        recovery = next
        sound.recovery = next.status
    }

    private func selectionAudio(_ preferences: [SelectionAudioTrack]) -> [SelectionAudioTrack] {
        let options = audible?.options ?? []
        let hasSourceDefault = options.enumerated().contains { index, option in
            option.isPlayable && preferences.contains { $0.isDefault && $0.playable && $0.id == id(index, audio: true) }
        }
        return options.enumerated().map { index, option in
            let identifier = id(index, audio: true)
            let evidence = preferences.first { $0.id == identifier }
            let reported: AudioTrackRole = option.hasMediaCharacteristic(.describesVideoForAccessibility) ? .description : evidence?.role ?? .unknown
            return SelectionAudioTrack(id: identifier, language: option.extendedLanguageTag ?? option.locale?.identifier ?? evidence?.language,
                channels: evidence?.channels, isDefault: hasSourceDefault ? evidence?.isDefault == true : option == audible?.defaultOption,
                playable: option.isPlayable && (evidence?.playable ?? true),
                role: resolvePlaybackAudioRole(reported: reported, title: titles[option] ?? option.displayName),
                outputFit: evidence?.outputFit ?? .unknown)
        }
    }

    public func applyTrackPolicy(_ preferences: TrackSelectionInput) throws -> TrackSelectionDecision {
        _ = try requireCurrent()
        let audio = selectionAudio(preferences.audio)
        let subtitles = (legible?.options ?? []).enumerated().map { index, option in
            let identifier = id(index, audio: false)
            let evidence = preferences.subtitles.first { $0.id == identifier }
            return SelectionSubtitleTrack(id: identifier, language: option.extendedLanguageTag ?? option.locale?.identifier,
                isDefault: option === legible?.defaultOption,
                isForced: option.hasMediaCharacteristic(.containsOnlyForcedSubtitles),
                hearingImpaired: option.hasMediaCharacteristic(.transcribesSpokenDialogForAccessibility)
                    || option.hasMediaCharacteristic(.describesMusicAndSoundForAccessibility),
                playable: option.isPlayable && (evidence?.playable ?? true))
        }
        let facts = TrackSelectionInput(
            preferredLanguage: preferences.preferredLanguage,
            preferredSubtitleLanguage: preferences.preferredSubtitleLanguage,
            preferredRegion: preferences.preferredRegion, subtitleMode: preferences.subtitleMode,
            audio: audio, subtitles: subtitles,
            currentAudioId: audioTracks.first(where: { $0.selected })?.id,
            currentSubtitleId: subtitleTracks.first(where: { $0.selected })?.id,
            manualAudioId: preferences.manualAudioId, manualAudioLanguage: preferences.manualAudioLanguage,
            manualSubtitleId: preferences.manualSubtitleId, manualSubtitleLanguage: preferences.manualSubtitleLanguage,
            manualSubtitlesOff: preferences.manualSubtitlesOff,
            preferAudioDescription: preferences.preferAudioDescription)
        let decision = selectPlaybackTracks(input: facts)
        if let id = decision.audioId { try selectAudio(id: id) }
        try selectSubtitle(id: decision.subtitleId)
        return decision
    }
}
#endif
