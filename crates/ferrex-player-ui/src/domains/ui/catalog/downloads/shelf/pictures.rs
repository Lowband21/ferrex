//! Read only the visible page and keep thumbnails within this signed-in
//! device. The shelf checks every permit before releasing cover bytes.
use super::*;
use iced::widget::image::Handle;
use std::{collections::BTreeMap, sync::Weak};

#[derive(Clone, Default)]
pub struct Pictures(BTreeMap<String, (i64, Handle)>);

impl std::fmt::Debug for Pictures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LocalArtwork")
    }
}

impl Pictures {
    pub(super) fn active(&self, key: &str, now: i64) -> Option<&Handle> {
        self.0
            .get(key)
            .filter(|(expires, _)| *expires > now)
            .map(|(_, image)| image)
    }
}

#[derive(Default)]
pub(super) struct Cache {
    loading: Option<Arc<Uuid>>,
    pub(super) pictures: Pictures,
}

impl Cache {
    pub(super) fn receive(&mut self, id: Uuid, pictures: Pictures) {
        if self.loading.as_deref() == Some(&id) {
            self.pictures = pictures;
            self.loading = None;
        }
    }
}

fn small(bytes: Vec<u8>) -> Option<Handle> {
    let mut decoder = ::image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = ::image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    decoder.limits(limits);
    let image = decoder.decode().ok()?.thumbnail(96, 96).to_rgba8();
    Some(Handle::from_rgba(
        image.width(),
        image.height(),
        image.into_raw(),
    ))
}

enum Source {
    File(i64),
    Album,
}

fn load(
    store: &SavedLibrary,
    targets: BTreeMap<String, Source>,
    active: Weak<Uuid>,
) -> Pictures {
    let mut pictures = Pictures::default();
    for (key, source) in targets {
        if active.strong_count() == 0 {
            break;
        }
        // Never decode a picture while holding the store's reader lock.
        let picture = store.access(|s| match source {
            Source::File(until) => {
                Ok(s.cover(&key)?.map(|bytes| (until, bytes)))
            }
            Source::Album => {
                let album = s.page(Some(&key), 0, 4)?;
                if album.selected.as_ref() != Some(&key) {
                    return Ok(None);
                }
                Ok(album.rows.into_iter().find_map(|copy| {
                    s.cover(&copy.key)
                        .ok()
                        .flatten()
                        .map(|bytes| (copy.expires_ms, bytes))
                }))
            }
        });
        if let Ok(Some((until, bytes))) = picture
            && let Some(handle) = small(bytes)
        {
            pictures.0.insert(key, (until, handle));
        }
    }
    pictures
}

pub(super) fn refresh(d: &mut Device) -> Task<DomainMessage> {
    d.shelf.art = Cache::default();
    if !d.shown {
        return Task::none();
    }
    let Some(store) = d.store.clone() else {
        return Task::none();
    };
    let selected = d.shelf.tab(d);
    let visible = match (d.list.is_some(), selected) {
        (true, _) | (_, Section::Files) => d
            .rows
            .iter()
            .filter(|file| {
                file.received == file.byte_len
                    && file.expires_ms > chrono::Utc::now().timestamp_millis()
            })
            .map(|file| (file.key.clone(), Source::File(file.expires_ms)))
            .collect::<BTreeMap<_, _>>(),
        (_, Section::Albums) => {
            let page = d
                .shelf
                .page
                .min(selected.count(d).saturating_sub(1) / PER_PAGE);
            d.lists
                .iter()
                .filter(|l| l.album)
                .skip(page * PER_PAGE)
                .take(PER_PAGE)
                .map(|album| (album.id.clone(), Source::Album))
                .collect()
        }
        _ => return Task::none(),
    };
    if visible.is_empty() {
        return Task::none();
    }
    let id = Uuid::new_v4();
    let token = Arc::new(id);
    let active = Arc::downgrade(&token);
    d.shelf.art.loading = Some(token);
    let stamp = d.stamp;
    Task::perform(
        async move {
            tokio::task::spawn_blocking(move || load(&store, visible, active))
                .await
                .unwrap_or_default()
        },
        move |pics| event(stamp, Event::Shelf(Control::Loaded(id, pics))),
    )
}
