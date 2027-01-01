//! Exercise subtitle selection, clearing and an audio codec change in one file.
use super::*;
use ferrex_player_playback::contract::PlaybackError;

pub(super) fn select(
    session: &mut PlaybackSession,
    key: Remote,
) -> Result<(), PlaybackError> {
    let list = session.refresh_tracks();
    let index = match key {
        Remote::Up => 0,
        Remote::Down => 1,
        Remote::Left => 2,
        Remote::Menu => return session.select_subtitle_track(None),
        Remote::Search => {
            if let Some(track) = list.audio.get(1) {
                return session.select_audio_track(&track.id);
            }
            return Ok(());
        }
        _ => return Ok(()),
    };
    if let Some(track) = list.subtitles.get(index) {
        session.select_subtitle_track(Some(&track.id))?;
        session.set_subtitles_enabled(true);
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Switches {
    // For each kind, wait for mpv to publish the image and for Iced to
    // upload it. The capture checks colours in the generated film, well
    // outside the player label at the lower left.
    index: usize,
    requested: Option<Instant>,
    disable: bool,
    cleared: bool,
    switched: Option<(f64, u32)>,
    complete: bool,
}

impl Switches {
    pub(super) fn complete(&self) -> bool {
        self.complete
    }

    pub(super) fn capture(&mut self, frame: &window::Screenshot) -> bool {
        if self.index >= 3 || self.requested.is_none() {
            return false;
        }
        let kind = ["text", "styled", "picture"][self.index];
        let found = frame
            .rgba
            .chunks_exact(4)
            .enumerate()
            .filter(|(offset, p)| {
                let x = offset % 1920;
                let y = offset / 1920;
                x > 595
                    && x < 1450
                    && p[3] > 190
                    && match self.index {
                        0 => y > 690 && p[0] > 190 && p[1] > 190 && p[2] > 190,
                        1 => {
                            y > 340
                                && y < 700
                                && p[0] > 180
                                && p[1] < 110
                                && p[2] < 110
                        }
                        _ => {
                            y > 300
                                && y < 700
                                && p[0] < 120
                                && p[1] > 175
                                && p[2] < 120
                        }
                    }
            })
            .count();
        if found > 100 {
            println!("CAPTION kind={kind} pixels={found}");
            self.index += 1;
            self.requested = None;
        }
        true
    }

    pub(super) fn advance(
        &mut self,
        session: &PlaybackSession,
    ) -> Result<Command> {
        let s = session.tv_status();
        let pos = s.position.unwrap_or(0.);
        let list = &session.snapshot().tracks;
        if self.complete || pos < 0.18 || !s.playing {
            return Ok(Command::Wait);
        }
        if self.index < 3 {
            if list.subtitles.len() != 3 || list.audio.len() != 2 {
                return Ok(Command::Wait);
            }
            let Some(start) = self.requested else {
                self.requested = Some(Instant::now());
                return Ok(Command::Press(
                    [Remote::Up, Remote::Down, Remote::Left][self.index],
                ));
            };
            let selected = list.selected_subtitle.as_ref()
                == Some(&list.subtitles[self.index].id);
            ensure!(
                start.elapsed() < Duration::from_secs(3),
                "Subtitle check timed out at {} selected={} shown={} count={}",
                self.index,
                selected,
                s.subtitle_visible,
                s.subtitles
            );
            if selected
                && s.subtitle_visible
                && start.elapsed() > Duration::from_millis(140)
            {
                return Ok(Command::Capture);
            }
        } else if !self.disable {
            self.disable = true;
            return Ok(Command::Press(Remote::Menu));
        } else if !self.cleared
            && !s.subtitle_visible
            && list.selected_subtitle.is_none()
        {
            println!("CAPTION cleared=1");
            self.cleared = true;
        } else if self.cleared && self.switched.is_none() && pos > 4.1 {
            self.switched = Some((pos, s.loads));
            return Ok(Command::Press(Remote::Search));
        } else if let Some((before, count)) = self.switched
            && s.loads > count
            && s.sound_seen
            && s.picture_seen
            && list.audio.len() == 2
            && list.selected_audio.as_ref() == Some(&list.audio[1].id)
        {
            println!(
                "SOUND before_ms={:.0} after_ms={:.0} loads={}",
                before * 1000.,
                pos * 1000.,
                s.loads
            );
            ensure!(
                (before - pos).abs() < 1.1,
                "Soundtrack change lost the playhead"
            );
            self.complete = true;
        }
        Ok(Command::Wait)
    }
}
