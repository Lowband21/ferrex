//! One film from opening to closing. The app asks, plays what comes back, and
//! reports what does not play.
use ferrex_client_core::{
    feature::{FeatureRequest, FeatureRequestError},
    playback::{
        FilmAnswer, FilmAudioSupport, FilmChroma, FilmDevice, FilmHdr,
        FilmLanguages, FilmPlayback, FilmPlayer, FilmRecovery, FilmScreen,
        FilmSoundtrack, FilmStart, FilmStreamSupport, FilmSubtitle,
        FilmSubtitleChoice, FilmSubtitleFormat, FilmSubtitleMode,
        FilmSubtitleSource, FilmTrouble, FilmVideoSupport,
    },
};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[uniffi::remote(Record)]
pub struct FilmDevice {
    pub players: Vec<FilmPlayer>,
    pub screen: FilmScreen,
    pub audio_channels: u16,
}

#[uniffi::remote(Record)]
pub struct FilmScreen {
    pub width: u32,
    pub height: u32,
}

#[uniffi::remote(Record)]
pub struct FilmPlayer {
    pub name: String,
    pub containers: Vec<String>,
    pub video: Vec<FilmVideoSupport>,
    pub audio: Vec<FilmAudioSupport>,
    pub subtitles: Vec<String>,
    pub subtitle_files: Vec<FilmSubtitleFormat>,
    pub hdr: Vec<FilmHdr>,
    pub tone_maps: Vec<FilmHdr>,
    pub deinterlaces: bool,
    pub stream: Option<FilmStreamSupport>,
}

#[uniffi::remote(Record)]
pub struct FilmVideoSupport {
    pub codec: String,
    pub profiles: Vec<String>,
    pub tags: Vec<String>,
    pub max_width: u32,
    pub max_height: u32,
    pub max_frame_rate: Option<f64>,
    pub max_bit_rate: Option<u64>,
    pub bit_depth: u8,
    pub chroma: Vec<FilmChroma>,
    pub dolby_vision: Vec<u8>,
}

#[uniffi::remote(Record)]
pub struct FilmAudioSupport {
    pub codec: String,
    pub max_channels: u16,
    pub passthrough: bool,
}

#[uniffi::remote(Record)]
pub struct FilmStreamSupport {
    pub video: Vec<String>,
    pub audio: Vec<String>,
    pub audio_tracks: bool,
    pub subtitles: bool,
    pub adaptive: bool,
}

#[uniffi::remote(Enum)]
pub enum FilmHdr {
    Hdr10,
    Hdr10Plus,
    Hlg,
    DolbyVision,
    Unknown,
}

#[uniffi::remote(Enum)]
pub enum FilmChroma {
    C420,
    C422,
    C444,
    Other,
}

#[uniffi::remote(Enum)]
pub enum FilmSubtitleFormat {
    Ass,
    Srt,
    WebVtt,
    Unknown,
}

#[uniffi::remote(Record)]
pub struct FilmLanguages {
    pub audio_language: Option<String>,
    pub subtitle_language: Option<String>,
    pub subtitle_mode: Option<FilmSubtitleMode>,
}

#[uniffi::remote(Enum)]
pub enum FilmSubtitleMode {
    Auto,
    On,
    Off,
}

#[uniffi::remote(Enum)]
pub enum FilmAnswer {
    Play { start: FilmStart },
    Unplayable { message: String },
    NoAnswer { away: bool },
}

#[uniffi::remote(Record)]
pub struct FilmStart {
    pub player: Option<String>,
    pub stream: Option<String>,
    pub note: Option<String>,
    pub soundtracks: Vec<FilmSoundtrack>,
    pub subtitles: Vec<FilmSubtitle>,
    pub drawn: Option<FilmSubtitleChoice>,
}

#[uniffi::remote(Record)]
pub struct FilmSoundtrack {
    pub track: u32,
    pub name: Option<String>,
    pub chosen: bool,
}

#[uniffi::remote(Record)]
pub struct FilmSubtitle {
    pub choice: FilmSubtitleChoice,
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_default: bool,
    pub forced: bool,
    pub hearing_impaired: bool,
    pub commentary: bool,
    pub source: FilmSubtitleSource,
}

#[uniffi::remote(Enum)]
pub enum FilmSubtitleChoice {
    Off,
    Track(u32),
    File(String),
}

#[uniffi::remote(Enum)]
pub enum FilmSubtitleSource {
    Player {
        name: Option<String>,
    },
    File {
        address: String,
        format: FilmSubtitleFormat,
    },
    Server,
}

#[uniffi::remote(Enum)]
pub enum FilmTrouble {
    Video,
    Audio,
    Unknown,
    Network,
    Refused {
        status: u16,
        media_error: Option<String>,
    },
}

#[uniffi::remote(Enum)]
pub enum FilmRecovery {
    Ask { after_seconds: u64 },
    GiveUp,
}

/// One film or episode, from the moment it is opened until it is closed.
#[derive(Debug, uniffi::Object)]
pub struct FilmPlaybackHandle(Mutex<FilmPlayback>);

impl FilmPlaybackHandle {
    fn film(&self) -> MutexGuard<'_, FilmPlayback> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[uniffi::export]
impl FilmPlaybackHandle {
    #[uniffi::constructor]
    pub fn new(media_id: String) -> Result<Arc<Self>, FeatureRequestError> {
        let film = FilmPlayback::new(&media_id)?;
        Ok(Arc::new(Self(Mutex::new(film))))
    }

    /// Asks how to play the film from `position_ms` on. `languages` are those
    /// the viewer chose by hand, for this film or for the one before it.
    pub fn request(
        &self,
        device: FilmDevice,
        languages: FilmLanguages,
        position_ms: u64,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.film().request(device, languages, position_ms)
    }

    /// What to play, from the server's response to the last request.
    pub fn answered(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> FilmAnswer {
        self.film().answered(status, retry_after.as_deref(), &body)
    }

    /// The same without a response: the request was lost, or took longer than
    /// the app wants to wait.
    pub fn unanswered(&self) -> FilmAnswer {
        self.film().unanswered()
    }

    /// Playback stopped at `position_ms` in `player`, by the app's own name
    /// for it.
    pub fn stopped(
        &self,
        player: String,
        trouble: FilmTrouble,
        position_ms: u64,
    ) -> FilmRecovery {
        self.film().stopped(&player, trouble, position_ms)
    }

    /// The viewer wants it tried again. Whatever went wrong may be over by now,
    /// so the next request rules nothing out.
    pub fn start_over(&self) {
        self.film().start_over();
    }

    /// The viewer chose one of the listed soundtracks, by its index in the
    /// file. Nil when they switched to a track the server did not name; its
    /// language belongs into the next request.
    pub fn choose_soundtrack(&self, track: Option<u32>) {
        self.film().choose_soundtrack(track);
    }

    /// The viewer chose one of the listed subtitles, or `Off`. Nil when they
    /// switched to a track the server did not name; its language belongs into
    /// the next request. Returns whether that takes a request.
    pub fn choose_subtitle(&self, choice: Option<FilmSubtitleChoice>) -> bool {
        self.film().choose_subtitle(choice)
    }

    /// The viewer has left: what to tell the server, which can then stop its
    /// work at once. Nothing depends on the response. Nil when there is
    /// nothing to end.
    pub fn closed(&self) -> Option<FeatureRequest> {
        self.film().closed()
    }
}
