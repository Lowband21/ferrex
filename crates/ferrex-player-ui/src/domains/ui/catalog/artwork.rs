//! Catalog pictures are account-scoped. Reuse a current revision while moving
//! between the grid and a title, never through the shared movie image cache.
use super::*;
use futures::{
    future::{AbortHandle, Abortable},
    stream::once,
};
use std::collections::{HashSet, VecDeque};
use tokio::sync::Semaphore;

const CONCURRENT: usize = 4;
const KEEP: usize = 64;
const COVER_EDGE: u32 = 512;
const BACKDROP_EDGE: u32 = 1600;

/// Use the current account's decoded art as a source of colour, never as
/// a stretched second copy of the same album. Sample a small, fixed grid
/// without allocating a texture or retaining anything beyond this frame.
pub(super) fn wash(cover: Option<&image::Handle>) -> iced::Background {
    use ferrex_player_kit::{color::mix, tone};
    use iced::Color;
    let base = tone::panel();
    let Some(image::Handle::Rgba {
        width,
        height,
        pixels,
        ..
    }) = cover
    else {
        return base.into();
    };
    let (w, h) = (*width as usize, *height as usize);
    if w == 0 || h == 0 || w > 8192 || h > 8192 || pixels.len() != w * h * 4 {
        return base.into();
    }
    let band = |start: usize| {
        let mut sum = [0u32; 3];
        for i in start..start + 4 {
            for j in 0..8 {
                let index =
                    4 * ((h * (2 * i + 1) / 16) * w + w * (2 * j + 1) / 16);
                for (c, value) in sum.iter_mut().enumerate() {
                    *value += u32::from(pixels[index + c]);
                }
            }
        }
        Color::from_rgb8(
            (sum[0] / 32) as u8,
            (sum[1] / 32) as u8,
            (sum[2] / 32) as u8,
        )
    };
    let top = band(0);
    let bottom = band(4);
    iced::gradient::Linear::new(iced::Radians(2.67))
        .add_stop(0., mix(base, top, 0.33))
        .add_stop(0.49, mix(base, bottom, 0.16))
        .add_stop(1., tone::canvas())
        .into()
}

#[derive(Default)]
pub(super) struct Loader {
    visit: Option<Visit>,
    reads: HashMap<String, Read>,
    retry_after: HashMap<String, Instant>,
    recent: VecDeque<String>,
    pool: Option<Arc<Semaphore>>,
}

struct Read(AbortHandle);

impl Drop for Read {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(super) struct Picture {
    path: String,
    title: CatalogTitle,
    extra: Option<CatalogImage>,
}

impl Picture {
    pub fn cover(title: &CatalogTitle) -> Option<Self> {
        Some(Self {
            path: title.cover_path.clone()?,
            title: title.clone(),
            extra: None,
        })
    }

    pub(super) fn frame(detail: &CatalogDetail) -> Option<&CatalogImage> {
        let video = detail.summary.kind == "tv.episode"
            || detail.summary.kind == "music.recording"
                && detail.media.as_ref().is_some_and(|m| m.video);
        if !video || !detail.summary.available {
            return None;
        }
        detail.artwork.iter().find(|a| a.slot == "thumbnail")
    }

    pub(super) fn scene(detail: &CatalogDetail) -> Option<&CatalogImage> {
        detail
            .artwork
            .iter()
            .find(|a| a.slot == "backdrop")
            .or_else(|| Self::frame(detail))
    }

    pub(super) fn still(
        title: &CatalogTitle,
        card: Option<&CatalogCard>,
    ) -> Option<Self> {
        let shot = CatalogImage::video_still(title, card?)?;
        Some(Self {
            path: shot.path.clone(),
            title: title.clone(),
            extra: Some(shot),
        })
    }

    /// A backdrop and an episode still can both be present. When the still
    /// fills both roles the authenticated resource is only requested once.
    fn detail_images(
        detail: &CatalogDetail,
    ) -> impl Iterator<Item = Self> + '_ {
        let frame = Self::frame(detail);
        let background =
            Self::scene(detail).filter(|image| Some(*image) != frame);
        frame.into_iter().chain(background).map(move |extra| Self {
            path: extra.path.clone(),
            title: detail.summary.clone(),
            extra: Some(extra.clone()),
        })
    }
}

type Reply = Result<image::Handle, HistoryError>;

impl Loader {
    /// Reconcile actual demand. A scroll cancels obsolete work, keeps
    /// overlapping reads alive and never queues duplicate playlist entries.
    pub fn load(
        &mut self,
        visit: Visit,
        pictures: Vec<Picture>,
        covers: &mut HashMap<String, image::Handle>,
        session: &CatalogSession,
        connection: &CatalogConnection,
        send: impl Fn(String, Reply) -> DomainMessage + Copy + Send + 'static,
    ) -> Task<DomainMessage> {
        if self.visit != Some(visit) {
            self.reads.clear();
            self.retry_after.clear();
            self.visit = Some(visit);
        }
        let keys: HashSet<_> =
            pictures.iter().map(|p| p.path.as_str()).collect();
        self.reads.retain(|k, _| keys.contains(k.as_str()));
        let now = Instant::now();
        self.retry_after
            .retain(|k, after| now < *after && keys.contains(k.as_str()));
        self.recent
            .retain(|k| !keys.contains(k.as_str()) && covers.contains_key(k));
        // Retain only a short trail behind the viewport, in most recent order.
        // A detail backdrop is much larger and is only kept while in use.
        let spare = KEEP.saturating_sub(keys.len());
        self.recent.retain(|k| !k.contains("/artwork/backdrop/"));
        self.recent.truncate(spare);
        covers.retain(|k, _| {
            keys.contains(k.as_str()) || self.recent.contains(k)
        });
        self.recent
            .extend(keys.iter().map(|path| (*path).to_owned()));
        self.recent.rotate_right(keys.len());
        let pool = self
            .pool
            .get_or_insert_with(|| Arc::new(Semaphore::new(CONCURRENT)));
        let mut tasks = Vec::new();
        for picture in pictures {
            let path = picture.path.as_str();
            if covers.contains_key(path)
                || self.reads.contains_key(path)
                || self.retry_after.contains_key(path)
            {
                continue;
            }
            let (abort, registration) = AbortHandle::new_pair();
            self.reads.insert(path.into(), Read(abort));
            let title = picture.title;
            let extra = picture.extra;
            let connection = connection.clone();
            let session = session.clone();
            let pool = pool.clone();
            let path = path.to_owned();
            let read = once(async move {
                // Reacquire the grant and release our slot while waiting.
                // Dropping the visit cancels the retry before another read.
                let mut retried = false;
                let (_permit, data) = loop {
                    let permit =
                        pool.acquire().await.expect("artwork pool stays open");
                    let result = if let Some(extra) = &extra {
                        connection.artwork(&session, &title, extra).await
                    } else {
                        connection.cover(&session, &title).await
                    };
                    match result {
                        Err(error) if !retried && interrupted(&error) => {
                            retried = true;
                            drop(permit);
                            tokio::time::sleep(Duration::from_secs(1)).await;
                        }
                        other => break (permit, other?),
                    }
                };
                if title.kind == "personal.video"
                    || title.kind == "creator.upload"
                {
                    return Ok(crate::infra::cache::iced_image_handle::lazy_or_tv_image(data));
                }
                let edge =
                    if extra.as_ref().is_some_and(|a| a.slot == "backdrop") {
                        BACKDROP_EDGE
                    } else {
                        COVER_EDGE
                    };
                tokio::task::spawn_blocking(move || decode(data, edge))
                    .await
                    .ok()
                    .flatten()
                    .ok_or(HistoryError {
                        failure: HistoryFailure::Protocol,
                        delivery:
                            ferrex_player_api::history::Delivery::ReadOnly,
                        status: None,
                        conflict: None,
                    })
            });
            tasks.push(Task::run(
                Abortable::new(read, registration),
                move |reply| send(path.clone(), reply),
            ));
        }
        Task::batch(tasks)
    }

    pub(super) fn pending(&self, title: &CatalogTitle) -> bool {
        title
            .cover_path
            .as_deref()
            .is_some_and(|path| self.waiting_for(path))
    }

    pub(super) fn finished(&mut self, path: &str) {
        self.reads.remove(path);
    }

    // Reconsider a failed image on later demand without issuing a fresh
    // request on every scroll event or player update. A new revision has
    // its own path and can be read immediately.
    pub(super) fn failed(&mut self, path: &str) {
        if self.reads.remove(path).is_some() {
            self.retry_after
                .insert(path.into(), Instant::now() + Duration::from_secs(30));
        }
    }

    pub fn waiting_for(&self, path: &str) -> bool {
        self.reads.contains_key(path)
    }
}

fn interrupted(error: &HistoryError) -> bool {
    matches!(error.failure, HistoryFailure::Unavailable)
        && matches!(error.status, None | Some(408 | 502 | 504))
}

fn decode(bytes: Vec<u8>, edge: u32) -> Option<image::Handle> {
    use ::image::{ImageFormat, ImageReader, Limits};
    use std::io::Cursor;
    let mut reader =
        ImageReader::with_format(Cursor::new(bytes), ImageFormat::Jpeg);
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let picture = reader.decode().ok()?;
    if cfg!(all(
        feature = "tv-shell",
        not(feature = "desktop-integration")
    )) {
        return Some(
            crate::infra::cache::iced_image_handle::tv_pixels(picture).0,
        );
    }
    let scaled = if picture.width() > edge || picture.height() > edge {
        picture.thumbnail(edge, edge)
    } else {
        picture
    };
    Some(image::Handle::from_rgba(
        scaled.width(),
        scaled.height(),
        scaled.into_rgba8().into_raw(),
    ))
}

/// A detached player and its caller have different visits and loaders.
pub(super) fn output(state: &mut State) -> Task<DomainMessage> {
    let show = !state.catalog.docked && !state.interface_mode.is_tenfoot();
    let Some(s) = state.catalog.output_mut().filter(|s| s.is_collection())
    else {
        return Task::none();
    };
    s.playing_art(show)
}

impl Surface {
    pub(super) fn still(
        &self,
        title: &CatalogTitle,
        card: Option<&CatalogCard>,
    ) -> Option<&image::Handle> {
        let shot = CatalogImage::video_still(title, card?)?;
        self.covers.get(&shot.path)
    }

    pub(super) fn art(&mut self) -> Task<DomainMessage> {
        let mut pictures = Vec::new();
        if let Some(d) = &self.detail {
            pictures.extend(Picture::cover(&d.summary));
            pictures.extend(Picture::detail_images(d));
        }
        pictures.extend(self.editor.pictures().filter_map(Picture::cover));
        // A landscape rail needs one image per placement. Keep the portrait
        // for the episode page or when a still has not been supplied.
        pictures.extend(self.inline.titles().filter_map(|(title, card)| {
            Picture::still(title, card).or_else(|| Picture::cover(title))
        }));
        pictures.extend(
            self.lists
                .page
                .iter()
                .flat_map(|p| p.entries.iter())
                .filter_map(|e| Picture::cover(&e.title)),
        );
        if !self.browser.enabled {
            pictures.extend(
                self.page
                    .iter()
                    .flat_map(|p| p.titles.iter())
                    .filter_map(Picture::cover),
            );
        }
        for i in self.browse_range() {
            if let Some((title, card)) = self.at(i) {
                pictures.extend(Picture::cover(title));
                if self.mode == ViewMode::Wide || self.music_videos() {
                    pictures.extend(Picture::still(title, card));
                }
            }
        }
        self.request_pictures(pictures)
    }

    /// Prioritize the current title. The lineup can contain thousands of
    /// tracks. Only the visible page (at most 40 occurrences) needs covers.
    /// Use the fresh detail for the playing item even if an old queue has a
    /// different cover revision for that title.
    pub(super) fn playing_art(&mut self, visible: bool) -> Task<DomainMessage> {
        let Some(current) = self
            .detail
            .as_ref()
            .map(|d| &d.summary)
            .filter(|t| t.kind == "music.recording")
        else {
            return self.art();
        };
        let mut pictures =
            Picture::cover(current).into_iter().collect::<Vec<_>>();
        if visible
            && self.sequence.expanded
            && !self.playlist_output
            && let Some(page) = self.sequence.lineup.queue_page()
        {
            pictures.extend(
                page.rows
                    .iter()
                    .map(|slot| &slot.title)
                    .filter(|t| {
                        t.available
                            && t.kind == "music.recording"
                            && t.target.library == current.target.library
                            && t.target != current.target
                    })
                    .filter_map(Picture::cover),
            );
        }
        self.request_pictures(pictures)
    }

    fn request_pictures(
        &mut self,
        pictures: Vec<Picture>,
    ) -> Task<DomainMessage> {
        let Some(session) = self.session.as_ref() else {
            return Task::none();
        };
        let token = self.token();
        self.pictures.load(
            token,
            pictures,
            &mut self.covers,
            session,
            &self.connection,
            move |path, reply| msg(Message::Cover(token, path, reply)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::image::{Rgb, RgbImage, codecs::jpeg::JpegEncoder};

    #[test]
    fn cover_decode_keeps_aspect_and_avoids_upscaling_small_images() {
        for (width, height, output) in
            [(1200, 800, (512, 341)), (48, 64, (48, 64))]
        {
            let rgb = RgbImage::from_pixel(width, height, Rgb([45, 91, 160]));
            let mut jpeg = Vec::new();
            JpegEncoder::new(&mut jpeg).encode_image(&rgb).unwrap();
            let Some(image::Handle::Rgba { width, height, .. }) =
                decode(jpeg, COVER_EDGE)
            else {
                panic!("expected a display-ready image")
            };
            assert_eq!((width, height), output);
        }
        assert!(decode(vec![255, 216, 255], COVER_EDGE).is_none());
    }

    #[tokio::test]
    async fn queue_covers_follow_the_page_after_detaching_and_ignore_retired_slots()
     {
        let mut state = view::detail::tests::sample("music.recording");
        state.interface_mode = crate::state::InterfaceMode::Desktop;
        state.domains.player.state.untitled = Some(Untitled::Catalog);
        let mut output = state.catalog.surface.take().unwrap();
        let current = output.detail.as_ref().unwrap().summary.clone();
        let cover = current.cover_path.clone().unwrap();
        let song = |n| {
            let mut song = current.clone();
            song.target.item = Uuid::from_u128(n).to_string();
            song.cover_path = Some(format!(
                "/api/v1/catalog/{}/{}/artwork/cover/1",
                song.target.library, song.target.item
            ));
            song
        };
        let mut rows = vec![current.clone(), song(100), song(100)];
        rows.extend((101..198).map(song));
        rows[4].available = false;
        let page_one = rows[1].cover_path.clone().unwrap();
        let unavailable = rows[4].cover_path.clone().unwrap();
        let page_two = rows[40].cover_path.clone().unwrap();
        let page_three = rows[80].cover_path.clone().unwrap();
        output.sequence.lineup = Default::default();
        assert!(output.sequence.lineup.insert(rows, false));
        state.catalog.surface = Some(Surface::new(
            output.authority.clone(),
            output.connection.clone(),
            output.grant.clone(),
        ));
        let token = output.token();
        state.catalog.listening = Some(output);
        let waiting = |s: &State, path: &str| {
            s.catalog
                .listening
                .as_ref()
                .unwrap()
                .pictures
                .waiting_for(path)
        };
        drop(sequence::transport(&mut state, Transport::OpenQueue));
        assert!(waiting(&state, &cover));
        assert!(waiting(&state, &page_one));
        assert!(!waiting(&state, &unavailable));
        assert!(!waiting(&state, &page_two));
        assert_eq!(
            state
                .catalog
                .listening
                .as_ref()
                .unwrap()
                .pictures
                .reads
                .len(),
            38
        );
        drop(sequence::transport(
            &mut state,
            Transport::QueuePage(Some(40)),
        ));
        assert!(waiting(&state, &cover));
        assert!(!waiting(&state, &page_one));
        assert!(waiting(&state, &page_two));
        assert!(!waiting(&state, &page_three));
        for path in [&page_one, &page_two] {
            let handle = image::Handle::from_rgba(1, 1, vec![0, 1, 2, 255]);
            drop(update(
                &mut state,
                Message::Cover(token, path.clone(), Ok(handle)),
            ));
        }
        let output = state.catalog.listening.as_ref().unwrap();
        assert!(!output.covers.contains_key(&page_one));
        assert!(output.covers.contains_key(&page_two));
        assert!(
            !state
                .catalog
                .surface
                .as_ref()
                .unwrap()
                .covers
                .contains_key(&page_two)
        );
        drop(sequence::transport(&mut state, Transport::Panel));
        assert!(waiting(&state, &cover));
        assert!(!waiting(&state, &page_two));
        state.catalog.docked = true;
        state.catalog.listening.as_mut().unwrap().sequence.expanded = true;
        drop(super::output(&mut state));
        assert!(waiting(&state, &cover));
        assert_eq!(
            state
                .catalog
                .listening
                .as_ref()
                .unwrap()
                .pictures
                .reads
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn failed_covers_leave_loading_and_retry_on_later_demand() {
        let mut state = view::detail::tests::sample("music.release");
        let s = state.catalog.surface.as_mut().unwrap();
        let title = s.detail.as_ref().unwrap().summary.clone();
        let path = title.cover_path.clone().unwrap();
        s.covers.remove(&path);
        drop(s.art());
        let visit = s.token();
        assert!(s.pictures.pending(&title));
        let error = HistoryError {
            failure: HistoryFailure::Unavailable,
            delivery: ferrex_player_api::history::Delivery::ReadOnly,
            status: Some(503),
            conflict: None,
        };
        drop(update(
            &mut state,
            Message::Cover(visit, path.clone(), Err(error)),
        ));
        let s = state.catalog.surface.as_mut().unwrap();
        assert!(!s.pictures.pending(&title));
        drop(s.art());
        assert!(!s.pictures.pending(&title));
        *s.pictures.retry_after.get_mut(&path).unwrap() = Instant::now();
        drop(s.art());
        assert!(s.pictures.pending(&title));
        let handle = image::Handle::from_rgba(1, 1, vec![0, 1, 2, 255]);
        drop(update(
            &mut state,
            Message::Cover(visit, path.clone(), Ok(handle)),
        ));
        let s = state.catalog.surface.as_mut().unwrap();
        drop(s.art());
        assert!(s.covers.contains_key(&path));
        assert!(!s.pictures.pending(&title));
    }

    #[test]
    fn retry_only_interrupted_reads() {
        let mut error = HistoryError {
            failure: HistoryFailure::Unavailable,
            delivery: ferrex_player_api::history::Delivery::ReadOnly,
            status: None,
            conflict: None,
        };
        assert!(interrupted(&error));
        for code in [403, 404, 409, 429, 503] {
            error.status = Some(code);
            assert!(!interrupted(&error));
        }
        error.status = None;
        error.failure = HistoryFailure::IdentityChanged;
        assert!(!interrupted(&error));
    }

    #[test]
    fn dropping_a_visit_cancels_queued_reads() {
        let mut loader = Loader::default();
        let (handle, guard) = AbortHandle::new_pair();
        let check = handle.clone();
        loader.reads.insert("a".into(), Read(handle));
        assert!(loader.waiting_for("a"));
        drop(loader);
        assert!(check.is_aborted());
        drop(guard);
    }
}
