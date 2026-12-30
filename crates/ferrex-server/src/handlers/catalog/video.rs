//! Bounded HLS for clients that cannot present the original picture or
//! its subtitles. Every playlist, initialization segment and piece uses
//! the same credentials as a direct range request. No token enters a URL.
use super::{delivery::ResourcePath, *};
use crate::handlers::users::auth::middleware::ValidatedAuthSessionContext;
use axum::{body::Bytes, http::HeaderMap};
use ferrex_model::playback::{
    facts::{Label, MediaFacts, Transfer},
    plan::SubtitleChoice,
};
use ferrex_transcode::{
    engine::{Asset, Session, TrackError},
    inspect,
    plan::{
        AudioCodec, AudioForm, AudioTarget, Stream, VideoCodec, VideoForm,
        VideoTarget,
    },
};
use serde::Deserialize;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, OnceCell, Semaphore};

const IDLE: Duration = Duration::from_secs(100);
const PIECE_LIMIT: usize = 20 * 1024 * 1024;
const BAD: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;

pub(super) fn routes() -> Router<AppState> {
    let base = route::RESOURCE;
    Router::new()
        .route(&format!("{base}/hls/options"), get(fetch))
        .route(
            &format!("{base}/hls/{{quality}}/{{sound}}/{{words}}/{{piece}}"),
            get(fetch),
        )
        .layer(Extension(Pool::default()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Choice {
    /// Maximum height, or 0 for a ladder selected by the player.
    quality: u16,
    /// Zero selects the main audio, or turns off subtitles.
    /// Other values are the input stream index plus one.
    sound: u32,
    words: u32,
}

#[derive(Deserialize)]
struct AssetPath {
    quality: Option<u16>,
    sound: Option<u32>,
    words: Option<u32>,
    piece: Option<String>,
}

#[derive(Default)]
struct Slot {
    facts: OnceCell<MediaFacts>,
    active: Mutex<Option<(Choice, Arc<Session>)>>,
}

struct Entry {
    account: Uuid,
    login: Uuid,
    request: ResourceRequest,
    used: Instant,
    slot: Arc<Slot>,
}

#[derive(Clone)]
struct Pool {
    active: Arc<Mutex<Vec<Entry>>>,
    building: Arc<Semaphore>,
}

impl Default for Pool {
    fn default() -> Self {
        Self {
            active: Default::default(),
            building: Arc::new(Semaphore::new(2)),
        }
    }
}

impl Pool {
    async fn slot(
        &self,
        account: Uuid,
        login: Uuid,
        request: &ResourceRequest,
    ) -> Result<Arc<Slot>, StatusCode> {
        let mut active = self.active.lock().await;
        // An existing reaper sleeps while the last entries are expiring.
        // It exits only under this lock after observing an empty table.
        let start_reaper = active.is_empty();
        active.retain(|v| {
            v.used.elapsed() < IDLE || Arc::strong_count(&v.slot) > 1
        });
        if let Some(item) = active.iter_mut().find(|v| {
            v.account == account && v.login == login && &v.request == request
        }) {
            item.used = Instant::now();
            return Ok(item.slot.clone());
        }
        // Drop only this viewer's oldest inactive stream on quick switches.
        if active.iter().filter(|v| v.account == account).count() >= 3 {
            let oldest = active
                .iter()
                .enumerate()
                .filter(|(_, v)| {
                    v.account == account && Arc::strong_count(&v.slot) == 1
                })
                .min_by_key(|(_, v)| v.used)
                .map(|(n, _)| n)
                .ok_or(StatusCode::TOO_MANY_REQUESTS)?;
            active.swap_remove(oldest);
        }
        if active.len() >= 10 {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        if start_reaper {
            let weak = Arc::downgrade(&self.active);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(IDLE).await;
                    let Some(pool) = weak.upgrade() else { break };
                    let mut items = pool.lock().await;
                    items.retain(|v| {
                        v.used.elapsed() < IDLE
                            || Arc::strong_count(&v.slot) > 1
                    });
                    if items.is_empty() {
                        break;
                    }
                }
            });
        }
        let slot = Arc::new(Slot::default());
        active.push(Entry {
            account,
            login,
            request: request.clone(),
            used: Instant::now(),
            slot: slot.clone(),
        });
        Ok(slot)
    }
}

async fn fetch(
    State(state): State<AppState>,
    Extension(pool): Extension<Pool>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Extension(session): Extension<ValidatedAuthSessionContext>,
    Extension(rights): Extension<UserPermissions>,
    Path(path): Path<ResourcePath>,
    Path(asset): Path<AssetPath>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    require(&rights, permissions::MEDIA_STREAM)?;
    let request = path.request(&headers)?;
    let repo = repository(&state);
    let (resource, companions) = repo
        .video_resource(&corpus, &request)
        .await
        .map_err(status)?;
    if !resource.media_type.starts_with("video/") {
        return Err(StatusCode::NOT_FOUND);
    }
    let login = session.session_id;
    repo.lease_deadline(&corpus, &request, login)
        .await
        .map_err(status)?;
    let slot = pool.slot(corpus.account_id(), login, &request).await?;
    let file = resource.file.into_std().await;
    let routes = state.playbacks().story_routes();
    let facts = slot
        .facts
        .get_or_try_init(|| async {
            let _permit = pool
                .building
                .try_acquire()
                .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
            inspect::from_handle(routes.tools(), &file)
                .await
                .map_err(|_| BAD)
        })
        .await?;
    let response = if let Some(piece) = asset.piece {
        if !valid_name(&piece) {
            return Err(StatusCode::NOT_FOUND);
        }
        let choice = Choice {
            quality: asset.quality.ok_or(BAD)?,
            sound: asset.sound.ok_or(BAD)?,
            words: asset.words.ok_or(BAD)?,
        };
        let mut current = slot.active.lock().await;
        let play = if let Some((_, play)) = current
            .as_ref()
            .filter(|(v, play)| v == &choice && play.failure().is_none())
        {
            play.clone()
        } else {
            let stream = choice.plan(facts)?;
            let sidecar = if choice.words >= 0x4000_0000 {
                let selected = companions
                    .tracks()
                    .await
                    .into_iter()
                    .find(|one| one.number == choice.words)
                    .ok_or(BAD)?;
                Some(subtitles::load(&companions, selected).await?)
            } else {
                None
            };
            let _permit = pool
                .building
                .try_acquire()
                .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
            *current = None;
            let now = routes.now(std::path::Path::new("")).await;
            let reader = Session::with_text(file, facts, stream, &now, sidecar)
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            let play = Arc::new(reader);
            *current = Some((choice, play.clone()));
            play
        };
        drop(current);
        tokio::time::timeout(Duration::from_secs(48), response(&play, &piece))
            .await
            .map_err(|_| StatusCode::GATEWAY_TIMEOUT)??
    } else {
        let mut choices = options(facts);
        choices.subtitles.extend(
            companions
                .tracks()
                .await
                .into_iter()
                .map(|file| Word::External(subtitles::choice(file))),
        );
        Json(choices).into_response()
    };
    // Authorization may change during cold start or waiting for a segment.
    repo.lease_deadline(&corpus, &request, login)
        .await
        .map_err(status)?;
    Ok(response)
}

fn valid_name(name: &str) -> bool {
    name.len() <= 40
        && (name == "main.m3u8"
            || (name.starts_with(['v', 'a'])
                && name.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')
                })))
}

async fn response(
    session: &Session,
    name: &str,
) -> Result<Response, StatusCode> {
    let asset = session
        .asset(name, &|value| value.to_owned())
        .await
        .map_err(|error| match error {
            TrackError::NoSuchPiece => StatusCode::NOT_FOUND,
            _ => StatusCode::SERVICE_UNAVAILABLE,
        })?;
    let (kind, data) = match asset {
        Asset::Playlist(m) => ("application/vnd.apple.mpegurl", Bytes::from(m)),
        Asset::Head(bytes) => ("video/mp4", bytes),
        Asset::Piece(piece) => {
            let blocks = piece
                .whole()
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
            if blocks.iter().map(Bytes::len).sum::<usize>() > PIECE_LIMIT {
                return Err(BAD);
            }
            ("video/iso.segment", Bytes::from(blocks.concat()))
        }
        Asset::Text(_) => return Err(StatusCode::NOT_FOUND),
    };
    Ok(([(header::CONTENT_TYPE, kind)], data).into_response())
}

#[derive(Serialize)]
struct Options<'a> {
    audio: Vec<Track<'a>>,
    subtitles: Vec<Word<'a>>,
    fonts: u32,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Word<'a> {
    Embedded(Track<'a>),
    External(subtitles::OptionInfo),
}

#[derive(Serialize)]
struct Track<'a> {
    number: u32,
    codec: &'a str,
    #[serde(flatten)]
    label: &'a Label,
}

fn offered(codec: &str) -> bool {
    matches!(
        codec,
        "ass"
            | "ssa"
            | "subrip"
            | "webvtt"
            | "mov_text"
            | "hdmv_pgs_subtitle"
            | "dvd_subtitle"
    )
}

fn options(facts: &MediaFacts) -> Options<'_> {
    Options {
        audio: facts
            .audio
            .iter()
            .map(|a| Track {
                number: a.index + 1,
                codec: &a.codec,
                label: &a.label,
            })
            .collect(),
        subtitles: facts
            .subtitles
            .iter()
            .filter(|s| offered(&s.codec))
            .map(|s| Track {
                number: s.index + 1,
                codec: &s.codec,
                label: &s.label,
            })
            .map(Word::Embedded)
            .collect(),
        fonts: facts.fonts,
    }
}

impl Choice {
    fn plan(self, facts: &MediaFacts) -> Result<Stream, StatusCode> {
        if !facts
            .duration
            .is_some_and(|v| (0.1..=24. * 3600.).contains(&v))
        {
            return Err(BAD);
        }
        let picture = facts.main_video().ok_or(BAD)?;
        let audio = if let Some(n) = self.sound.checked_sub(1) {
            Some(facts.audio.iter().find(|a| a.index == n).ok_or(BAD)?)
        } else {
            ferrex_transcode::plan::default_audio(facts)
        };
        let audio = audio
            .into_iter()
            .map(|a| AudioForm {
                track: a.index,
                encode: Some(AudioTarget {
                    codec: AudioCodec::Aac,
                    channels: a.channels.clamp(1, 2),
                    bit_rate: 160_000,
                }),
            })
            .collect();
        let burn = if self.words >= 0x4000_0000 {
            Some(SubtitleChoice::File(self.words.to_string()))
        } else if let Some(n) = self.words.checked_sub(1) {
            let s = facts
                .subtitles
                .iter()
                .find(|s| s.index == n && offered(&s.codec))
                .ok_or(BAD)?;
            Some(SubtitleChoice::Track(s.index))
        } else {
            None
        };
        let video = ladder(picture.display_size(), self.quality, burn)?;
        Ok(Stream {
            first: usize::from(video.len() > 2),
            video,
            audio,
            subtitles: Vec::new(),
            subtitle: None,
            one_variant: false,
        })
    }
}

/// Bound both dimensions, never stretch a small original and skip repeated
/// rungs. The video encoder takes even dimensions.
fn ladder(
    (w, h): (u32, u32),
    quality: u16,
    burn: Option<SubtitleChoice>,
) -> Result<Vec<VideoForm>, StatusCode> {
    if w < 16 || h < 16 || w > 32768 || h > 32768 {
        return Err(BAD);
    }
    let mut video = Vec::new();
    for (height, bits) in
        [(1080u16, 5_000_000), (720, 2_500_000), (360, 800_000)]
    {
        if quality != 0 && quality != height {
            continue;
        }
        let bound = f64::from(height);
        let scale = (bound / f64::from(h))
            .min(16.0 * bound / (9.0 * f64::from(w)))
            .min(1.);
        let side = |n: u32| ((f64::from(n) * scale).round() as u32) & !1;
        let size = (side(w), side(h));
        if size.0 < 16 || size.1 < 16 {
            continue;
        }
        // Several caps may resolve to the same small picture. Keep the
        // lower bitrate in the adaptive ladder.
        if let Some(VideoForm::Encode(target)) = video.last_mut()
            && (target.width, target.height) == size
        {
            target.bit_rate = bits;
            continue;
        }
        video.push(VideoForm::Encode(VideoTarget {
            codec: VideoCodec::H264,
            width: size.0,
            height: size.1,
            transfer: Transfer::Sdr,
            bit_depth: 8,
            frame_rate: None,
            bit_rate: bits,
            steady: true,
            burn: burn.clone(),
        }));
    }
    if video.is_empty() {
        return Err(BAD);
    }
    Ok(video)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_video_profiles_fit_the_original_and_preserve_the_track() {
        let draw = Some(SubtitleChoice::Track(7));
        let forms = ladder((2560, 1080), 0, draw.clone()).unwrap();
        let sizes = forms
            .iter()
            .map(|one| {
                let VideoForm::Encode(target) = one else {
                    panic!()
                };
                assert_eq!(target.burn, draw);
                (target.width, target.height)
            })
            .collect::<Vec<_>>();
        assert_eq!(sizes, [(1920, 810), (1280, 540), (640, 270)]);
        assert_eq!(ladder((560, 315), 0, None).unwrap().len(), 1);
        assert!(ladder((0, 1980), 0, None).is_err());
        assert!(ladder((640, 480), 900, None).is_err());
        assert!(valid_name("a0-234.m4s"));
        assert!(!valid_name("v1/../../main.m3u8"));
    }
}
