//! Authorization of playlist readers is shared with synchronized playback.
use super::*;
use crate::{
    api::types::sharing::*,
    database::repositories::sharing::{SharingRepository, visibility},
    domain::users::rbac::UserPermissions,
};

pub(super) fn access(
    family: LibraryFamily,
    viewer: Uuid,
    owner: Option<Uuid>,
    audience: &str,
    shared: bool,
    record_listens: bool,
    smart: bool,
    station: Uuid,
) -> Result<Option<PlaylistAccess>> {
    if family != LibraryFamily::Music || owner.is_none() {
        return Ok(None);
    }
    Ok(Some(PlaylistAccess {
        is_owner: owner == Some(viewer),
        visibility: visibility(audience)?,
        progress: ChannelProgress::from_shared(shared),
        record_listens,
        smart,
        station,
    }))
}

impl PostgresCatalogRepository {
    /// The visibility revision also covers the playlist contents. A picker
    /// opened before the owner changed the order cannot publish it unseen.
    pub async fn playlist_sharing(
        &self,
        corpus: &AuthorizedCorpus,
        permissions: &UserPermissions,
        library: LibraryId,
        id: Uuid,
        change: Option<&SetVisibilityRequest>,
    ) -> Result<SharingSettings> {
        self.playlist_audience(corpus, permissions, library, id, change)
            .await
            .map(|(s, ..)| s)
    }

    /// Report policy changes with their committed station ID. A history
    /// change requires a new session, just as a progress change does.
    pub async fn playlist_audience(
        &self,
        corpus: &AuthorizedCorpus,
        permissions: &UserPermissions,
        library: LibraryId,
        id: Uuid,
        change: Option<&SetVisibilityRequest>,
    ) -> Result<(SharingSettings, Uuid, bool, Vec<Uuid>)> {
        let viewer = corpus.account_id();
        if viewer != permissions.user_id {
            return Err(missing());
        }
        let mut tx = self.publishing(corpus, library).await?;
        let mut retired = vec![];
        if Self::snapshot_on(&mut tx, library).await?.1 != LibraryFamily::Music
        {
            return Err(missing());
        }
        let repo = SharingRepository::new(&self.pool, permissions);
        let row=sqlx::query!(
            r#"SELECT p.revision,p.visibility,p.shared_progress,p.record_listens,p.music_assistant,p.station,
                   ARRAY(SELECT r.user_id FROM ferrex.catalog_playlist_recipients r
                         JOIN ferrex.users u ON u.id=r.user_id AND u.is_active
                         WHERE r.library_id=p.library_id AND r.playlist_id=p.id ORDER BY r.user_id) AS "recipients!"
               FROM ferrex.catalog_playlists p
               WHERE p.library_id=$1 AND p.id=$2 AND p.owner_id=$3 FOR UPDATE OF p"#,
            library.0,id,viewer
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        let mut result =
            repo.settings(&row.visibility, row.revision, true, row.recipients)?;
        let mut shared = row.shared_progress;
        let mut listens = row.record_listens;
        let mut bridge = row.music_assistant;
        if let Some(request) = change {
            repo.validate(&mut tx, row.revision, request).await?;
            shared = request.visibility != SharingVisibility::Private
                && request
                    .channel_progress
                    .map_or(row.visibility == "private" || shared, |v| {
                        v == ChannelProgress::Shared
                    });
            listens = request.record_listens.unwrap_or(listens);
            if request.visibility != SharingVisibility::Public
                && request.music_assistant == Some(true)
            {
                return Err(invalid());
            }
            bridge = request.visibility == SharingVisibility::Public
                && request.music_assistant.unwrap_or(bridge);
            let revision=sqlx::query_scalar!(
                "UPDATE ferrex.catalog_playlists
                    SET visibility=$4,shared_progress=$5,record_listens=$6,music_assistant=$7,
                        revision=revision+1,changed_at=clock_timestamp()
                  WHERE library_id=$1 AND id=$2 AND owner_id=$3 RETURNING revision",
                library.0,id,viewer,request.visibility.as_str(),shared,listens,bridge
            ).fetch_one(&mut *tx).await?;
            sqlx::query!("DELETE FROM ferrex.catalog_playlist_recipients WHERE library_id=$1 AND playlist_id=$2",
                library.0,id).execute(&mut *tx).await?;
            if request.visibility == SharingVisibility::Shared {
                sqlx::query!("INSERT INTO ferrex.catalog_playlist_recipients(library_id,playlist_id,user_id)
                              SELECT $1,$2,unnest($3::uuid[])",
                    library.0,id,&request.shared_user_ids).execute(&mut *tx).await?;
            }
            if shared != row.shared_progress
                || listens != row.record_listens
                || request.visibility == SharingVisibility::Private
            {
                sqlx::query!(
                    "DELETE FROM ferrex.catalog_playlist_runs WHERE station=$1",
                    row.station
                )
                .execute(&mut *tx)
                .await?;
            }
            // A later invitation cannot re-enable a removed screen's old
            // capability. Only new opens can rejoin after a revocation.
            if listens != row.record_listens {
                retired = retire(&mut tx, row.station, &[]).await?;
            } else if request.visibility != SharingVisibility::Public {
                let mut keep = request.shared_user_ids.clone();
                keep.push(viewer);
                retired = retire(&mut tx, row.station, &keep).await?;
            }
            result = repo.settings(
                request.visibility.as_str(),
                revision,
                true,
                request.shared_user_ids.clone(),
            )?;
        }
        // Private playback always uses the account's own place. Offer a
        // common place by default when this owner starts sharing.
        result.channel_progress = Some(ChannelProgress::from_shared(
            result.visibility == SharingVisibility::Private || shared,
        ));
        result.record_listens = Some(listens);
        result.music_assistant = Some(bridge);
        Self::ensure_current(&mut tx, corpus, library, self.features).await?;
        tx.commit().await?;
        Ok((result, row.station, listens != row.record_listens, retired))
    }
}

/// Sharing edits must see any leases or device groups committed while
/// waiting for this playlist. Start the write transaction at read committed
/// isolation, lock the publication and re-check the actor before committing.
impl PostgresCatalogRepository {
    pub(super) async fn publishing(
        &self,
        actor: &AuthorizedCorpus,
        shelf: LibraryId,
    ) -> Result<Transaction<'_, Postgres>> {
        let mut tx = self.pool.begin().await?;
        sqlx::query!("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .execute(&mut *tx)
            .await?;
        Self::ensure_current(&mut tx, actor, shelf, self.features).await?;
        Ok(tx)
    }
}

/// Serialize new leases and station assignments with publication changes.
/// Plain queues with no source playlist have nothing to lock.
pub(super) async fn lock_publication(
    tx: &mut PgConnection,
    station: Uuid,
    shelf: LibraryId,
) -> Result<()> {
    sqlx::query!(
        "SELECT p.station FROM ferrex.catalog_playlists p WHERE p.library_id=$2 AND
            p.station=coalesce((SELECT q.playlist_station FROM ferrex.catalog_play_queues q
                                  WHERE q.listening_station=$1 AND q.library_id=$2),$1)
            FOR SHARE OF p",station,shelf.0
    ).fetch_optional(tx).await?;
    Ok(())
}

/// Retire *both* a listener's direct stream and any personal device
/// groups derived from it. Keep the private bookmark for fresh playback
/// if the owner ever publishes the order to this listener again.
pub(super) async fn retire(
    tx: &mut PgConnection,
    source: Uuid,
    keep: &[Uuid],
) -> Result<Vec<Uuid>> {
    sqlx::query!(
        "UPDATE ferrex.catalog_leases SET expires_at=clock_timestamp()
         WHERE playlist_station=$1 AND NOT(account_id=ANY($2::uuid[])) AND expires_at>clock_timestamp()",
        source,keep
    ).execute(&mut *tx).await?;
    let retired = sqlx::query_scalar!(
        r#"WITH removed AS MATERIALIZED (
            SELECT queue_key,listening_station FROM ferrex.catalog_play_queues
             WHERE playlist_station=$1 AND listening_station IS NOT NULL
               AND NOT(account_id=ANY($2::uuid[])) FOR UPDATE
         ) UPDATE ferrex.catalog_play_queues q SET listening_station=NULL
             FROM removed r WHERE q.queue_key=r.queue_key
          RETURNING r.listening_station AS "station!""#,
        source,
        keep
    )
    .fetch_all(&mut *tx)
    .await?;
    if !retired.is_empty() {
        sqlx::query!(
            "UPDATE ferrex.catalog_leases SET expires_at=clock_timestamp()
             WHERE playlist_station=ANY($1::uuid[]) AND expires_at>clock_timestamp()",
            &retired
        ).execute(&mut *tx).await?;
        sqlx::query!("DELETE FROM ferrex.catalog_playlist_runs WHERE station=ANY($1::uuid[])",&retired)
            .execute(&mut *tx).await?;
    }
    Ok(retired)
}
