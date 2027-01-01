//! Transfer through the normal authorized range client, one bounded block
//! at a time. A resumed transfer must acquire a new exact source permit.
use super::*;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

#[derive(Default)]
pub(super) struct Transfer {
    pub(super) cancelled: AtomicBool,
    pub(super) percent: AtomicU8,
}

impl Transfer {
    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }
    pub(super) fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

pub(super) async fn access<T: Send + 'static>(
    store: &Arc<SavedLibrary>,
    f: impl FnOnce(&mut offline::Shelf) -> Result<T, offline::Error>
    + Send
    + 'static,
) -> Option<T> {
    let store = store.clone();
    tokio::task::spawn_blocking(move || store.access(f))
        .await
        .ok()?
        .ok()
}

#[derive(Clone)]
pub(super) struct Network {
    pub(super) connection: CatalogConnection,
    pub(super) directory: CatalogSession,
    pub(super) grant: FeatureGrant,
}

impl Network {
    pub(super) fn current(&self) -> bool {
        self.connection
            .grant()
            .is_ok_and(|current| current == self.grant)
    }

    pub(super) async fn reconcile(
        &self,
        store: &Arc<SavedLibrary>,
    ) -> Option<()> {
        if !self.current()
            || store.server.to_string() != self.grant.server_id
            || store.account.to_string() != self.grant.account_id
        {
            return None;
        }
        let grant = self.grant.clone();
        let controls = self.directory.controls(&grant).ok()?;
        let libraries: Vec<_> = self
            .directory
            .libraries(&grant)
            .ok()?
            .into_iter()
            .filter(|f| {
                f.enabled
                    && !f.is_private
                    && (matches!(f.family.as_str(), "music" | "mixed_video")
                        || (controls.profile_downloads
                            && controls.anime_profiles.contains(&f.id)))
            })
            .map(|f| f.id)
            .collect();
        let days = controls.offline_days;
        access(store, move |s| s.reconcile(&grant, &libraries, days)).await
    }

    pub(super) async fn sync(&self, store: &Arc<SavedLibrary>) -> Option<()> {
        self.reconcile(store).await?;
        let mut complete = true;
        while let Some(event) = access(store, |s| s.pending()).await? {
            if !self.current() {
                return None;
            }
            let call = self.directory.synchronize(&self.grant, &event).ok()?;
            let reply = self.connection.exchange(&call).await;
            if !self.current() {
                return None;
            }
            match reply {
                Ok(answer) => {
                    let CatalogData::Sync(accepted) = answer.data else {
                        return None;
                    };
                    access(store, move |s| s.acknowledge(&accepted)).await?;
                }
                Err(error) => {
                    let status = error.status?;
                    access(store, move |s| {
                        s.defer_unavailable(&event.operation_id, status)
                    })
                    .await?;
                    complete = false;
                }
            }
        }
        complete.then_some(())
    }

    pub(super) async fn save(
        &self,
        store: &Arc<SavedLibrary>,
        selection: Selection,
        kbps: Option<u16>,
        job: &Transfer,
    ) -> Option<()> {
        self.reconcile(store).await?;
        let album = match &selection {
            Selection::Title(title, true) => {
                Some((title.target.clone(), title.title.clone()))
            }
            _ => None,
        };
        let mut album_revision = None;
        let (first, list) = match selection {
            Selection::Order(order) => {
                return order.save(self, store, kbps, job).await;
            }
            Selection::Title(title, false) => {
                return self
                    .save_item(store, &title.target, kbps, job)
                    .await
                    .map(|_| ());
            }
            Selection::Title(title, true) => (
                self.directory
                    .children(&title.target, "album".to_owned())
                    .ok()?,
                None,
            ),
            Selection::List(list) => {
                let call = self
                    .directory
                    .playlists(
                        &list.library,
                        CatalogListAction::Read { list: list.clone() },
                    )
                    .ok()?;
                (call, Some(list))
            }
        };
        let mut request = Some(first);
        let mut keys = Vec::new();
        let mut done =
            std::collections::HashMap::<(String, String), String>::new();
        while let Some(call) = request {
            if job.cancelled() {
                return None;
            }
            let result = self.connection.exchange(&call).await.ok()?;
            let tracks = match result.data {
                CatalogData::Children(children) if list.is_none() => {
                    let (release, _) = album.as_ref()?;
                    if children.parent != *release
                        || children.scheme != "album"
                        || album_revision
                            .replace(children.revision)
                            .is_some_and(|v| v != children.revision)
                    {
                        return None;
                    }
                    let titles = children.page?.titles;
                    if titles.len() != children.entries.len()
                        || titles.iter().zip(&children.entries).any(
                            |(item, placement)| {
                                item.target != placement.child
                                    || item.target.library != release.library
                                    || !item.available
                                    || item.gap_from.is_some()
                            },
                        )
                    {
                        return None;
                    }
                    titles
                }
                CatalogData::Playlists(page) if list.is_some() => {
                    page.entries.into_iter().map(|r| r.title).collect()
                }
                _ => return None,
            };
            if tracks.is_empty() {
                return None;
            }
            for item in tracks {
                if keys.len() >= 32_768 || job.cancelled() {
                    return None;
                }
                let identity =
                    (item.target.library.clone(), item.target.item.clone());
                let key = if let Some(stored) = done.get(&identity) {
                    stored.clone()
                } else {
                    let saved =
                        self.save_item(store, &item.target, kbps, job).await?;
                    done.insert(identity, saved.clone());
                    saved
                };
                keys.push(key);
            }
            request = result.next;
        }
        if job.cancelled() || !self.current() {
            return None;
        }
        if let Some(list) = list {
            access(store, move |s| {
                let record = list.access.is_none_or(|a| a.record_listens);
                s.save_order(list.library, list.id, list.name, keys, record)
            })
            .await?;
        } else if let Some((release, name)) = album {
            access(store, move |s| {
                s.save_album(release.library, release.item, name, keys)
            })
            .await?;
        }
        Some(())
    }

    pub(super) async fn save_item(
        &self,
        store: &Arc<SavedLibrary>,
        subject: &CatalogTarget,
        kbps: Option<u16>,
        job: &Transfer,
    ) -> Option<String> {
        if job.cancelled() || !self.current() {
            return None;
        }
        let detail = self.directory.detail(subject).ok()?;
        let CatalogData::Detail(detail) =
            self.connection.exchange(&detail).await.ok()?.data
        else {
            return None;
        };
        if &detail.summary.target != subject || !detail.summary.available {
            return None;
        }
        let open = self.directory.for_download(&detail).ok()?;
        let CatalogData::Opened(original) =
            self.connection.exchange(&open).await.ok()?.data
        else {
            return None;
        };
        let plan = if let Some(rate) = kbps
            && detail.summary.kind == "music.recording"
            && !original.playback(&self.grant).ok()?.video
        {
            original.listening_at(&self.grant, rate).ok()?
        } else {
            original
        };
        let playback = plan.playback(&self.grant).ok()?;
        if playback.audio_kbps.is_some() {
            self.connection
                .warm_audio(&plan, &playback.part)
                .await
                .ok()?;
        }
        let installation =
            access(store, |s| Ok(s.installation().to_owned())).await?;
        let call = self
            .directory
            .download(
                &self.grant,
                &plan,
                &detail,
                &installation,
                chrono::Utc::now().timestamp_millis(),
            )
            .ok()?;
        let CatalogData::Download(copy) =
            self.connection.exchange(&call).await.ok()?.data
        else {
            return None;
        };
        let cover = if detail.summary.cover_path.is_some() {
            self.connection
                .cover(&self.directory, &detail.summary)
                .await
                .ok()
        } else {
            None
        };
        if job.cancelled() || !self.current() {
            return None;
        }
        let permit = copy.permit.clone();
        let mime = copy.media_type.clone();
        let mut text = if playback.video {
            self.connection.subtitle_files(&plan, &playback.part).await
        } else {
            Vec::new()
        };
        let mut remaining = 12usize << 20;
        text.retain(|track| {
            if let Some(rest) = remaining.checked_sub(track.contents.len()) {
                remaining = rest;
                true
            } else {
                false
            }
        });
        if job.cancelled() || !self.current() {
            return None;
        }
        let row =
            access(store, move |s| s.begin_with_subtitles(*copy, cover, text))
                .await?;
        let length = row.byte_len;
        let mut offset = row.received;
        while offset < length {
            if job.cancelled() || !store.current() {
                return None;
            }
            job.percent
                .store((offset * 100 / length) as u8, Ordering::Relaxed);
            let end = length.min(offset + offline::BLOCK as u64) - 1;
            let data = self
                .connection
                .range(&plan, &playback.part, offset, end)
                .await
                .ok()?;
            if job.cancelled()
                || !self.current()
                || data.length != length
                || data.media_type != mime
                || data.bytes.len() as u64 != end - offset + 1
            {
                return None;
            }
            let key = row.key.clone();
            let token = permit.clone();
            offset = access(store, move |s| {
                s.append(&key, &token, offset, &data.bytes)
            })
            .await?;
        }
        Some(row.key)
    }
}
