//! Blocking, account-scoped I/O. Dispatch on the host's file queue.
use ferrex_client_core::{
    catalog::{
        CatalogDownload, CatalogOfflineEvent, CatalogSync, CatalogTitle,
    },
    feature::FeatureGrant,
};
use ferrex_offline::{
    CatalogDownloadEntry, CatalogLocalList, CatalogLocalOrder,
    CatalogLocalPage, CatalogLocalStep, CatalogSavedSubtitle, Error, Shelf,
};

#[uniffi::remote(Record)]
pub struct CatalogSavedSubtitle {
    pub id: String,
    pub format: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub preferred: bool,
    pub forced: bool,
    pub commentary: bool,
    pub sdh: bool,
    pub contents: String,
}

#[uniffi::remote(Record)]
pub struct CatalogLocalList {
    pub album: bool,
    pub record_listens: bool,
    pub id: String,
    pub name: String,
    pub count: u32,
}

#[uniffi::remote(Record)]
pub struct CatalogLocalPage {
    /// Full reservations include incomplete transfers, artwork and subtitles.
    pub reserved_bytes: u64,
    pub limit_bytes: u64,
    pub limits_gib: Vec<u16>,
    pub lists: Vec<CatalogLocalList>,
    pub selected: Option<String>,
    pub rows: Vec<CatalogDownloadEntry>,
}

#[uniffi::remote(Record)]
pub struct CatalogLocalStep {
    pub key: String,
    pub slot: u32,
    pub independent: Option<String>,
}

#[uniffi::remote(Record)]
pub struct CatalogLocalOrder {
    pub steps: Vec<CatalogLocalStep>,
    pub index: u32,
}
use std::{
    path::Path,
    sync::{Mutex, MutexGuard},
};

#[uniffi::remote(Record)]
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
    pub local_position_only: bool,
}

#[derive(Debug, uniffi::Error, thiserror::Error)]
pub enum DownloadError {
    #[error("{reason}")]
    Unavailable { reason: String },
}

impl From<Error> for DownloadError {
    fn from(value: Error) -> Self {
        Self::Unavailable {
            reason: value.to_string(),
        }
    }
}

#[uniffi::export]
pub fn catalog_download_secret() -> Vec<u8> {
    ferrex_offline::random_key()
}

#[derive(uniffi::Object)]
pub struct CatalogStorageHandle(Mutex<Shelf>, ferrex_offline::PlaybackRights);

impl std::fmt::Debug for CatalogStorageHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CatalogStorageHandle")
            .finish_non_exhaustive()
    }
}

impl CatalogStorageHandle {
    fn shelf(&self) -> Result<MutexGuard<'_, Shelf>, DownloadError> {
        self.0.lock().map_err(|_| Error::Storage.into())
    }
}

#[uniffi::export]
impl CatalogStorageHandle {
    #[uniffi::constructor]
    pub fn new(
        root: String,
        secret: Vec<u8>,
        installation: String,
        server: String,
        account: String,
        quota: u64,
    ) -> Result<Self, DownloadError> {
        let shelf = Shelf::open(
            Path::new(&root),
            secret,
            installation,
            server,
            account,
            quota,
        )?;
        let rights = shelf.playback_rights();
        Ok(Self(Mutex::new(shelf), rights))
    }

    pub fn block_size(&self) -> u32 {
        ferrex_offline::BLOCK as u32
    }

    pub fn installation(&self) -> Result<String, DownloadError> {
        Ok(self.shelf()?.installation().to_owned())
    }

    pub fn reconcile(
        &self,
        current: FeatureGrant,
        enabled: Vec<String>,
        days: u8,
    ) -> Result<(), DownloadError> {
        Ok(self.shelf()?.reconcile(&current, &enabled, days)?)
    }

    pub fn save_list(
        &self,
        library: String,
        id: String,
        name: String,
        keys: Vec<String>,
        record_listens: bool,
    ) -> Result<(), DownloadError> {
        Ok(self
            .shelf()?
            .save_order(library, id, name, keys, record_listens)?)
    }

    /// Apply an offered download limit to this sign-in only.
    pub fn set_limit(&self, gib: u16) -> Result<(), DownloadError> {
        Ok(self.shelf()?.set_limit(gib)?)
    }

    pub fn remove_list(&self, id: String) -> Result<(), DownloadError> {
        Ok(self.shelf()?.remove_list(&id)?)
    }

    pub fn page(
        &self,
        list: Option<String>,
        start: u32,
        limit: u32,
    ) -> Result<CatalogLocalPage, DownloadError> {
        Ok(self.shelf()?.page(list.as_deref(), start, limit)?)
    }

    pub fn order(
        &self,
        list: Option<String>,
        at: u32,
        key: String,
    ) -> Result<CatalogLocalOrder, DownloadError> {
        Ok(self.shelf()?.order(list.as_deref(), at, &key)?)
    }

    pub fn entries(
        &self,
        start: u32,
        limit: u32,
    ) -> Result<Vec<CatalogDownloadEntry>, DownloadError> {
        Ok(self.shelf()?.entries(start, limit)?)
    }

    pub fn begin_with_subtitles(
        &self,
        manifest: CatalogDownload,
        cover: Option<Vec<u8>>,
        tracks: Vec<CatalogSavedSubtitle>,
    ) -> Result<CatalogDownloadEntry, DownloadError> {
        Ok(self
            .shelf()?
            .begin_with_subtitles(manifest, cover, tracks)?)
    }

    pub fn subtitles(
        &self,
        key: String,
        permit: String,
    ) -> Result<Vec<CatalogSavedSubtitle>, DownloadError> {
        Ok(self.shelf()?.subtitles(&key, &permit)?)
    }

    pub fn begin(
        &self,
        manifest: CatalogDownload,
        cover: Option<Vec<u8>>,
    ) -> Result<CatalogDownloadEntry, DownloadError> {
        Ok(self.shelf()?.begin(manifest, cover)?)
    }

    pub fn append(
        &self,
        key: String,
        permit: String,
        offset: u64,
        bytes: Vec<u8>,
    ) -> Result<u64, DownloadError> {
        Ok(self.shelf()?.append(&key, &permit, offset, &bytes)?)
    }

    pub fn open_item(
        &self,
        step: CatalogLocalStep,
    ) -> Result<CatalogDownload, DownloadError> {
        Ok(self.shelf()?.open_step(&step)?)
    }

    pub fn valid(&self, key: String, permit: String) -> bool {
        self.1.valid(&key, &permit)
    }

    pub fn read(
        &self,
        key: String,
        permit: String,
        offset: u64,
        count: u32,
    ) -> Result<Vec<u8>, DownloadError> {
        Ok(self.shelf()?.read(&key, &permit, offset, count)?)
    }

    pub fn cover(&self, key: String) -> Result<Option<Vec<u8>>, DownloadError> {
        Ok(self.shelf()?.cover(&key)?)
    }

    pub fn checkpoint(
        &self,
        step: CatalogLocalStep,
        permit: String,
        source_ms: u64,
        played_ms: u64,
        finished: bool,
        settle: bool,
    ) -> Result<(), DownloadError> {
        Ok(self.shelf()?.checkpoint_step(
            &step, &permit, source_ms, played_ms, finished, settle,
        )?)
    }

    pub fn pending(
        &self,
    ) -> Result<Option<CatalogOfflineEvent>, DownloadError> {
        Ok(self.shelf()?.pending()?)
    }

    pub fn defer_unavailable(
        &self,
        operation_id: String,
        status: u16,
    ) -> Result<(), DownloadError> {
        Ok(self.shelf()?.defer_unavailable(&operation_id, status)?)
    }

    pub fn acknowledge(
        &self,
        receipt: CatalogSync,
    ) -> Result<(), DownloadError> {
        Ok(self.shelf()?.acknowledge(&receipt)?)
    }

    pub fn remove(&self, key: String) -> Result<(), DownloadError> {
        Ok(self.shelf()?.remove(&key)?)
    }

    pub fn erase(&self) -> Result<(), DownloadError> {
        Ok(self.shelf()?.erase()?)
    }
}
