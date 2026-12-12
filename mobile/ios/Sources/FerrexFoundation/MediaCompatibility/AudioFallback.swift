import FerrexPresentationCore
import FerrexPresentationFfi

/// The launch path has no manual choice to restore. Ask the shared policy
/// for a playable option, preferring program audio when available.
/// Never apply a subtitle decision as a side effect of audio recovery.
func fallbackAudioID(_ tracks: [SelectionAudioTrack]) -> String? {
    let input = TrackSelectionInput(preferredLanguage: nil, preferredSubtitleLanguage: nil,
        preferredRegion: nil, subtitleMode: .auto, audio: tracks, subtitles: [],
        currentAudioId: nil, currentSubtitleId: nil, manualAudioId: nil, manualAudioLanguage: nil,
        manualSubtitleId: nil, manualSubtitleLanguage: nil, manualSubtitlesOff: false)
    return selectPlaybackTracks(input: input).audioId
}
