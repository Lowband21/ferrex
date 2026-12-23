//! Small host-facing windows and relative resource paths.
use super::*;

/// A library visible to this account. No owner or filesystem paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogFolder {
    /// Canonical ID within the owning library.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Stable family code.
    pub family: String,
    /// Reading also requires ownership or explicit membership.
    pub is_private: bool,
    /// Disabled libraries have no browse or open calls.
    pub enabled: bool,
}
impl From<&CatalogLibrary> for CatalogFolder {
    fn from(l: &CatalogLibrary) -> Self {
        Self {
            id: l.id.0.to_string(),
            name: l.name.clone(),
            family: l.family.code().into(),
            is_private: l.private,
            enabled: l.enabled,
        }
    }
}

/// Both UUIDs are required, including when two libraries contain the same file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogTarget {
    /// Library UUID.
    pub library: String,
    /// Item UUID within the library.
    pub item: String,
}
impl From<ItemRef> for CatalogTarget {
    fn from(target: ItemRef) -> Self {
        Self {
            library: target.library.0.to_string(),
            item: target.item.0.to_string(),
        }
    }
}
impl CatalogTarget {
    pub(super) fn reference(&self) -> Result<ItemRef, Refusal> {
        Ok(ItemRef {
            library: LibraryId(id(&self.library)?),
            item: ItemId(id(&self.item)?),
        })
    }
}

/// Display and opening hints for one library-qualified result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogTitle {
    /// Library-qualified subject.
    pub target: CatalogTarget,
    /// Namespaced kind. A future kind remains displayable.
    pub kind: String,
    /// Display title.
    pub title: String,
    /// Revision of the returned subject or snapshot.
    pub revision: i64,
    /// The subject is available and its kind is understood by this client.
    pub available: bool,
    /// Versioned relative path, when a cover exists.
    pub cover_path: Option<String>,
}

impl From<Summary> for CatalogTitle {
    fn from(s: Summary) -> Self {
        let cover_path = s.cover_revision.map(|revision| {
            ArtworkRequest {
                target: s.target,
                slot: ArtSlot::Cover,
                revision,
            }
            .path()
        });
        Self {
            target: s.target.into(),
            available: s.available && s.known_kind().is_some(),
            kind: s.kind,
            title: s.title,
            revision: s.revision,
            cover_path,
        }
    }
}

/// A single title window from a stable snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogPage {
    /// Library UUID.
    pub library: String,
    /// Revision of the returned subject or snapshot.
    pub revision: i64,
    /// Titles in server order.
    pub titles: Vec<CatalogTitle>,
}

/// One changed subject. Several edits can coalesce into a single entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogInvalidation {
    /// Library-qualified subject.
    pub target: CatalogTarget,
    /// Revision of the returned subject or snapshot.
    pub revision: i64,
    /// Drop the subject from local results.
    pub removed: bool,
}

/// Invalidate this window before committing its watermark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogChanges {
    /// Library UUID.
    pub library: String,
    /// Latest publication at the time of the read.
    pub head: i64,
    /// Advance to this revision only after applying every entry.
    pub through: i64,
    /// Discard the previous snapshot and start a new one.
    pub reset: bool,
    /// Ordered entries in this window.
    pub entries: Vec<CatalogInvalidation>,
}

/// One occurrence of a child in an ordering, including repetitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogPlacement {
    /// Canonical ID within the owning library.
    pub id: String,
    /// Subject to resolve when this occurrence is selected.
    pub child: CatalogTarget,
    /// Edition UUID, when selected.
    pub edition: Option<String>,
    /// Sort position within this scheme.
    pub position: u32,
}

/// An ordered window of placements under a parent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogChildren {
    /// Container whose ordering was requested.
    pub parent: CatalogTarget,
    /// Order identifier supplied by the family.
    pub scheme: String,
    /// Revision of the returned subject or snapshot.
    pub revision: i64,
    /// Ordered entries in this window.
    pub entries: Vec<CatalogPlacement>,
    /// Titles for the same occurrences, if the server included them.
    pub page: Option<CatalogPage>,
}

/// An edition and one of its representations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogChoice {
    /// Edition UUID, when selected.
    pub edition: String,
    /// Rendition UUID, when selected.
    pub rendition: String,
    /// Edition label, if known.
    pub label: Option<String>,
    /// Resource type code used to negotiate playback or reading.
    pub content: String,
    /// The subject is available and its kind is understood by this client.
    pub available: bool,
    /// A supported choice for the built-in player or the film and TV planner.
    pub playable: bool,
}

/// An authorized artwork slot with its normalized dimensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogImage {
    /// Artwork role.
    pub slot: String,
    /// Authenticated, origin-relative resource path.
    pub path: String,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// Additional fields for the selected title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogDetail {
    /// Title from the same read.
    pub summary: CatalogTitle,
    /// Schemes available for child windows.
    pub orderings: Vec<String>,
    /// Renditions in preference order.
    pub choices: Vec<CatalogChoice>,
    /// Ordered contributors and roles.
    pub credits: Vec<Credit>,
    /// Additional credits exist beyond the detail limit.
    pub more_credits: bool,
    /// One normalized image per available role.
    pub artwork: Vec<CatalogImage>,
    /// Recognized local source information for an imported upload.
    pub uploaded: Option<UploadInfo>,
    /// Publication date in ISO calendar format, if known.
    pub published_on: Option<String>,
    /// Album name supplied by local metadata.
    pub album: Option<String>,
}

impl From<Detail> for CatalogDetail {
    fn from(d: Detail) -> Self {
        let target = d.summary.target;
        let kind = d.summary.known_kind();
        let choices = d
            .renditions
            .into_iter()
            .map(|r| CatalogChoice {
                edition: r.edition.0.to_string(),
                rendition: r.rendition.0.to_string(),
                label: r.label,
                content: r.content.code().into(),
                available: r.available && kind.is_some(),
                playable: r.available
                    && match kind {
                        // The existing movie and TV planner owns shared episodes.
                        Some(ItemKind::Movie | ItemKind::Episode) => true,
                        Some(ItemKind::PersonalVideo | ItemKind::Upload) => {
                            r.whole_file && r.content.video()
                        }
                        Some(
                            ItemKind::Recording
                            | ItemKind::PodcastEpisode
                            | ItemKind::Audiobook,
                        ) => r.whole_file && r.content == Content::Audio,
                        _ => false,
                    },
            })
            .collect();
        let artwork = d
            .artwork
            .into_iter()
            .map(|a| CatalogImage {
                slot: a.slot.code().into(),
                width: a.width,
                height: a.height,
                path: ArtworkRequest {
                    target,
                    slot: a.slot,
                    revision: a.revision,
                }
                .path(),
            })
            .collect();
        Self {
            summary: d.summary.into(),
            choices,
            artwork,
            credits: d.credits,
            more_credits: d.more_credits,
            orderings: d.orderings,
            uploaded: d.uploaded,
            published_on: d.published_on.map(|d| d.to_string()),
            album: d.album,
        }
    }
}

/// The server's acknowledgement of the exact position command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogReceipt {
    /// Caller-supplied command UUID.
    pub operation_id: String,
    /// Revision of the returned subject or snapshot.
    pub revision: i64,
}

impl CatalogSession {
    /// Reconstruct the exact authorized cover path, including its revision,
    /// before any host attaches an account credential.
    pub fn cover(
        &self,
        title: &CatalogTitle,
        current: &FeatureGrant,
    ) -> Result<String, Refusal> {
        self.authority.check(current)?;
        let target = title.target.reference()?;
        self.call(target.library, Subject::Detail(target))?;
        let path = title.cover_path.as_deref().ok_or(Refusal::Invalid)?;
        let revision = path
            .rsplit('/')
            .next()
            .and_then(|part| part.parse::<i64>().ok())
            .filter(|r| *r > 0)
            .ok_or(Refusal::Invalid)?;
        let expected = ArtworkRequest {
            target,
            slot: ArtSlot::Cover,
            revision,
        }
        .path();
        if expected != path {
            return Err(Refusal::Invalid);
        }
        Ok(expected)
    }
}
