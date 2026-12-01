//! One deterministic audio/subtitle policy for all playback hosts.
//!
//! Hosts supply current, generation-scoped identities and route evidence. They
//! apply the result before output, confirm it against their engine, and retain
//! manual intent across retries. Hardware discovery stays in the host.

use serde::{Deserialize, Serialize};

mod language_aliases;

/// Maximum number of each kind of track considered in one decision.
pub const MAX_SELECTION_TRACKS: usize = 1024;

/// Account preference, independent of whether subtitles happen to be selected.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum SubtitleMode {
    /// Off with matching audio; matching subtitles with known foreign audio.
    #[default]
    Auto,
    /// Select matching subtitles whenever possible.
    On,
    /// Disable subtitles unless explicitly selected for this playback.
    Off,
}

/// Content role from container flags or an explicit audio-track label.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum AudioTrackRole {
    /// Ordinary program dialogue.
    Main,
    /// Commentary must not substitute for translated program dialogue.
    Commentary,
    /// Audio description is selected explicitly when main audio exists.
    Description,
    /// Missing role metadata remains eligible as ordinary audio.
    #[default]
    Unknown,
}

/// Resolve a host's native disposition and audio-track title consistently.
///
/// Specific commentary/accessibility flags remain authoritative. A bounded,
/// standalone English commentary label can refine absent or generic Main flags.
/// Hosts must supply the track label, never the media title or filename. No role
/// is inferred from codec, channel count, language, or a person's name.
pub fn resolve_audio_track_role(
    reported: AudioTrackRole,
    title: Option<&str>,
) -> AudioTrackRole {
    if matches!(
        reported,
        AudioTrackRole::Commentary | AudioTrackRole::Description
    ) {
        return reported;
    }
    let Some(title) = title.filter(|title| title.len() <= 4096) else {
        return reported;
    };
    let lower = title.to_ascii_lowercase();
    let words: Vec<_> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let negative =
        |word: &str| matches!(word, "no" | "non" | "not" | "without");
    for (index, word) in words.iter().enumerate() {
        if !matches!(*word, "commentary" | "commentaries") {
            continue;
        }
        let negated = words[..index].last().is_some_and(|word| negative(word))
            || (index >= 2
                && matches!(words[index - 1], "a" | "an" | "any" | "audio")
                && negative(words[index - 2]))
            || words.get(index + 1).is_some_and(|word| *word == "free");
        if !negated {
            return AudioTrackRole::Commentary;
        }
    }
    reported
}

/// Evidence for this track on the active output route, not device potential.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum AudioOutputFit {
    /// The route cannot establish its actual channel layout.
    #[default]
    Unknown,
    /// The decoder/output can reproduce the track by downmixing it.
    Downmix,
    /// The current PCM route can reproduce the channel layout.
    Native,
    /// An active spatial renderer supports this format and layout.
    Spatialized,
    /// The current encoded output path supports this format and layout.
    Passthrough,
}

/// Audio facts extracted by a host; unsupported encoded output may still decode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SelectionAudioTrack {
    /// Identity meaningful only in the current media generation.
    pub id: String,
    /// Container/engine language tag; absent means unknown.
    pub language: Option<String>,
    /// Positive count, if known. Layout compatibility is captured in output_fit.
    pub channels: Option<u32>,
    /// The container's default flag.
    pub is_default: bool,
    /// A supported decoding or encoded output path exists.
    pub playable: bool,
    /// Program/commentary/accessibility disposition.
    pub role: AudioTrackRole,
    /// Suitability on the current output route.
    pub output_fit: AudioOutputFit,
}

/// Subtitle facts, without backend-specific index or format types.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SelectionSubtitleTrack {
    /// Identity meaningful only in the current media generation.
    pub id: String,
    /// Container/engine language tag; absent means unknown.
    pub language: Option<String>,
    /// The container's default flag.
    pub is_default: bool,
    /// Forced-only tracks usually cover only a subset of dialogue.
    pub is_forced: bool,
    /// Hearing-impaired/SDH disposition, if reported.
    pub hearing_impaired: bool,
    /// The active renderer can display this track.
    pub playable: bool,
}

/// Owned facts make the same policy callable through the native language bridge.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TrackSelectionInput {
    /// Effective library/server locale; UI or operating-system locale is not used.
    pub preferred_language: Option<String>,
    /// Explicit semantic subtitle language, otherwise the effective audio locale.
    pub preferred_subtitle_language: Option<String>,
    /// Refines a regionless preferred language; never supplies a language.
    pub preferred_region: Option<String>,
    /// Account-level automatic subtitle behavior.
    pub subtitle_mode: SubtitleMode,
    /// Current audio candidates, in stable engine order.
    pub audio: Vec<SelectionAudioTrack>,
    /// Current subtitle candidates, in stable engine order.
    pub subtitles: Vec<SelectionSubtitleTrack>,
    /// Current engine default, used when no preferred language can be matched.
    pub current_audio_id: Option<String>,
    /// Current engine subtitle, used by On only when no locale was configured.
    pub current_subtitle_id: Option<String>,
    /// Explicit user choice for this generation, rather than an automatic result.
    pub manual_audio_id: Option<String>,
    /// Portable explicit audio language; IDs take precedence on the source host.
    pub manual_audio_language: Option<String>,
    /// Explicit user subtitle choice, including while the account mode is Off.
    pub manual_subtitle_id: Option<String>,
    /// Portable explicit subtitle language, distinct from account defaults.
    pub manual_subtitle_language: Option<String>,
    /// Explicit local Off wins over a track choice or account preference.
    pub manual_subtitles_off: bool,
}

/// Why a decision was made, suitable for host diagnostics and support reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum TrackSelectionReason {
    /// A valid explicit user selection won.
    Manual,
    /// A preferred language matched.
    LanguageMatch,
    /// Available route evidence determined the audio rendition.
    OutputFit,
    /// The container default was retained.
    ContainerDefault,
    /// The current backend default was retained with incomplete metadata.
    BackendDefault,
    /// Stable identity breaks a tie with no usable default metadata.
    DeterministicFallback,
    /// No supported audio candidate exists.
    NoPlayableTrack,
    /// The user or account explicitly disabled subtitles.
    SubtitlesOff,
    /// Matching playable program audio exists; Auto keeps subtitles off.
    MatchingAudio,
    /// A known foreign audio selection needs matching-language subtitles.
    ForeignAudio,
    /// Insufficient language metadata to enable subtitles automatically.
    UnknownLanguage,
    /// No subtitle in the requested language can be displayed.
    NoMatchingSubtitle,
}

/// Selected identities remain local to the host and must be confirmed by it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TrackSelectionDecision {
    /// None means no playable audio was supplied, not a request to mute audio.
    pub audio_id: Option<String>,
    /// None means subtitles should be disabled.
    pub subtitle_id: Option<String>,
    /// Audio decision explanation.
    pub audio_reason: TrackSelectionReason,
    /// Subtitle decision explanation.
    pub subtitle_reason: TrackSelectionReason,
}

/// Choose defaults without consulting any platform or persistent state.
pub fn select_tracks(input: TrackSelectionInput) -> TrackSelectionDecision {
    let preferred = input
        .preferred_language
        .as_deref()
        .and_then(normalize_language_tag)
        .map(|tag| with_region(tag, input.preferred_region.as_deref()));
    let playable: Vec<_> = input
        .audio
        .iter()
        .take(MAX_SELECTION_TRACKS)
        .filter(|t| t.playable && valid_id(&t.id))
        .collect();
    let has_main = playable.iter().any(|t| ordinary(t.role));
    let has_non_commentary = playable
        .iter()
        .any(|t| t.role != AudioTrackRole::Commentary);
    let candidates: Vec<_> = playable
        .iter()
        .copied()
        // Commentary is a last resort even when the alternative is description
        // audio, another language, or requires downmixing on this output.
        .filter(|t| !has_non_commentary || t.role != AudioTrackRole::Commentary)
        .filter(|t| !has_main || ordinary(t.role))
        .collect();
    let manual_language = input
        .manual_audio_language
        .as_deref()
        .and_then(normalize_language_tag);
    let manual = input
        .manual_audio_id
        .as_ref()
        .and_then(|id| playable.iter().copied().find(|t| &t.id == id))
        .or_else(|| {
            candidates
                .iter()
                .copied()
                .filter(|t| {
                    language_score(
                        t.language.as_deref(),
                        manual_language.as_deref(),
                    ) > 0
                })
                .max_by(|a, b| {
                    audio_rank(a, &input, manual_language.as_deref())
                        .cmp(&audio_rank(b, &input, manual_language.as_deref()))
                        .then_with(|| b.id.cmp(&a.id))
                })
        });
    let audio = manual.or_else(|| {
        candidates.iter().copied().max_by(|a, b| {
            audio_rank(a, &input, preferred.as_deref())
                .cmp(&audio_rank(b, &input, preferred.as_deref()))
                // Stable identities make equivalent results independent of catalog reorder.
                .then_with(|| b.id.cmp(&a.id))
        })
    });
    let audio_reason = match audio {
        None => TrackSelectionReason::NoPlayableTrack,
        Some(_) if manual.is_some() => TrackSelectionReason::Manual,
        Some(t)
            if language_score(t.language.as_deref(), preferred.as_deref())
                > 0 =>
        {
            TrackSelectionReason::LanguageMatch
        }
        Some(t) if t.output_fit != AudioOutputFit::Unknown => {
            TrackSelectionReason::OutputFit
        }
        Some(t) if input.current_audio_id.as_ref() == Some(&t.id) => {
            TrackSelectionReason::BackendDefault
        }
        Some(t) if t.is_default => TrackSelectionReason::ContainerDefault,
        Some(_) => TrackSelectionReason::DeterministicFallback,
    };
    let (subtitle, subtitle_reason) =
        select_subtitle(&input, preferred.as_deref(), &candidates, audio);
    TrackSelectionDecision {
        audio_id: audio.map(|t| t.id.clone()),
        subtitle_id: subtitle.map(|t| t.id.clone()),
        audio_reason,
        subtitle_reason,
    }
}

fn select_subtitle<'a>(
    input: &'a TrackSelectionInput,
    preferred: Option<&str>,
    audio_candidates: &[&SelectionAudioTrack],
    audio: Option<&SelectionAudioTrack>,
) -> (Option<&'a SelectionSubtitleTrack>, TrackSelectionReason) {
    let candidates: Vec<_> = input
        .subtitles
        .iter()
        .take(MAX_SELECTION_TRACKS)
        .filter(|t| t.playable && valid_id(&t.id))
        .collect();
    if input.manual_subtitles_off {
        return (None, TrackSelectionReason::SubtitlesOff);
    }
    if let Some(track) = input
        .manual_subtitle_id
        .as_ref()
        .and_then(|id| candidates.iter().copied().find(|t| &t.id == id))
    {
        return (Some(track), TrackSelectionReason::Manual);
    }
    let manual_language = input
        .manual_subtitle_language
        .as_deref()
        .and_then(normalize_language_tag);
    if let Some(track) = candidates
        .iter()
        .copied()
        .filter(|t| {
            language_score(t.language.as_deref(), manual_language.as_deref())
                > 0
        })
        .max_by(|a, b| {
            let rank = |t: &SelectionSubtitleTrack| {
                (
                    language_score(
                        t.language.as_deref(),
                        manual_language.as_deref(),
                    ),
                    !t.is_forced,
                    !t.hearing_impaired,
                    t.is_default,
                )
            };
            rank(a).cmp(&rank(b)).then_with(|| b.id.cmp(&a.id))
        })
    {
        return (Some(track), TrackSelectionReason::Manual);
    }
    if input.subtitle_mode == SubtitleMode::Off {
        return (None, TrackSelectionReason::SubtitlesOff);
    }
    let reason = if input.subtitle_mode == SubtitleMode::Auto {
        if preferred.is_none() {
            return (None, TrackSelectionReason::UnknownLanguage);
        }
        if audio_candidates
            .iter()
            .any(|t| language_score(t.language.as_deref(), preferred) > 0)
        {
            return (None, TrackSelectionReason::MatchingAudio);
        }
        if audio
            .and_then(|t| t.language.as_deref())
            .and_then(normalize_language_tag)
            .is_none()
        {
            return (None, TrackSelectionReason::UnknownLanguage);
        }
        TrackSelectionReason::ForeignAudio
    } else {
        TrackSelectionReason::LanguageMatch
    };
    let subtitle_language = input
        .preferred_subtitle_language
        .as_deref()
        .and_then(normalize_language_tag);
    let subtitle_preferred = subtitle_language.as_deref().or(preferred);
    let selected = candidates
        .into_iter()
        .filter(|t| {
            subtitle_preferred.is_none()
                || language_score(t.language.as_deref(), subtitle_preferred) > 0
        })
        .max_by(|a, b| {
            let rank = |t: &SelectionSubtitleTrack| {
                (
                    language_score(t.language.as_deref(), subtitle_preferred),
                    !t.is_forced,
                    !t.hearing_impaired,
                    subtitle_preferred.is_none()
                        && input.current_subtitle_id.as_ref() == Some(&t.id),
                    t.is_default,
                )
            };
            rank(a).cmp(&rank(b)).then_with(|| b.id.cmp(&a.id))
        });
    match selected {
        Some(t) => (Some(t), reason),
        None => (None, TrackSelectionReason::NoMatchingSubtitle),
    }
}

fn ordinary(role: AudioTrackRole) -> bool {
    matches!(role, AudioTrackRole::Main | AudioTrackRole::Unknown)
}
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 512
}
fn audio_rank(
    track: &SelectionAudioTrack,
    input: &TrackSelectionInput,
    preferred: Option<&str>,
) -> (u8, u8, u8, u32, bool, bool) {
    let fit = match track.output_fit {
        AudioOutputFit::Unknown => 0,
        AudioOutputFit::Downmix => 1,
        _ => 2,
    };
    (
        language_score(track.language.as_deref(), preferred),
        u8::from(track.role == AudioTrackRole::Main),
        fit,
        // Counts are meaningful only where the host established layout compatibility.
        if fit == 2 {
            track.channels.unwrap_or(0).min(64)
        } else {
            0
        },
        input.current_audio_id.as_ref() == Some(&track.id),
        track.is_default,
    )
}

/// Canonicalize bounded language tags and the complete ISO 639-2/639-1 aliases.
/// Unknown/multiple/non-linguistic language codes remain unknown.
pub fn normalize_language_tag(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value.len() > 63 || !value.is_ascii() {
        return None;
    }
    let lower = value.to_ascii_lowercase().replace('_', "-");
    let mut pieces = lower.split('-');
    let primary = pieces.next()?;
    if !(2..=3).contains(&primary.len())
        || !primary.bytes().all(|c| c.is_ascii_alphabetic())
        || matches!(primary, "und" | "mul" | "zxx" | "mis")
    {
        return None;
    }
    let primary = match primary {
        "iw" => "he",
        "in" => "id",
        "ji" => "yi",
        other => other,
    };
    let primary = language_aliases::ALIASES
        .binary_search_by_key(&primary, |(from, _)| *from)
        .ok()
        .map(|index| language_aliases::ALIASES[index].1)
        .unwrap_or(primary);
    let mut normalized = primary.to_string();
    for piece in pieces {
        if piece.is_empty()
            || piece.len() > 8
            || !piece.bytes().all(|c| c.is_ascii_alphanumeric())
        {
            return None;
        }
        normalized.push('-');
        normalized.push_str(piece);
    }
    Some(normalized)
}

fn with_region(mut tag: String, region: Option<&str>) -> String {
    if tag.split('-').skip(1).any(is_region) {
        return tag;
    }
    if let Some(region) = region.map(str::trim).filter(|r| is_region(r)) {
        tag.push('-');
        tag.push_str(&region.to_ascii_lowercase());
    }
    tag
}
fn is_region(piece: &str) -> bool {
    (piece.len() == 2 && piece.bytes().all(|c| c.is_ascii_alphabetic()))
        || (piece.len() == 3 && piece.bytes().all(|c| c.is_ascii_digit()))
}
fn script(tag: &str) -> Option<&str> {
    tag.split('-')
        .skip(1)
        .find(|p| p.len() == 4 && p.bytes().all(|c| c.is_ascii_alphabetic()))
}
/// Positive scores mean a compatible same-language match; explicit scripts must agree.
fn language_score(actual: Option<&str>, preferred: Option<&str>) -> u8 {
    let (Some(actual), Some(preferred)) =
        (actual.and_then(normalize_language_tag), preferred)
    else {
        return 0;
    };
    if actual == preferred {
        return 3;
    }
    if actual.split('-').next() != preferred.split('-').next() {
        return 0;
    }
    if matches!((script(&actual), script(preferred)), (Some(a), Some(b)) if a != b)
    {
        return 0;
    }
    if script(&actual).is_some() && script(&actual) == script(preferred) {
        2
    } else {
        1
    }
}
