//! Order snapshots live alongside the encrypted index. A playlist holds
//! occurrences, never a second copy of a song. Write its new membership
//! only after all requested representations arrive.
use super::*;

const MAX_LISTS: usize = 256;
const MAX_SLOTS: usize = 32_768;

/// Native collections can span several libraries. Keep the old single-library
/// JSON map and its validation intact. Older readers can continue to open all
/// of their lists and pins without misinterpreting a cross-library order.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Orders {
    #[serde(default)]
    lists: BTreeMap<String, Collection>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    collection_orders: BTreeMap<String, Collection>,
}

impl Orders {
    fn iter(&self) -> impl Iterator<Item = (&String, &Collection)> {
        self.lists.iter().chain(&self.collection_orders)
    }
    fn iter_mut(&mut self) -> impl Iterator<Item = (&String, &mut Collection)> {
        self.lists.iter_mut().chain(&mut self.collection_orders)
    }
    fn values(&self) -> impl Iterator<Item = &Collection> {
        self.lists.values().chain(self.collection_orders.values())
    }
    fn len(&self) -> usize {
        self.lists.len() + self.collection_orders.len()
    }
    fn get(&self, key: &str) -> Option<&Collection> {
        self.lists
            .get(key)
            .or_else(|| self.collection_orders.get(key))
    }
    fn get_mut(&mut self, key: &str) -> Option<&mut Collection> {
        self.lists
            .get_mut(key)
            .or_else(|| self.collection_orders.get_mut(key))
    }
    fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
    fn remove(&mut self, key: &str) -> Option<Collection> {
        self.lists
            .remove(key)
            .or_else(|| self.collection_orders.remove(key))
    }
    fn insert(&mut self, key: String, list: Collection) -> Option<Collection> {
        if list.library.is_some() {
            self.lists.insert(key, list)
        } else {
            self.collection_orders.insert(key, list)
        }
    }
    pub(super) fn retain(
        &mut self,
        mut keep: impl FnMut(&String, &mut Collection) -> bool,
    ) {
        self.lists.retain(&mut keep);
        self.collection_orders.retain(keep);
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Collection {
    // Older indexes contain only lists made with ordinary library history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    independent: Option<LocalPlace>,
    // A downloaded album keeps the release order separately from any
    // user playlist containing the same files.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    album: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) library: Option<String>,
    name: String,
    pub(super) keys: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct LocalPlace {
    version: String,
    position: Option<(u32, u64)>,
}

impl LocalPlace {
    fn resume(&self, at: u32, duration: Option<u64>) -> Option<u64> {
        self.position.and_then(|(slot, ms)| {
            (slot == at && ms < duration.unwrap_or(i64::MAX as u64))
                .then_some(ms)
        })
    }
}

impl Collection {
    pub(super) fn remove_copy(&mut self, key: &str) {
        if !self.keys.iter().any(|k| k == key) {
            return;
        }
        if let Some(b) = &mut self.independent {
            b.version = Uuid::new_v4().to_string();
            b.position = b.position.and_then(|(slot, ms)| {
                let before = self.keys.get(..slot as usize)?;
                (self.keys.get(slot as usize)? != key).then(|| {
                    (
                        before.iter().filter(|k| k.as_str() != key).count()
                            as u32,
                        ms,
                    )
                })
            });
        }
        self.keys.retain(|k| k != key);
    }
}

/// A repeated copy in an Independent list has its own location. The
/// snapshot ID keeps an old player from checkpointing a replacement list.
#[derive(Clone, PartialEq, Eq)]
pub struct CatalogLocalStep {
    /// Local download key. May occur more than once in a list.
    pub key: String,
    /// Zero-based position in the saved list, including unavailable rows.
    pub slot: u32,
    /// Snapshot handle for a device-only bookmark.
    pub independent: Option<String>,
}

/// A saved album, collection or playlist in its downloaded order.
#[derive(Clone, PartialEq, Eq)]
pub struct CatalogLocalList {
    /// This is the release order rather than an edited listening order.
    pub album: bool,
    /// Whether this snapshot contributes to library history.
    pub record_listens: bool,
    /// Local list handle scoped to this store.
    pub id: String,
    /// Display name at the time of download.
    pub name: String,
    /// Number of entries, including repeats.
    pub count: u32,
}

/// One page of downloads with storage use and saved orders.
#[derive(Clone, PartialEq, Eq)]
pub struct CatalogLocalPage {
    /// Full reservations include incomplete transfers, artwork and subtitles.
    pub reserved_bytes: u64,
    /// Maximum reservation for this store.
    pub limit_bytes: u64,
    /// Available storage choices in GiB.
    pub limits_gib: Vec<u16>,
    /// Saved orders for this account.
    pub lists: Vec<CatalogLocalList>,
    /// List handle or the root downloads view when absent.
    pub selected: Option<String>,
    /// Requested window in display order.
    pub rows: Vec<CatalogDownloadEntry>,
}

/// Playback order after omitting unavailable files.
#[derive(Clone, PartialEq, Eq)]
pub struct CatalogLocalOrder {
    /// Playable occurrences in saved order.
    pub steps: Vec<CatalogLocalStep>,
    /// Zero-based initial step in this filtered order.
    pub index: u32,
}

macro_rules! redacted {
    ($($kind:ident),+)=>{$(
        impl std::fmt::Debug for $kind {
            fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {
                f.debug_struct(stringify!($kind)).finish_non_exhaustive()
            }
        }
    )+};
}
redacted!(
    CatalogLocalStep,
    CatalogLocalList,
    CatalogLocalPage,
    CatalogLocalOrder
);

impl Index {
    pub(super) fn valid_lists(&self) -> bool {
        self.lists.len() <= MAX_LISTS
            && self.lists.values().map(|l| l.keys.len()).sum::<usize>()
                <= MAX_SLOTS
            && self.lists.iter().all(|(key, list)| {
                key.len() == 64
                    && match &list.library {
                        Some(library) => {
                            uuid(library)
                                && !self
                                    .lists
                                    .collection_orders
                                    .contains_key(key)
                        }
                        None => !self.lists.lists.contains_key(key),
                    }
                    && !list.keys.is_empty()
                    && list.independent.as_ref().is_none_or(|mark| {
                        uuid(&mark.version)
                            && mark.position.is_none_or(|(slot, ms)| {
                                ms > 0
                                    && ms < i64::MAX as u64
                                    && (slot as usize) < list.keys.len()
                            })
                    })
                    && !list.name.trim().is_empty()
                    && list.name.len() <= 512
                    && !list.name.chars().any(char::is_control)
                    && list.keys.iter().all(|k| {
                        self.items.get(k).is_some_and(|p| {
                            list.library.as_ref().is_none_or(|l| {
                                &p.summary.title.target.library == l
                            })
                        })
                    })
            })
    }
}

impl Shelf {
    /// A new download of the same playlist replaces its order atomically.
    pub fn save_list(
        &mut self,
        library: String,
        id: String,
        name: String,
        keys: Vec<String>,
    ) -> Result<()> {
        self.save_order(library, id, name, keys, true)
    }

    /// Snapshot a complete list for this device. An Independent renewal
    /// carries its position only if all download keys and slots still agree.
    pub fn save_order(
        &mut self,
        library: String,
        id: String,
        name: String,
        keys: Vec<String>,
        record_listens: bool,
    ) -> Result<()> {
        self.write_order(Some(library), id, name, keys, record_listens, false)
    }

    /// Link completed, independently authorized pins to a saved collection.
    /// Materialized play order has its own slot identities and local progress.
    pub fn save_collection(
        &mut self,
        id: String,
        name: String,
        keys: Vec<String>,
        record_listens: bool,
    ) -> Result<()> {
        self.write_order(None, id, name, keys, record_listens, false)
    }

    /// Publish the album only after all tracks are pinned. Use a distinct
    /// key space so an album cannot replace an independent playlist.
    pub fn save_album(
        &mut self,
        library: String,
        id: String,
        name: String,
        keys: Vec<String>,
    ) -> Result<()> {
        self.write_order(Some(library), id, name, keys, true, true)
    }

    fn write_order(
        &mut self,
        library: Option<String>,
        id: String,
        name: String,
        keys: Vec<String>,
        record_listens: bool,
        album: bool,
    ) -> Result<()> {
        if !uuid(&id)
            || library.as_deref().is_some_and(|l| !uuid(l))
            || keys.is_empty()
            || keys.len() > MAX_SLOTS
        {
            return Err(Error::Invalid);
        }
        let (grant, enabled, days) =
            self.current.as_ref().ok_or(Error::Denied)?;
        if *days == 0 {
            return Err(Error::Denied);
        }
        let key = match &library {
            Some(library) => {
                digest(&[if album { "album" } else { "list" }, library, &id])
            }
            None => digest(&["collection", &id]),
        };
        if self.index.lists.len() >= MAX_LISTS
            && !self.index.lists.contains_key(&key)
        {
            return Err(Error::Quota);
        }
        for entry in &keys {
            let pin = self.pin(entry)?;
            let shelf = &pin.summary.title.target.library;
            if library.as_ref().is_some_and(|scope| shelf != scope)
                || !enabled.contains(shelf)
                || !grant
                    .permitted_libraries
                    .iter()
                    .any(|l| l.eq_ignore_ascii_case(shelf))
            {
                return Err(Error::Denied);
            }
            if pin.summary.received != pin.summary.byte_len {
                return Err(Error::Incomplete);
            }
        }
        // An offline renewal can replace the permit without changing any
        // bytes. Carry a mark only across the exact same order and files.
        // Fresh handles still prevent an old renderer from overwriting it.
        let independent = (!record_listens).then(|| {
            let position = self
                .index
                .lists
                .get(&key)
                .filter(|before| before.keys == keys)
                .and_then(|before| before.independent.as_ref()?.position)
                .filter(|&(slot, ms)| {
                    keys.get(slot as usize)
                        .and_then(|k| self.index.items.get(k))
                        .is_some_and(|pin| {
                            ms < pin
                                .summary
                                .duration_ms
                                .unwrap_or(i64::MAX as u64)
                        })
                });
            LocalPlace {
                version: Uuid::new_v4().to_string(),
                position,
            }
        });
        let before = self.index.lists.insert(
            key.clone(),
            Collection {
                album,
                independent,
                library,
                name,
                keys,
            },
        );
        let result = if self.index.valid_lists() {
            self.persist()
        } else {
            Err(Error::Invalid)
        };
        if let Err(error) = result {
            if let Some(old) = before {
                self.index.lists.insert(key, old);
            } else {
                self.index.lists.remove(&key);
            }
            return Err(error);
        }
        Ok(())
    }

    /// Removing a playlist keeps the individual downloads.
    pub fn remove_list(&mut self, key: &str) -> Result<()> {
        self.now()?;
        let old = self.index.lists.remove(key).ok_or(Error::Denied)?;
        if let Err(error) = self.persist() {
            self.index.lists.insert(key.to_owned(), old);
            return Err(error);
        }
        Ok(())
    }

    fn ordered(
        &self,
        selected: Option<&str>,
    ) -> Result<Vec<&CatalogDownloadEntry>> {
        if let Some(id) = selected {
            let list = self.index.lists.get(id).ok_or(Error::Denied)?;
            return list
                .keys
                .iter()
                .map(|k| {
                    self.index
                        .items
                        .get(k)
                        .map(|p| &p.summary)
                        .ok_or(Error::Damaged)
                })
                .collect();
        }
        let mut items: Vec<_> =
            self.index.items.values().map(|p| &p.summary).collect();
        items.sort_by_cached_key(|v| {
            (
                v.album.as_deref().unwrap_or("").to_lowercase(),
                v.disc.unwrap_or(1),
                v.track.unwrap_or(u16::MAX),
                v.title.title.to_lowercase(),
                v.key.clone(),
            )
        });
        Ok(items)
    }

    /// Restore the directory and one selected page under the same grant.
    pub fn page(
        &self,
        list: Option<&str>,
        start: u32,
        limit: u32,
    ) -> Result<CatalogLocalPage> {
        self.now()?;
        let mut lists = self
            .index
            .lists
            .iter()
            .map(|(id, l)| CatalogLocalList {
                id: id.clone(),
                album: l.album,
                name: l.name.clone(),
                count: l.keys.len() as u32,
                record_listens: l.independent.is_none(),
            })
            .collect::<Vec<_>>();
        lists.sort_by_cached_key(|l| l.name.to_lowercase());
        let selected = list
            .filter(|id| self.index.lists.contains_key(*id))
            .map(str::to_owned);
        let mark = selected
            .as_ref()
            .and_then(|id| self.index.lists.get(id))
            .and_then(|list| list.independent.as_ref());
        let rows = self
            .ordered(selected.as_deref())?
            .into_iter()
            .enumerate()
            .skip(start as usize)
            .take(limit.min(100) as usize)
            .map(|(at, v)| {
                let mut row = v.clone();
                if let Some(mark) = mark {
                    row.resume_ms = mark.resume(at as u32, v.duration_ms);
                }
                let pin = self.index.items.get(&v.key).ok_or(Error::Invalid)?;
                row.local_position_only = mark.is_none() && !pin.write_position;
                row.received = self.disk.received(&v.key, v.byte_len)?;
                Ok(row)
            })
            .collect::<Result<_>>()?;
        let reserved_bytes = self.reserved(None);
        Ok(CatalogLocalPage {
            reserved_bytes,
            limit_bytes: self.budget(),
            limits_gib: self.limits(reserved_bytes),
            lists,
            selected,
            rows,
        })
    }

    /// Snapshot the selected occurrence independently of a page boundary.
    /// A root video plays on its own. A playlist can intentionally mix video
    /// and audio. A removed or changed selection must be re-read.
    pub fn order(
        &self,
        list: Option<&str>,
        at: u32,
        key: &str,
    ) -> Result<CatalogLocalOrder> {
        let now = self.now()?;
        let rows = self.ordered(list)?;
        let first = rows
            .get(at as usize)
            .filter(|v| v.key == key)
            .ok_or(Error::Denied)?;
        if first.expires_ms <= now {
            return Err(Error::Expired);
        }
        if first.received != first.byte_len {
            return Err(Error::Incomplete);
        }
        let independent = list
            .and_then(|id| self.index.lists.get(id))
            .and_then(|l| l.independent.as_ref());
        let step = |slot: u32, key: &str| CatalogLocalStep {
            slot,
            key: key.to_owned(),
            independent: independent.map(|b| b.version.clone()),
        };
        if list.is_none() && first.video {
            return Ok(CatalogLocalOrder {
                steps: vec![step(at, key)],
                index: 0,
            });
        }
        let mut steps = vec![];
        let mut index = None;
        for (number, row) in rows.into_iter().enumerate() {
            if row.expires_ms <= now
                || row.received != row.byte_len
                || (list.is_none() && row.video)
            {
                continue;
            }
            if number == at as usize {
                index = Some(steps.len() as u32);
            }
            steps.push(step(number as u32, &row.key));
        }
        Ok(CatalogLocalOrder {
            steps,
            index: index.ok_or(Error::Denied)?,
        })
    }
}

impl Shelf {
    fn step_place(
        &self,
        step: &CatalogLocalStep,
    ) -> Result<Option<&LocalPlace>> {
        let Some(version) = &step.independent else {
            return Ok(None);
        };
        let list = self
            .index
            .lists
            .values()
            .find(|l| {
                l.independent
                    .as_ref()
                    .is_some_and(|m| &m.version == version)
            })
            .ok_or(Error::Denied)?;
        if list.keys.get(step.slot as usize) != Some(&step.key) {
            return Err(Error::Denied);
        }
        Ok(list.independent.as_ref())
    }

    /// Caption and expiry for the exact playable occurrence. The list can
    /// contain repeated recordings and gaps between available downloads.
    /// Neither reading a caption nor moving through pages opens a decoder.
    pub fn step_label(&self, step: &CatalogLocalStep) -> Result<(String, i64)> {
        self.step_place(step)?;
        let pin = self.pin(&step.key)?;
        if self.disk.received(&step.key, pin.summary.byte_len)?
            != pin.summary.byte_len
        {
            return Err(Error::Incomplete);
        }
        Ok((pin.summary.title.title.clone(), pin.summary.expires_ms))
    }

    /// Only the playlist stores this position. A direct open of the same
    /// encrypted copy still sees the listener's personal resume point.
    pub fn open_step(
        &mut self,
        step: &CatalogLocalStep,
    ) -> Result<CatalogDownload> {
        let mut item = self.open_item(&step.key)?;
        if let Some(place) = self.step_place(step)? {
            item.playback.resume_ms =
                place.resume(step.slot, item.playback.duration_ms);
        }
        Ok(item)
    }

    /// Record progress for this occurrence. Independent playback changes
    /// only the local bookmark and produces no playback receipt.
    pub fn checkpoint_step(
        &mut self,
        step: &CatalogLocalStep,
        permit: &str,
        source_ms: u64,
        played_ms: u64,
        finished: bool,
        settle: bool,
    ) -> Result<()> {
        let Some(version) = &step.independent else {
            return self.checkpoint(
                &step.key, permit, source_ms, played_ms, finished, settle,
            );
        };
        let now = self.now()?;
        let pin = self.pin(&step.key)?;
        if pin.permit != permit {
            return Err(Error::Denied);
        }
        if (finished && (!settle || source_ms != 0))
            || source_ms >= pin.summary.duration_ms.unwrap_or(i64::MAX as u64)
        {
            return Err(Error::Invalid);
        }
        let Some((id, list)) = self.index.lists.iter_mut().find(|(_, l)| {
            l.independent
                .as_ref()
                .is_some_and(|m| &m.version == version)
        }) else {
            // A removed or replaced order cannot receive a late Stop.
            return Ok(());
        };
        if list.keys.get(step.slot as usize) != Some(&step.key) {
            return Err(Error::Denied);
        }
        let id = id.clone();
        let place = list.independent.as_mut().ok_or(Error::Denied)?;
        let before = place.position;
        place.position = (source_ms > 0).then_some((step.slot, source_ms));
        self.index.last_use = now;
        if let Err(err) = self.persist() {
            if let Some(place) = self
                .index
                .lists
                .get_mut(&id)
                .and_then(|l| l.independent.as_mut())
            {
                place.position = before;
            }
            return Err(err);
        }
        Ok(())
    }
}
