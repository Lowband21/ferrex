//! Operator settings use the same library and create/update types as the
//! server. These are configuration reads, separate from catalog admission.
use super::*;
use crate::catalog_index::CatalogMediaKind;
use ferrex_api_types::{
    api::{
        routes::v1::libraries,
        types::library::{CreateLibraryRequest, UpdateLibraryRequest},
    },
    types::library::{Library, LibraryType},
};

/// Configuration deliberately excludes media. Only a library operator sees
/// the server paths, which are never interpreted as native filesystem URLs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibrarySettings {
    /// Server label.
    pub name: String,
    /// Immutable after creation.
    pub kind: CatalogMediaKind,
    /// Ordered scan roots.
    pub paths: Vec<String>,
    /// Automatic scan interval in minutes.
    pub scan_interval_minutes: u32,
    /// Enabled on the server.
    pub enabled: bool,
    /// Scan periodically.
    pub auto_scan: bool,
    /// Observe filesystem updates.
    pub watch_for_changes: bool,
    /// Server media analysis.
    pub analyze_on_scan: bool,
    /// Server retry setting.
    pub max_retry_attempts: u32,
    /// Movie reference page size.
    pub movie_ref_batch_size: u32,
}

/// One library from the operator's permitted directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedLibrary {
    /// Server-generated UUID.
    pub id: String,
    /// Current edits must preserve unmodified fields.
    pub settings: LibrarySettings,
    /// Last successful server scan in Unix milliseconds, if any.
    pub last_scan_ms: Option<i64>,
}

/// Exact action determines both privilege and expected reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryOperation {
    /// Add without immediately starting a scan.
    Create,
    /// Replace configuration and preserve kind.
    Update,
    /// Remove the selected library.
    Delete,
}

impl LibrarySettings {
    /// A library that `was` without a folder has its titles from elsewhere.
    fn validate(&self, was: Option<&Self>) -> Result<(), Error> {
        let mut seen = HashSet::new();
        let needs_none = was.is_some_and(|was| was.paths.is_empty());
        if !label(&self.name, 1024)
            || self.paths.is_empty() && !needs_none
            || self.paths.len() > WINDOW_MAX
            || !self.paths.iter().all(|s| label(s, 8192) && seen.insert(s))
            || self.movie_ref_batch_size == 0
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

impl Administration {
    pub(super) fn permitted(&self, library: &str) -> Result<(), Error> {
        id(library)?;
        if self.grant.permitted_libraries.iter().any(|k| k == library) {
            Ok(())
        } else {
            Err(Error::Stale)
        }
    }

    /// Request the JSON metadata directory, never a snapshot of all media.
    /// Everybody may ask for the libraries that they see.
    pub fn libraries(&self) -> FeatureRequest {
        request(FeatureMethod::Get, libraries::COLLECTION)
    }

    /// Reject mixed grants and duplicate libraries. Catalog data and
    /// unsupported metadata cannot become operator settings.
    pub fn decode_libraries(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Vec<ManagedLibrary>, Refusal> {
        let rows: Vec<Library> =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        if rows.len() > WINDOW_MAX {
            return Err(Refusal::Malformed);
        }
        let mut seen = HashSet::new();
        rows.into_iter()
            .map(|row| {
                let key = row.id.0.to_string();
                self.permitted(&key).map_err(|_| Refusal::Forbidden)?;
                if !seen.insert(row.id)
                    || row.paths.len() > WINDOW_MAX
                    || !label(&row.name, 1024)
                {
                    return Err(Refusal::Malformed);
                }
                let paths = row
                    .paths
                    .into_iter()
                    .map(|path| {
                        path.into_os_string()
                            .into_string()
                            .map_err(|_| Refusal::Malformed)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if paths.iter().any(|s| !label(s, 8192)) {
                    return Err(Refusal::Malformed);
                }
                Ok(ManagedLibrary {
                    id: key,
                    last_scan_ms: row.last_scan.map(|t| t.timestamp_millis()),
                    settings: LibrarySettings {
                        name: row.name,
                        kind: match row.library_type {
                            LibraryType::Movies => CatalogMediaKind::Movie,
                            LibraryType::Series => CatalogMediaKind::Series,
                        },
                        paths,
                        scan_interval_minutes: row.scan_interval_minutes,
                        enabled: row.enabled,
                        auto_scan: row.auto_scan,
                        watch_for_changes: row.watch_for_changes,
                        analyze_on_scan: row.analyze_on_scan,
                        max_retry_attempts: row.max_retry_attempts,
                        movie_ref_batch_size: row.movie_ref_batch_size.get(),
                    },
                })
            })
            .collect()
    }

    fn library_path(
        &self,
        operation: LibraryOperation,
        library: Option<&str>,
    ) -> Result<String, Error> {
        match (operation, library) {
            (LibraryOperation::Create, None) => {
                self.require("libraries:create")?;
                Ok(libraries::COLLECTION.into())
            }
            (
                LibraryOperation::Update | LibraryOperation::Delete,
                Some(key),
            ) => {
                self.require(if operation == LibraryOperation::Update {
                    "libraries:update"
                } else {
                    "libraries:delete"
                })?;
                self.permitted(key)?;
                Ok(libraries::ITEM.replace("{id}", key))
            }
            _ => Err(Error::Invalid),
        }
    }

    /// The operator explicitly requests creation. Starting a scan would be
    /// a different action requiring distinct permissions and a receipt.
    pub fn create_library(
        &self,
        settings: LibrarySettings,
    ) -> Result<FeatureRequest, Error> {
        let path = self.library_path(LibraryOperation::Create, None)?;
        settings.validate(None)?;
        request(FeatureMethod::Post, &path).with_body(&CreateLibraryRequest {
            name: settings.name,
            library_type: match settings.kind {
                CatalogMediaKind::Movie => LibraryType::Movies,
                CatalogMediaKind::Series => LibraryType::Series,
            },
            paths: settings.paths,
            scan_interval_minutes: settings.scan_interval_minutes,
            enabled: settings.enabled,
            auto_scan: settings.auto_scan,
            watch_for_changes: settings.watch_for_changes,
            analyze_on_scan: settings.analyze_on_scan,
            max_retry_attempts: settings.max_retry_attempts,
            movie_ref_batch_size: settings.movie_ref_batch_size,
            start_scan: false,
        })
    }

    /// Changing the kind of an existing library is unsupported.
    pub fn edit_library(
        &self,
        original: &ManagedLibrary,
        settings: LibrarySettings,
    ) -> Result<FeatureRequest, Error> {
        let path =
            self.library_path(LibraryOperation::Update, Some(&original.id))?;
        settings.validate(Some(&original.settings))?;
        if original.settings.kind != settings.kind {
            return Err(Error::Invalid);
        }
        request(FeatureMethod::Put, &path).with_body(&UpdateLibraryRequest {
            name: Some(settings.name),
            paths: Some(settings.paths),
            scan_interval_minutes: Some(settings.scan_interval_minutes),
            enabled: Some(settings.enabled),
            auto_scan: Some(settings.auto_scan),
            watch_for_changes: Some(settings.watch_for_changes),
            analyze_on_scan: Some(settings.analyze_on_scan),
            max_retry_attempts: Some(settings.max_retry_attempts),
            movie_ref_batch_size: Some(settings.movie_ref_batch_size),
        })
    }

    /// Require the exact library ID and its delete grant.
    pub fn delete_library(
        &self,
        library: &str,
    ) -> Result<FeatureRequest, Error> {
        Ok(request(
            FeatureMethod::Delete,
            &self.library_path(LibraryOperation::Delete, Some(library))?,
        ))
    }

    /// A create returns an ID. Other operations return a status string, with
    /// state confirmed separately through a new directory.
    pub fn changed_library(
        &self,
        operation: LibraryOperation,
        library: Option<&str>,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<String, Refusal> {
        self.library_path(operation, library)
            .map_err(|_| Refusal::Forbidden)?;
        let reply: String =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        match (operation, library) {
            (LibraryOperation::Create, None) if id(&reply).is_ok() => Ok(reply),
            (LibraryOperation::Update, Some(k))
                if reply == "Library updated" =>
            {
                Ok(k.into())
            }
            (LibraryOperation::Delete, Some(k))
                if reply == "Library deleted" =>
            {
                Ok(k.into())
            }
            _ => Err(Refusal::Malformed),
        }
    }
}
