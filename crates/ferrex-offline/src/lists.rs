//! Order snapshots live alongside the encrypted index. A playlist holds
//! occurrences, never a second copy of a song. Write its new membership
//! only after all requested representations arrive.
use super::*;

const MAX_LISTS: usize = 256;
const MAX_SLOTS: usize = 32_768;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Collection {
    pub(super) library: String,
    name: String,
    pub(super) keys: Vec<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct CatalogLocalList {
    pub id: String,
    pub name: String,
    pub count: u32,
}

#[derive(Clone, PartialEq, Eq)]
pub struct CatalogLocalPage {
    /// Full reservations include incomplete transfers, artwork and subtitles.
    pub reserved_bytes: u64,
    pub limit_bytes: u64,
    pub limits_gib: Vec<u16>,
    pub lists: Vec<CatalogLocalList>,
    pub selected: Option<String>,
    pub rows: Vec<CatalogDownloadEntry>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct CatalogLocalOrder {
    pub keys: Vec<String>,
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
redacted!(CatalogLocalList, CatalogLocalPage, CatalogLocalOrder);

impl Index {
    pub(super) fn valid_lists(&self) -> bool {
        self.lists.len() <= MAX_LISTS
            && self.lists.values().map(|l| l.keys.len()).sum::<usize>()
                <= MAX_SLOTS
            && self.lists.iter().all(|(key, list)| {
                key.len() == 64
                    && uuid(&list.library)
                    && !list.keys.is_empty()
                    && !list.name.trim().is_empty()
                    && list.name.len() <= 512
                    && !list.name.chars().any(char::is_control)
                    && list.keys.iter().all(|k| {
                        self.items.get(k).is_some_and(|p| {
                            p.summary.title.target.library == list.library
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
        if !uuid(&id)
            || !uuid(&library)
            || keys.is_empty()
            || keys.len() > MAX_SLOTS
        {
            return Err(Error::Invalid);
        }
        let (_, enabled, days) = self.current.as_ref().ok_or(Error::Denied)?;
        if *days == 0 || !enabled.contains(&library) {
            return Err(Error::Denied);
        }
        let key = digest(&["list", &library, &id]);
        if self.index.lists.len() >= MAX_LISTS
            && !self.index.lists.contains_key(&key)
        {
            return Err(Error::Quota);
        }
        for entry in &keys {
            let pin = self.pin(entry)?;
            if pin.summary.title.target.library != library {
                return Err(Error::Denied);
            }
            if pin.summary.received != pin.summary.byte_len {
                return Err(Error::Incomplete);
            }
        }
        let before = self.index.lists.insert(
            key.clone(),
            Collection {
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
                name: l.name.clone(),
                count: l.keys.len() as u32,
            })
            .collect::<Vec<_>>();
        lists.sort_by_cached_key(|l| l.name.to_lowercase());
        let selected = list
            .filter(|id| self.index.lists.contains_key(*id))
            .map(str::to_owned);
        let rows = self
            .ordered(selected.as_deref())?
            .into_iter()
            .skip(start as usize)
            .take(limit.min(100) as usize)
            .map(|v| {
                let mut row = v.clone();
                let pin = self.index.items.get(&v.key).ok_or(Error::Invalid)?;
                row.local_position_only = !pin.write_position;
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
        if list.is_none() && first.video {
            return Ok(CatalogLocalOrder {
                keys: vec![key.to_owned()],
                index: 0,
            });
        }
        let mut keys = vec![];
        let mut index = None;
        for (number, row) in rows.into_iter().enumerate() {
            if row.expires_ms <= now
                || row.received != row.byte_len
                || (list.is_none() && row.video)
            {
                continue;
            }
            if number == at as usize {
                index = Some(keys.len() as u32);
            }
            keys.push(row.key.clone());
        }
        Ok(CatalogLocalOrder {
            keys,
            index: index.ok_or(Error::Denied)?,
        })
    }
}
