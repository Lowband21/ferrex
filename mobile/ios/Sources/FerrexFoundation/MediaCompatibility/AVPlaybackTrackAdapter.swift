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
    private var generation = UUID()
    private var item: AVPlayerItem?
    private var audible: AVMediaSelectionGroup?
    private var legible: AVMediaSelectionGroup?
    private var authorization: (@Sendable () -> Bool)?
    public init() {}

    public func prepare(item: AVPlayerItem, authorization: @escaping @Sendable () -> Bool) async throws {
        invalidate()
        let attempt = generation
        self.item = item; self.authorization = authorization
        do {
            guard authorization() else { throw LocalMediaError.revoked }
            let audio = try await item.asset.loadMediaSelectionGroup(for: .audible)
            try Task.checkCancellation()
            guard generation == attempt, authorization() else { throw LocalMediaError.revoked }
            let subtitles = try await item.asset.loadMediaSelectionGroup(for: .legible)
            try Task.checkCancellation()
            guard generation == attempt, authorization() else { throw LocalMediaError.revoked }
            audible = audio; legible = subtitles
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
        return group.options.enumerated().map { index, option in
            Track(id: id(index, audio: audio), name: option.displayName, selected: option === selected,
                  language: option.extendedLanguageTag ?? option.locale?.identifier, channels: nil)
        }
    }
    public var audioTracks: [Track] { tracks(audible, audio: true) }
    public var subtitleTracks: [Track] { tracks(legible, audio: false) }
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
    }
    public func applyTrackPolicy(_ preferences: TrackSelectionInput) throws -> TrackSelectionDecision {
        _ = try requireCurrent()
        let audio = (audible?.options ?? []).enumerated().map { index, option in
            let identifier = id(index, audio: true)
            let evidence = preferences.audio.first { $0.id == identifier }
            let reported: AudioTrackRole = option.hasMediaCharacteristic(.describesVideoForAccessibility) ? .description : evidence?.role ?? .unknown
            return SelectionAudioTrack(id: identifier, language: option.extendedLanguageTag ?? option.locale?.identifier,
                channels: evidence?.channels, isDefault: option === audible?.defaultOption,
                playable: option.isPlayable && (evidence?.playable ?? true),
                role: resolvePlaybackAudioRole(reported: reported, title: option.displayName),
                outputFit: evidence?.outputFit ?? .unknown)
        }
        let subtitles = (legible?.options ?? []).enumerated().map { index, option in
            SelectionSubtitleTrack(id: id(index, audio: false), language: option.extendedLanguageTag ?? option.locale?.identifier,
                isDefault: option === legible?.defaultOption,
                isForced: option.hasMediaCharacteristic(.containsOnlyForcedSubtitles),
                hearingImpaired: option.hasMediaCharacteristic(.transcribesSpokenDialogForAccessibility)
                    || option.hasMediaCharacteristic(.describesMusicAndSoundForAccessibility), playable: option.isPlayable)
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
            manualSubtitlesOff: preferences.manualSubtitlesOff)
        let decision = selectPlaybackTracks(input: facts)
        if let id = decision.audioId { try selectAudio(id: id) }
        try selectSubtitle(id: decision.subtitleId)
        return decision
    }
}
#endif
