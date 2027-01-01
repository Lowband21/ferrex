//! One film from opening to closing. The app asks, plays what comes back, and
//! reports what does not play.
use ferrex_client_core::{
    feature::{FeatureRequest, FeatureRequestError},
    playback::{
        FilmAdvice, FilmAnswer, FilmAudioSupport, FilmChroma, FilmDataLimit,
        FilmDetail, FilmDevice, FilmHdr, FilmLanguages, FilmLoading,
        FilmPlayback, FilmPlayer, FilmQuality, FilmRecovery, FilmScale,
        FilmScreen, FilmSoundtrack, FilmSource, FilmSpeed, FilmStart, FilmStep,
        FilmStreamSupport, FilmSubtitle, FilmSubtitleChoice,
        FilmSubtitleFormat, FilmSubtitleMode, FilmSubtitleSource, FilmTrouble,
        FilmVideoSupport, data_limits,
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
    #[uniffi(default = None)]
    pub frame_rate_limit: Option<u32>,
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
    #[uniffi(default = false)]
    pub prefer_audio_description: bool,
}

#[uniffi::remote(Enum)]
pub enum FilmSubtitleMode {
    Auto,
    On,
    Off,
}

#[uniffi::remote(Enum)]
pub enum FilmAnswer {
    Play { start: FilmStart, same: bool },
    Unplayable { message: String, ends: bool },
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
    #[uniffi(default = None)]
    pub connection: Option<u64>,
    #[uniffi(default = [])]
    pub details: Vec<FilmDetail>,
    #[uniffi(default = None)]
    pub starts_at_ms: Option<u64>,
}

#[uniffi::remote(Record)]
pub struct FilmSource {
    pub file: String,
    pub name: String,
    #[uniffi(default = None)]
    pub cut: Option<String>,
    pub about: String,
    #[uniffi(default = false)]
    pub plays: bool,
    #[uniffi(default = None)]
    pub trouble: Option<String>,
}

#[uniffi::remote(Record)]
pub struct FilmDetail {
    pub label: String,
    pub value: String,
}

#[uniffi::remote(Record)]
pub struct FilmSoundtrack {
    pub track: u32,
    pub name: Option<String>,
    pub chosen: bool,
    #[uniffi(default = None)]
    pub about: Option<String>,
    #[uniffi(default = None)]
    pub language: Option<String>,
    #[uniffi(default = None)]
    pub title: Option<String>,
    #[uniffi(default = false)]
    pub is_default: bool,
    #[uniffi(default = false)]
    pub commentary: bool,
    #[uniffi(default = false)]
    pub visual_impaired: bool,
    #[uniffi(default = false)]
    pub matches_default: bool,
    #[uniffi(default = None)]
    pub channels: Option<u16>,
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

#[uniffi::remote(Enum)]
pub enum FilmQuality {
    Original,
    P2160,
    P1080,
    P720,
    P480,
    Auto,
}

#[uniffi::remote(Record)]
pub struct FilmScale {
    pub steps: Vec<FilmStep>,
    pub connection: Option<FilmSpeed>,
    pub chosen: FilmQuality,
}

#[uniffi::remote(Record)]
pub struct FilmStep {
    pub quality: FilmQuality,
    pub name: String,
    pub about: Option<String>,
    pub rate: Option<String>,
    pub at: u32,
    pub plays: bool,
}

#[uniffi::remote(Record)]
pub struct FilmSpeed {
    pub rate: String,
    pub at: u32,
    pub label_at: Option<u32>,
}

#[uniffi::remote(Record)]
pub struct FilmLoading {
    pub waiting: bool,
    pub position_ms: u64,
    pub loaded_ms: Option<u64>,
    pub received: Option<u64>,
    #[uniffi(default = None)]
    pub pace: Option<u32>,
}

#[uniffi::remote(Enum)]
pub enum FilmAdvice {
    GoOn,
    Ask,
    Measure { bytes: u64, within_ms: u64 },
}

#[uniffi::remote(Record)]
pub struct FilmDataLimit {
    pub bits_per_second: u64,
    pub lines: u32,
}

/// What the viewer can allow at most where data costs money, the most first.
#[uniffi::export]
pub fn film_data_limits() -> Vec<FilmDataLimit> {
    data_limits()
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

    /// Another film, opened after this one. `now_ms` is a clock that never
    /// goes back.
    pub fn next(
        &self,
        now_ms: u64,
        media_id: String,
    ) -> Result<Arc<Self>, FeatureRequestError> {
        let film = self.film().next(now_ms, &media_id)?;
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

    /// Everything that can play the title, or nothing if that is one file. The
    /// server says so with every answer, even if nothing plays.
    pub fn sources(&self) -> Vec<FilmSource> {
        self.film().sources().to_vec()
    }

    /// The file that plays, or the one that the app asked for while nothing
    /// does. The same address can bring another one after an answer: then its
    /// tracks count anew, and the player has to load it again.
    pub fn file(&self) -> String {
        self.film().file()
    }

    /// Whether the file that the app asked for is the one that plays. What is
    /// known about its openings and credits says nothing about another one.
    pub fn plays_own_file(&self) -> bool {
        self.film().plays_own_file()
    }

    /// The file that would play if the viewer agreed, after an `Unplayable`
    /// whose message says how it differs. `pick` it then, and send another
    /// request.
    pub fn offered(&self) -> Option<String> {
        self.film().offered()
    }

    /// The viewer picks another file that can play the title, by its `file` in
    /// `sources`. The next request tells the server, which remembers it.
    pub fn pick(&self, file: String) -> Result<(), FeatureRequestError> {
        self.film().pick(&file)
    }

    /// Others watch along, as in a party, or a channel says where the film
    /// is. Say so before the first request. Then the title's own cut plays at
    /// the place that the app asks for, whatever the viewer picked for
    /// themselves, and `sources` is empty. The next film goes on like that.
    /// Returns whether to send another request, because something else plays.
    pub fn watch_together(&self, together: bool) -> bool {
        self.film().watch_together(together)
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

    /// How the film loads, about once a second while it should play.
    pub fn loading(&self, now_ms: u64, loading: FilmLoading) -> FilmAdvice {
        self.film().loading(now_ms, loading)
    }

    /// What came of `Measure`: so many bytes of the original in this time, or
    /// none. Returns whether to send another request. Otherwise `loading` says
    /// when.
    pub fn measured(&self, now_ms: u64, bytes: u64, ms: u64) -> bool {
        self.film().measured(now_ms, bytes, ms)
    }

    /// The most bits a second the viewer allows on the connection in use.
    /// `loading` says when the server has to know.
    pub fn allow(&self, limit: Option<u64>) {
        self.film().allow(limit);
    }

    /// The device is on another network now. What the last one carried says
    /// nothing about it.
    pub fn moved(&self) {
        self.film().moved();
    }

    /// The viewer chose how much of the film to get. Returns whether to send
    /// another request.
    pub fn choose_quality(&self, quality: FilmQuality) -> bool {
        self.film().choose_quality(quality)
    }

    /// Whether the original picture plays because the viewer chose it. It then
    /// stays, even where the device does not keep up with it.
    pub fn insists(&self) -> bool {
        self.film().insists()
    }

    /// The app has given up on the last request, or could not even send it, and
    /// the film goes on. What the viewer chose since is void.
    pub fn kept(&self) {
        self.film().kept();
    }

    /// A few words about how the film plays: what the server did to it, or that
    /// the connection is too slow for anything. Nil for the original.
    pub fn note(&self) -> Option<String> {
        self.film().note()
    }

    /// Whether the connection was last seen to carry less than the least that
    /// a server makes of a film.
    pub fn too_slow(&self) -> bool {
        self.film().too_slow()
    }

    /// Whether the server refused the film only because it has too much to do.
    /// Another try may succeed.
    pub fn busy(&self) -> bool {
        self.film().busy()
    }

    /// The qualities to choose from, along a line of a thousand parts, if there
    /// is another than the one that plays. `width` and `height` are those of
    /// the picture on the screen, and `speed` the bits a second that the app
    /// itself has seen the connection carry.
    pub fn scale(
        &self,
        width: Option<u32>,
        height: Option<u32>,
        speed: Option<u64>,
    ) -> Option<FilmScale> {
        self.film().scale(width.zip(height), speed)
    }

    /// What there is to know about what plays with this soundtrack, by its
    /// index in the file. Without one it is the one that plays first.
    pub fn details(&self, soundtrack: Option<u32>) -> Vec<FilmDetail> {
        self.film().details(soundtrack)
    }

    /// The viewer has left: what to tell the server, which can then stop its
    /// work at once. Nothing depends on the response. Nil when there is
    /// nothing to end.
    pub fn closed(&self) -> Option<FeatureRequest> {
        self.film().closed()
    }
}
