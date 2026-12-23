//! Which sound and subtitles play unless the viewer chose others. The apps go
//! by the same rules among the tracks of an original.

use super::{
    Converter, Selection, ShownBy, Situation, Subtitle,
    candidate::{shown_with_original, shown_with_stream},
    fit,
};
use ferrex_model::playback::{
    defaults::SubtitleMode,
    facts::{Label, SubtitleForm},
};
use ferrex_presentation::track_selection::{
    AudioOutputFit, AudioTrackRole, SelectionAudioTrack,
    SelectionSubtitleTrack, SubtitleMode as Mode, TrackSelectionInput,
    resolve_audio_track_role, select_tracks,
};

pub(super) fn select<'a>(
    situation: &Situation<'a>,
    server: &dyn Converter,
) -> Option<Selection<'a>> {
    let Situation {
        facts,
        request,
        defaults,
        ..
    } = *situation;
    let video = facts.main_video()?;
    let kept = &request.kept;
    let mode = kept.subtitle_mode.unwrap_or(
        // Whoever chose a language wants to see it.
        match kept.subtitle_language {
            Some(_) => SubtitleMode::On,
            None => defaults.subtitle_mode,
        },
    );
    let mut asked = facts.audio.iter();
    let asked = asked.position(|track| Some(track.index) == request.audio);
    let mut input = TrackSelectionInput {
        preferred_language: defaults.language.clone(),
        preferred_region: defaults.region.clone(),
        subtitle_mode: match mode {
            SubtitleMode::Auto => Mode::Auto,
            SubtitleMode::On => Mode::On,
            SubtitleMode::Off => Mode::Off,
        },
        audio: soundtracks(situation, server),
        manual_audio_id: asked.map(id),
        manual_audio_language: kept.audio_language.clone(),
        manual_subtitle_language: kept.subtitle_language.clone(),
        manual_subtitles_off: kept.subtitle_mode == Some(SubtitleMode::Off),
        ..TrackSelectionInput::default()
    };
    let subtitles = situation.subtitles().collect::<Vec<_>>();
    input.subtitles =
        offered(&subtitles, |one| shows_untouched(situation, one));
    let mut chosen = select_tracks(input.clone());
    // Pictures the server has to draw are for films without anything else.
    if chosen.subtitle_id.is_none() && converts(situation, server) {
        let image = |one: &Subtitle<'_>| one.form == SubtitleForm::Image;
        input.subtitles = offered(&subtitles, image);
        chosen = select_tracks(input);
    }
    let position = |chosen: Option<String>| chosen?.parse::<usize>().ok();
    let audio = position(chosen.audio_id);
    let audio = audio.and_then(|n| facts.audio.get(n));
    let subtitle = match &request.subtitle {
        Some(choice) => subtitles.iter().find(|one| one.choice() == *choice),
        None => position(chosen.subtitle_id).and_then(|n| subtitles.get(n)),
    };
    Some(Selection {
        video,
        audio: audio.or_else(|| facts.main_audio()),
        subtitle: subtitle.copied(),
    })
}

/// Tracks go by their place among the others. The first of several equal ones
/// is the one with the lowest id.
fn id(position: usize) -> String {
    format!("{position:06}")
}

fn converts(situation: &Situation<'_>, server: &dyn Converter) -> bool {
    let mut players = situation.request.device.players.iter();
    server.works() && players.any(|player| player.stream.is_some())
}

fn soundtracks(
    situation: &Situation<'_>,
    server: &dyn Converter,
) -> Vec<SelectionAudioTrack> {
    let device = &situation.request.device;
    let converts = converts(situation, server);
    let tracks = situation.facts.audio.iter().enumerate().map(|(n, track)| {
        let mut players = device.players.iter();
        let plays = players.any(|player| fit::sound(player, track).is_ok());
        SelectionAudioTrack {
            id: id(n),
            language: track.label.language.clone(),
            channels: Some(track.channels.into()),
            is_default: track.label.default,
            playable: plays || converts,
            role: role(&track.label),
            // Among tracks that are equal otherwise, one that plays as it is.
            output_fit: match plays {
                true if track.channels <= device.audio_channels => {
                    AudioOutputFit::Native
                }
                true => AudioOutputFit::Downmix,
                false => AudioOutputFit::Unknown,
            },
        }
    });
    tracks.collect()
}

fn role(label: &Label) -> AudioTrackRole {
    let flagged = if label.commentary {
        AudioTrackRole::Commentary
    } else if label.visual_impaired {
        AudioTrackRole::Description
    } else {
        AudioTrackRole::Unknown
    };
    resolve_audio_track_role(flagged, label.title.as_deref())
}

/// Whether a player here shows them without another picture.
fn shows_untouched(situation: &Situation<'_>, one: &Subtitle<'_>) -> bool {
    let mut players = situation.request.device.players.iter();
    players.any(|player| {
        let stream = player.stream.as_ref();
        let stream = stream.map(|with| shown_with_stream(player, with, one));
        let ways = [Some(shown_with_original(player, one)), stream];
        let mut ways = ways.into_iter().flatten();
        ways.any(|by| matches!(by, ShownBy::Player | ShownBy::File))
    })
}

fn offered(
    subtitles: &[Subtitle<'_>],
    playable: impl Fn(&Subtitle<'_>) -> bool,
) -> Vec<SelectionSubtitleTrack> {
    let offered = subtitles.iter().enumerate();
    let offered = offered.map(|(n, one)| SelectionSubtitleTrack {
        id: id(n),
        language: one.label.language.clone(),
        is_default: one.label.default,
        is_forced: one.label.forced,
        hearing_impaired: one.label.hearing_impaired,
        playable: !one.label.commentary && playable(one),
    });
    offered.collect()
}
