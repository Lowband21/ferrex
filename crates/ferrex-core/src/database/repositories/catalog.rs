//! One authorized read path for the specialized film projections and catalog
//! records. Each transaction validates both the supplied and current scope.

use crate::{
    api::types::catalog::*,
    domain::{content_access::AuthorizedCorpus, server_changes::Author},
    error::{MediaError, Result},
};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};

use super::collections::channel_source::corpus_on;

mod browse;
mod cards;
mod collection_window;
mod detail;
mod discovery;
mod grid;
mod group_order;
#[cfg(feature = "scan-runtime")]
mod inventory;
mod overview;
mod video_membership;
mod video_selection;
mod video_watch;
#[cfg(feature = "scan-runtime")]
pub(crate) use inventory::CoverCandidate;
#[cfg(feature = "scan-runtime")]
pub use inventory::{ProviderPicture, ReviewInput};
#[cfg(feature = "scan-runtime")]
mod sources;
#[cfg(feature = "scan-runtime")]
pub use sources::CatalogSource;
#[cfg(feature = "scan-runtime")]
mod administration;
#[cfg(feature = "scan-runtime")]
pub use administration::{CatalogSchedule, CompletedWalk, LibrarySetup};
mod activity;
mod covers;
mod exchange;
mod labels;
pub mod listens;
mod music_index;
#[cfg(feature = "scan-runtime")]
pub mod music_lookup;
mod offline;
mod positions;
mod profile_downloads;
mod profiles;
#[cfg(feature = "scan-runtime")]
pub mod progress_links;
mod spoilers;
pub use music_index::{MusicImport, MusicIndexQuery, MusicRow};
mod playlists;
pub use playlists::group::{
    OrderDelivery, PlaylistChange, PlaylistProgramme, PlaylistSeat,
};
mod queues;
mod resources;
mod soundtracks;
mod working_order;
pub use resources::{CueWindow, Resource};
mod subtitles;
pub use subtitles::{Companions, TextTrack};

#[derive(Debug, Clone)]
pub struct PostgresCatalogRepository {
    pool: PgPool,
    author: Author,
    features: Option<CatalogFeatures>,
}

/// Immutable for the process lifetime. Rehearsal is a separate opt-in
/// for isolated installations. It cannot enable Music or Anime.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CatalogFeatures {
    pub rehearsal: bool,
    pub music: bool,
    pub anime: bool,
}

impl CatalogFeatures {
    pub fn any(self) -> bool {
        self.rehearsal || self.music || self.anime
    }

    pub fn permits(self, family: LibraryFamily) -> bool {
        match family {
            LibraryFamily::Movies | LibraryFamily::Series => true,
            LibraryFamily::MixedVideo => self.anime,
            LibraryFamily::Music => self.music,
            _ => self.rehearsal,
        }
    }
}

fn missing() -> MediaError {
    MediaError::NotFound("catalog_target_unavailable".into())
}
fn invalid() -> MediaError {
    MediaError::InvalidMedia("invalid_catalog_request".into())
}
fn conflict() -> MediaError {
    MediaError::Conflict("catalog_revision_conflict".into())
}

impl PostgresCatalogRepository {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            author: Author::default(),
            features: None,
        }
    }

    /// Bind server-facing reads and mutations to the operator's choices.
    /// Internal inventory and migration tools have no HTTP feature policy.
    pub fn with_features(mut self, features: CatalogFeatures) -> Self {
        self.features = Some(features);
        self
    }

    fn require_family(&self, family: LibraryFamily) -> Result<()> {
        if self.features.is_some_and(|f| !f.permits(family)) {
            return Err(missing());
        }
        Ok(())
    }

    /// Where new libraries and shares come from, for the record of changes.
    pub fn by(mut self, author: Author) -> Self {
        self.author = author;
        self
    }

    async fn authorized(
        &self,
        corpus: &AuthorizedCorpus,
        library: LibraryId,
    ) -> Result<Transaction<'_, Postgres>> {
        if !corpus.permits_library(library) {
            return Err(missing());
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query!("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .execute(&mut *tx)
            .await?;
        Self::ensure_current(&mut tx, corpus, library, self.features).await?;
        Ok(tx)
    }

    async fn ensure_current(
        tx: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        library: LibraryId,
        features: Option<CatalogFeatures>,
    ) -> Result<()> {
        if !corpus.permits_library(library) {
            return Err(missing());
        }
        if let Some(features) = features {
            let (_, family) = Self::snapshot_on(tx, library).await?;
            if !features.permits(family) {
                return Err(missing());
            }
        }
        let current = corpus_on(tx, corpus.account_id()).await?;
        if current.server_id() != corpus.server_id()
            || current.corpus_revision() != corpus.corpus_revision()
            || current.policy_revision() != corpus.policy_revision()
            || !current.permits_library(library)
        {
            return Err(missing());
        }
        Ok(())
    }

    pub async fn open(
        &self,
        corpus: &AuthorizedCorpus,
        request: &OpenRequest,
    ) -> Result<OpenPlan> {
        self.open_for(corpus, request, None, None).await
    }

    pub async fn open_playlist(
        &self,
        corpus: &AuthorizedCorpus,
        request: &PlaylistOpen,
        seat: PlaylistSeat,
    ) -> Result<OpenPlan> {
        if seat.login.is_nil()
            || seat.station != request.station
            || seat.occurrence != request.occurrence
        {
            return Err(missing());
        }
        if let Some(order) = seat.order {
            if order.target != request.request.target
                || order.file != request.file
                || Some(order.rendition) != request.request.rendition
            {
                return Err(missing());
            }
        } else {
            self.require_family(LibraryFamily::Music)?;
        }
        self.open_for(corpus, &request.request, Some((request, seat)), None)
            .await
    }

    /// A local queue has its own delivery and saved place. Its authorization
    /// never depends on a party or the publisher's current playhead.
    pub async fn open_personal(
        &self,
        corpus: &AuthorizedCorpus,
        request: &PersonalOpen,
    ) -> Result<OpenPlan> {
        self.require_family(LibraryFamily::Music)?;
        self.open_for(corpus, &request.request, None, Some(request.playlist))
            .await
    }

    async fn open_for(
        &self,
        corpus: &AuthorizedCorpus,
        request: &OpenRequest,
        group: Option<(&PlaylistOpen, PlaylistSeat)>,
        personal: Option<PersonalPlaylist>,
    ) -> Result<OpenPlan> {
        let target = request.target;
        let mut tx = self.authorized(corpus, target.library).await?;
        let choices = sqlx::query!(
            r#"SELECT e.kind AS "kind!", p.edition_id AS "edition!", p.rendition_id AS "rendition!",
                      p.content AS "content!", p.preference AS "preference!"
                 FROM ferrex.catalog_manifest_parts p
                 JOIN ferrex.catalog_entries e ON e.id=p.item_id AND e.library_id=p.library_id
                 JOIN ferrex.libraries l ON l.id=p.library_id AND l.enabled
                WHERE p.library_id=$1 AND p.item_id=$2
                  AND ($3::uuid IS NULL OR p.edition_id=$3)
                  AND ($4::uuid IS NULL OR p.rendition_id=$4)
                GROUP BY e.kind,p.edition_id,p.rendition_id,p.content,p.preference
               HAVING bool_and(p.available)
                ORDER BY p.preference,p.edition_id,p.rendition_id LIMIT $5"#,
            target.library.0,target.item.0,request.edition.map(|id|id.0),request.rendition.map(|id|id.0),
            MAX_RENDITIONS as i64+1,
        ).fetch_all(&mut *tx).await?;
        if choices.is_empty() {
            return Err(missing());
        }
        if choices.len() > MAX_RENDITIONS {
            return Err(invalid());
        }
        let (edition, rendition, presentation) = choices
            .iter()
            .find_map(|row| {
                let kind = ItemKind::from_code(&row.kind)?;
                let content = Content::from_code(&row.content)?;
                let presentation = request.outputs.select(
                    kind,
                    content,
                    request.presentation,
                )?;
                Some((
                    EditionId(row.edition),
                    RenditionId(row.rendition),
                    presentation,
                ))
            })
            .ok_or_else(|| {
                MediaError::InvalidMedia("catalog_output_unavailable".into())
            })?;
        let (manifest, delivery) =
            Self::manifest_on(&mut tx, target, edition, rendition).await?;
        let position = match delivery {
            _ if group.is_some() || personal.is_some() => None,
            Delivery::FilmTicket => None,
            Delivery::CatalogResource => {
                Self::position_on(&mut tx, corpus.account_id(), target, edition)
                    .await?
            }
        };
        let mut lease = match delivery {
            Delivery::FilmTicket => None,
            Delivery::CatalogResource => {
                let revision = position.as_ref().map_or(0, |p| p.revision);
                Some(
                    Self::lease_on(&mut tx, corpus, &manifest, revision)
                        .await?,
                )
            }
        };
        if let Some(source) = personal {
            Self::bind_personal(
                &mut tx,
                corpus,
                source,
                &manifest,
                lease.as_ref().ok_or_else(missing)?,
            )
            .await?;
        }
        if let Some((group, seat)) = group {
            Self::bind_playlist(
                &mut tx,
                corpus,
                group,
                seat,
                &manifest,
                lease.as_mut().ok_or_else(missing)?,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(OpenPlan {
            manifest,
            presentation,
            delivery,
            position,
            lease,
        })
    }

    async fn manifest_on(
        tx: &mut PgConnection,
        target: ItemRef,
        edition: EditionId,
        rendition: RenditionId,
    ) -> Result<(Manifest, Delivery)> {
        let rows = sqlx::query!(
            r#"SELECT e.kind AS "kind!",p.manifest_revision AS "revision!",p.content AS "content!",
                      p.part_id AS "part!",p.asset_id AS "asset!",p.asset_revision AS "asset_revision!",
                      p.duration_ms AS "duration_ms?",p.start_ms AS "start_ms?",p.end_ms AS "end_ms?",
                      p.shared_ordinal AS "shared_ordinal?",p.film_file AS "film_file!",
                      p.available AS "available!",p.position AS "position!"
                 FROM ferrex.catalog_manifest_parts p
                 JOIN ferrex.catalog_entries e ON e.id=p.item_id AND e.library_id=p.library_id
                 JOIN ferrex.libraries l ON l.id=p.library_id AND l.enabled
                WHERE p.library_id=$1 AND p.item_id=$2 AND p.edition_id=$3 AND p.rendition_id=$4
                ORDER BY p.position LIMIT $5"#,
            target.library.0,target.item.0,edition.0,rendition.0,MAX_PARTS as i64+1
        ).fetch_all(tx).await?;
        let first = rows.first().ok_or_else(missing)?;
        if rows.len() > MAX_PARTS {
            return Err(invalid());
        }
        let mut manifest = Manifest {
            target,
            edition,
            rendition,
            revision: first.revision,
            kind: ItemKind::from_code(&first.kind).ok_or_else(invalid)?,
            content: Content::from_code(&first.content).ok_or_else(invalid)?,
            parts: Vec::with_capacity(rows.len()),
        };
        for (i, r) in rows.iter().enumerate() {
            if !r.available {
                return Err(missing());
            }
            if r.position as usize != i
                || r.revision != first.revision
                || r.film_file != first.film_file
                || r.content != first.content
                || r.kind != first.kind
            {
                return Err(invalid());
            }
            let extent = match (r.start_ms, r.end_ms, r.shared_ordinal) {
                (None, None, None) => Extent::Whole,
                (Some(start), Some(end), None) if start >= 0 && end > start => {
                    Extent::Segment {
                        start_ms: start as u64,
                        end_ms: end as u64,
                    }
                }
                (None, None, Some(ordinal)) if ordinal >= 0 => Extent::Shared {
                    ordinal: ordinal as u32,
                },
                _ => return Err(invalid()),
            };
            manifest.parts.push(Part {
                id: PartId(r.part),
                asset: AssetId(r.asset),
                asset_revision: r.asset_revision,
                extent,
                duration_ms: r.duration_ms.map(|v| v as u64),
            });
        }
        if !manifest.valid() {
            return Err(invalid());
        }
        let delivery = if first.film_file {
            Delivery::FilmTicket
        } else {
            Delivery::CatalogResource
        };
        Ok((manifest, delivery))
    }
}
