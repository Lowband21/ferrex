//! ReplayGain of an audio-only session.
//!
//! mpv puts a file's own options back when that file ends, so a mode given with
//! `loadfile` cannot be changed for a song that waits behind the playing one.
//! An audio-only session therefore has one mode of its own. No file carries
//! one, and a change reaches the playing song and all that follow.
use super::*;
use crate::contract::MusicGain;

#[derive(Default)]
pub(super) struct SessionGain {
    mode: MusicGain,
    /// The listener has chosen a mode here. It outranks that of later sources.
    chosen: bool,
}

pub(super) fn mode_name(gain: MusicGain) -> &'static str {
    match gain {
        MusicGain::Off => "no",
        MusicGain::Track => "track",
        MusicGain::Album => "album",
    }
}

/// Leave the mode to the session.
pub(super) fn without_file_gain(mut command: MpvNode) -> MpvNode {
    if let MpvNode::Array(parts) = &mut command
        && let Some(MpvNode::Map(options)) = parts.get_mut(4)
    {
        options.retain(|(name, _)| name != "replaygain");
    }
    command
}

impl MpvPlaybackAdapter {
    /// Change the mode of the playing song and of every later one here.
    pub(crate) fn set_music_gain(
        &mut self,
        gain: MusicGain,
    ) -> Result<(), PlaybackError> {
        if !self.snapshot.target.is_audio_only() {
            return Err(unsupported_mpv_extension(
                "ReplayGain only changes with the next recording here.",
            ));
        }
        self.submit_music_gain(gain)?;
        self.gain = SessionGain {
            mode: gain,
            chosen: true,
        };
        Ok(())
    }

    /// Goes before the load of `source` in mpv's ordered command queue.
    pub(super) fn prepare_music_gain(
        &mut self,
        source: &PlaybackSource,
    ) -> Result<(), PlaybackError> {
        if !self.gain.chosen {
            self.gain.mode = source.music_gain;
        }
        self.submit_music_gain(self.gain.mode)
    }

    /// Without a choice made here, a song with another mode needs its own load.
    pub(super) fn gain_admits(&self, source: &PlaybackSource) -> bool {
        !self.snapshot.target.is_audio_only()
            || self.gain.chosen
            || self.gain.mode == source.music_gain
    }

    fn submit_music_gain(
        &mut self,
        gain: MusicGain,
    ) -> Result<(), PlaybackError> {
        self.submit_property(
            "replaygain",
            MpvNode::String(mode_name(gain).into()),
            "set ReplayGain",
        )?;
        Ok(())
    }
}
