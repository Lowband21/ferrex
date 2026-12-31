//! Keeps a film going when mpv cannot: it notices what goes wrong, has the
//! server asked, and loads what the server offers in its place. Until nothing
//! helps, the viewer only sees that the film waits.
//!
//! It also offers the subtitles that mpv does not find in what it plays: files
//! that the server hands out, and pictures that only the server can draw.

use std::time::Instant;

use ferrex_client_core::playback::{
    FilmLoading, FilmStart, FilmSubtitle, FilmSubtitleChoice,
    FilmSubtitleSource, FilmTrouble,
};
use tokio::task::AbortHandle;

use super::*;
use crate::film::{
    Doubt, OpenFilm, Settling, Verdict, languages, milliseconds,
};

#[cfg(test)]
mod tests;

/// How early a film may end. What files say about their length is not exact.
const REST: Duration = Duration::from_secs(10);
/// How long nothing may move before the server is looked at, and how often.
const WAIT: Duration = Duration::from_secs(4);
/// How long nothing may move before the film is opened again.
const STUCK: Duration = Duration::from_secs(30);
const SECOND: Duration = Duration::from_secs(1);
/// How far the picture of a fast enough computer stays behind the sound at
/// most, in seconds. mpv drops pictures to catch up long before that.
const LATE: f64 = 0.5;

/// For the viewer who chose subtitles that only the server can draw.
const UNCHANGED: &str = "The server could not change the subtitles.";
const ABSENT: &str = "The server cannot show these subtitles right now.";
/// For the viewer who chose another quality.
const NO_OTHER: &str = "The server could not change the quality.";
/// For the viewer who picked another source.
const NO_SOURCE: &str = "The server could not change the source.";

/// What the viewer chose by hand. The inner absence is to see no subtitles.
type Chosen = Option<Option<TrackId>>;

/// The film that mpv plays, or that is about to go on.
pub(super) struct Playing {
    source: PlaybackSource,
    film: OpenFilm,
    /// It has played before, in this form or in another.
    again: bool,
    stage: Stage,
    /// Where the viewer is, or wants to be.
    position: Duration,
    /// They went there after mpv was told where to begin.
    sought: bool,
    /// mpv has ended it, and the viewer does not know.
    interrupted: bool,
    /// Whether it is to wait for the viewer once it goes on.
    paused: bool,
    watch: Watch,
    doubt: Option<InDoubt>,
    next: Option<Box<PlaybackSource>>,
    waking: Option<AbortHandle>,
    subtitles: Vec<Beside>,
    /// The one of them to show once mpv has it.
    wanted: Option<TrackId>,
    /// The number that each of mpv's tracks has in the file, once mpv has
    /// said what there is. A stream has other numbers.
    numbers: Option<HashMap<TrackId, u32>>,
    /// The subtitles on the screen.
    shown: Option<TrackId>,
    /// While the viewer waits for the subtitles they chose: the choice before.
    before: Option<Chosen>,
}

/// How far mpv has come with a film.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// It has yet to begin with it. What it plays until then is something else.
    Replacing,
    /// It opens the film, and cannot look for a place in it yet.
    Opening,
    Open,
}

struct InDoubt {
    doubt: Doubt,
    settling: Settling,
    /// What mpv said, if that is what is in doubt.
    withheld: Option<PlaybackEvent>,
}

impl InDoubt {
    /// Whether how the film loads still matters. A slow connection shows only
    /// in what comes, so there is no need to ask whether anything does. While
    /// it is measured, what mpv gets is a part of what it carries.
    fn leaves_loading(&self) -> bool {
        match self.doubt {
            Doubt::Waiting => self.withheld.is_none(),
            Doubt::Unmeasured { .. } => true,
            _ => false,
        }
    }
}

/// Counts what mpv gets from the server.
#[derive(Debug, Default)]
pub(super) struct Received {
    bytes: u64,
    /// When mpv last said how many bytes come in a second. It looks about once
    /// a second, but never in the middle of a picture, and says the average of
    /// that look and the one before.
    said: Option<(Instant, u64)>,
    /// How many came in a second before its last look.
    speed: u64,
    told: u64,
}

impl Received {
    /// Until mpv looks again, more is likely to have come. Not for long: the
    /// server may have stopped.
    const LIKELY: Duration = Duration::from_secs(2);

    pub(super) fn note(&mut self, now: Instant, rate: u64) {
        let exact = (2 * rate).saturating_sub(self.speed);
        let speed = match self.said {
            Some((_, last)) if last == rate => return,
            // Nobody knows how long that took.
            None => exact,
            Some((since, _)) => {
                let time = now - since;
                // A look that nobody saw would make this too much and too
                // little by turns for ever. Half of that is gone each time.
                let speed = if time > Self::LIKELY {
                    exact
                } else {
                    (exact + rate) / 2
                };
                // When it came slower than was likely, what follows counts
                // again after no more than a second.
                let ahead = self.told.saturating_sub(speed);
                self.bytes = ahead.max(self.bytes + came(speed, time));
                speed
            }
        };
        (self.said, self.speed) = (Some((now, rate)), speed);
    }

    fn bytes(&mut self, now: Instant) -> Option<u64> {
        let (since, _) = self.said?;
        let more = came(self.speed, (now - since).min(Self::LIKELY));
        self.told = self.told.max(self.bytes + more);
        Some(self.told)
    }
}

fn came(speed: u64, time: Duration) -> u64 {
    (speed as f64 * time.as_secs_f64()).round() as u64
}

/// Subtitles that are not in what mpv plays.
struct Beside {
    id: TrackId,
    subtitle: FilmSubtitle,
    /// Where mpv loads them from. The server draws those that have none.
    address: Option<String>,
    asked: Option<MpvRequestId>,
    failed: bool,
}

/// What mpv's list of tracks says beyond the catalog.
#[derive(Debug, Default)]
pub(super) struct Listing {
    /// Whether the film has moving pictures, shown or not.
    picture: bool,
    sounds: Vec<Listed>,
    subtitles: Vec<Listed>,
}

#[derive(Debug)]
struct Listed {
    id: i64,
    /// Its number in what mpv plays, unless it comes from elsewhere.
    number: Option<u32>,
    title: Option<String>,
    /// Where it comes from.
    address: Option<String>,
}

impl Listing {
    pub(super) fn new(tracks: Option<&MpvNode>) -> Self {
        let mut listing = Self::default();
        let Some(MpvNode::Array(tracks)) = tracks else {
            return listing;
        };
        for track in tracks.iter().filter_map(node_map) {
            let still = ["albumart", "image"];
            match map_str(track, "type") {
                Some("video") => {
                    listing.picture |= !still
                        .iter()
                        .any(|key| map_bool(track, key) == Some(true));
                }
                Some("audio") => listing.sounds.extend(Listed::new(track)),
                Some("sub") => listing.subtitles.extend(Listed::new(track)),
                _ => {}
            }
        }
        listing
    }

    /// The number in the file of each of these tracks, as far as it is known.
    fn numbers(
        &self,
        (sounds, subtitles): (&HashMap<TrackId, i64>, &HashMap<TrackId, i64>),
        start: &FilmStart,
    ) -> HashMap<TrackId, u32> {
        let named = |title: &String| {
            let mut named = start
                .soundtracks
                .iter()
                .filter(|one| one.name.as_ref() == Some(title));
            let first = named.next()?;
            named.next().is_none().then_some(first.track)
        };
        let number = |listed: &Listed| match start.stream {
            // Only the name of a stream's soundtrack tells which one it is.
            Some(_) => listed.title.as_ref().and_then(named),
            None => listed.number,
        };
        let sounds = sounds.iter().zip(std::iter::repeat(&self.sounds));
        let subtitles =
            subtitles.iter().zip(std::iter::repeat(&self.subtitles));
        sounds
            .chain(subtitles)
            .filter_map(|((id, native), listed)| {
                let one = listed.iter().find(|one| one.id == *native)?;
                Some((id.clone(), number(one)?))
            })
            .collect()
    }
}

impl Listed {
    fn new(track: &[(String, MpvNode)]) -> Option<Self> {
        let address = map_owned_string(track, "external-filename");
        let number = map_i64(track, "ff-index");
        Some(Self {
            id: map_i64(track, "id")?,
            number: number
                .filter(|_| address.is_none())
                .and_then(|number| u32::try_from(number).ok()),
            title: map_owned_string(track, "title"),
            address,
        })
    }
}

impl Playing {
    /// `before` is what mpv was to play until now.
    pub(super) fn new(
        source: &PlaybackSource,
        position: Duration,
        before: Option<Self>,
    ) -> Option<Self> {
        let film = source.film()?;
        let mut files = 0;
        let beside = film.start().subtitles.iter().filter_map(|subtitle| {
            let id = match &subtitle.choice {
                FilmSubtitleChoice::Off => return None,
                FilmSubtitleChoice::Track(number) => {
                    TrackId::new(format!("film:track:{number}"))
                }
                // Its name tells which film this is.
                FilmSubtitleChoice::File(_) => {
                    files += 1;
                    TrackId::new(format!("film:file:{files}"))
                }
            };
            let address = match &subtitle.source {
                FilmSubtitleSource::Player { .. } => return None,
                FilmSubtitleSource::File { address, .. } => {
                    Some(film.address(address)?.into())
                }
                FilmSubtitleSource::Server => None,
            };
            Some(Beside {
                id,
                subtitle: subtitle.clone(),
                address,
                asked: None,
                failed: false,
            })
        });
        let before = before.filter(|one| one.film.goes_on_as(film));
        let again = before.is_some();
        // Nobody waits for the subtitles of another file.
        let before = before.filter(|one| one.film.has_file_of(film));
        Some(Self {
            again,
            stage: Stage::Replacing,
            position,
            sought: false,
            interrupted: false,
            paused: false,
            watch: Watch::default(),
            doubt: None,
            next: None,
            waking: None,
            subtitles: beside.collect(),
            wanted: None,
            numbers: None,
            shown: None,
            before: before.and_then(|one| one.before),
            film: film.clone(),
            source: source.clone(),
        })
    }

    /// The subtitles that are in the picture.
    fn drawn(&self) -> Option<&Beside> {
        let drawn = self.film.start().drawn.as_ref()?;
        self.subtitles
            .iter()
            .find(|one| one.subtitle.choice == *drawn)
    }

    /// What the server calls these subtitles. None if it does not know them.
    fn choice(&self, id: Option<&TrackId>) -> Option<FilmSubtitleChoice> {
        let Some(id) = id else {
            return Some(FilmSubtitleChoice::Off);
        };
        if let Some(one) = self.subtitles.iter().find(|one| one.id == *id) {
            return Some(one.subtitle.choice.clone());
        }
        let number = *self.numbers.as_ref()?.get(id)?;
        let choice = FilmSubtitleChoice::Track(number);
        let mut named = self.film.start().subtitles.iter();
        named.any(|one| one.choice == choice).then_some(choice)
    }

    /// The subtitles that the server calls this, as they are here now.
    fn chosen(&self, choice: &FilmSubtitleChoice) -> Chosen {
        let mut beside = self.subtitles.iter();
        let beside = beside.find(|one| one.subtitle.choice == *choice);
        match (choice, beside) {
            (FilmSubtitleChoice::Off, _) => Some(None),
            (_, Some(beside)) => Some(Some(beside.id.clone())),
            (FilmSubtitleChoice::Track(number), None) => {
                self.numbered(*number).map(Some)
            }
            (FilmSubtitleChoice::File(_), None) => None,
        }
    }

    /// The track that has this number in the file.
    fn numbered(&self, number: u32) -> Option<TrackId> {
        let mut numbers = self.numbers.iter().flatten();
        let found = numbers.find(|(_, one)| **one == number);
        found.map(|(id, _)| id.clone())
    }

    fn asks_for_subtitles(&self) -> bool {
        let doubt = self.doubt.as_ref();
        doubt.is_some_and(|one| one.doubt == Doubt::Subtitles)
    }

    fn is_near_its_end(&self, duration: Option<Duration>) -> bool {
        duration.is_none_or(|duration| {
            duration.saturating_sub(self.position) <= REST
        })
    }

    fn waits(&self) -> PlaybackEvent {
        PlaybackEvent::StateChanged(if self.paused {
            PlaybackState::Paused
        } else {
            PlaybackState::Buffering
        })
    }
}

impl InDoubt {
    /// Whether playback cannot go on without an answer.
    fn stops(&self) -> bool {
        matches!(
            self.doubt,
            Doubt::Short | Doubt::Failed | Doubt::Waiting | Doubt::Stuck
        )
    }
}

impl Beside {
    fn track(&self, chosen: bool) -> SubtitleTrack {
        let language = self.subtitle.language.clone();
        let title = self.subtitle.title.clone();
        let title = title
            // The server's name for a track without one.
            .filter(|title| Some(title) != language.as_ref())
            .or_else(|| {
                let commentary = self.subtitle.commentary;
                commentary.then(|| "Commentary".into())
            })
            .or_else(|| match &self.subtitle.choice {
                FilmSubtitleChoice::File(name) if language.is_none() => {
                    Some(name.clone())
                }
                _ => None,
            });
        SubtitleTrack {
            hearing_impaired: self.subtitle.hearing_impaired,
            // Not for the automatic choice, unless they are on their way.
            playable: chosen || self.address.is_some() && !self.failed,
            id: self.id.clone(),
            title,
            language,
            codec: None,
            kind: match self.address {
                Some(_) => SubtitleKind::Text,
                None => SubtitleKind::Bitmap,
            },
            is_default: self.subtitle.is_default,
            is_forced: self.subtitle.forced,
            is_external: self.address.is_some(),
        }
    }
}

impl MpvPlaybackAdapter {
    /// The launch source can describe a different delivery after a quality
    /// or subtitle change. Clip the accepted form of the very same film.
    pub(crate) fn scene_source(
        &self,
        selected: &PlaybackSource,
        session: uuid::Uuid,
        target_ms: u64,
        end_ms: u64,
    ) -> Option<PlaybackSource> {
        if !self.cue_position_ready() {
            return None;
        }
        let current = match &self.playing {
            Some(playing) if playing.film.goes_on_as(selected.film()?) => {
                &playing.source
            }
            Some(_) => return None,
            None => selected,
        };
        current.scene_source(session, target_ms, end_ms)
    }

    pub(crate) fn can_park_film(&self) -> bool {
        self.playing.as_ref().is_none_or(|playing| {
            !playing.interrupted
                && playing.next.is_none()
                && playing.doubt.is_none()
        })
    }

    /// What the viewer gets to know of an event.
    pub(super) fn film_event(
        &mut self,
        event: PlaybackEvent,
    ) -> Option<PlaybackEvent> {
        let event = match event {
            PlaybackEvent::TracksChanged(tracks)
                if !self.film_interrupted() =>
            {
                PlaybackEvent::TracksChanged(self.film_tracks(tracks))
            }
            event => event,
        };
        let Some(playing) = &mut self.playing else {
            return Some(event);
        };
        if self.companion_start.is_some() {
            // Whoever starts it from elsewhere learns how that went.
            return Some(event);
        }
        match event {
            PlaybackEvent::Error(PlaybackError {
                kind: PlaybackErrorKind::UnsupportedMedia,
                // No sound or picture comes out of this computer.
                code: Some(-15 | -14),
                ..
            }) => Some(event),
            PlaybackEvent::Error(PlaybackError {
                kind: PlaybackErrorKind::UnsupportedMedia,
                ..
            }) => self.interrupt_film(Doubt::Failed, event),
            PlaybackEvent::Ended(EndReason::Eof)
                if !playing.is_near_its_end(self.snapshot.duration) =>
            {
                self.interrupt_film(Doubt::Short, event)
            }
            PlaybackEvent::StateChanged(_)
            | PlaybackEvent::PositionChanged(_)
            | PlaybackEvent::SeekCompleted { .. }
            | PlaybackEvent::DurationChanged(_)
            | PlaybackEvent::BufferChanged(_)
            | PlaybackEvent::TracksChanged(_)
            | PlaybackEvent::ChaptersChanged(_)
            | PlaybackEvent::ChapterChanged(_)
            | PlaybackEvent::EditionsChanged(_)
            | PlaybackEvent::EditionChanged(_)
            | PlaybackEvent::VideoParametersChanged(_)
                if playing.interrupted =>
            {
                None
            }
            // It is as long as before.
            PlaybackEvent::DurationChanged(None) if playing.again => None,
            // mpv is held until its tracks are chosen.
            PlaybackEvent::StateChanged(PlaybackState::Paused)
                if playing.again
                    && self.automatic_release_pause == Some(false) =>
            {
                Some(PlaybackEvent::StateChanged(PlaybackState::Buffering))
            }
            // mpv has yet to hear where the viewer went.
            PlaybackEvent::PositionChanged(_) if playing.sought => None,
            PlaybackEvent::PositionChanged(position) => {
                if playing.stage != Stage::Replacing && !self.mapper.seeking {
                    playing.position = position;
                }
                Some(event)
            }
            PlaybackEvent::SeekCompleted { position } => {
                playing.position = position;
                Some(event)
            }
            event => Some(event),
        }
    }

    /// A replacement can absorb an in-flight seek into its starting offset.
    /// The new load itself only proves that a different source was requested.
    pub(super) fn begin_film_reload(&mut self) {
        self.snapshot.film_reload = None;
        if self.playing.as_ref().is_some_and(|p| p.again)
            && let Some(start) = self.snapshot.last_sequence
        {
            self.snapshot.film_reload =
                Some(crate::contract::FilmReload::Pending(start));
            self.snapshot.last_position_sequence = None;
            self.snapshot.native_sample = None;
        }
    }

    pub(super) fn confirm_film_reload(&mut self) {
        use crate::contract::FilmReload;
        let Some(FilmReload::Pending(start)) = self.snapshot.film_reload else {
            return;
        };
        let Some((first, since)) = self.mapper.first_restart else {
            return;
        };
        if first <= start
            || self.mapper.seeking
            || self.absolute_seeks.active.is_some()
            || !self.playing.as_ref().is_some_and(|p| {
                p.stage == Stage::Open && !p.sought && !p.interrupted
            })
        {
            return;
        }
        // A paused replacement can report its new frame only in the explicit
        // time-pos reply, without another property change for that frame.
        if self
            .snapshot
            .last_position_sequence
            .is_none_or(|s| s < first)
            && let Some(sample) = &self.snapshot.native_sample
            && sample.requested_at >= since
        {
            self.record(PlaybackEvent::PositionChanged(sample.position));
        }
        if self
            .snapshot
            .last_position_sequence
            .is_some_and(|s| s >= first)
        {
            self.snapshot.film_reload = Some(FilmReload::Confirmed(start));
        }
    }

    /// Whether this is only about what the film takes the place of.
    pub(super) fn film_replaces(&self, event: &MpvEvent) -> bool {
        let playing = self.playing.as_ref();
        playing.is_some_and(|playing| playing.stage == Stage::Replacing)
            && matches!(
                event,
                MpvEvent::EndFile(end) if !matches!(
                    end.reason,
                    MpvEndFileReason::Quit | MpvEndFileReason::Unknown(_)
                )
            )
    }

    pub(super) fn film_begins(&mut self) {
        if let Some(playing) = &mut self.playing {
            playing.stage = Stage::Opening;
        }
    }

    /// Makes up for what the viewer did while mpv could not follow.
    pub(super) fn film_opened(&mut self) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        playing.stage = Stage::Open;
        let position = playing.position;
        if std::mem::take(&mut playing.sought)
            && let Err(error) = self.queue_seek(SeekTarget::Absolute(position))
        {
            log::warn!("{error}");
        }
        if let Some(playing) = &mut self.playing
            && let Some(doubt) = playing.film.outdated()
        {
            if doubt == Doubt::Subtitles {
                playing.before.get_or_insert_default();
            }
            self.doubt_film(doubt, None);
        }
    }

    /// Whether mpv can look for a place in what it plays.
    pub(super) fn film_takes_seeks(&self) -> bool {
        let playing = self.playing.as_ref();
        playing.is_none_or(|playing| playing.stage == Stage::Open)
    }

    /// Whether subtitles are a matter for the server now.
    pub(super) fn film_draws_subtitles(&self) -> bool {
        self.playing.as_ref().is_some_and(|playing| {
            playing.drawn().is_some() || playing.asks_for_subtitles()
        })
    }

    /// Whether mpv has nothing to do commands to.
    pub(super) fn film_interrupted(&self) -> bool {
        self.playing
            .as_ref()
            .is_some_and(|playing| playing.interrupted)
    }

    pub(super) fn film_sought(&mut self, position: Duration) {
        if let Some(playing) = &mut self.playing {
            playing.position = position;
        }
    }

    /// Does what a command means to the film. Returns what mpv has to do.
    pub(super) fn film_command(
        &mut self,
        command: PlaybackCommand,
    ) -> Option<PlaybackCommand> {
        let Some(playing) = &mut self.playing else {
            return Some(command);
        };
        let position = match &command {
            PlaybackCommand::Load(_) | PlaybackCommand::Shutdown => {
                self.playing = None;
                return Some(command);
            }
            PlaybackCommand::Stop => {
                let interrupted = playing.interrupted;
                self.playing = None;
                if interrupted {
                    self.publish(PlaybackEvent::Ended(EndReason::Stopped));
                    return None;
                }
                return Some(command);
            }
            PlaybackCommand::SetPaused(paused) => {
                let held =
                    playing.again && self.automatic_release_pause.is_some();
                if !playing.interrupted && !held {
                    return Some(command);
                }
                playing.paused = *paused;
                let event = playing.waits();
                self.publish(event);
                return None;
            }
            PlaybackCommand::SelectAudio(id) if playing.interrupted => {
                let mut tracks = self.snapshot.tracks.clone();
                tracks.selected_audio = Some(id.clone());
                self.automatic_tracks.manual_audio(id.clone());
                self.publish(PlaybackEvent::TracksChanged(tracks));
                return None;
            }
            PlaybackCommand::SelectSubtitle(_) => {
                return self.choose_film_subtitles(command);
            }
            PlaybackCommand::ChooseQuality(quality) => {
                // An interrupted film comes in it as soon as it goes on.
                if playing.film.choose_quality(*quality) && !playing.interrupted
                {
                    self.doubt_film(Doubt::Quality, None);
                }
                return None;
            }
            PlaybackCommand::PickSource(file) => {
                let awaited = playing.doubt.as_ref().map(|one| &one.doubt);
                // The last pick counts, even if it goes back to what plays.
                let other = match awaited {
                    Some(Doubt::Source(awaited)) => awaited != file,
                    _ => !playing.film.plays(file),
                };
                // An interrupted film comes from it as soon as it goes on.
                if other && playing.film.pick(file) && !playing.interrupted {
                    self.doubt_film(Doubt::Source(file.clone()), None);
                }
                return None;
            }
            PlaybackCommand::WatchTogether => {
                if !playing.interrupted {
                    self.doubt_film(Doubt::Together, None);
                }
                return None;
            }
            PlaybackCommand::SeekAbsolute(position) => *position,
            PlaybackCommand::SeekRelative(delta) => {
                let seconds =
                    playing.position.as_secs_f64() + delta.as_seconds_f64();
                duration_from_seconds(seconds.max(0.0))
                    .unwrap_or(playing.position)
            }
            PlaybackCommand::SelectChapter(id) => {
                let mut chapters = self.snapshot.chapters.iter();
                let chapter = chapters.find(|chapter| chapter.id == *id);
                let Some(chapter) = chapter else {
                    return Some(command);
                };
                chapter.start
            }
            _ => return Some(command),
        };
        playing.position = match self.snapshot.duration {
            Some(duration) => position.min(duration),
            None => position,
        };
        if !playing.interrupted && playing.stage == Stage::Open {
            return Some(command);
        }
        playing.sought = true;
        let position = playing.position;
        self.publish(PlaybackEvent::SeekPreviewed { position });
        None
    }

    fn choose_film_subtitles(
        &mut self,
        command: PlaybackCommand,
    ) -> Option<PlaybackCommand> {
        let PlaybackCommand::SelectSubtitle(id) = &command else {
            return Some(command);
        };
        let native = id
            .as_ref()
            .is_none_or(|id| self.mapper.subtitle_ids.contains_key(id));
        let Some(playing) = &mut self.playing else {
            return Some(command);
        };
        let mut subtitles = playing.subtitles.iter_mut();
        let beside = subtitles.find(|one| Some(&one.id) == id.as_ref());
        if !native && beside.is_none() && !playing.interrupted {
            return Some(command);
        }
        if let Some(beside) = beside {
            // It may work this time.
            beside.failed = false;
        }
        playing.wanted = None;
        // An earlier choice is void, and so is what the server makes of it.
        playing.doubt.take_if(|one| one.doubt == Doubt::Subtitles);
        let asks = playing.film.choose(playing.choice(id.as_ref()));
        let mpv_can = native && !asks && playing.drawn().is_none();
        let before = self.automatic_tracks.manual_subtitle(id.clone());
        playing.before.get_or_insert(before);
        let id = id.clone();
        // Otherwise the next form of the film comes with them.
        let now = !playing.interrupted;
        if now && asks {
            self.doubt_film(Doubt::Subtitles, None);
        } else if now && !mpv_can {
            self.fetch_film_subtitles(id.as_ref());
        }
        self.show_film_tracks();
        (now && mpv_can).then_some(command)
    }

    /// There are no such subtitles, whoever chose them. If the viewer waits
    /// for them, it is again as it was before.
    fn film_subtitles_refused(&mut self, message: String) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        if let Some(before) = playing.before.take() {
            self.automatic_tracks.restore_subtitle(before);
        }
        self.publish(PlaybackEvent::Notice(message));
        self.show_film_tracks();
    }

    /// Has mpv load the subtitles, if they are ones it does not have. Returns
    /// whether the selection is out of mpv's hands for now.
    pub(super) fn fetch_film_subtitles(
        &mut self,
        id: Option<&TrackId>,
    ) -> bool {
        let Some(playing) = &mut self.playing else {
            return false;
        };
        if playing.drawn().is_some() {
            return true;
        }
        let Some(id) = id else {
            return false;
        };
        if self.mapper.subtitle_ids.contains_key(id) {
            return false;
        }
        let mut subtitles = playing.subtitles.iter_mut();
        let Some(beside) = subtitles.find(|one| one.id == *id) else {
            return false;
        };
        let Some(address) = beside.address.clone() else {
            return true;
        };
        if beside.failed {
            return true;
        }
        playing.wanted = Some(id.clone());
        if beside.asked.is_some() {
            return true;
        }
        let address = address.as_str();
        let remembered = self.redactor.remember_local_values([address]);
        let request = remembered.and_then(|()| {
            // Without a title mpv logs and shows the name of the file.
            let arguments = ["sub-add", address, "auto", "Subtitles"];
            let request = self.worker()?.command_async(arguments);
            self.track_request(request, PendingAction::FilmSubtitles)
        });
        match request {
            Ok(request) => self.set_film_subtitles_asked(id, request),
            Err(error) => {
                log::warn!("Could not load subtitles: {error}");
                self.film_subtitles_failed(id);
            }
        }
        true
    }

    fn set_film_subtitles_asked(
        &mut self,
        id: &TrackId,
        request: MpvRequestId,
    ) {
        let playing = self.playing.iter_mut();
        let mut subtitles = playing.flat_map(|playing| &mut playing.subtitles);
        if let Some(beside) = subtitles.find(|one| one.id == *id) {
            beside.asked = Some(request);
        }
    }

    pub(super) fn film_subtitles_fetched(&mut self, reply: &MpvAsyncReply) {
        let playing = self.playing.iter();
        let mut subtitles = playing.flat_map(|playing| &playing.subtitles);
        let beside = subtitles.find(|one| one.asked == Some(reply.id));
        let (Some(beside), Err(error)) = (beside, &reply.result) else {
            return;
        };
        log::warn!("mpv could not load subtitles: {}", error.description);
        let id = beside.id.clone();
        self.film_subtitles_failed(&id);
    }

    fn film_subtitles_failed(&mut self, id: &TrackId) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        let subtitles = &mut playing.subtitles;
        if let Some(beside) = subtitles.iter_mut().find(|one| one.id == *id) {
            beside.failed = true;
            beside.asked = None;
        }
        if playing.wanted.take_if(|wanted| wanted == id).is_some() {
            let message = "These subtitles could not be loaded.";
            self.film_subtitles_refused(message.into());
        } else {
            self.show_film_tracks();
        }
    }

    fn show_film_tracks(&mut self) {
        let tracks = self.real_tracks();
        let tracks = self.film_tracks(tracks);
        self.publish(PlaybackEvent::TracksChanged(tracks));
    }

    /// The tracks as the viewer knows them, but with the subtitles that are on
    /// the screen in place of those that they wait for.
    pub(super) fn real_tracks(&self) -> TrackCatalog {
        let mut tracks = self.snapshot.tracks.clone();
        if let Some(playing) = &self.playing {
            tracks.selected_subtitle = playing.shown.clone();
        }
        tracks
    }

    /// mpv's tracks and those that the server has besides.
    fn film_tracks(&mut self, mut tracks: TrackCatalog) -> TrackCatalog {
        let Some(playing) = &mut self.playing else {
            return tracks;
        };
        if playing.stage == Stage::Replacing {
            // These are not its own.
            return TrackCatalog::default();
        }
        let listing = &self.mapper.listing;
        if !listing.picture && tracks.audio.is_empty() {
            // The film is not open yet.
            return tracks;
        }
        let stream = playing.film.start().stream.is_some();
        if playing.numbers.is_none() {
            let ids = (&self.mapper.audio_ids, &self.mapper.subtitle_ids);
            playing.numbers = Some(listing.numbers(ids, playing.film.start()));
            // What the viewer chose has another name in each form of the film.
            let (sound, subtitles) = playing.film.chosen();
            if let Some(id) = sound.and_then(|one| playing.numbered(one)) {
                self.automatic_tracks.manual_audio(id);
            }
            if let Some(choice) = subtitles {
                let here = playing.chosen(&choice);
                if here.is_none() {
                    // No use in waiting for them.
                    playing.before = None;
                }
                // The next form of the film may have them again.
                let missing = || Some(TrackId::new("film:missing"));
                let id = here.unwrap_or_else(missing);
                self.automatic_tracks.manual_subtitle(id);
            }
        }
        let original = |id: &TrackId| {
            let number = playing.numbers.as_ref()?.get(id)?;
            playing
                .film
                .start()
                .soundtracks
                .iter()
                .find(|s| s.track == *number)
        };
        // An HLS rendition can carry a different default from the source.
        let has_default = tracks.audio.iter().any(|t| {
            t.playable && original(&t.id).is_some_and(|s| s.is_default)
        });
        for track in &mut tracks.audio {
            let source = original(&track.id);
            if has_default {
                track.is_default = source.is_some_and(|s| s.is_default);
            }
            if let Some(source) = source {
                track.role =
                    ferrex_presentation::track_selection::source_audio_role(
                        track.role,
                        source.title.as_deref(),
                        source.commentary,
                        source.visual_impaired,
                        source.matches_default,
                    );
                track.language =
                    track.language.take().or_else(|| source.language.clone());
                track.channels = track.channels.or(source.channels);
            }
            if stream {
                // The server's name for a track without one.
                track
                    .title
                    .take_if(|title| Some(&*title) == track.language.as_ref());
            }
        }
        let drawn = playing.drawn().map(|one| one.id.clone());
        let (_, chosen) = self.automatic_tracks.chosen();
        let chosen = chosen.flatten().cloned();
        let ids = &mut self.mapper.subtitle_ids;
        for beside in &playing.subtitles {
            let loaded = listing.subtitles.iter().find(|one| {
                one.address.is_some() && one.address == beside.address
            });
            // mpv knows them by the name of the file alone.
            let known = loaded.and_then(|loaded| {
                let mut known = ids.iter().filter(|(_, id)| **id == loaded.id);
                known.next().map(|(known, _)| known.clone())
            });
            if let (Some(loaded), Some(known)) = (loaded, known) {
                ids.remove(&known);
                ids.insert(beside.id.clone(), loaded.id);
                tracks.subtitles.retain(|track| track.id != known);
                if tracks.selected_subtitle.as_ref() == Some(&known) {
                    tracks.selected_subtitle = Some(beside.id.clone());
                }
            }
            tracks.subtitles.retain(|track| track.id != beside.id);
            let id = Some(&beside.id);
            let awaited = playing.before.is_some() && chosen.as_ref() == id;
            tracks
                .subtitles
                .push(beside.track(awaited || drawn.as_ref() == id));
        }
        if drawn.is_some() {
            tracks.selected_subtitle = drawn;
        }
        let heard = tracks.selected_audio.as_ref();
        playing.film.hears(
            heard.and_then(|id| playing.numbers.as_ref()?.get(id).copied()),
        );
        playing.shown = tracks.selected_subtitle.clone();
        if playing.shown == chosen {
            playing.before = None;
        } else if playing.before.is_some() {
            // The viewer need not hear that they are not there yet.
            tracks.selected_subtitle = chosen;
        }
        let wanted = playing.wanted.as_ref();
        if let Some(native) = wanted.and_then(|id| ids.get(id)).copied() {
            playing.wanted = None;
            let native = MpvNode::Int(native);
            if let Err(error) =
                self.submit_property("sid", native, "select film subtitles")
            {
                log::warn!("{error}");
            }
        }
        tracks
    }

    /// Has the server know, by its own names, what the viewer chose by hand.
    fn note_film_tracks(&mut self) {
        // The names in another file, which is about to play, are others.
        let playing = self.playing.as_ref();
        let Some(playing) = playing.filter(|one| one.film.is_current()) else {
            return;
        };
        let tracks = &self.snapshot.tracks;
        let (sound, subtitles) = self.automatic_tracks.chosen();
        // What came from an earlier form of the film is known already.
        if let Some(id) = sound
            && tracks.audio.iter().any(|one| one.id == *id)
        {
            let numbers = playing.numbers.as_ref();
            let number = numbers.and_then(|numbers| numbers.get(id));
            playing.film.choose_soundtrack(number.copied());
        }
        let choice = match subtitles {
            None => None,
            Some(id) => {
                let mut here = tracks.subtitles.iter();
                if id.is_some_and(|id| here.all(|one| one.id != *id)) {
                    return;
                }
                playing.choice(id)
            }
        };
        playing.film.choose(choice);
    }

    /// Withholds that mpv has ended the film until that is certain. Returns
    /// what the viewer sees instead.
    fn interrupt_film(
        &mut self,
        doubt: Doubt,
        event: PlaybackEvent,
    ) -> Option<PlaybackEvent> {
        let held = self.automatic_release_pause.take();
        self.automatic_file_loaded = None;
        let paused = held.unwrap_or(self.mapper.paused);
        let playing = self.playing.as_mut()?;
        playing.interrupted = true;
        playing.sought = false;
        playing.paused = paused;
        let waits = playing.waits();
        if playing.next.is_none() {
            self.doubt_film(doubt, Some(event));
        }
        Some(waits)
    }

    fn doubt_film(&mut self, doubt: Doubt, withheld: Option<PlaybackEvent>) {
        self.note_film_tracks();
        let Some(playing) = &mut self.playing else {
            return;
        };
        let intent = self.automatic_tracks.intent();
        let intent = intent.as_ref().or(playing.source.track_intent());
        let settling = playing.film.settle(
            playing.source.clone(),
            doubt.clone(),
            playing.position,
            languages(intent),
            self.wake.clone(),
        );
        playing.doubt = Some(InDoubt {
            doubt,
            settling,
            withheld,
        });
        // That was the answer to an earlier question.
        playing.next = None;
    }

    /// Looks after the film: how it plays, and what the server has said.
    pub(super) fn follow_film(&mut self) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        if self.companion_start.is_some() || playing.next.is_some() {
            return;
        }
        let settling = playing.doubt.as_mut().map(|one| &mut one.settling);
        if let Some(verdict) = settling.and_then(Settling::verdict) {
            if let Some(doubt) = playing.doubt.take() {
                self.settle_film(doubt, verdict);
            }
            return;
        }
        if playing.interrupted {
            return;
        }

        let now = Instant::now();
        let state = self.snapshot.state;
        let cached = self.mapper.buffer.cached_duration.unwrap_or_default();
        let still =
            playing
                .watch
                .look(now, state, (self.snapshot.position, cached));
        if matches!(still, Seen::Moves)
            && let Some(Doubt::Waiting | Doubt::Stuck) =
                playing.doubt.as_ref().map(|one| &one.doubt)
        {
            // mpv has got on by itself.
            playing.doubt = None;
            playing.film.went_on();
        }
        let waits = is_waiting(state);
        if waits
            && playing.doubt.is_none()
            && playing.waking.as_ref().is_none_or(AbortHandle::is_finished)
        {
            // Nothing else may come from an mpv that waits.
            let wake = self.wake.clone();
            playing.waking = Some(playing.film.wake_later(SECOND, wake));
        }
        let doubt = match still {
            Seen::Doubt(doubt) => Some(doubt),
            // Each of these is said only once.
            _ if playing.doubt.is_none()
                && playing.watch.is_due(now, state) =>
            {
                let sample = self.sample_film();
                let playing = self.playing.as_mut();
                playing.and_then(|playing| playing.watch.sample(sample))
            }
            _ => None,
        };
        let slow = self.film_loads(now);
        let sure = self.playing.as_ref().is_some_and(|one| one.doubt.is_none());
        if let Some(doubt) = slow.or(doubt.filter(|_| sure)) {
            self.doubt_film(doubt, None);
        }
    }

    /// Whether the connection carries the film, looked at once a second.
    fn film_loads(&mut self, now: Instant) -> Option<Doubt> {
        let state = self.snapshot.state;
        let waiting = is_waiting(state);
        let playing = self.playing.as_mut()?;
        let last = playing.watch.loads;
        let early = last
            .is_some_and(|last| now.saturating_duration_since(last) < SECOND);
        if early
            || playing
                .doubt
                .as_ref()
                .is_some_and(|one| !one.leaves_loading())
            || !waiting && state != PlaybackState::Playing
        {
            return None;
        }
        playing.watch.loads = Some(now);
        playing
            .film
            .carries(self.mapper.input_rate.unwrap_or_default());
        let ahead = self.mapper.buffer.cached_duration.unwrap_or_default();
        let loading = FilmLoading {
            waiting,
            position_ms: milliseconds(playing.position),
            loaded_ms: Some(milliseconds(playing.position + ahead)),
            received: self.mapper.received.bytes(now),
            pace: Some((self.snapshot.speed * 100.0).round() as u32),
        };
        playing.film.loads(now, loading)
    }

    fn settle_film(&mut self, doubt: InDoubt, verdict: Verdict) {
        let stops = doubt.stops();
        let event = match (verdict, doubt.withheld) {
            (Verdict::Play(source), _) => {
                let film = source.film();
                let lacks = film.is_some_and(OpenFilm::lacks_subtitles);
                if let Some(playing) = &mut self.playing {
                    playing.next = Some(source);
                }
                if lacks {
                    self.film_subtitles_refused(ABSENT.into());
                }
                // Whoever polls the adapter alone does not load it.
                let _ = self.wake.try_send(());
                return;
            }
            (Verdict::Stands, Some(event)) => {
                if let Some(playing) = &mut self.playing
                    && std::mem::take(&mut playing.sought)
                {
                    // It was over, but the viewer went back meanwhile.
                    self.doubt_film(doubt.doubt, Some(event));
                    return;
                }
                event
            }
            (Verdict::GiveUp(Some(message)), _)
                if stops || matches!(doubt.doubt, Doubt::Missing(_)) =>
            {
                let kind = PlaybackErrorKind::UnsupportedMedia;
                PlaybackEvent::Error(mpv_error(kind, message, true))
            }
            (Verdict::GiveUp(None), Some(event @ PlaybackEvent::Error(_))) => {
                event
            }
            (Verdict::GiveUp(None), _) if stops => {
                PlaybackEvent::Error(mpv_error(
                    PlaybackErrorKind::Connection,
                    "The server does not answer. Check your connection and \
                     retry.",
                    true,
                ))
            }
            // Playback goes on as it is.
            (verdict, _) => {
                let Some(playing) = &self.playing else {
                    return;
                };
                playing.film.went_on();
                // It was about those as well, unless mpv loads them.
                let awaited =
                    playing.before.is_some() && playing.wanted.is_none();
                let (subtitles, unchanged) = match doubt.doubt {
                    // Without an answer it is asked for once more.
                    Doubt::Together if verdict == Verdict::GiveUp(None) => {
                        return;
                    }
                    Doubt::Subtitles => (true, UNCHANGED),
                    Doubt::Quality | Doubt::Together if awaited => {
                        (true, UNCHANGED)
                    }
                    Doubt::Quality => (false, NO_OTHER),
                    Doubt::Source(_) => (awaited, NO_SOURCE),
                    Doubt::Together => (false, NO_SOURCE),
                    _ => return,
                };
                let said = match verdict {
                    Verdict::GiveUp(message) => message,
                    // It plays in that quality already.
                    _ if !subtitles => return,
                    _ => None,
                };
                let said = said.unwrap_or_else(|| unchanged.into());
                if subtitles {
                    self.film_subtitles_refused(said);
                } else {
                    self.publish(PlaybackEvent::Notice(said));
                }
                return;
            }
        };
        self.playing = None;
        self.publish(event);
    }

    pub(crate) fn has_film_to_load(&self) -> bool {
        self.playing
            .as_ref()
            .is_some_and(|playing| playing.next.is_some())
    }

    /// Goes on with the film in the form that the server has for it now.
    pub(crate) fn load_film(&mut self) {
        let Some((source, position)) = self.next_film() else {
            return;
        };
        log::info!("Playback at {position:?} goes on from the server's answer");
        // It begins where they were to lead, and mpv never finishes them.
        self.absolute_seeks.clear();
        self.companion_seek_requests.clear();
        self.invalidate_companion_control();
        self.redactor.replace_source(&source);
        let loaded = self
            .begin_startup_diagnostics()
            .and_then(|()| self.submit_load(&source, position));
        if let Err(error) = loaded {
            self.playing = None;
            self.publish(PlaybackEvent::Error(error));
        }
    }

    /// That form, with all that the viewer wants of it, and where they are.
    fn next_film(&mut self) -> Option<(PlaybackSource, Duration)> {
        let source = self.playing.as_mut()?.next.take()?;
        self.note_film_tracks();
        let playing = self.playing.as_ref()?;
        let paused = if playing.interrupted {
            playing.paused
        } else {
            self.automatic_release_pause.unwrap_or(self.mapper.paused)
        };
        let intent = self.automatic_tracks.intent();
        let mut intent = intent.or(playing.source.track_intent().cloned());
        let film = source.film();
        if !film.is_some_and(|film| film.has_file_of(&playing.film))
            && let Some(intent) = &mut intent
        {
            // Another file has other tracks. Only their languages count there.
            intent.local_target = None;
        }
        let mut source =
            source.with_start_paused(paused).with_track_intent(intent);
        if let Some(title) = playing.source.title() {
            source = source.with_title(title);
        }
        Some((source, playing.position))
    }

    fn sample_film(&self) -> Sample {
        let mut tracks = self.snapshot.tracks.clone();
        crate::automatic_tracks::apply_decoder_capabilities(
            &mut tracks,
            self.audio_decoders.as_ref(),
        );
        let video = self.mapper.video.as_ref();
        #[cfg(feature = "mpv-vulkan-composited")]
        let shown = self
            .compositor_lease
            .as_ref()
            .map(MpvVulkanSessionLease::shown);
        #[cfg(not(feature = "mpv-vulkan-composited"))]
        let shown = None;
        Sample {
            picture: self.mapper.listing.picture,
            size: video.and_then(|video| video.width.zip(video.height)),
            silent: !tracks.audio.is_empty()
                && tracks.audio.iter().all(|track| !track.playable),
            late: self.snapshot.speed <= 1.0
                && self.mapper.av_sync_seconds.is_some_and(|by| by >= LATE),
            shown,
        }
    }
}

fn is_waiting(state: PlaybackState) -> bool {
    matches!(
        state,
        PlaybackState::Loading
            | PlaybackState::Seeking
            | PlaybackState::Buffering
    )
}

/// Tells from how playback goes what mpv does not say.
#[derive(Debug, Default)]
struct Watch {
    still: Option<Still>,
    /// When it was last asked how the film loads.
    loads: Option<Instant>,
    sampled: Option<Instant>,
    /// How often in a row it was found playing.
    samples: u32,
    /// Which of the last ten times the picture was late, one bit for each.
    late: u16,
    shown: Option<u64>,
    /// Each is said once.
    without_picture: bool,
    without_sound: bool,
    slow: bool,
}

/// Since when nothing has moved.
#[derive(Debug)]
struct Still {
    at: (Duration, Duration),
    since: Instant,
    looked: Duration,
}

#[derive(Debug, PartialEq, Eq)]
enum Seen {
    Moves,
    Still,
    Doubt(Doubt),
}

/// How the film plays at one moment.
#[derive(Debug, Clone, Copy)]
struct Sample {
    /// The film has a picture.
    picture: bool,
    /// Its size, once mpv decodes it.
    size: Option<(u32, u32)>,
    /// mpv decodes none of its soundtracks.
    silent: bool,
    late: bool,
    /// How many pictures have come onto the screen, where that is known. None
    /// do while the window is hidden, which makes them late as well.
    shown: Option<u64>,
}

impl Watch {
    /// `at` is how far mpv has come with playing and with loading.
    fn look(
        &mut self,
        now: Instant,
        state: PlaybackState,
        at: (Duration, Duration),
    ) -> Seen {
        if !is_waiting(state) {
            self.still = None;
            return Seen::Moves;
        }
        let still = match &mut self.still {
            Some(still) if still.at == at => still,
            still => {
                *still = Some(Still {
                    at,
                    since: now,
                    looked: Duration::ZERO,
                });
                return Seen::Moves;
            }
        };
        let long = now.saturating_duration_since(still.since);
        if long < still.looked + WAIT {
            return Seen::Still;
        }
        still.looked = long;
        // Opening ends by itself, at the latest when mpv loses patience.
        let stuck = long >= STUCK && state != PlaybackState::Loading;
        Seen::Doubt(if stuck { Doubt::Stuck } else { Doubt::Waiting })
    }

    fn is_due(&mut self, now: Instant, state: PlaybackState) -> bool {
        if state != PlaybackState::Playing {
            self.samples = 0;
            self.late = 0;
            return false;
        }
        let due = self.sampled.is_none_or(|sampled| {
            now.saturating_duration_since(sampled) >= SECOND
        });
        if due {
            self.sampled = Some(now);
        }
        due
    }

    fn sample(&mut self, sample: Sample) -> Option<Doubt> {
        let visible = match (self.shown, sample.shown) {
            (Some(before), Some(now)) => now > before,
            (None, Some(_)) => false,
            (_, None) => true,
        };
        self.shown = sample.shown;
        self.samples += 1;
        let late = u16::from(sample.late && visible);
        self.late = ((self.late << 1) | late) & 0x3ff;
        if sample.silent && !self.without_sound {
            self.without_sound = true;
            return Some(Doubt::Missing(FilmTrouble::Audio));
        }
        match sample.size {
            None if sample.picture
                && self.samples >= 5
                && !self.without_picture =>
            {
                self.without_picture = true;
                Some(Doubt::Missing(FilmTrouble::Video))
            }
            Some((width, height))
                if self.late.count_ones() >= 8 && !self.slow =>
            {
                self.slow = true;
                Some(Doubt::Slow(width, height))
            }
            _ => None,
        }
    }
}
