//! Playback remains local until the same authenticated account has
//! reconnected. A rewind or a skipped item is not a completed listen.
use super::*;

// This lock never covers disk I/O or serialization. Platform media controls
// and the UI clock have to check a buffered item during other transfers.
#[derive(Default)]
pub(super) struct Active {
    permits: BTreeMap<String, (String, i64)>,
    last_use: i64,
}

/// A cheap, non-owning check for previously opened decoders. Dropping the
/// shelf, replacing a permit or removing access fences the decoder too.
#[derive(Clone)]
pub struct PlaybackRights {
    start: (i64, Instant),
    active: Weak<RwLock<Active>>,
}

pub(super) fn now(start: (i64, Instant), last_use: i64) -> Result<i64> {
    let wall = wall()?;
    let floor = start
        .0
        .saturating_add(start.1.elapsed().as_millis() as i64)
        .max(last_use);
    if wall.saturating_add(5_000) < floor {
        return Err(Error::Clock);
    }
    Ok(wall.max(floor))
}

impl PlaybackRights {
    /// Only permits opened on this live shelf may keep playing from a buffer.
    pub fn valid(&self, key: &str, permit: &str) -> bool {
        let Some(active) = self.active.upgrade() else {
            return false;
        };
        let Ok(active) = active.read() else {
            return false;
        };
        active.permits.get(key).is_some_and(|(id, expiry)| {
            id == permit
                && now(self.start, active.last_use).is_ok_and(|t| t < *expiry)
        })
    }
}

impl Shelf {
    pub fn playback_rights(&self) -> PlaybackRights {
        PlaybackRights {
            start: self.start,
            active: Arc::downgrade(&self.active),
        }
    }

    pub(super) fn close_playback(&mut self) {
        self.closed = true;
        if let Ok(mut active) = self.active.write() {
            active.permits.clear();
        }
    }

    pub(super) fn refresh_playback(&self) -> Result<()> {
        let mut active = self.active.write().map_err(|_| Error::Storage)?;
        active.last_use = self.index.last_use;
        active.permits.retain(|key, (permit, expiry)| {
            self.index.items.get(key).is_some_and(|item| {
                *expiry = (*expiry).min(item.summary.expires_ms);
                item.permit == *permit
            })
        });
        Ok(())
    }

    /// Return the current snapshot only when every media block is present.
    pub fn open_item(&mut self, key: &str) -> Result<CatalogDownload> {
        let pin = self.pin(key)?;
        let len = pin.summary.byte_len;
        if self.disk.received(key, len)? != len {
            return Err(Error::Incomplete);
        }
        let info = self
            .disk
            .load(&format!("{key}.info"))?
            .ok_or(Error::Damaged)?;
        let mut copy: CatalogDownload = serde_json::from_slice(&info)?;
        if copy.permit != pin.permit
            || copy.installation != self.installation
            || copy.server != self.server
            || copy.account != self.account
            || representation(&copy) != key
            || copy.byte_len != len
            || copy.title != pin.summary.title
        {
            return Err(Error::Damaged);
        }
        copy.expires_ms = pin.summary.expires_ms;
        copy.playback.resume_ms = pin.summary.resume_ms;
        copy.playback.revision = pin.revision;
        self.index.last_use = self.now()?;
        self.persist()?;
        self.active
            .write()
            .map_err(|_| Error::Storage)?
            .permits
            .insert(key.to_owned(), (copy.permit.clone(), copy.expires_ms));
        Ok(copy)
    }

    /// The currently selected copy must stay valid for every range and
    /// during pause, even after the player has buffered the entire song.
    pub fn valid(&self, key: &str, permit: &str) -> bool {
        self.pin(key).is_ok_and(|p| p.permit == permit)
    }

    pub fn cover(&self, key: &str) -> Result<Option<Vec<u8>>> {
        self.pin(key)?;
        self.disk.load(&format!("{key}.cover"))
    }

    pub fn read(
        &self,
        key: &str,
        permit: &str,
        offset: u64,
        count: u32,
    ) -> Result<Vec<u8>> {
        let p = self.pin(key)?;
        if p.permit != permit {
            return Err(Error::Denied);
        }
        let data = self.disk.read(key, p.summary.byte_len, offset, count)?;
        self.pin(key)?;
        Ok(data)
    }

    /// Persist a source position without queueing a listen. Settle once at
    /// the end of this decoder attempt, including when the user presses Stop.
    pub fn checkpoint(
        &mut self,
        key: &str,
        permit: &str,
        source_ms: u64,
        played_ms: u64,
        finished: bool,
        settle: bool,
    ) -> Result<()> {
        let now = self.now()?;
        let pin = self.pin(key)?;
        if pin.permit != permit {
            return Err(Error::Denied);
        }
        if finished && (!settle || source_ms != 0)
            || source_ms >= pin.summary.duration_ms.unwrap_or(i64::MAX as u64)
        {
            return Err(Error::Invalid);
        }
        if settle && self.index.pending.len() >= MAX_EVENTS {
            return Err(Error::Quota);
        }
        let original = pin.clone();
        let p = self.index.items.get_mut(key).ok_or(Error::Denied)?;
        if settle {
            let observed_ms = now.max(p.issued_ms);
            self.index.pending.push_back(CatalogOfflineEvent {
                operation_id: Uuid::new_v4().to_string(),
                installation: self.installation.clone(),
                permit: permit.to_owned(),
                target: p.summary.title.target.clone(),
                observed_ms,
                played_ms: played_ms.min((observed_ms - p.issued_ms) as u64),
                source_ms,
                finished,
                expected_revision: p.revision,
                write_position: p.write_position,
            });
            if p.write_position {
                p.revision = p.revision.saturating_add(1);
            }
        }
        p.summary.resume_ms = (source_ms != 0).then_some(source_ms);
        self.index.last_use = now;
        if let Err(error) = self.persist() {
            self.index.items.insert(key.to_owned(), original);
            if settle {
                self.index.pending.pop_back();
            }
            return Err(error);
        }
        Ok(())
    }

    /// At most one event may be in flight. No automatic replay of a pending
    /// write under another login or after permissions have been withdrawn.
    pub fn pending(&self) -> Result<Option<CatalogOfflineEvent>> {
        self.now()?;
        let (_, _, days) = self.current.as_ref().ok_or(Error::Denied)?;
        if *days == 0 {
            return Ok(None);
        }
        Ok(self
            .index
            .pending
            .iter()
            .find(|event| !self.deferred.contains(&event.target))
            .cloned())
    }

    /// A withdrawn interval or missing file must not block unrelated
    /// listens. Leave this event and its entire revision chain in storage.
    /// Only a fresh directory check permits a retry. A route outage must
    /// not cause an unbounded run of requests against the same endpoint.
    pub fn defer_unavailable(
        &mut self,
        operation_id: &str,
        status: u16,
    ) -> Result<()> {
        let event = self.pending()?.ok_or(Error::Invalid)?;
        if event.operation_id != operation_id
            || !matches!(status, 404 | 410 | 422)
            || self.deferred.len() >= 16
        {
            return Err(Error::Invalid);
        }
        self.deferred.push(event.target);
        Ok(())
    }

    /// A conflict on one event invalidates the predicted revisions of all
    /// later events on that target. They can still contribute listens.
    pub fn acknowledge(&mut self, receipt: &CatalogSync) -> Result<()> {
        let event = self.pending()?.ok_or(Error::Invalid)?;
        if receipt.operation_id != event.operation_id
            || receipt.revision.is_some_and(|r| {
                !event.write_position
                    || event.expected_revision.checked_add(1) != Some(r)
            })
        {
            return Err(Error::Invalid);
        }
        let index = self
            .index
            .pending
            .iter()
            .position(|e| e.operation_id == event.operation_id)
            .ok_or(Error::Invalid)?;
        let before = self.index.clone();
        self.index.pending.remove(index);
        if receipt.revision.is_none() {
            for next in &mut self.index.pending {
                if next.target == event.target {
                    next.write_position = false;
                }
            }
            for item in self.index.items.values_mut() {
                if item.summary.title.target == event.target {
                    item.write_position = false;
                }
            }
        }
        if let Err(error) = self.persist() {
            self.index = before;
            return Err(error);
        }
        Ok(())
    }
}
