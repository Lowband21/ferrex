//! Commit metadata, image selection and invalidation as one publication.
//! A cover edit never updates the edition or asset revision.
use super::*;
use crate::domain::scan::catalog::{Artwork, LocalFields, LocalItem};
use sha2::{Digest, Sha256};

impl PostgresCatalogRepository {
    pub(super) async fn publish_local(
        tx: &mut PgConnection,
        library: LibraryId,
        asset: AssetId,
        family: LibraryFamily,
        content: Content,
        local: LocalItem,
        previous: Option<&Previous>,
        decision: Decision,
    ) -> Result<Publication> {
        if !family.accepts_kind(local.kind) || !local.kind.accepts(content) {
            return Err(invalid());
        }
        let existing = previous.and_then(|p| p.item);
        let (approval, mut provider, issue) = match decision {
            Decision::Local(issue) => (None, None, issue),
            Decision::Reviewed(id, revision) => {
                (Some((id, revision)), None, None)
            }
            Decision::Verified(edit)
                if family == LibraryFamily::MixedVideo
                    && existing.is_none() =>
            {
                (None, Some(edit), Some(TmdbIssue::Identity))
            }
            _ => return Err(invalid()),
        };
        let mut target = ItemRef {
            library,
            item: existing
                .or(approval.map(|(id, _)| id))
                .unwrap_or_else(ItemId::generate),
        };
        let reviewable =
            matches!(family, LibraryFamily::Music | LibraryFamily::MixedVideo)
                && local.fields.notes.is_some()
                && !local.metadata_invalid;
        let mut kind = local.kind;
        let mut fields = local.fields;
        // A lost database does not have catalog item IDs yet. Recover
        // reviewed fields only for an unambiguous unchanged local file.
        let mut recovered = None;
        let mixed = family == LibraryFamily::MixedVideo;
        let signature = if mixed {
            Some(format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&fields)?)
            ))
        } else {
            None
        };
        if approval.is_none() && reviewable && existing.is_none() {
            let mut candidates=sqlx::query!(
                "SELECT saved.source_id,saved.correction,saved.approved_evidence
                   FROM ferrex.catalog_assets a JOIN ferrex.catalog_deferred_matches saved
                     ON saved.library_id=a.library_id AND saved.root_path=a.root_path
                    AND saved.relative_path=a.relative_path AND saved.byte_len=a.byte_len
                    AND saved.modified_ns=a.modified_ns AND saved.file_key IS NOT DISTINCT FROM a.file_key
                  WHERE a.library_id=$1 AND a.id=$2 AND saved.input_kind=$3 LIMIT 2",
                library.0,asset.0,kind.code()
            ).fetch_all(&mut *tx).await?;
            if !candidates.is_empty() {
                // A pending restore always wins. Even ambiguous recovery
                // evidence must not be bypassed by a provider.
                provider = None;
            }
            let mut revised = fields.clone();
            if candidates.len() == 1
                && let Some(row) = candidates.pop()
                && (row.approved_evidence.is_none()
                    || row.approved_evidence == signature)
                && let Ok(edit) = serde_json::from_value::<LocalCorrection>(
                    row.correction.clone(),
                )
                && edit.valid(family)
                && let Ok(classification) =
                    super::corrections::project(kind, &mut revised, &edit)
                && classification.accepts(content)
            {
                recovered = Some((
                    row.source_id,
                    row.correction,
                    edit.prefer_cover == Some(true),
                    kind,
                    fields,
                ));
                fields = revised;
                kind = classification;
            }
        }
        let mut dependencies: Vec<_> = local
            .sidecars
            .iter()
            .map(|p| text(p).map(str::to_owned))
            .collect::<Result<_>>()?;
        for slot in &local.artwork {
            for path in &slot.dependencies {
                dependencies.push(text(path)?.to_owned());
            }
        }
        dependencies.sort();
        dependencies.dedup();
        if mixed
            && existing.is_some()
            && approval.is_none()
            && reviewable
            && super::pending::reassigned(tx, target, asset, kind, &fields)
                .await?
        {
            Self::propose_release(
                tx,
                library,
                asset,
                kind,
                &fields,
                &local.artwork,
                &dependencies,
                local.release_revision.as_deref().ok_or_else(invalid)?,
                existing,
                None,
            )
            .await?;
            return Ok(Publication::AwaitingReview);
        }
        if existing.is_some() && reviewable {
            let edit = Self::remember_source(tx, target, kind, &fields).await?;
            if mixed && approval.is_none() {
                sqlx::query!("UPDATE ferrex.catalog_review_sources SET approved_evidence=$3
                    WHERE library_id=$1 AND item_id=$2 AND approved_evidence IS NOT NULL
                      AND approved_evidence IS DISTINCT FROM $3", library.0,target.item.0,signature)
                    .execute(&mut *tx).await?;
            }
            let edit =
                super::corrections::proposal_base(edit, approval.is_some());
            kind = super::corrections::project(kind, &mut fields, &edit)?;
        }
        let mut automatic = None;
        if let Some(proof) = provider
            && reviewable
            && recovered.is_none()
            && existing.is_none()
            && proof.patch.valid(family)
            && proof.patch.episode_key.is_none()
            && proof.patch.timeline.is_none()
            && matches!(
                (kind, proof.patch.catalog_match),
                (ItemKind::Episode, Some(ReleaseMatch::TmdbEpisode { .. }))
                    | (ItemKind::Movie, Some(ReleaseMatch::TmdbMovie { .. }))
            )
        {
            let mut values = fields.clone();
            if super::corrections::project(kind, &mut values, &proof.patch)
                .is_ok_and(|result| result == kind)
            {
                // A reviewer may have approved a pending file while we
                // waited. Never replace that decision or create two works.
                if sqlx::query_scalar!(
                    r#"SELECT EXISTS(SELECT FROM ferrex.catalog_parts
                    WHERE library_id=$1 AND asset_id=$2) AS "exists!""#,
                    library.0,
                    asset.0
                )
                .fetch_one(&mut *tx)
                .await?
                {
                    return Err(conflict());
                }
                if let Some(prior)=sqlx::query!(
                    "SELECT item_id,replacing FROM ferrex.catalog_anime_proposals
                      WHERE library_id=$1 AND asset_id=$2 FOR UPDATE",library.0,asset.0
                ).fetch_optional(&mut *tx).await?{
                    if prior.replacing{return Err(conflict());}
                    target.item=ItemId(prior.item_id);
                }
                automatic = Some((fields, proof));
                fields = values;
            }
        }
        let key = format!("{:x}", Sha256::digest(serde_json::to_vec(&fields)?));
        let previous_key = previous.and_then(|p| p.metadata_key.as_deref());
        let edit_fields = existing.is_none()
            || (!local.metadata_invalid && previous_key != Some(&key));
        if mixed
            && existing.is_none()
            && approval.is_none()
            && recovered.is_none()
            && automatic.is_none()
        {
            if reviewable {
                Self::propose_release(
                    tx,
                    library,
                    asset,
                    kind,
                    &fields,
                    &local.artwork,
                    &dependencies,
                    local.release_revision.as_deref().ok_or_else(invalid)?,
                    None,
                    issue,
                )
                .await?;
            } else {
                sqlx::query!("DELETE FROM ferrex.catalog_anime_proposals WHERE library_id=$1 AND asset_id=$2",
                    library.0,asset.0).execute(&mut *tx).await?;
            }
            return Ok(if reviewable {
                Publication::AwaitingReview
            } else {
                Publication::Invalid
            });
        }
        let art = Self::changed_artwork(tx, target, local.artwork).await?;
        let update = edit_fields
            || !art.is_empty()
            || previous.is_some_and(|p| !p.available);
        if !update {
            // A newly added fallback or moved file may change dependencies
            // without changing the selected image.
            if !local.metadata_invalid {
                sqlx::query!("UPDATE ferrex.catalog_local_bindings SET dependencies=$3
                     WHERE library_id=$1 AND asset_id=$2 AND dependencies IS DISTINCT FROM $3",
                     library.0,asset.0,&dependencies
                ).execute(tx).await?;
            }
            return Ok(Publication::Unchanged);
        }
        let title = fields.title.as_deref().unwrap_or("Untitled");
        let revision = if existing.is_some() {
            sqlx::query_scalar!(
                "UPDATE ferrex.catalog_items SET title=CASE WHEN $3 AND NOT title_pinned THEN $4 ELSE title END,
                        published_on=CASE WHEN $3 THEN $5 ELSE published_on END,
                        kind=CASE WHEN $3 AND family='mixed_video' THEN $6 ELSE kind END
                  WHERE library_id=$1 AND id=$2 RETURNING revision",
                library.0,target.item.0,edit_fields,title,fields.published_on,kind.code()
            ).fetch_one(&mut *tx).await?
        } else {
            let revision=sqlx::query_scalar!(
                "INSERT INTO ferrex.catalog_items(library_id,id,kind,family,title,published_on)
                 VALUES($1,$2,$3,$4,$5,$6) RETURNING revision",
                library.0,target.item.0,kind.code(),family.code(),title,fields.published_on
            ).fetch_one(&mut *tx).await?;
            let edition = EditionId::generate();
            let rendition = RenditionId::generate();
            sqlx::query!("INSERT INTO ferrex.catalog_editions(library_id,id,item_id) VALUES($1,$2,$3)",
                library.0,edition.0,target.item.0).execute(&mut *tx).await?;
            sqlx::query!("INSERT INTO ferrex.catalog_renditions(library_id,id,edition_id,content) VALUES($1,$2,$3,$4)",
                library.0,rendition.0,edition.0,content.code()).execute(&mut *tx).await?;
            sqlx::query!("INSERT INTO ferrex.catalog_parts(library_id,rendition_id,position,asset_id) VALUES($1,$2,0,$3)",
                library.0,rendition.0,asset.0).execute(&mut *tx).await?;
            revision
        };
        sqlx::query!(
            "INSERT INTO ferrex.catalog_local_bindings AS b(library_id,asset_id,item_id,metadata_key,dependencies,album)
             VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(library_id,asset_id) DO UPDATE SET
                metadata_key=CASE WHEN $7 THEN excluded.metadata_key ELSE b.metadata_key END,
                album=CASE WHEN $7 THEN excluded.album ELSE b.album END,
                dependencies=CASE WHEN $8 THEN b.dependencies ELSE excluded.dependencies END",
            library.0,asset.0,target.item.0,key,&dependencies,fields.album,edit_fields,local.metadata_invalid
        ).execute(&mut *tx).await?;
        if let Some((id, patch, preferred, original, evidence)) = recovered {
            Self::remember_source(tx, target, original, &evidence).await?;
            let applied=sqlx::query!(
                "WITH recovered AS (
                     DELETE FROM ferrex.catalog_deferred_matches
                      WHERE library_id=$1 AND source_id=$3 AND correction=$4 RETURNING correction,verified_with_id
             ) UPDATE ferrex.catalog_review_sources AS r SET previous=r.correction,
                verified_with_id=recovered.verified_with_id,
                        correction=recovered.correction,revision=r.revision+1,
                        preferred_at=CASE WHEN $5 THEN now() END
                   FROM recovered WHERE r.library_id=$1 AND r.item_id=$2",
                library.0,target.item.0,id,patch,preferred
            ).execute(&mut *tx).await?.rows_affected();
            if applied != 1 {
                return Err(conflict());
            }
        } else if let Some((local, proof)) = automatic {
            Self::remember_source(tx, target, kind, &local).await?;
            let edit = super::corrections::patch_value(&proof.patch)?;
            sqlx::query!(
                "UPDATE ferrex.catalog_review_sources r
                    SET previous=r.correction,correction=$3,verified_with_id=$4,revision=greatest(r.revision,coalesce(
                         (SELECT p.revision FROM ferrex.catalog_anime_proposals p
                           WHERE p.library_id=$1 AND p.item_id=$2),0))+1
                  WHERE r.library_id=$1 AND r.item_id=$2",
                library.0,target.item.0,edit,proof.by_id
            ).execute(&mut *tx).await?;
        } else if existing.is_none() && reviewable {
            Self::remember_source(tx, target, kind, &fields).await?;
        }
        if mixed && (existing.is_none() || approval.is_some()) {
            let version = approval.map(|(_, revision)| revision).unwrap_or(1);
            sqlx::query!("UPDATE ferrex.catalog_review_sources SET approved_evidence=$3,revision=greatest(revision,$4)
                WHERE library_id=$1 AND item_id=$2",library.0,target.item.0,signature,version)
                .execute(&mut *tx).await?;
            sqlx::query!("DELETE FROM ferrex.catalog_anime_proposals WHERE library_id=$1 AND asset_id=$2",library.0,asset.0)
                .execute(&mut *tx).await?;
        }
        if edit_fields {
            Self::local_evidence(tx, target, kind, &fields).await?;
        }
        for changed in art {
            let slot = changed.slot.code();
            match changed.selection {
                Selection::Selected(pic) => {
                    sqlx::query!(
                        "WITH store AS (
                             INSERT INTO ferrex.catalog_pictures(library_id,fingerprint,jpeg)
                             SELECT $1,$6,$7 WHERE $10::boolean ON CONFLICT DO NOTHING
                         )
                         INSERT INTO ferrex.catalog_artwork AS a
                           (library_id,item_id,slot,revision,provenance,fingerprint,jpeg,width,height,picture)
                         VALUES($1,$2,$3,$4,$5,$6,CASE WHEN NOT $10 THEN $7 END,$8,$9,CASE WHEN $10 THEN $6 END)
                         ON CONFLICT(library_id,item_id,slot) DO UPDATE SET
                           revision=excluded.revision,provenance=excluded.provenance,fingerprint=excluded.fingerprint,
                           picture=excluded.picture,jpeg=excluded.jpeg,width=excluded.width,height=excluded.height
                         WHERE NOT a.pinned",
                        library.0,target.item.0,slot,revision,pic.provenance,pic.fingerprint,pic.jpeg,pic.width as i32,pic.height as i32,
                        matches!(family, LibraryFamily::Music | LibraryFamily::MixedVideo)
                    ).execute(&mut *tx).await?;
                }
                Selection::Absent => {
                    sqlx::query!("DELETE FROM ferrex.catalog_artwork WHERE library_id=$1 AND item_id=$2 AND slot=$3 AND NOT pinned",
                        library.0,target.item.0,slot).execute(&mut *tx).await?;
                }
                Selection::Invalid | Selection::Retained => {}
            }
        }
        if mixed {
            Self::provider_images(tx, target).await?;
        }
        if let Some(notes) = &fields.notes
            && (edit_fields || !local.metadata_invalid)
        {
            Self::organize(tx, target, kind, &fields, notes).await?;
        }
        Ok(Publication::Published)
    }

    async fn changed_artwork(
        tx: &mut PgConnection,
        target: ItemRef,
        images: Vec<Artwork>,
    ) -> Result<Vec<Artwork>> {
        let current=sqlx::query!(
            "SELECT slot,provenance,pinned,fingerprint FROM ferrex.catalog_artwork
              WHERE library_id=$1 AND item_id=$2 FOR UPDATE",
            target.library.0,target.item.0
        ).fetch_all(tx).await?;
        Ok(images
            .into_iter()
            .filter(|image| {
                let prior =
                    current.iter().find(|p| p.slot == image.slot.code());
                if prior.is_some_and(|p| p.pinned) {
                    return false;
                }
                match &image.selection {
                    Selection::Absent => prior.is_some_and(|p| {
                        !matches!(
                            p.provenance.as_str(),
                            "tmdb:catalog" | "local:album"
                        )
                    }),
                    Selection::Invalid | Selection::Retained => false,
                    Selection::Selected(pic) => prior.is_none_or(|p| {
                        p.fingerprint != pic.fingerprint
                            || p.provenance != pic.provenance
                    }),
                }
            })
            .collect())
    }

    async fn local_evidence(
        tx: &mut PgConnection,
        target: ItemRef,
        kind: ItemKind,
        fields: &LocalFields,
    ) -> Result<()> {
        let library = target.library.0;
        let item = target.item.0;
        sqlx::query!("DELETE FROM ferrex.catalog_credits WHERE library_id=$1 AND item_id=$2 AND provenance='local'",
            library,item).execute(&mut *tx).await?;
        if let Some(creator) = &fields.creator
            && fields
                .notes
                .as_ref()
                .is_none_or(|notes| notes.music.is_none())
        {
            let role = if kind == ItemKind::Recording {
                "artist"
            } else {
                "creator"
            };
            sqlx::query!("INSERT INTO ferrex.catalog_credits(library_id,item_id,role,position,credited_as,provenance)
                VALUES($1,$2,$3,0,$4,'local') ON CONFLICT DO NOTHING",
                library,item,role,creator).execute(&mut *tx).await?;
        }
        if kind == ItemKind::Upload {
            sqlx::query!("DELETE FROM ferrex.catalog_aliases WHERE library_id=$1 AND item_id=$2 AND provenance='info.json'",
                library,item).execute(&mut *tx).await?;
            sqlx::query!("DELETE FROM ferrex.catalog_uploads WHERE library_id=$1 AND item_id=$2",
                library,item).execute(&mut *tx).await?;
            if let Some(source) = &fields.source {
                sqlx::query!(
                    "INSERT INTO ferrex.catalog_aliases(library_id,item_id,provider,entity,external_id,provenance)
                     VALUES($1,$2,$3,'video',$4,'info.json') ON CONFLICT DO NOTHING",
                    library,item,source.site,source.external_id
                ).execute(&mut *tx).await?;
                sqlx::query!(
                    "INSERT INTO ferrex.catalog_uploads(library_id,item_id,site,external_id,channel_id,playlist_id,playlist_position)
                     VALUES($1,$2,$3,$4,$5,$6,$7)",
                    library,item,source.site,source.external_id,source.channel_id,source.playlist_id,source.playlist_position
                ).execute(&mut *tx).await?;
            }
        }
        Ok(())
    }
}
