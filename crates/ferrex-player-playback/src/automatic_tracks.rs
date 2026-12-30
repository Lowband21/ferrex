//! Per-media automatic selection, preserving manual intent across catalog refreshes.
use crate::contract::{TrackCatalog, TrackId, TrackPreferenceIntent};
use ferrex_core::api::types::playback_defaults::{
    PlaybackDefaults, SubtitleMode as WireMode,
};
use ferrex_presentation::track_selection::{
    self as policy, AudioOutputFit, TrackSelectionInput,
};

#[derive(Debug, Default)]
pub(crate) struct AutomaticTracks {
    intent: Option<TrackPreferenceIntent>,
    dialogue: Option<String>,
    defaults: Option<PlaybackDefaults>,
    prefer_audio_description: bool,
    manual_audio: Option<TrackId>,
    manual_subtitle: Option<Option<TrackId>>,
    previous: Option<TrackCatalog>,
    expected: Option<(Option<TrackId>, Option<TrackId>)>,
    settled: bool,
    previous_channels: Option<u32>,
    previous_route: Option<String>,
    native_controls: bool,
    target: Option<crate::contract::PlaybackTarget>,
    attempted_at: Option<std::time::Instant>,
    attempts: u8,
}
impl AutomaticTracks {
    pub fn new(defaults: Option<PlaybackDefaults>) -> Self {
        Self {
            defaults,
            prefer_audio_description:
                crate::audio_output::prefers_audio_description(),
            ..Self::default()
        }
    }
    pub fn with_dialogue(mut self, dialogue: Option<&str>) -> Self {
        self.dialogue = dialogue.map(str::to_owned);
        self
    }

    pub fn with_target(
        mut self,
        target: crate::contract::PlaybackTarget,
    ) -> Self {
        self.target = Some(target);
        self
    }
    pub fn with_native_controls(mut self) -> Self {
        self.native_controls = true;
        self
    }
    pub fn with_intent(
        mut self,
        intent: Option<TrackPreferenceIntent>,
    ) -> Self {
        if let Some(intent) = intent.as_ref().filter(|intent| {
            intent.local_target.is_some() && intent.local_target == self.target
        }) {
            self.manual_audio = intent.local_audio_id.clone();
            self.manual_subtitle = intent.local_subtitle_id.clone().map(Some);
        }
        self.intent = intent;
        self
    }
    pub fn intent(&self) -> Option<TrackPreferenceIntent> {
        let defaults = self.defaults.as_ref()?;
        let catalog = self.previous.as_ref();
        // Another form of the film has other names for its tracks. Then the
        // language that came along with the choice is what is left of it.
        let earlier = self.intent.as_ref();
        let audio = self
            .manual_audio
            .as_ref()
            .and_then(|id| catalog?.audio.iter().find(|track| track.id == *id));
        let subtitle = self.manual_subtitle.iter().flatten().next();
        let subtitle = subtitle.and_then(|id| {
            catalog?.subtitles.iter().find(|track| track.id == *id)
        });
        Some(TrackPreferenceIntent {
            local_target: self.target,
            local_audio_id: self.manual_audio.clone(),
            local_subtitle_id: self.manual_subtitle.clone().flatten(),
            subtitle_mode: match &self.manual_subtitle {
                Some(None) => WireMode::Off,
                Some(Some(_)) => WireMode::On,
                None => self
                    .intent
                    .as_ref()
                    .map_or(defaults.subtitle_mode, |i| i.subtitle_mode),
            },
            audio_language: match audio {
                Some(track) => track.language.clone(),
                None => earlier.and_then(|i| i.audio_language.clone()),
            }
            .and_then(|language| policy::normalize_language_tag(&language)),
            subtitle_language: match (subtitle, &self.manual_subtitle) {
                (Some(track), _) => track.language.clone(),
                (None, Some(None)) => None,
                (None, _) => earlier.and_then(|i| i.subtitle_language.clone()),
            }
            .and_then(|language| policy::normalize_language_tag(&language)),
        })
    }
    pub fn manual_audio(&mut self, id: TrackId) {
        self.manual_audio = Some(id);
    }
    pub fn manual_subtitles_enabled(&mut self, enabled: bool) {
        if !enabled {
            self.manual_subtitle(None);
            return;
        }
        self.manual_subtitle = None;
        let intent = self.intent.get_or_insert_with(Default::default);
        intent.subtitle_mode = WireMode::On;
        intent.subtitle_language = None;
        intent.local_subtitle_id = None;
    }
    /// The soundtrack, and the subtitles or none of them.
    pub fn chosen(&self) -> (Option<&TrackId>, Option<Option<&TrackId>>) {
        let subtitle = self.manual_subtitle.as_ref();
        (self.manual_audio.as_ref(), subtitle.map(Option::as_ref))
    }
    /// Returns the choice before, for [`Self::restore_subtitle`].
    pub fn manual_subtitle(
        &mut self,
        id: Option<TrackId>,
    ) -> Option<Option<TrackId>> {
        self.manual_subtitle.replace(id)
    }
    pub fn restore_subtitle(&mut self, before: Option<Option<TrackId>>) {
        self.manual_subtitle = before;
        self.retry();
    }
    pub fn retry(&mut self) {
        self.expected = None;
        self.settled = false;
        self.attempted_at = None;
    }
    pub fn decide(
        &mut self,
        catalog: &TrackCatalog,
        channels: Option<u32>,
        route: Option<String>,
    ) -> Option<(Option<TrackId>, Option<TrackId>)> {
        let defaults = self.defaults.as_ref()?;
        if catalog.audio.is_empty() && catalog.subtitles.is_empty() {
            return None;
        }
        let same_catalog = self.previous.as_ref().is_some_and(|old| {
            old.audio == catalog.audio && old.subtitles == catalog.subtitles
        });
        if self.native_controls
            && same_catalog
            && route.is_some()
            && route == self.previous_route
            && channels == self.previous_channels
            && self.settled
            && let Some((audio, subtitle)) = &self.expected
        {
            if catalog.selected_audio != *audio {
                self.manual_audio = catalog.selected_audio.clone();
            }
            if catalog.selected_subtitle != *subtitle {
                self.manual_subtitle = Some(catalog.selected_subtitle.clone());
            }
        }
        let mut input = TrackSelectionInput {
            prefer_audio_description: self.prefer_audio_description,
            preferred_subtitle_language: None,
            preferred_language: defaults.language.clone(),
            manual_audio_language: self
                .intent
                .as_ref()
                .and_then(|i| i.audio_language.clone()),
            manual_subtitle_language: self
                .intent
                .as_ref()
                .and_then(|i| i.subtitle_language.clone()),
            preferred_region: defaults.region.clone(),
            subtitle_mode: match self
                .intent
                .as_ref()
                .map_or(defaults.subtitle_mode, |i| i.subtitle_mode)
            {
                WireMode::Auto => policy::SubtitleMode::Auto,
                WireMode::On => policy::SubtitleMode::On,
                WireMode::Off => policy::SubtitleMode::Off,
            },
            audio: catalog
                .audio
                .iter()
                .map(|track| policy::SelectionAudioTrack {
                    id: track.id.to_string(),
                    language: track.language.clone(),
                    channels: track.channels.map(u32::from),
                    is_default: track.is_default,
                    playable: track.playable,
                    // All desktop engines retain their stream title even when
                    // the container lacks a commentary disposition.
                    role: policy::resolve_audio_track_role(
                        track.role,
                        track.title.as_deref(),
                    ),
                    output_fit: match (channels, track.channels) {
                        (Some(output), Some(source))
                            if u32::from(source) <= output =>
                        {
                            AudioOutputFit::Native
                        }
                        (Some(_), Some(_)) => AudioOutputFit::Downmix,
                        _ => AudioOutputFit::Unknown,
                    },
                })
                .collect(),
            subtitles: catalog
                .subtitles
                .iter()
                .map(|track| policy::SelectionSubtitleTrack {
                    id: track.id.to_string(),
                    language: track.language.clone(),
                    is_default: track.is_default,
                    is_forced: track.is_forced,
                    hearing_impaired: track.hearing_impaired,
                    playable: track.playable,
                })
                .collect(),
            current_audio_id: catalog
                .selected_audio
                .as_ref()
                .map(ToString::to_string),
            current_subtitle_id: catalog
                .selected_subtitle
                .as_ref()
                .map(ToString::to_string),
            manual_audio_id: self
                .manual_audio
                .as_ref()
                .map(ToString::to_string),
            manual_subtitle_id: self
                .manual_subtitle
                .as_ref()
                .and_then(|id| id.as_ref())
                .map(ToString::to_string),
            manual_subtitles_off: self.manual_subtitle == Some(None),
        };
        let mut dialogue_subtitle = None;
        if let Some(code) = &self.dialogue {
            use ferrex_presentation::dialogue::{DialogueTrack, select};
            let audio: Vec<_> = catalog
                .audio
                .iter()
                .filter(|t| {
                    t.playable
                        && !matches!(
                            t.role,
                            policy::AudioTrackRole::Commentary
                                | policy::AudioTrackRole::Description
                        )
                })
                .map(|t| DialogueTrack {
                    id: t.id.to_string(),
                    language: t.language.clone(),
                    title: t.title.clone(),
                    preferred: t.is_default,
                    forced: t.is_forced,
                })
                .collect();
            let subtitles: Vec<_> = catalog
                .subtitles
                .iter()
                .filter(|t| t.playable)
                .map(|t| DialogueTrack {
                    id: t.id.to_string(),
                    language: t.language.clone(),
                    title: t.title.clone(),
                    preferred: t.is_default,
                    forced: t.is_forced,
                })
                .collect();
            if let Some(selected) = select(code, &audio, &subtitles) {
                // A series chooses a language, not a particular rendition.
                if self.manual_audio.is_none()
                    && input.manual_audio_language.is_none()
                    && let Some(track) = input
                        .audio
                        .iter()
                        .find(|t| Some(&t.id) == selected.audio.as_ref())
                {
                    input.manual_audio_language = track.language.clone();
                    if track.language.is_none() {
                        input.manual_audio_id = selected.audio;
                    }
                }
                if self.manual_subtitle.is_none() {
                    dialogue_subtitle = Some(selected.subtitle);
                }
            }
        }
        let mut decision = policy::select_tracks(input);
        if let Some(subtitle) = dialogue_subtitle {
            decision.subtitle_id = subtitle;
        }
        let desired = (
            decision.audio_id.map(TrackId::new),
            decision.subtitle_id.map(TrackId::new),
        );
        let observed = (
            catalog.selected_audio.clone(),
            catalog.selected_subtitle.clone(),
        );
        let selection_changed = self.expected.as_ref() != Some(&desired);
        let confirmation_timed_out = !self.settled
            && self.attempts < 3
            && self.attempted_at.is_some_and(|at| {
                at.elapsed() >= std::time::Duration::from_secs(1)
            });
        let changed = selection_changed
            || confirmation_timed_out
            || self.previous_channels != channels
            || self.previous_route != route
            || (self.settled && observed != desired)
            || !same_catalog;
        self.settled = observed == desired;
        self.previous = Some(catalog.clone());
        self.previous_channels = channels;
        self.previous_route = route;
        self.expected = Some(desired.clone());
        if changed {
            log::debug!(
                "Track defaults: audio={:?}, subtitles={:?}, output_channels={channels:?}",
                decision.audio_reason,
                decision.subtitle_reason
            );
        }
        if changed && observed != desired {
            if selection_changed {
                self.attempts = 0;
            }
            self.attempts = self.attempts.saturating_add(1);
            self.attempted_at = Some(std::time::Instant::now());
            Some(desired)
        } else {
            if observed == desired {
                self.attempted_at = None;
                self.attempts = 0;
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::{AudioTrack, SubtitleKind, SubtitleTrack};
    fn audio(id: &str, language: &str, channels: u16) -> AudioTrack {
        AudioTrack {
            id: TrackId::new(id),
            title: None,
            language: Some(language.into()),
            codec: Some("aac".into()),
            channels: Some(channels),
            sample_rate: None,
            is_default: false,
            is_forced: false,
            playable: true,
            role: Default::default(),
        }
    }
    fn catalog() -> TrackCatalog {
        let mut stereo = audio("stereo", "eng", 2);
        let mut surround = audio("surround", "en", 6);
        stereo.role = policy::AudioTrackRole::Main;
        surround.is_default = true;
        TrackCatalog {
            audio: vec![audio("ja", "jpn", 8), stereo, surround],
            subtitles: vec![SubtitleTrack {
                id: TrackId::new("sub"),
                title: None,
                language: Some("eng".into()),
                codec: None,
                kind: SubtitleKind::Text,
                is_default: true,
                is_forced: false,
                is_external: false,
                hearing_impaired: false,
                playable: true,
            }],
            selected_audio: Some(TrackId::new("ja")),
            selected_subtitle: Some(TrackId::new("sub")),
        }
    }
    fn policy() -> AutomaticTracks {
        AutomaticTracks::new(Some(PlaybackDefaults {
            language: Some("en".into()),
            region: None,
            subtitle_mode: WireMode::Auto,
        }))
    }
    #[test]
    fn story_uses_the_observed_tracks_for_the_current_file() {
        use crate::{
            contract::{
                PlaybackCapabilities, PlaybackSnapshot, PlaybackSource,
                PlaybackTarget,
            },
            state::PlayerDomainState,
            story::ReturnPoint,
        };
        let mut policy = policy().with_native_controls();
        let mut c = catalog();
        let (sound, text) =
            policy.decide(&c, Some(6), Some("stereo".into())).unwrap();
        c.selected_audio = sound;
        c.selected_subtitle = text;
        assert_eq!(c.selected_audio, Some(TrackId::new("surround")));
        assert!(policy.intent().unwrap().audio_language.is_none());

        let mut state = PlayerDomainState::default();
        state.set_playback_source(
            PlaybackSource::new("file:///automatic.mkv".parse().unwrap())
                .with_track_intent(policy.intent()),
        );
        let mut snapshot = PlaybackSnapshot::new(
            state.playback_generation,
            PlaybackTarget::MPV_VULKAN_COMPOSITED,
            PlaybackCapabilities::default(),
        );
        snapshot.tracks = c;
        state.test_snapshot = Some(snapshot);
        let en = Some("en".to_owned());
        let ja = Some("ja".to_owned());
        assert_eq!(
            ReturnPoint::track_languages(&state),
            (en.clone(), en.clone())
        );

        let s = state.test_snapshot.as_mut().unwrap();
        s.tracks.selected_audio = Some(TrackId::new("ja"));
        s.tracks.selected_subtitle = Some(TrackId::new("sub"));
        assert_eq!(ReturnPoint::track_languages(&state), (ja, en.clone()));

        let s = state.test_snapshot.as_mut().unwrap();
        s.tracks.audio[0].language = Some("und".into());
        assert_eq!(ReturnPoint::track_languages(&state), (None, en));

        state.set_playback_source(
            PlaybackSource::new("file:///manual.mkv".parse().unwrap())
                .with_track_intent(Some(TrackPreferenceIntent {
                    audio_language: Some("fra".into()),
                    ..Default::default()
                })),
        );
        let s = state.test_snapshot.as_mut().unwrap();
        s.generation = state.playback_generation.next().unwrap();
        s.tracks.selected_audio = Some(TrackId::new("stereo"));
        assert_eq!(
            ReturnPoint::track_languages(&state),
            (Some("fr".into()), Some("fr".into()))
        );
    }

    #[test]
    fn route_changes_reselect_automatic_renditions_but_keep_manual_tracks() {
        let mut policy = policy().with_native_controls();
        let mut catalog = catalog();
        let selected = policy
            .decide(&catalog, Some(6), Some("default".into()))
            .unwrap();
        assert_eq!(selected, (Some(TrackId::new("surround")), None));
        catalog.selected_audio = selected.0;
        catalog.selected_subtitle = selected.1;
        assert!(
            policy
                .decide(&catalog, Some(6), Some("default".into()))
                .is_none()
        );
        let selected = policy
            .decide(&catalog, Some(2), Some("default".into()))
            .unwrap();
        assert_eq!(selected.0, Some(TrackId::new("stereo")));
        catalog.selected_audio = selected.0;
        policy.decide(&catalog, Some(2), Some("default".into()));
        // Native keyboard/OSC change, observed without a Ferrex setter.
        catalog.selected_audio = Some(TrackId::new("ja"));
        policy.decide(&catalog, Some(2), Some("default".into()));
        policy.decide(&catalog, Some(6), Some("default".into()));
        assert_eq!(
            policy.intent().unwrap().audio_language.as_deref(),
            Some("ja")
        );
    }
    #[test]
    fn connecting_headphones_cannot_change_to_an_unidentified_track() {
        let mut selector = policy();
        let mut tracks = catalog();
        tracks.audio[1].role = policy::AudioTrackRole::Unknown;
        tracks.selected_audio = Some(TrackId::new("stereo"));
        let (sound, text) = selector
            .decide(&tracks, Some(2), Some("headphones".into()))
            .unwrap();
        assert_eq!(sound, Some(TrackId::new("surround")));
        tracks.selected_audio = sound;
        tracks.selected_subtitle = text;
        for title in ["English Stereo", "Audio Description", "English [AD]"] {
            tracks.audio[1].title = Some(title.into());
            assert!(
                selector
                    .decide(&tracks, Some(2), Some("headphones".into()))
                    .is_none()
            );
        }
        selector.prefer_audio_description = true;
        assert_eq!(
            selector
                .decide(&tracks, Some(2), Some("headphones".into()))
                .unwrap()
                .0,
            Some(TrackId::new("stereo"))
        );
    }

    #[test]
    fn commentary_never_auto_wins_for_language_default_or_output_fit() {
        use policy::AudioTrackRole;
        for (reported, title) in [
            (AudioTrackRole::Commentary, None),
            (AudioTrackRole::Unknown, Some("Director’s Commentary")),
        ] {
            for ordinary_role in
                [AudioTrackRole::Unknown, AudioTrackRole::Description]
            {
                let mut commentary = audio("commentary", "eng", 2);
                commentary.role = reported;
                commentary.title = title.map(str::to_owned);
                commentary.is_default = true;
                let mut ordinary = audio("ordinary", "jpn", 6);
                ordinary.role = ordinary_role;
                let mut catalog = TrackCatalog {
                    audio: vec![commentary, ordinary],
                    selected_audio: Some(TrackId::new("commentary")),
                    ..Default::default()
                };
                let mut selector = policy();
                // Commentary has every automatic advantage: matching language,
                // native stereo, container default and current backend selection.
                let selected = selector
                    .decide(&catalog, Some(2), Some("headphones".into()))
                    .unwrap();
                assert_eq!(selected.0, Some(TrackId::new("ordinary")));
                catalog.selected_audio = selected.0;
                selector.decide(&catalog, Some(2), Some("headphones".into()));
                // An explicit selection remains available to people who want it.
                selector.manual_audio(TrackId::new("commentary"));
                assert_eq!(
                    selector
                        .decide(&catalog, Some(2), Some("headphones".into()))
                        .unwrap()
                        .0,
                    Some(TrackId::new("commentary"))
                );
            }
        }
    }

    #[test]
    fn auto_off_and_manual_off_have_different_transfer_intent() {
        let mut policy = policy();
        let mut catalog = catalog();
        let selected = policy
            .decide(&catalog, Some(2), Some("default".into()))
            .unwrap();
        catalog.selected_audio = selected.0;
        catalog.selected_subtitle = selected.1;
        policy.decide(&catalog, Some(2), Some("default".into()));
        assert_eq!(policy.intent().unwrap().subtitle_mode, WireMode::Auto);
        policy.manual_subtitle(None);
        policy.decide(&catalog, Some(6), Some("default".into()));
        assert_eq!(policy.intent().unwrap().subtitle_mode, WireMode::Off);
    }
    #[test]
    fn route_induced_native_selection_is_not_a_manual_override() {
        let mut policy = policy().with_native_controls();
        let mut catalog = catalog();
        let selected = policy
            .decide(&catalog, Some(6), Some("hdmi".into()))
            .unwrap();
        catalog.selected_audio = selected.0;
        catalog.selected_subtitle = selected.1;
        policy.decide(&catalog, Some(6), Some("hdmi".into()));
        catalog.selected_audio = Some(TrackId::new("ja"));
        let selected = policy
            .decide(&catalog, Some(2), Some("headphones".into()))
            .unwrap();
        assert_eq!(selected.0, Some(TrackId::new("stereo")));
        assert_eq!(policy.intent().unwrap().audio_language, None);
        policy.manual_audio(TrackId::new("ja"));
        policy.decide(&catalog, Some(6), Some("hdmi".into()));
        assert_eq!(
            policy.intent().unwrap().audio_language.as_deref(),
            Some("ja")
        );
    }
    #[test]
    fn local_off_clears_incoming_manual_subtitle_language() {
        let mut policy = policy().with_intent(Some(TrackPreferenceIntent {
            subtitle_mode: WireMode::On,
            audio_language: None,
            subtitle_language: Some("eng".into()),
            ..Default::default()
        }));
        policy.decide(&catalog(), Some(2), Some("default".into()));
        policy.manual_subtitle(None);
        let outgoing = policy.intent().unwrap();
        assert_eq!(outgoing.subtitle_mode, WireMode::Off);
        assert_eq!(outgoing.subtitle_language, None);
    }
    #[test]
    fn a_language_outlasts_the_names_of_the_tracks() {
        let mut first = policy();
        first.decide(&catalog(), Some(6), Some("default".into()));
        first.manual_audio(TrackId::new("ja"));
        first.manual_subtitle(Some(TrackId::new("sub")));
        let mut other = catalog();
        other.audio[0].id = TrackId::new("1");
        other.subtitles[0].id = TrackId::new("2");
        let mut second = policy().with_intent(first.intent());
        second.decide(&other, Some(6), Some("default".into()));
        let third = second.intent().unwrap();
        assert_eq!(third.audio_language.as_deref(), Some("ja"));
        assert_eq!(third.subtitle_language.as_deref(), Some("en"));
    }
    #[test]
    fn retry_preserves_local_rendition_only_on_same_provider() {
        use crate::contract::PlaybackTarget;
        let mut first = policy().with_target(PlaybackTarget::MPV_NATIVE_WINDOW);
        let catalog = catalog();
        first.decide(&catalog, Some(6), Some("default".into()));
        first.manual_audio(TrackId::new("stereo"));
        let intent = first.intent();
        let mut retry = policy()
            .with_target(PlaybackTarget::MPV_NATIVE_WINDOW)
            .with_intent(intent.clone());
        assert_eq!(
            retry
                .decide(&catalog, Some(6), Some("default".into()))
                .unwrap()
                .0,
            Some(TrackId::new("stereo"))
        );
        let mut fallback = policy()
            .with_target(PlaybackTarget::MPV_VULKAN_COMPOSITED)
            .with_intent(intent);
        assert_eq!(
            fallback
                .decide(&catalog, Some(6), Some("default".into()))
                .unwrap()
                .0,
            Some(TrackId::new("surround"))
        );
    }
    #[test]
    fn known_missing_decoder_allows_other_language_and_auto_subtitles() {
        let mut catalog = catalog();
        catalog.audio[0].codec = Some("flac".into());
        apply_decoder_capabilities(
            &mut catalog,
            Some(&std::collections::HashSet::from(["flac".into()])),
        );
        let selected =
            policy().decide(&catalog, Some(6), Some("default".into()));
        // Native already has the only decodable audio and matching subtitles.
        assert_eq!(selected, None);
        assert!(!catalog.audio[1].playable);
        assert!(catalog.audio[0].playable);
    }
    #[test]
    fn absent_server_defaults_preserve_legacy_selection() {
        assert!(
            AutomaticTracks::default()
                .decide(&catalog(), Some(2), Some("default".into()))
                .is_none()
        );
    }
}

/// The OS monitor describes the shared default PCM endpoint, not an explicit
/// mpv device, direct ALSA route, or an encoded passthrough connection.
pub(crate) fn mpv_uses_default_output(
    device: Option<&str>,
    driver: Option<&str>,
    passthrough: bool,
) -> bool {
    if device != Some("auto")
        || passthrough
        || std::env::var_os("PULSE_SINK").is_some()
    {
        return false;
    }
    match std::env::consts::OS {
        "linux" => matches!(driver, Some("pulse" | "pipewire")),
        "windows" => driver == Some("wasapi"),
        "macos" => driver == Some("coreaudio"),
        _ => false,
    }
}

pub(crate) fn apply_decoder_capabilities(
    catalog: &mut TrackCatalog,
    codecs: Option<&std::collections::HashSet<String>>,
) {
    let Some(codecs) = codecs.filter(|codecs| !codecs.is_empty()) else {
        return;
    };
    for track in &mut catalog.audio {
        if let Some(codec) = track.codec.as_ref() {
            track.playable = codecs.contains(codec);
        }
    }
}

pub(crate) fn mpv_route_identity(
    device: Option<&str>,
    driver: Option<&str>,
    passthrough: bool,
    system_route: Option<&str>,
) -> Option<String> {
    let device = device?;
    let driver = driver?;
    let route = if device == "auto" {
        system_route?
    } else {
        device
    };
    Some(format!("{driver}:{route}:passthrough={passthrough}"))
}
