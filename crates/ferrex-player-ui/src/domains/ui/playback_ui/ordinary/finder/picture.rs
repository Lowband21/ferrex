//! The next picture can be ready when Right is pressed. It has no route to
//! the screen until that press, or a full interval after the last picture
//! was displayed. Dropping the picker cancels its sole outstanding read.
use super::*;
use futures::future::AbortHandle;
use iced::widget::image::Handle;

#[derive(Clone)]
pub(super) struct Picture {
    pub loc: Location,
    pub map: Arc<StoryPlaces>,
    pub handle: Handle,
    pub near_input: bool,
}
impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Picture")
            .field("loc", &self.loc)
            .finish_non_exhaustive()
    }
}
impl Picture {
    pub fn point(&self) -> StoryPoint {
        self.map
            .point(self.loc.index, false)
            .expect("validated picture")
    }
    pub fn next(&self, catalog: &Catalog) -> Option<Location> {
        self.forward(catalog, 1)
    }

    fn forward(&self, catalog: &Catalog, steps: usize) -> Option<Location> {
        if self.loc.episodes {
            let to = self.loc.episode.checked_add(steps)?;
            (to < catalog.entries.len()).then(|| Location::tour(to))
        } else {
            let index = self.loc.index.checked_add(steps)?;
            (index < self.map.marks.len())
                .then_some(Location { index, ..self.loc })
        }
    }

    pub fn nearby(&self, catalog: &Catalog) -> [Option<Location>; 4] {
        // A jump can leave the picture behind us cold. Prefer the next
        // step, then Earlier, then the rest of the forward buffer.
        [
            self.next(catalog),
            self.earlier(),
            self.forward(catalog, 2),
            self.forward(catalog, 3),
        ]
    }

    pub fn earlier(&self) -> Option<Location> {
        let mut loc = self.loc;
        let step = if loc.episodes {
            &mut loc.episode
        } else {
            &mut loc.index
        };
        *step = step.checked_sub(1)?;
        Some(loc)
    }
}

fn decode(data: Vec<u8>) -> Option<Handle> {
    use image::{ImageFormat, ImageReader};
    let input = std::io::Cursor::new(data.as_slice());
    let (w, h) = ImageReader::with_format(input.clone(), ImageFormat::Jpeg)
        .into_dimensions()
        .ok()?;
    if w == 0 || h == 0 || w > 960 || h > 540 {
        return None;
    }
    let mut reader = ImageReader::with_format(input, ImageFormat::Jpeg);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(960);
    limits.max_image_height = Some(540);
    limits.max_alloc = Some(16 * 1024 * 1024);
    reader.limits(limits);
    let rgba = reader.decode().ok()?.into_rgba8();
    Some(Handle::from_rgba(w, h, rgba.into_raw()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fault {
    Map,
    Still,
    Changed,
    Access,
    Unsupported,
    Play,
}
impl Fault {
    pub fn read(
        err: ferrex_player_api::history::HistoryError,
        fallback: Self,
    ) -> Self {
        use ferrex_player_api::history::HistoryFailure as Failure;
        match err.failure {
            Failure::Reauthentication
            | Failure::AccessDenied
            | Failure::IdentityChanged => Self::Access,
            Failure::Missing | Failure::Gone | Failure::Conflict => {
                Self::Changed
            }
            Failure::Unsupported | Failure::InvalidRequest
                if fallback == Self::Still =>
            {
                Self::Unsupported
            }
            _ => fallback,
        }
    }
    pub fn stale(self) -> bool {
        matches!(self, Self::Changed | Self::Access)
    }
    pub fn copy(self) -> &'static str {
        match self {
            Self::Map => {
                "Couldn’t load the timeline. Check your connection and try again."
            }
            Self::Still => {
                "Couldn’t load that picture. Try again or choose an earlier point."
            }
            Self::Changed => {
                "This video changed. Close and reopen the title to refresh it."
            }
            Self::Access => {
                "Access changed. Close and sign in again to see this title."
            }
            Self::Unsupported => {
                "This video has no preview here. You can still use normal playback."
            }
            Self::Play => {
                "Couldn’t confirm this starting point. Check your connection and try again."
            }
        }
    }
}

pub(super) async fn fetch(
    connection: StoryConnection,
    catalog: Catalog,
    origin: Entry,
    want: Destination,
    known: Option<Arc<StoryPlaces>>,
) -> Result<Picture, Fault> {
    let mut anchor = None;
    let mut loc = match want {
        Destination::Here(loc) => loc,
        Destination::Start => {
            let mut loc = if catalog.tour {
                Location::tour(catalog.first)
            } else {
                Location::start(catalog.first)
            };
            if !catalog.tour
                && let Ok(Ok(Some(hint))) = tokio::time::timeout(
                    Duration::from_millis(900),
                    connection.anchor(origin.file),
                )
                .await
                && let Some(id) = catalog.entries.iter().position(|e| {
                    e.file == hint.file_id
                        && e.limit.is_none_or(|limit| hint.position_ms <= limit)
                })
            {
                loc = Location::start(id);
                anchor = Some(hint);
            }
            loc
        }
    };
    let entry = catalog.entries.get(loc.episode).ok_or(Fault::Changed)?;
    let request = StoryPlacesRequest {
        file_id: entry.file,
        limit_ms: entry.limit,
        language: None,
    };
    let map = match known.filter(|m| m.valid_for(&request)) {
        Some(map) => map,
        None => Arc::new(
            connection
                .places(&request)
                .await
                .map_err(|err| Fault::read(err, Fault::Map))?,
        ),
    };
    let near_input = anchor.is_some_and(|hint| {
        if hint.file_revision != map.file_revision
            || hint.position_ms >= map.duration_ms
        {
            return false;
        }
        // The actual picture, as well as the restart point, should precede
        // the button press. A volume change is only a place to start looking.
        loc.index = map
            .marks
            .partition_point(|m| m.still_ms <= hint.position_ms)
            .saturating_sub(1);
        map.marks[loc.index].still_ms <= hint.position_ms
    });
    let point = map.point(loc.index, true).ok_or(Fault::Changed)?;
    let data = connection
        .still(&point)
        .await
        .map_err(|err| Fault::read(err, Fault::Still))?;
    let handle = tokio::task::spawn_blocking(move || decode(data))
        .await
        .ok()
        .flatten()
        .ok_or(Fault::Still)?;
    if !connection.current() {
        return Err(Fault::Changed);
    }
    Ok(Picture {
        loc,
        map,
        handle,
        near_input,
    })
}

#[derive(Debug)]
pub(super) struct Pending {
    pub id: Uuid,
    pub want: Destination,
    pub show: bool,
    cancel: AbortHandle,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.abort()
    }
}
impl Picker {
    pub(super) fn load(
        &mut self,
        want: Destination,
        show: bool,
    ) -> Task<DomainMessage> {
        if let Some(p) = &mut self.pending
            && (p.want == want
                || matches!((p.want, want),
                (Destination::Here(a), Destination::Here(b)) if a.same_picture(b)))
        {
            p.want = want;
            p.show |= show;
            return Task::none();
        }
        let id = Uuid::new_v4();
        let known =
            self.picture.iter().chain(&self.prepared).find_map(
                |p| match want {
                    Destination::Here(loc) if p.loc.episode == loc.episode => {
                        Some(p.map.clone())
                    }
                    _ => None,
                },
            );
        let (read, cancel) = futures::future::abortable(fetch(
            self.offer.access.connection.clone(),
            self.catalog.clone(),
            self.offer.origin,
            want,
            known,
        ));
        self.pending = Some(Pending {
            id,
            want,
            show,
            cancel,
        });
        Task::perform(read, move |result| event(Kind::Read(id, result.ok())))
    }
}
