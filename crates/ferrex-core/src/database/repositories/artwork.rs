//! Atomic entity-artwork attachment and image delivery. No playback writes.
use crate::database::{
    repositories::content_access::PostgresContentAccessRepository,
    repository_ports::content_access::ContentAccessRepository,
};
use crate::{
    api::types::{artwork::*, collections::*},
    database::{
        repositories::collections::{
            PostgresCollectionRepository, channel_source::corpus_on,
        },
        repository_ports::collections::{
            CollectionReadMode, CollectionRepository,
        },
    },
    domain::content_access::AuthorizedCorpus,
    error::{MediaError, Result},
};
use ferrex_model::{ImageSize, image::ImageVariant};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use std::collections::{BTreeSet, HashMap};
use uuid::Uuid;

pub(super) const AUTOMATIC_CANDIDATES: u16 = 16;

#[derive(Clone, Debug)]
pub struct PostgresArtworkRepository {
    pool: PgPool,
}
fn unavailable() -> MediaError {
    MediaError::NotFound("artwork_unavailable".into())
}
fn conflict() -> MediaError {
    MediaError::Conflict("artwork_revision_conflict".into())
}
impl PostgresArtworkRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn load_on(
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        kind: ArtworkEntity,
        id: Uuid,
        write: bool,
    ) -> Result<ArtworkPresentation> {
        let libraries: Vec<_> =
            corpus.library_ids().iter().map(|id| id.0).collect();
        let value: Option<Value> = match kind {
            ArtworkEntity::Channel if write => sqlx::query_scalar!(r#"SELECT artwork AS "artwork!" FROM channels WHERE id=$1 AND owner_id=$2 AND published_by IS NULL FOR UPDATE"#, id, corpus.account_id())
                .fetch_optional(&mut *connection).await?,
            ArtworkEntity::Channel => sqlx::query_scalar!(r#"SELECT artwork AS "artwork!" FROM readable_channels WHERE id=$1 AND owner_id=$2"#, id, corpus.account_id())
                .fetch_optional(&mut *connection).await?,
            ArtworkEntity::Collection => sqlx::query_scalar!(r#"SELECT artwork AS "artwork?" FROM collection_definitions c WHERE id=$1 AND deleted_at IS NULL AND collection_visible_to(c,$2) AND (NOT $4 OR owner_user_id=$2) AND (library_id IS NULL OR library_id=ANY($3)) AND (NOT $4 OR (owner_type='user' AND kind<>'system')) AND (kind<>'system' OR EXISTS(SELECT 1 FROM collection_shelf_placements sp WHERE sp.collection_id=c.id AND (sp.scope_user_id IS NULL OR sp.scope_user_id=$2))) FOR UPDATE"#, id, corpus.account_id(), &libraries, write)
                .fetch_optional(&mut *connection).await?.map(|v: Option<Value>|v.unwrap_or(json!({}))),
        };
        let value = value.ok_or_else(unavailable)?;
        if kind == ArtworkEntity::Collection {
            return Ok(Self::collection_presentation(&serde_json::from_value(
                value,
            )?));
        }
        Self::channel_presentation(value)
    }

    pub(super) fn channel_presentation(
        value: Value,
    ) -> Result<ArtworkPresentation> {
        if value == json!({}) {
            Ok(ArtworkPresentation::default())
        } else {
            Ok(serde_json::from_value(value)?)
        }
    }

    pub fn collection_presentation(
        artwork: &CollectionArtwork,
    ) -> ArtworkPresentation {
        artwork.presentation.clone().unwrap_or_else(|| {
            let selected = |iid: Option<Uuid>| {
                iid.map(|iid| ArtworkVariant {
                    iid,
                    origin: ArtworkOrigin::Selected,
                    crop: ArtworkCrop::default(),
                    image_source: None,
                })
            };
            ArtworkPresentation {
                revision: 0,
                poster: selected(artwork.poster_iid),
                backdrop: selected(artwork.backdrop_iid),
                thumbnail: selected(artwork.thumbnail_iid),
            }
        })
    }

    /// Bounded retained drafts/receipts and detached bytes are removed even if
    /// their owner never returns to the editor. Called by the hourly worker.
    pub async fn maintenance(&self) -> Result<()> {
        sqlx::query!("DELETE FROM artwork_uploads a WHERE channel_id IS NULL AND collection_id IS NULL AND expires_at<=now() AND id IN (SELECT id FROM artwork_uploads WHERE channel_id IS NULL AND collection_id IS NULL AND expires_at<=now() LIMIT 1000)").execute(&self.pool).await?;
        sqlx::query!("DELETE FROM artwork_commands WHERE (owner_id,command_id) IN (SELECT owner_id,command_id FROM artwork_commands WHERE created_at < now()-interval '30 days' LIMIT 10000)").execute(&self.pool).await?;
        Ok(())
    }

    pub async fn get(
        &self,
        account: Uuid,
        kind: ArtworkEntity,
        id: Uuid,
    ) -> Result<ArtworkPresentation> {
        let mut tx = self.pool.begin().await?;
        let corpus = corpus_on(&mut tx, account).await?;
        let stored = Self::load_on(&mut tx, &corpus, kind, id, false).await?;
        tx.commit().await?;
        self.project(&corpus, kind, id, stored).await
    }

    /// Project only currently authorized image references, including automatic
    /// members. Never inspect session/current/next or persist derived candidates.
    pub async fn project(
        &self,
        corpus: &AuthorizedCorpus,
        kind: ArtworkEntity,
        id: Uuid,
        stored: ArtworkPresentation,
    ) -> Result<ArtworkPresentation> {
        let mut media = BTreeSet::new();
        let mut collections = BTreeSet::new();
        match kind {
            ArtworkEntity::Collection => {
                collections.insert(id);
            }
            ArtworkEntity::Channel => {
                let definition: Option<Value>=sqlx::query_scalar!(r#"SELECT document->'definition' AS "definition!" FROM readable_channels WHERE id=$1 AND owner_id=$2"#, id, corpus.account_id()).fetch_optional(&self.pool).await?;
                if let Some(definition) = definition {
                    collect_sources(&definition, &mut media, &mut collections);
                }
            }
        }
        let scoped = PostgresCollectionRepository::new(self.pool.clone())
            .authorized(corpus)?;
        // A bounded source projection follows existing collection authorization
        // and rule evaluation; inaccessible/deleted sources contribute no art.
        for collection in collections.into_iter().take(50) {
            match scoped
                .list_collection_items(
                    CollectionId(collection),
                    ListCollectionItemsRequest {
                        page: CollectionPagination {
                            cursor: None,
                            limit: AUTOMATIC_CANDIDATES,
                        },
                        availability: None,
                    },
                    CollectionReadMode::Normal,
                )
                .await
            {
                Ok(items) => media.extend(
                    items.items.iter().map(|item| *item.media_id.as_uuid()),
                ),
                Err(MediaError::NotFound(_)) => {}
                Err(error) => return Err(error),
            }
        }
        self.project_from_media(corpus, stored, media.into_iter().collect())
            .await
    }

    /// Reuse the collection summary's bounded authorized member projection
    /// instead of reevaluating a dynamic rule per summary.
    pub async fn project_from_media(
        &self,
        corpus: &AuthorizedCorpus,
        stored: ArtworkPresentation,
        ids: Vec<Uuid>,
    ) -> Result<ArtworkPresentation> {
        let mut page = [(stored, ids)];
        self.project_many_from_media(corpus, &mut page).await?;
        let [(artwork, _)] = page;
        Ok(artwork)
    }

    /// Each row supplies its own authorized member IDs. Keep the row ordinal
    /// with each candidate, even if several shelves share the same media.
    pub(super) async fn project_many_from_media(
        &self,
        corpus: &AuthorizedCorpus,
        page: &mut [(ArtworkPresentation, Vec<Uuid>)],
    ) -> Result<()> {
        let custom = page
            .iter()
            .flat_map(|(art, _)| [&art.poster, &art.backdrop, &art.thumbnail])
            .flatten()
            .map(|v| v.iid)
            .collect::<Vec<_>>();
        let access = PostgresContentAccessRepository::new(self.pool.clone());
        let allowed = access.ensure_images_access(corpus, &custom).await?;
        let mut rows = Vec::new();
        let mut media = Vec::new();
        let mut variants = Vec::new();
        for (index, (art, ids)) in page.iter_mut().enumerate() {
            for (variant, slot) in [
                ("poster", &mut art.poster),
                ("backdrop", &mut art.backdrop),
                ("thumbnail", &mut art.thumbnail),
            ] {
                if slot.as_ref().is_some_and(|v| !allowed.contains(&v.iid)) {
                    *slot = None;
                }
                if slot.is_none() {
                    for &id in ids.iter() {
                        rows.push(index as i32);
                        media.push(id);
                        variants.push(variant.to_owned());
                    }
                }
            }
        }
        if !media.is_empty() {
            // Use canonical metadata, including parent series art. A shared
            // provider path need not name the member as its original owner.
            // Check each distinct first choice once. Read permissions
            // for runners-up only where the preferred image was denied.
            // The final ordering is identical for both paths.
            let images=sqlx::query!(
                r#"
                WITH requested AS MATERIALIZED (
                    SELECT * FROM unnest($1::int[], $2::uuid[], $3::text[]) AS r(shelf,id,variant)
                ), candidates AS MATERIALIZED (
                    SELECT shelf,id,variant,TRUE AS direct FROM requested
                    UNION ALL
                    SELECT r.shelf,e.series_id,r.variant,FALSE FROM requested r
                        JOIN episode_references e ON e.id=r.id
                    UNION ALL
                    SELECT r.shelf,s.series_id,r.variant,FALSE FROM requested r
                        JOIN season_references s ON s.id=r.id
                ), images AS MATERIALIZED (
                    SELECT c.*,CASE c.variant WHEN 'poster' THEN m.primary_poster_image_id
                        WHEN 'backdrop' THEN m.primary_backdrop_image_id END AS iid
                        FROM candidates c JOIN movie_metadata m ON m.movie_id=c.id
                    UNION ALL
                    SELECT c.*,CASE c.variant WHEN 'poster' THEN s.primary_poster_image_id
                        WHEN 'backdrop' THEN s.primary_backdrop_image_id END
                        FROM candidates c JOIN series_metadata s ON s.series_id=c.id
                    UNION ALL
                    SELECT c.*,s.primary_poster_image_id FROM candidates c
                        JOIN season_metadata s ON s.season_id=c.id WHERE c.variant='poster'
                    UNION ALL
                    SELECT c.*,e.primary_thumbnail_image_id FROM candidates c
                        JOIN episode_metadata e ON e.episode_id=c.id WHERE c.variant='thumbnail'
                ), preferred AS MATERIALIZED (
                    SELECT DISTINCT ON (shelf,variant) shelf,variant,iid
                    FROM images WHERE iid IS NOT NULL
                    ORDER BY shelf,variant,direct DESC,id,iid
                ), decisions AS MATERIALIZED (
                    SELECT iid,content_account_can_read_catalog_image($4,iid) AS allowed
                    FROM (SELECT DISTINCT iid FROM preferred) first_choices
                ), remaining AS MATERIALIZED (
                    SELECT i.iid FROM preferred p JOIN decisions d USING(iid)
                    JOIN images i USING(shelf,variant)
                    WHERE d.allowed IS NOT TRUE AND i.iid IS NOT NULL
                    EXCEPT SELECT iid FROM decisions
                ), admitted AS MATERIALIZED (
                    SELECT iid FROM decisions WHERE allowed
                    UNION ALL
                    SELECT iid FROM remaining WHERE content_account_can_read_catalog_image($4,iid)
                )
                SELECT DISTINCT ON (shelf,variant) shelf AS "shelf!", variant AS "variant!", iid AS "iid!"
                    FROM images JOIN admitted USING(iid)
                    ORDER BY shelf,variant,direct DESC,id,iid
                "#,
                &rows, &media, &variants, corpus.account_id(),
            ).fetch_all(&self.pool).await?;
            for image in images {
                let art = &mut page[image.shelf as usize].0;
                let slot = match image.variant.as_str() {
                    "poster" => &mut art.poster,
                    "backdrop" => &mut art.backdrop,
                    "thumbnail" => &mut art.thumbnail,
                    _ => {
                        return Err(MediaError::Internal(
                            "Unexpected artwork variant".into(),
                        ));
                    }
                };
                *slot = Some(ArtworkVariant {
                    iid: image.iid,
                    origin: ArtworkOrigin::Automatic,
                    crop: ArtworkCrop::default(),
                    image_source: None,
                });
            }
        }

        // Derive sources only for admitted IIDs, ignoring all stored hints.
        let iids = page
            .iter()
            .flat_map(|(art, _)| [&art.poster, &art.backdrop, &art.thumbnail])
            .flatten()
            .map(|v| v.iid)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        if iids.is_empty() {
            return Ok(());
        }
        let manifests = self.manifest_many(&iids).await?;
        let catalog=sqlx::query!(
            r#"SELECT id,image_variant AS "variant!: ImageVariant" FROM tmdb_image_variants WHERE id=ANY($1)"#,
            &iids
        ).fetch_all(&self.pool).await?.into_iter().map(|r|(r.id,ArtworkImageSource::Catalog{
            category:ArtworkImageCategory::from_size(ImageSize::original_unknown(r.variant)),
        })).collect::<HashMap<_,_>>();
        for (art, _) in page {
            for value in
                [&mut art.poster, &mut art.backdrop, &mut art.thumbnail]
                    .into_iter()
                    .flatten()
            {
                value.image_source = if manifests.contains_key(&value.iid) {
                    Some(ArtworkImageSource::AttachedBlob)
                } else {
                    catalog.get(&value.iid).copied()
                };
            }
        }
        Ok(())
    }

    pub async fn stage(
        &self,
        account: Uuid,
        id: Uuid,
        input_hash: &str,
        token: &str,
        jpeg: Vec<u8>,
        width: u32,
        height: u32,
    ) -> Result<ArtworkUpload> {
        if id.is_nil() {
            return Err(MediaError::InvalidMedia(
                "artwork_upload_id_required".into(),
            ));
        }
        let mut tx = self.pool.begin().await?;
        // One quota/admission boundary per account, also used by cancellation.
        sqlx::query!(
            "SELECT id FROM users WHERE id=$1 AND is_active FOR UPDATE",
            account,
        )
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(unavailable)?;
        Self::cleanup_on(&mut tx, account).await?;
        let saved:Option<(String,Uuid,i32,i32,chrono::DateTime<chrono::Utc>)>=sqlx::query!("SELECT input_hash,iid,width,height,expires_at FROM artwork_uploads WHERE id=$1 AND owner_id=$2", id, account).fetch_optional(&mut *tx).await?
            .map(|r| (r.input_hash, r.iid, r.width, r.height, r.expires_at));
        let result = if let Some((hash, iid, width, height, expires_at)) = saved
        {
            if hash != input_hash {
                return Err(MediaError::Conflict(
                    "artwork_upload_id_reused".into(),
                ));
            }
            ArtworkUpload {
                upload_id: id,
                iid,
                width: width as u32,
                height: height as u32,
                expires_at,
            }
        } else {
            let count:i64=sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM artwork_uploads WHERE owner_id=$1 AND channel_id IS NULL AND collection_id IS NULL"#, account).fetch_one(&mut *tx).await?;
            if count >= 8 {
                return Err(MediaError::ConcurrencyLimit(
                    "artwork_draft_limit".into(),
                ));
            }
            let iid = Uuid::now_v7();
            let expires_at=sqlx::query_scalar!("INSERT INTO artwork_uploads(id,owner_id,iid,input_hash,token,jpeg,width,height) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(id) DO NOTHING RETURNING expires_at",
                id, account, iid, input_hash, token, jpeg, width as i32, height as i32).fetch_optional(&mut *tx).await?.ok_or_else(||MediaError::Conflict("artwork_upload_id_reused".into()))?;
            ArtworkUpload {
                upload_id: id,
                iid,
                width,
                height,
                expires_at,
            }
        };
        tx.commit().await?;
        Ok(result)
    }

    pub async fn cancel(&self, account: Uuid, id: Uuid) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        // Lock only; the rows are discarded exactly as `execute` did.
        sqlx::query!("SELECT id FROM users WHERE id=$1 FOR UPDATE", account)
            .fetch_all(&mut *tx)
            .await?;
        let attached:Option<bool>=sqlx::query_scalar!(r#"SELECT (channel_id IS NOT NULL OR collection_id IS NOT NULL) AS "attached!" FROM artwork_uploads WHERE id=$1 AND owner_id=$2 FOR UPDATE"#, id, account).fetch_optional(&mut *tx).await?;
        if attached == Some(true) {
            return Err(MediaError::Conflict(
                "artwork_already_attached".into(),
            ));
        }
        sqlx::query!(
            "DELETE FROM artwork_uploads WHERE id=$1 AND owner_id=$2",
            id,
            account
        )
        .execute(&mut *tx)
        .await?;
        Self::cleanup_on(&mut tx, account).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn update(
        &self,
        account: Uuid,
        kind: ArtworkEntity,
        id: Uuid,
        request: UpdateArtworkRequest,
    ) -> Result<ArtworkPresentation> {
        if request.command_id.is_nil()
            || [&request.poster, &request.backdrop, &request.thumbnail]
                .into_iter()
                .flatten()
                .any(|v| !v.crop.is_valid())
        {
            return Err(MediaError::InvalidMedia(
                "artwork_invalid_request".into(),
            ));
        }
        let input = serde_json::to_value(&request)?;
        let kind_name = match kind {
            ArtworkEntity::Channel => "channel",
            ArtworkEntity::Collection => "collection",
        };
        let mut tx = self.pool.begin().await?;
        // Serialize requests with staging/cancellation and duplicate command IDs.
        sqlx::query!(
            "SELECT id FROM users WHERE id=$1 AND is_active FOR UPDATE",
            account,
        )
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(unavailable)?;
        let corpus = corpus_on(&mut tx, account).await?;
        let stored = Self::load_on(&mut tx, &corpus, kind, id, true).await?;
        let saved:Option<(Value,String,Uuid)>=sqlx::query!("SELECT request,entity_kind,entity_id FROM artwork_commands WHERE owner_id=$1 AND command_id=$2", account, request.command_id).fetch_optional(&mut *tx).await?
            .map(|r| (r.request, r.entity_kind, r.entity_id));
        if let Some((saved, entity, saved_id)) = saved {
            if saved != input || entity != kind_name || saved_id != id {
                return Err(MediaError::Conflict(
                    "artwork_command_id_reused".into(),
                ));
            }
            tx.commit().await?;
            return self.project(&corpus, kind, id, stored).await;
        }
        if stored.revision != request.expected_revision {
            return Err(conflict());
        }
        let mut updated = ArtworkPresentation {
            revision: stored.revision.checked_add(1).ok_or_else(conflict)?,
            ..Default::default()
        };
        for (selection, slot) in [
            (&request.poster, &mut updated.poster),
            (&request.backdrop, &mut updated.backdrop),
            (&request.thumbnail, &mut updated.thumbnail),
        ] {
            let Some(selection) = selection else {
                continue;
            };
            let (iid, origin) = match selection.source {
                ArtworkSelection::Existing { iid } => {
                    // An attached custom IID may be retained only on its existing
                    // entity by its owner. It does not become media authority.
                    let attached:bool=sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM artwork_uploads WHERE iid=$1 AND owner_id=$2 AND (($3='channel' AND channel_id=$4) OR ($3='collection' AND collection_id=$4))) AS "attached!""#,
                        iid, account, kind_name, id).fetch_one(&mut *tx).await?;
                    let allowed: bool = sqlx::query_scalar!(
                        r#"SELECT content_account_can_read_catalog_image($1,$2) AS "allowed!""#,
                        account,
                        iid,
                    )
                    .fetch_one(&mut *tx)
                    .await?;
                    if !allowed && !attached {
                        return Err(unavailable());
                    }
                    (
                        iid,
                        if attached {
                            ArtworkOrigin::Uploaded
                        } else {
                            ArtworkOrigin::Selected
                        },
                    )
                }
                ArtworkSelection::Upload { upload_id } => {
                    let row:Option<(Uuid,Option<Uuid>,Option<Uuid>,bool)>=sqlx::query!(r#"SELECT iid,channel_id,collection_id,expires_at>now() AS "valid!" FROM artwork_uploads WHERE id=$1 AND owner_id=$2 FOR UPDATE"#, upload_id, account).fetch_optional(&mut *tx).await?
                        .map(|r| (r.iid, r.channel_id, r.collection_id, r.valid));
                    let (iid, channel, collection, valid) =
                        row.ok_or_else(unavailable)?;
                    let already = match kind {
                        ArtworkEntity::Channel => channel == Some(id),
                        ArtworkEntity::Collection => collection == Some(id),
                    };
                    if !already
                        && (!valid || channel.is_some() || collection.is_some())
                    {
                        return Err(unavailable());
                    }
                    sqlx::query!("UPDATE artwork_uploads SET channel_id=$2,collection_id=$3 WHERE id=$1",
                        upload_id, if kind==ArtworkEntity::Channel {Some(id)}else{None}, if kind==ArtworkEntity::Collection {Some(id)}else{None}).execute(&mut *tx).await?;
                    (iid, ArtworkOrigin::Uploaded)
                }
            };
            *slot = Some(ArtworkVariant {
                iid,
                origin,
                crop: selection.crop,
                image_source: None,
            });
        }
        let value = serde_json::to_value(&updated)?;
        match kind {
            ArtworkEntity::Channel => {
                sqlx::query!(
                    "UPDATE channels SET artwork=$2 WHERE id=$1 AND owner_id=$3 AND published_by IS NULL",
                    id,
                    &value, account
                )
                .execute(&mut *tx)
                .await?;
            }
            ArtworkEntity::Collection => {
                sqlx::query!("UPDATE collection_definitions SET artwork=(artwork - 'poster_iid' - 'backdrop_iid' - 'thumbnail_iid' - 'provider_image_path') || jsonb_build_object('presentation',$2::jsonb,'source',$6::text,'poster_iid',$3::uuid,'backdrop_iid',$4::uuid,'thumbnail_iid',$5::uuid),revision=revision+1,etag=concat('collection:',id::text,':v',revision+1),updated_at=now() WHERE id=$1",
                    id, &value, updated.poster.as_ref().map(|v|v.iid), updated.backdrop.as_ref().map(|v|v.iid), updated.thumbnail.as_ref().map(|v|v.iid), if updated.poster.is_some() || updated.backdrop.is_some() || updated.thumbnail.is_some() {"manual"} else {"first_member"}).execute(&mut *tx).await?;
            }
        }
        sqlx::query!("INSERT INTO artwork_commands(owner_id,command_id,request,entity_kind,entity_id,response) VALUES($1,$2,$3,$4,$5,$6)", account, request.command_id, input, kind_name, id, value).execute(&mut *tx).await?;
        Self::cleanup_on(&mut tx, account).await?;
        tx.commit().await?;
        self.project(&corpus, kind, id, updated).await
    }

    async fn cleanup_on(
        connection: &mut PgConnection,
        account: Uuid,
    ) -> Result<()> {
        sqlx::query!("DELETE FROM artwork_commands WHERE owner_id=$1 AND created_at < now()-interval '30 days'", account).execute(&mut *connection).await?;
        sqlx::query!("DELETE FROM artwork_uploads a WHERE owner_id=$1 AND ((channel_id IS NULL AND collection_id IS NULL AND expires_at<=now()) OR (channel_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM channels c WHERE c.id=a.channel_id AND c.owner_id=a.owner_id AND c.published_by IS NULL AND artwork_document_references(c.artwork,a.iid))) OR (collection_id IS NOT NULL AND NOT EXISTS(SELECT 1 FROM collection_definitions c WHERE c.id=a.collection_id AND c.deleted_at IS NULL AND artwork_document_references(c.artwork->'presentation',a.iid))))", account).execute(connection).await?;
        Ok(())
    }

    /// Called only after ordinary image authorization; staging alone grants no delivery.
    pub async fn manifest(&self, iid: Uuid) -> Result<Option<(String, u64)>> {
        let row:Option<(String,i32)>=sqlx::query!(r#"SELECT token,octet_length(jpeg) AS "len!" FROM artwork_uploads WHERE iid=$1 AND (channel_id IS NOT NULL OR collection_id IS NOT NULL)"#, iid).fetch_optional(&self.pool).await?
            .map(|r| (r.token, r.len));
        Ok(row.map(|(token, len)| (token, len as u64)))
    }
    /// [`Self::manifest`] for many iids in one statement (`iid` is unique);
    /// absent iids have no delivered upload. Same precondition: pass only
    /// already-authorized iids.
    pub async fn manifest_many(
        &self,
        iids: &[Uuid],
    ) -> Result<HashMap<Uuid, (String, u64)>> {
        if iids.is_empty() {
            return Ok(HashMap::new());
        }
        let rows = sqlx::query!(r#"SELECT iid,token,octet_length(jpeg) AS "len!" FROM artwork_uploads WHERE iid = ANY($1) AND (channel_id IS NOT NULL OR collection_id IS NOT NULL)"#, iids).fetch_all(&self.pool).await?;
        Ok(rows
            .into_iter()
            .map(|r| (r.iid, (r.token, r.len as u64)))
            .collect())
    }
    pub async fn blob(
        &self,
        account: Uuid,
        token: &str,
    ) -> Result<Option<Vec<u8>>> {
        Ok(sqlx::query_scalar!("SELECT jpeg FROM artwork_uploads WHERE token=$1 AND artwork_account_can_read_asset($2,iid) LIMIT 1", token, account).fetch_optional(&self.pool).await?)
    }
}

fn collect_sources(
    definition: &Value,
    media: &mut BTreeSet<Uuid>,
    collections: &mut BTreeSet<Uuid>,
) {
    // Only actual authoring inputs: never provenance, forecast, session, cursor,
    // or embedded evidence. Unsupported source shapes contribute nothing.
    if let Some(sources) = definition.get("sources").and_then(Value::as_array) {
        for entry in sources {
            if let Some(source) = entry.get("source") {
                if let Ok(source) = serde_json::from_value::<
                    crate::api::types::channels::PersonalChannelSource,
                >(source.clone())
                {
                    match source {
                        crate::api::types::channels::PersonalChannelSource::Collection {collection_id} => { collections.insert(collection_id.0); },
                        crate::api::types::channels::PersonalChannelSource::Series {media_id} => { media.insert(*media_id.as_uuid()); },
                    }
                }
            }
        }
    }
    if let Some(preview) = definition.get("preview") {
        if let Some(entries) = preview.get("entries").and_then(Value::as_array)
        {
            for entry in entries {
                for key in ["media_id", "source_media_id"] {
                    if let Some(value) = entry.get(key) {
                        if let Ok(id) = serde_json::from_value::<
                            ferrex_model::MediaID,
                        >(value.clone())
                        {
                            media.insert(*id.as_uuid());
                        }
                    }
                }
            }
        }
        if let Some(source) = preview.pointer("/request/source") {
            if let Ok(
                crate::api::types::channels::ChannelSource::Collection {
                    collection_id,
                },
            ) = serde_json::from_value(source.clone())
            {
                collections.insert(collection_id.0);
            }
        }
    }
}
