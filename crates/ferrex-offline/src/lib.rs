//! A private, per-login media store for native players.
//!
//! The host owns the installation identifier and a random 32-byte key in
//! its credential store. There is no network or credential fallback. Open
//! one shelf for a remembered login. Close it on account change and destroy
//! the key on logout. Call blocking I/O methods off the UI and audio threads.
mod disk;
mod text;
pub use text::CatalogSavedSubtitle;
mod lists;
pub use lists::{
    CatalogLocalList, CatalogLocalOrder, CatalogLocalPage, CatalogLocalStep,
};
mod playback;
pub use playback::PlaybackRights;
#[cfg(test)]
mod tests;

use disk::Disk;
pub use disk::random_key;
use ferrex_client_core::{
    catalog::{
        CatalogDownload, CatalogOfflineEvent, CatalogSync, CatalogTarget,
        CatalogTitle,
    },
    feature::FeatureGrant,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
    sync::{Arc, RwLock, Weak},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;
use zeroize::Zeroizing;

/// Range requests and disk blocks are bounded independently of the file.
/// This is within the regular catalog transport's range limit.
pub const BLOCK: u64 = 512 * 1024;
const MAX_COVER: usize = 1_048_576;
const MAX_ITEMS: usize = 10_000;
const MAX_EVENTS: usize = 4_096;

/// Public failures contain no path, credential or private metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Storage,
    Busy,
    Quota,
    Damaged,
    Denied,
    Expired,
    Incomplete,
    Clock,
}

impl From<std::io::Error> for Error {
    fn from(_: std::io::Error) -> Self {
        Self::Storage
    }
}
impl From<serde_json::Error> for Error {
    fn from(_: serde_json::Error) -> Self {
        Self::Damaged
    }
}

type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogDownloadEntry {
    pub key: String,
    pub title: CatalogTitle,
    pub album: Option<String>,
    pub artist: Option<String>,
    pub video: bool,
    pub audio_kbps: Option<u16>,
    pub byte_len: u64,
    pub received: u64,
    pub expires_ms: i64,
    pub disc: Option<u16>,
    pub track: Option<u16>,
    pub duration_ms: Option<u64>,
    pub resume_ms: Option<u64>,
    /// The server kept its newer position. Derived from the permit on read.
    #[serde(skip)]
    pub local_position_only: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Pin {
    summary: CatalogDownloadEntry,
    permit: String,
    revision: i64,
    write_position: bool,
    reserved: u64,
    #[serde(default)]
    has_subtitles: bool,
    issued_ms: i64,
    policy_revision: i64,
    corpus_revision: i64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Index {
    items: BTreeMap<String, Pin>,
    pending: VecDeque<CatalogOfflineEvent>,
    #[serde(flatten)]
    lists: lists::Orders,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    limit_gib: Option<u16>,
    last_use: i64,
}

const GIB: u64 = 1 << 30;
const LIMITS_GIB: [u16; 9] = [1, 2, 4, 8, 16, 32, 64, 128, 256];

/// A locked directory for one account and installation.
pub struct Shelf {
    disk: Disk,
    installation: String,
    server: String,
    account: String,
    index: Index,
    quota: u64,
    start: (i64, Instant),
    active: Arc<RwLock<playback::Active>>,
    closed: bool,
    current: Option<(FeatureGrant, Vec<String>, u8)>,
    // One sync attempt only. A reconnect retries the original events.
    deferred: Vec<CatalogTarget>,
}

impl std::fmt::Debug for CatalogDownloadEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CatalogDownloadEntry")
            .finish_non_exhaustive()
    }
}
impl std::fmt::Debug for Shelf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shelf").finish_non_exhaustive()
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Invalid => "The download changed. Open the title again.",
            Self::Storage => "Check available device storage.",
            Self::Busy => "This download library is open elsewhere.",
            Self::Quota => "The download limit has been reached.",
            Self::Damaged => {
                "The saved copy could not be verified. Download it again."
            }
            Self::Denied => "This login no longer has access.",
            Self::Expired => "Reconnect to renew this download.",
            Self::Incomplete => "This download is incomplete.",
            Self::Clock => "Check the clock on this device.",
        })
    }
}
impl std::error::Error for Error {}

fn uuid(value: &str) -> bool {
    Uuid::parse_str(value)
        .is_ok_and(|id| !id.is_nil() && id.to_string() == value)
}
fn digest(fields: &[&str]) -> String {
    let mut h = Sha256::new();
    for field in fields {
        h.update((field.len() as u64).to_be_bytes());
        h.update(field.as_bytes());
    }
    format!("{:x}", h.finalize())
}

fn representation(d: &CatalogDownload) -> String {
    digest(&[
        "media",
        &d.title.target.library,
        &d.title.target.item,
        &d.edition,
        &d.rendition,
        &d.playback.part,
        &d.manifest_revision.to_string(),
        &d.asset_revision.to_string(),
        &d.playback.audio_kbps.unwrap_or_default().to_string(),
        &d.media_type,
        &d.byte_len.to_string(),
    ])
}

fn wall() -> Result<i64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Clock)?
        .as_millis()
        .try_into()
        .map_err(|_| Error::Clock)
}

impl Shelf {
    /// Use only an app-private, non-backed-up directory. A fresh random
    /// installation and secret belong to each remembered login generation.
    /// The supplied quota is an absolute ceiling. Until the user chooses a
    /// budget, reserve at most 16 GiB within that ceiling.
    pub fn open(
        root: &Path,
        secret: Vec<u8>,
        installation: String,
        server: String,
        account: String,
        quota: u64,
    ) -> Result<Self> {
        let input = Zeroizing::new(secret);
        if ![&installation, &server, &account]
            .into_iter()
            .all(|v| uuid(v))
            || quota == 0
        {
            return Err(Error::Invalid);
        }
        let key = Zeroizing::new(
            input.as_slice().try_into().map_err(|_| Error::Invalid)?,
        );
        let disk = Disk::open(
            root,
            digest(&["account", &installation, &server, &account]),
            key,
        )?;
        let index: Index = match disk.load("index")? {
            Some(v) => serde_json::from_slice(&v)?,
            None => Index::default(),
        };
        if index.limit_gib.is_some_and(|g| !LIMITS_GIB.contains(&g))
            || index.items.len() > MAX_ITEMS
            || index.pending.len() > MAX_EVENTS
            || !index.valid_lists()
            || index.items.iter().any(|(id, p)| {
                id != &p.summary.key
                    || id.len() != 64
                    || !id.bytes().all(|c| c.is_ascii_hexdigit())
            })
        {
            return Err(Error::Damaged);
        }
        let mut shelf = Self {
            disk,
            installation,
            server,
            account,
            index,
            quota,
            start: (wall()?, Instant::now()),
            closed: false,
            current: None,
            deferred: Vec::new(),
            active: Default::default(),
        };
        let now = shelf.now()?;
        shelf.index.last_use = now;
        shelf.persist()?;
        Ok(shelf)
    }

    /// Account namespace supplied by the local credential store.
    pub fn installation(&self) -> &str {
        &self.installation
    }

    fn now(&self) -> Result<i64> {
        if self.closed {
            return Err(Error::Denied);
        }
        playback::now(self.start, self.index.last_use)
    }

    fn persist(&self) -> Result<()> {
        self.refresh_playback()?;
        self.disk.store("index", &serde_json::to_vec(&self.index)?)
    }

    fn pin(&self, id: &str) -> Result<&Pin> {
        let now = self.now()?;
        let pin = self.index.items.get(id).ok_or(Error::Denied)?;
        if now >= pin.summary.expires_ms {
            return Err(Error::Expired);
        }
        Ok(pin)
    }

    fn budget(&self) -> u64 {
        self.quota
            .min(u64::from(self.index.limit_gib.unwrap_or(16)) * GIB)
    }

    fn reserved(&self, excluding: Option<&str>) -> u64 {
        self.index
            .items
            .iter()
            .filter(|(key, _)| Some(key.as_str()) != excluding)
            .fold(0_u64, |total, (_, pin)| total.saturating_add(pin.reserved))
    }

    fn limits(&self, reserved: u64) -> Vec<u16> {
        // An empty store may survive a policy change. Avoid advertising
        // Downloads to someone with no eligible libraries, including on a
        // fresh offline restart where the previous grants cannot be checked.
        if self.index.items.is_empty()
            && !self.current.as_ref().is_some_and(|(grant, enabled, days)| {
                *days > 0
                    && enabled.iter().any(|id| {
                        grant
                            .permitted_libraries
                            .iter()
                            .any(|lib| lib.eq_ignore_ascii_case(id))
                    })
            })
        {
            return vec![];
        }
        LIMITS_GIB
            .into_iter()
            .filter(|n| {
                let cap = u64::from(*n) * GIB;
                reserved <= cap && cap <= self.quota
            })
            .collect()
    }

    /// Resize the local budget. Never evict a download, an unfinished
    /// transfer or its pending history to fit a smaller value.
    pub fn set_limit(&mut self, gib: u16) -> Result<()> {
        self.now()?;
        if !self.limits(self.reserved(None)).contains(&gib) {
            return Err(Error::Quota);
        }
        let old = self.index.limit_gib.replace(gib);
        if let Err(error) = self.persist() {
            self.index.limit_gib = old;
            return Err(error);
        }
        Ok(())
    }

    /// Reserve space before starting a download. A renewal of the same
    /// representation keeps verified blocks. Replacing an edition never
    /// borrows bytes from a different source or audio quality.
    pub fn begin(
        &mut self,
        copy: CatalogDownload,
        cover: Option<Vec<u8>>,
    ) -> Result<CatalogDownloadEntry> {
        self.begin_with_subtitles(copy, cover, Vec::new())
    }

    /// Reserve checked text and media together. Renewal replaces the old
    /// set, including a deliberate change to embedded tracks only.
    pub fn begin_with_subtitles(
        &mut self,
        mut copy: CatalogDownload,
        cover: Option<Vec<u8>>,
        tracks: Vec<CatalogSavedSubtitle>,
    ) -> Result<CatalogDownloadEntry> {
        let now = self.now()?;
        let (grant, libraries, days) =
            self.current.as_ref().ok_or(Error::Denied)?;
        if *days == 0
            || copy.policy_revision != grant.policy_revision
            || copy.corpus_revision != grant.corpus_revision
            || !libraries.contains(&copy.title.target.library)
            || !grant
                .permitted_libraries
                .iter()
                .any(|l| l.eq_ignore_ascii_case(&copy.title.target.library))
            || copy.expires_ms.saturating_sub(copy.issued_ms)
                > i64::from(*days) * 86_400_000
        {
            return Err(Error::Denied);
        }
        if copy.server != self.server
            || copy.account != self.account
            || copy.installation != self.installation
        {
            return Err(Error::Denied);
        }
        if copy.expires_ms <= now {
            return Err(Error::Expired);
        }
        if copy.issued_ms <= 0
            || copy.issued_ms > now.saturating_add(300_000)
            || !(1..=30 * 86_400_000_i64)
                .contains(&copy.expires_ms.saturating_sub(copy.issued_ms))
            || !(1..=64 * 1024 * 1024 * 1024_u64).contains(&copy.byte_len)
            || copy.manifest_revision < 1
            || copy.asset_revision < 1
            || copy.playback.revision < 0
            || copy.policy_revision < 1
            || copy.corpus_revision < 1
            || ![
                &copy.permit,
                &copy.edition,
                &copy.rendition,
                &copy.playback.part,
                &copy.title.target.library,
                &copy.title.target.item,
            ]
            .into_iter()
            .all(|v| uuid(v))
            || !matches!(
                copy.title.kind.as_str(),
                "music.recording" | "tv.episode" | "film.movie"
            )
            || !copy.title.available
            || copy.title.title.len() > 4096
            || !matches!(copy.playback.audio_kbps, None | Some(128 | 256))
            || cover.as_ref().is_some_and(|v| v.len() > MAX_COVER)
        {
            return Err(Error::Invalid);
        }
        copy.title.cover_path = None;
        if let Some(media) = &mut copy.media {
            media.rooms.clear();
            media.related.clear();
        }
        let key = representation(&copy);
        let info = serde_json::to_vec(&copy)?;
        if info.len() > 512 * 1024 {
            return Err(Error::Invalid);
        }
        let subtitles = text::pack(&copy, tracks)?;
        let has_subtitles = subtitles.is_some();
        let reserved = copy.byte_len
            + subtitles.as_ref().map_or(0, |t| t.len() as u64 + 28)
            + copy.byte_len.div_ceil(BLOCK) * 28
            + info.len() as u64
            + cover.as_ref().map_or(0, |v| v.len() as u64)
            + 56;
        let used = self.reserved(Some(&key));
        if used.saturating_add(reserved) > self.budget()
            || (self.index.items.len() >= MAX_ITEMS
                && !self.index.items.contains_key(&key))
        {
            return Err(Error::Quota);
        }
        let received = self.disk.received(&key, copy.byte_len)?;
        let mut summary = CatalogDownloadEntry {
            key: key.clone(),
            title: copy.title,
            album: copy.album,
            video: copy.playback.video,
            disc: copy.media.as_ref().and_then(|m| m.disc),
            track: copy.media.as_ref().and_then(|m| m.track),
            artist: copy
                .media
                .as_ref()
                .and_then(|v| v.artists.first().cloned()),
            byte_len: copy.byte_len,
            received,
            expires_ms: copy.expires_ms,
            duration_ms: copy.playback.duration_ms,
            audio_kbps: copy.playback.audio_kbps,
            resume_ms: copy.playback.resume_ms,
            local_position_only: false,
        };
        let mut revision = copy.playback.revision;
        let mut write_position = true;
        if let Some(old) = self.index.items.get(&key)
            && self
                .index
                .pending
                .iter()
                .any(|e| e.target == summary.title.target)
        {
            summary.resume_ms = old.summary.resume_ms;
            revision = old.revision;
            write_position = old.write_position;
            summary.local_position_only = !write_position;
        }
        self.disk.store(&format!("{key}.info"), &info)?;
        if let Some(bytes) = cover {
            self.disk.store(&format!("{key}.cover"), &bytes)?;
        } else {
            self.disk.remove(&format!("{key}.cover"))?;
        }
        if let Some(data) = subtitles {
            self.disk.store(&format!("{key}.words"), &data)?;
        } else {
            self.disk.remove(&format!("{key}.words"))?;
        }
        let old = self.index.items.insert(
            key.clone(),
            Pin {
                summary: summary.clone(),
                permit: copy.permit,
                revision,
                write_position,
                reserved,
                has_subtitles,
                issued_ms: copy.issued_ms,
                policy_revision: copy.policy_revision,
                corpus_revision: copy.corpus_revision,
            },
        );
        self.index.last_use = now;
        if let Err(error) = self.persist() {
            if let Some(pin) = old {
                self.index.items.insert(key, pin);
            } else {
                self.index.items.remove(&key);
            }
            return Err(error);
        }
        Ok(summary)
    }

    /// Accept one checked byte range. The host must also verify its total
    /// length and MIME type against the permit on each HTTP response.
    pub fn append(
        &mut self,
        key: &str,
        permit: &str,
        offset: u64,
        bytes: &[u8],
    ) -> Result<u64> {
        let pin = self.pin(key)?;
        if pin.permit != permit {
            return Err(Error::Denied);
        }
        let len = pin.summary.byte_len;
        let end = self.disk.append(key, len, offset, bytes)?;
        self.index
            .items
            .get_mut(key)
            .ok_or(Error::Denied)?
            .summary
            .received = end;
        if end == len {
            self.index.last_use = self.now()?;
            self.persist()?;
        }
        Ok(end)
    }

    /// A bounded directory. Expired copies are visible only for renewal
    /// and removal. Playback and cover reads independently check the grant.
    pub fn entries(
        &self,
        start: u32,
        limit: u32,
    ) -> Result<Vec<CatalogDownloadEntry>> {
        Ok(self.page(None, start, limit)?.rows)
    }

    /// Remove a saved copy. An already completed listen has its own receipt.
    pub fn remove(&mut self, key: &str) -> Result<()> {
        self.now()?;
        let old = self.index.items.remove(key).ok_or(Error::Denied)?;
        let before = self.index.lists.clone();
        self.index.lists.retain(|_, list| {
            list.remove_copy(key);
            !list.keys.is_empty()
        });
        if let Err(error) = self.persist() {
            self.index.items.insert(key.to_owned(), old);
            self.index.lists = before;
            return Err(error);
        }
        self.disk.remove_item(key)
    }

    /// Called when a fresh verified directory arrives, before presenting
    /// any copies. Loss of a library, a feature or the right to download
    /// takes effect immediately. A different account is never substituted.
    pub fn reconcile(
        &mut self,
        grant: &FeatureGrant,
        enabled: &[String],
        days: u8,
    ) -> Result<()> {
        if grant.validate().is_err()
            || !self.account.eq_ignore_ascii_case(&grant.account_id)
            || !self.server.eq_ignore_ascii_case(&grant.server_id)
            || days > 30
        {
            self.close_playback();
            return Err(Error::Denied);
        }
        let now = self.now()?;
        let allowed = |lib: &str| {
            days > 0
                && enabled.iter().any(|l| l == lib)
                && grant
                    .permitted_libraries
                    .iter()
                    .any(|l| l.eq_ignore_ascii_case(lib))
        };
        let mut removed = vec![];
        self.index.items.retain(|key, p| {
            if !allowed(&p.summary.title.target.library) {
                removed.push(key.clone());
                return false;
            }
            p.summary.expires_ms = p
                .summary
                .expires_ms
                .min(p.issued_ms.saturating_add(i64::from(days) * 86_400_000));
            true
        });
        self.index.pending.retain(|e| allowed(&e.target.library));
        // A playlist title or order can itself disclose membership. Retire
        // the whole snapshot on lost library access, keeping unrelated pins.
        let remaining = &self.index.items;
        self.index.lists.retain(|_, list| {
            list.library.as_deref().is_none_or(allowed)
                && list.keys.iter().all(|key| remaining.contains_key(key))
        });
        self.current = Some((grant.clone(), enabled.to_vec(), days));
        self.deferred.clear();
        self.index.last_use = now;
        if let Err(error) = self.persist() {
            self.close_playback();
            return Err(error);
        }
        for key in removed {
            self.disk.remove_item(&key)?;
        }
        Ok(())
    }

    /// Invalidate every open range reader and delete this login's records.
    /// The host also destroys its local wrapping key on sign-out.
    pub fn erase(&mut self) -> Result<()> {
        self.close_playback();
        let old = std::mem::take(&mut self.index);
        self.disk.remove("index")?;
        for id in old.items.keys() {
            self.disk.remove_item(id)?;
        }
        Ok(())
    }
}
