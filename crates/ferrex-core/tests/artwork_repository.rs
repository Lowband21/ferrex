//! Real PostgreSQL authority, atomicity and recovery boundaries for artwork.
#![cfg(feature = "database")]
use anyhow::Result;
use ferrex_core::{
    api::types::artwork::*,
    database::repositories::artwork::PostgresArtworkRepository,
    error::MediaError,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

struct Fixture {
    pool: PgPool,
    owner: Uuid,
    other: Uuid,
    channel: Uuid,
    collection: Uuid,
    series: Uuid,
    image: Uuid,
}
async fn fixture(pool: &PgPool) -> Result<Fixture> {
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .after_connect(|c, _| {
            Box::pin(async move {
                sqlx::query("SET search_path=ferrex,public")
                    .execute(c)
                    .await?;
                Ok(())
            })
        })
        .connect_with((*pool.connect_options()).clone())
        .await?;
    let owner = Uuid::now_v7();
    let other = Uuid::now_v7();
    let channel = Uuid::now_v7();
    let collection = Uuid::now_v7();
    let library = Uuid::now_v7();
    let series = Uuid::now_v7();
    let image = Uuid::now_v7();
    for user in [owner, other] {
        sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Artwork fixture')").bind(user).bind(format!("art-{user}")).execute(&pool).await?;
    }
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,$2,'tvshows',ARRAY['/synthetic/artwork'],false,false)").bind(library).bind(format!("Art {library}")).execute(&pool).await?;
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,700058,'Artwork series')").bind(series).bind(library).execute(&pool).await?;
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'poster',$2,$3,'series',100,150,0,0)").bind(image).bind(format!("/{image}.jpg")).bind(series).execute(&pool).await?;
    sqlx::query("INSERT INTO series_metadata(series_id,tmdb_id,name,primary_poster_image_id) VALUES($1,700058,'Artwork series',$2)")
        .bind(series).bind(image).execute(&pool).await?;
    sqlx::query("INSERT INTO channels(id,owner_id,document) VALUES($1,$2,$3)").bind(channel).bind(owner).bind(json!({"definition":{"sources":[{"source":{"kind":"series","media_id":{"Series":series}}}]},"session":{"cursor":7,"position_ms":42}})).execute(&pool).await?;
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,visibility) VALUES($1,$2,'Artwork collection','user',$3,'private')").bind(collection).bind(format!("collection:{collection}")).bind(owner).execute(&pool).await?;
    Ok(Fixture {
        pool,
        owner,
        other,
        channel,
        collection,
        series,
        image,
    })
}
fn request(
    revision: u64,
    selection: Option<ArtworkSelection>,
) -> UpdateArtworkRequest {
    UpdateArtworkRequest {
        command_id: Uuid::now_v7(),
        expected_revision: revision,
        poster: selection.map(|source| ArtworkOverride {
            source,
            crop: ArtworkCrop::default(),
        }),
        backdrop: None,
        thumbnail: None,
    }
}
async fn stage(
    repo: &PostgresArtworkRepository,
    owner: Uuid,
) -> Result<ArtworkUpload> {
    Ok(repo
        .stage(
            owner,
            Uuid::now_v7(),
            "input",
            "aabb",
            vec![1, 2, 3],
            10,
            10,
        )
        .await?)
}
async fn can_read(pool: &PgPool, owner: Uuid, iid: Uuid) -> Result<bool> {
    Ok(
        sqlx::query_scalar("SELECT content_account_can_read_image($1,$2)")
            .bind(owner)
            .bind(iid)
            .fetch_one(pool)
            .await?,
    )
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn automatic_artwork_uses_canonical_iids_with_shared_variant_and_access_loss(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::database::repository_ports::content_access::ContentAccessRepository;

    let f = fixture(&pool).await?;
    let movie = Uuid::now_v7();
    let library = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,'Artwork movies','movies',ARRAY['/synthetic/artwork-movies'],false,false)")
        .bind(library).execute(&f.pool).await?;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,'fixture.mkv',1)")
        .bind(file).bind(library).bind(movie).bind(format!("/synthetic/artwork-movies/{movie}.mkv")).execute(&f.pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,700059,'Shared artwork movie',1)")
        .bind(movie).bind(library).bind(file).execute(&f.pool).await?;
    // The canonical movie IID remains valid even when the shared image row is
    // associated with a different logical reference by path deduplication.
    sqlx::query("INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,primary_poster_image_id) VALUES($1,$2,1,700059,'Shared artwork movie',$3)")
        .bind(movie).bind(library).bind(f.image).execute(&f.pool).await?;
    let variant_reference: Uuid = sqlx::query_scalar(
        "SELECT media_id FROM tmdb_image_variants WHERE id=$1",
    )
    .bind(f.image)
    .fetch_one(&f.pool)
    .await?;
    assert_ne!(variant_reference, movie);
    assert!(can_read(&f.pool, f.owner, f.image).await?);
    // A real catalog has many images outside the entity's source set. Without
    // a materialized candidate boundary, the planner authorizes all of them.
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) SELECT uuidv7(),'poster','/scale-'||uuidv7()::text,uuidv7(),'series',100,150,0,0 FROM generate_series(1,30000)")
        .execute(&f.pool).await?;
    sqlx::query("ANALYZE tmdb_image_variants")
        .execute(&f.pool)
        .await?;
    let corpus = ferrex_core::database::repositories::content_access::PostgresContentAccessRepository::new(f.pool.clone())
        .resolve_corpus(f.owner).await?;
    let bounded = PgPoolOptions::new()
        .max_connections(1)
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query("SET search_path=ferrex,public")
                    .execute(&mut *connection)
                    .await?;
                sqlx::query("SET statement_timeout='1s'")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect_with((*f.pool.connect_options()).clone())
        .await?;
    let repo = PostgresArtworkRepository::new(bounded.clone());
    let presentation = repo
        .project_from_media(
            &corpus,
            ArtworkPresentation::default(),
            vec![movie],
        )
        .await?;
    assert_eq!(
        presentation.poster.as_ref().map(|art| art.iid),
        Some(f.image)
    );
    assert!(
        presentation.backdrop.is_none() && presentation.thumbnail.is_none()
    );

    // The optimization must still reject a candidate whose library was removed
    // from the current account's grant, even when its IID is known.
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1")
        .bind(f.owner).execute(&f.pool).await?;
    let restricted = ferrex_core::database::repositories::content_access::PostgresContentAccessRepository::new(f.pool.clone())
        .resolve_corpus(f.owner).await?;
    let presentation = repo
        .project_from_media(
            &restricted,
            ArtworkPresentation::default(),
            vec![movie],
        )
        .await?;
    assert!(
        presentation.poster.is_none()
            && presentation.backdrop.is_none()
            && presentation.thumbnail.is_none()
    );
    bounded.close().await;
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn staged_attachment_replay_conflict_reset_and_cleanup(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let repo = PostgresArtworkRepository::new(f.pool.clone());
    // One set-based lookup falls through missing first-member art and resolves
    // a season's parent-series poster without granting access to other media.
    use ferrex_core::database::repository_ports::content_access::ContentAccessRepository;
    let corpus=ferrex_core::database::repositories::content_access::PostgresContentAccessRepository::new(f.pool.clone()).resolve_corpus(f.owner).await?;
    let season = Uuid::now_v7();
    sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) SELECT $1,id,1,700058,library_id FROM series WHERE id=$2").bind(season).bind(f.series).execute(&f.pool).await?;
    let fallback = repo
        .project_from_media(
            &corpus,
            ArtworkPresentation::default(),
            vec![Uuid::now_v7(), season],
        )
        .await?;
    assert_eq!(fallback.poster.unwrap().iid, f.image);
    let original: Value =
        sqlx::query_scalar("SELECT document FROM channels WHERE id=$1")
            .bind(f.channel)
            .fetch_one(&f.pool)
            .await?;
    assert_eq!(
        repo.get(f.owner, ArtworkEntity::Channel, f.channel)
            .await?
            .poster
            .unwrap()
            .iid,
        f.image
    );
    let upload = stage(&repo, f.owner).await?;
    assert!(!can_read(&f.pool, f.owner, upload.iid).await?);
    assert!(repo.manifest(upload.iid).await?.is_none());
    assert!(repo.manifest_many(&[upload.iid]).await?.is_empty());
    let update = request(
        0,
        Some(ArtworkSelection::Upload {
            upload_id: upload.upload_id,
        }),
    );
    let first = repo
        .update(f.owner, ArtworkEntity::Channel, f.channel, update.clone())
        .await?;
    assert_eq!(first.poster.as_ref().unwrap().iid, upload.iid);
    assert_eq!(
        first.poster.as_ref().unwrap().image_source,
        Some(ArtworkImageSource::AttachedBlob)
    );
    assert_eq!(first.revision, 1);
    assert_eq!(
        repo.update(f.owner, ArtworkEntity::Channel, f.channel, update.clone())
            .await?,
        first
    );
    assert!(matches!(
        repo.update(
            f.owner,
            ArtworkEntity::Channel,
            f.channel,
            request(0, None)
        )
        .await,
        Err(MediaError::Conflict(_))
    ));
    let mut reused = update.clone();
    reused.poster = None;
    assert!(matches!(
        repo.update(f.owner, ArtworkEntity::Channel, f.channel, reused)
            .await,
        Err(MediaError::Conflict(_))
    ));
    assert!(can_read(&f.pool, f.owner, upload.iid).await?);
    assert!(!can_read(&f.pool, f.other, upload.iid).await?);
    // The batched lookup answers exactly like the single-item one.
    let attached = repo.manifest(upload.iid).await?.unwrap();
    let batched = repo
        .manifest_many(&[upload.iid, f.image, Uuid::now_v7(), upload.iid])
        .await?;
    assert_eq!(batched.len(), 1);
    assert_eq!(batched.get(&upload.iid), Some(&attached));
    assert!(repo.manifest_many(&[]).await?.is_empty());
    assert!(repo.cancel(f.owner, upload.upload_id).await.is_err());
    // Retain an uploaded IID through the public readback contract, editing crop.
    let mut retained =
        request(1, Some(ArtworkSelection::Existing { iid: upload.iid }));
    retained.poster.as_mut().unwrap().crop = ArtworkCrop {
        x: 500,
        y: 500,
        width: 9000,
        height: 9000,
    };
    let retained = repo
        .update(f.owner, ArtworkEntity::Channel, f.channel, retained)
        .await?;
    assert_eq!(retained.poster.unwrap().origin, ArtworkOrigin::Uploaded);
    let reset = repo
        .update(f.owner, ArtworkEntity::Channel, f.channel, request(2, None))
        .await?;
    assert_eq!(reset.poster.unwrap().iid, f.image);
    assert!(!can_read(&f.pool, f.owner, upload.iid).await?);
    assert!(repo.manifest(upload.iid).await?.is_none());
    assert!(repo.manifest_many(&[upload.iid]).await?.is_empty());
    assert!(repo.blob(f.owner, "aabb").await?.is_none());
    let after: Value =
        sqlx::query_scalar("SELECT document FROM channels WHERE id=$1")
            .bind(f.channel)
            .fetch_one(&f.pool)
            .await?;
    assert_eq!(
        after, original,
        "artwork must never mutate channel session/programming"
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn collection_visibility_does_not_grant_media_or_cross_entity_attachment(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let repo = PostgresArtworkRepository::new(f.pool.clone());
    let upload = stage(&repo, f.owner).await?;
    repo.update(
        f.owner,
        ArtworkEntity::Collection,
        f.collection,
        request(
            0,
            Some(ArtworkSelection::Upload {
                upload_id: upload.upload_id,
            }),
        ),
    )
    .await?;
    assert!(!can_read(&f.pool, f.other, upload.iid).await?);
    sqlx::query(
        "UPDATE collection_definitions SET visibility='public' WHERE id=$1",
    )
    .bind(f.collection)
    .execute(&f.pool)
    .await?;
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1").bind(f.other).execute(&f.pool).await?;
    assert!(can_read(&f.pool, f.other, upload.iid).await?);
    assert!(!can_read(&f.pool, f.other, f.image).await?);
    let media_access: bool =
        sqlx::query_scalar("SELECT content_account_can_read_media($1,$2)")
            .bind(f.other)
            .bind(f.series)
            .fetch_one(&f.pool)
            .await?;
    assert!(!media_access);
    assert!(
        repo.get(f.other, ArtworkEntity::Collection, f.collection)
            .await?
            .poster
            .is_some()
    );
    assert!(
        repo.update(
            f.other,
            ArtworkEntity::Collection,
            f.collection,
            request(1, None)
        )
        .await
        .is_err()
    );
    assert!(
        repo.update(
            f.owner,
            ArtworkEntity::Channel,
            f.channel,
            request(0, Some(ArtworkSelection::Existing { iid: upload.iid }))
        )
        .await
        .is_err()
    );
    // A catalog pick still requires each viewer's media permission.
    repo.update(
        f.owner,
        ArtworkEntity::Collection,
        f.collection,
        request(1, Some(ArtworkSelection::Existing { iid: f.image })),
    )
    .await?;
    assert!(
        repo.get(f.other, ArtworkEntity::Collection, f.collection)
            .await?
            .poster
            .is_none()
    );
    assert!(!can_read(&f.pool, f.other, upload.iid).await?);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn failed_attachment_is_atomic_expired_drafts_and_racing_edits(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let repo = PostgresArtworkRepository::new(f.pool.clone());
    let upload = stage(&repo, f.owner).await?;
    let mut invalid = request(
        0,
        Some(ArtworkSelection::Upload {
            upload_id: upload.upload_id,
        }),
    );
    invalid.backdrop = Some(ArtworkOverride {
        source: ArtworkSelection::Existing {
            iid: Uuid::now_v7(),
        },
        crop: ArtworkCrop::default(),
    });
    assert!(
        repo.update(f.owner, ArtworkEntity::Channel, f.channel, invalid)
            .await
            .is_err()
    );
    assert!(!can_read(&f.pool, f.owner, upload.iid).await?);
    assert_eq!(
        repo.get(f.owner, ArtworkEntity::Channel, f.channel)
            .await?
            .revision,
        0
    );
    let a = request(
        0,
        Some(ArtworkSelection::Upload {
            upload_id: upload.upload_id,
        }),
    );
    let b = request(0, None);
    let (a, b) = tokio::join!(
        repo.update(f.owner, ArtworkEntity::Channel, f.channel, a),
        repo.update(f.owner, ArtworkEntity::Channel, f.channel, b)
    );
    assert_ne!(a.is_ok(), b.is_ok(), "exactly one conflicting edit commits");
    let draft = stage(&repo, f.owner).await?;
    sqlx::query("UPDATE artwork_uploads SET expires_at=now()-interval '1 second' WHERE id=$1").bind(draft.upload_id).execute(&f.pool).await?;
    repo.maintenance().await?;
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM artwork_uploads WHERE id=$1")
            .bind(draft.upload_id)
            .fetch_one(&f.pool)
            .await?;
    assert_eq!(count, 0);
    repo.cancel(f.owner, draft.upload_id).await?;
    // Live catalog/policy changes immediately remove automatic references.
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1").bind(f.owner).execute(&f.pool).await?;
    let current = repo.get(f.owner, ArtworkEntity::Channel, f.channel).await?;
    if let Some(poster) = current.poster {
        assert_eq!(poster.origin, ArtworkOrigin::Uploaded);
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn upload_admission_retry_cancel_and_soft_delete(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let repo = PostgresArtworkRepository::new(f.pool.clone());
    let first = stage(&repo, f.owner).await?;
    assert_eq!(
        repo.stage(
            f.owner,
            first.upload_id,
            "input",
            "aabb",
            vec![1, 2, 3],
            10,
            10
        )
        .await?,
        first
    );
    assert!(matches!(
        repo.stage(
            f.owner,
            first.upload_id,
            "different",
            "aabb",
            vec![1],
            10,
            10
        )
        .await,
        Err(MediaError::Conflict(_))
    ));
    for _ in 1..8 {
        stage(&repo, f.owner).await?;
    }
    assert!(matches!(
        stage(&repo, f.owner)
            .await
            .unwrap_err()
            .downcast_ref::<MediaError>(),
        Some(MediaError::ConcurrencyLimit(_))
    ));
    repo.cancel(f.other, first.upload_id).await?;
    let retained: i64 =
        sqlx::query_scalar("SELECT count(*) FROM artwork_uploads WHERE id=$1")
            .bind(first.upload_id)
            .fetch_one(&f.pool)
            .await?;
    assert_eq!(retained, 1);
    repo.cancel(f.owner, first.upload_id).await?;
    repo.cancel(f.owner, first.upload_id).await?;
    let next = stage(&repo, f.owner).await?;
    repo.update(
        f.owner,
        ArtworkEntity::Collection,
        f.collection,
        request(
            0,
            Some(ArtworkSelection::Upload {
                upload_id: next.upload_id,
            }),
        ),
    )
    .await?;
    sqlx::query("UPDATE collection_definitions SET archived_at=now(),deleted_at=now() WHERE id=$1").bind(f.collection).execute(&f.pool).await?;
    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*) FROM artwork_uploads WHERE id=$1")
            .bind(next.upload_id)
            .fetch_one(&f.pool)
            .await?;
    assert_eq!(
        remaining, 0,
        "soft deletion must collect the attached bytes atomically"
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn source_metadata_cold_cross_slot_read_replay_and_summary_preserve_storage_and_authority(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::database::{
        repositories::content_access::PostgresContentAccessRepository,
        repository_ports::content_access::ContentAccessRepository,
    };
    let f = fixture(&pool).await?;
    let repo = PostgresArtworkRepository::new(f.pool.clone());
    let crop = ArtworkCrop {
        x: 3334,
        y: 3334,
        width: 3333,
        height: 3333,
    };
    let corpus = PostgresContentAccessRepository::new(f.pool.clone())
        .resolve_corpus(f.owner)
        .await?;
    for (revision, (wire, category)) in [
        ("poster", ArtworkImageCategory::Poster),
        ("backdrop", ArtworkImageCategory::Backdrop),
        ("thumbnail", ArtworkImageCategory::Thumbnail),
    ]
    .into_iter()
    .enumerate()
    {
        let iid = Uuid::now_v7();
        sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,$2::text::image_variant,$3,$4,'series',900,600,0,0)")
            .bind(iid).bind(wire).bind(format!("/{iid}.jpg")).bind(f.series).execute(&f.pool).await?;
        let command = UpdateArtworkRequest {
            command_id: Uuid::now_v7(),
            expected_revision: revision as u64,
            poster: None,
            backdrop: None,
            thumbnail: Some(ArtworkOverride {
                source: ArtworkSelection::Existing { iid },
                crop,
            }),
        };
        let original_command = serde_json::to_value(&command)?;
        let updated = repo
            .update(
                f.owner,
                ArtworkEntity::Collection,
                f.collection,
                command.clone(),
            )
            .await?;
        let expected = Some(ArtworkImageSource::Catalog { category });
        let selected = updated.thumbnail.as_ref().unwrap();
        assert_eq!(
            (selected.iid, selected.crop, selected.image_source),
            (iid, crop, expected)
        );
        assert!(updated.poster.is_none() && updated.backdrop.is_none());
        let stored: Value = sqlx::query_scalar(
            "SELECT artwork FROM collection_definitions WHERE id=$1",
        )
        .bind(f.collection)
        .fetch_one(&f.pool)
        .await?;
        assert!(
            stored["presentation"]["thumbnail"]
                .get("image_source")
                .is_none()
        );
        let receipt: (Value, Value) = sqlx::query_as("SELECT request,response FROM artwork_commands WHERE owner_id=$1 AND command_id=$2").bind(f.owner).bind(command.command_id).fetch_one(&f.pool).await?;
        assert_eq!(receipt.0, original_command);
        assert!(receipt.1["thumbnail"].get("image_source").is_none());
        // A separate repository instance has no chooser/Browse state.
        let cold = PostgresArtworkRepository::new(f.pool.clone())
            .get(f.owner, ArtworkEntity::Collection, f.collection)
            .await?;
        assert_eq!(cold, updated);
        assert_eq!(
            repo.update(
                f.owner,
                ArtworkEntity::Collection,
                f.collection,
                command
            )
            .await?,
            updated
        );
        let mut input = cold.without_image_sources();
        input.thumbnail.as_mut().unwrap().image_source =
            Some(ArtworkImageSource::AttachedBlob);
        let summary = repo.project_from_media(&corpus, input, vec![]).await?;
        assert_eq!(summary, updated); // Stored/untrusted hints cannot override intrinsic source.
        let after: Value = sqlx::query_scalar(
            "SELECT artwork FROM collection_definitions WHERE id=$1",
        )
        .bind(f.collection)
        .fetch_one(&f.pool)
        .await?;
        assert_eq!(stored, after);
    }
    assert!(
        repo.get(f.other, ArtworkEntity::Collection, f.collection)
            .await
            .is_err()
    );
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1").bind(f.owner).execute(&f.pool).await?;
    let denied = repo
        .get(f.owner, ArtworkEntity::Collection, f.collection)
        .await?;
    assert!(
        denied.poster.is_none()
            && denied.backdrop.is_none()
            && denied.thumbnail.is_none()
    );
    Ok(())
}
