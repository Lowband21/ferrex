//! Actual manual collection writes and reads with both settings on the
//! same database. The typed reference must not alias another library.
use super::*;
use ferrex_core::{
    api::types::collections::*,
    database::{
        repositories::{
            catalog::CatalogFeatures, collections::PostgresCollectionRepository,
        },
        repository_ports::collections::{
            CollectionReadMode, CollectionRepository,
        },
    },
    types::{EpisodeID, MediaID, MovieID},
};

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn catalog_collection_videos_resolve_in_scope_and_disappear_at_gate(
    pool: PgPool,
) {
    let library_a = library(&pool, LibraryFamily::MixedVideo).await;
    let library_b = library(&pool, LibraryFamily::MixedVideo).await;
    let movie = item(&pool, library_a, ItemKind::Movie, "Harbor").await;
    sqlx::query(
        "INSERT INTO catalog_items(library_id,id,kind,family,title)
      VALUES($1,$2,'film.movie','mixed_video','Other film')",
    )
    .bind(library_b.0)
    .bind(movie.item.0)
    .execute(&pool)
    .await
    .unwrap();
    let other = ItemRef {
        library: library_b,
        item: movie.item,
    };
    for target in [movie, other] {
        let cut = edition(&pool, target).await;
        rendition(
            &pool,
            target,
            cut,
            Content::AudioVideo,
            &[PartId::generate()],
        )
        .await;
    }
    let viewer = account(&pool, "collector").await;
    let enabled = sqlx::postgres::PgPoolOptions::new()
        .max_connections(5)
        .after_connect(|conn, _| {
            Box::pin(async move {
                sqlx::query("SET ferrex.catalog_anime='on'")
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .unwrap();
    let features = CatalogFeatures {
        anime: true,
        ..Default::default()
    };
    let repo =
        PostgresCatalogRepository::new(enabled.clone()).with_features(features);
    let off =
        PostgresCatalogRepository::new(pool.clone()).with_features(features);
    let id = repo
        .detail(&viewer, movie)
        .await
        .unwrap()
        .collection_video
        .unwrap();
    assert_ne!(
        repo.detail(&viewer, other).await.unwrap().collection_video,
        Some(id)
    );
    let media_id = MediaID::Movie(MovieID(id));
    let wrong = MediaID::Episode(EpisodeID(id));
    assert_eq!(
        repo.collection_video(&viewer, media_id).await.unwrap(),
        Some(movie)
    );
    assert!(
        repo.collection_video(&viewer, wrong)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        off.detail(&viewer, movie)
            .await
            .unwrap()
            .collection_video
            .is_none()
    );
    assert!(
        off.collection_video(&viewer, media_id)
            .await
            .unwrap()
            .is_none()
    );
    let store = PostgresCollectionRepository::new(enabled.clone());
    let mine = store.authorized(&viewer).unwrap();
    let collection = store
        .create_collection(CreateCollectionRequest {
            title: "My shelf".into(),
            description: None,
            kind: CollectionKind::Manual,
            source: CollectionSource::Manual,
            owner: CollectionOwner {
                owner_type: CollectionOwnerType::User,
                user_id: Some(viewer.account_id()),
                ..Default::default()
            },
            scope: CollectionScope::User,
            visibility: CollectionVisibility::Private,
            presentation: CollectionPresentationMode::Shelf,
            media_scope: CollectionMediaScope::All,
            duplicate_policy: CollectionDuplicatePolicy::DeduplicateMedia,
            artwork: Default::default(),
            theme: Default::default(),
            provenance: None,
            rule: None,
        })
        .await
        .unwrap()
        .summary
        .identity
        .id;
    mine.manual_add_collection_items(
        collection,
        ManualAddCollectionItemsRequest {
            items: vec![CollectionManualAddItem {
                media_id,
                title_override: None,
                position: None,
            }],
            expected_revision: Some(0),
            duplicate_policy: None,
        },
        Some(viewer.account_id()),
    )
    .await
    .unwrap();
    let members = mine
        .list_collection_items(
            collection,
            Default::default(),
            CollectionReadMode::Normal,
        )
        .await
        .unwrap()
        .items;
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].title, "Harbor");
    assert_eq!(members[0].catalog, Some(movie));
    assert_eq!(members[0].media_id, media_id);

    use ferrex_core::api::types::channels::{
        COLLECTION_SOURCE_VERSION, ChannelPreviewRequest, ChannelSource,
        CollectionChannelPreviewRequest,
    };
    use ferrex_core::database::repositories::channels::PostgresChannelRepository;
    let channels = PostgresChannelRepository::new(enabled.clone());
    let request = CollectionChannelPreviewRequest {
        title: "Screening".into(),
        collection_id: collection,
        policy: Default::default(),
    };
    let preview = channels
        .collection_preview(
            viewer.account_id(),
            request.clone(),
            Some(COLLECTION_SOURCE_VERSION),
        )
        .await
        .unwrap();
    assert_eq!(preview.entries.len(), 1);
    assert_eq!(preview.entries[0].media_id, media_id);
    assert_eq!(preview.entries[0].duration_ms, Some(42000));
    assert!(
        sqlx::query_scalar::<_, bool>(
            "SELECT content_account_can_read_entries($1,$2)"
        )
        .bind(viewer.account_id())
        .bind(serde_json::to_value(&preview.entries).unwrap())
        .fetch_one(&enabled)
        .await
        .unwrap()
    );
    assert!(
        !sqlx::query_scalar::<_, bool>(
            "SELECT content_account_can_read_entries($1,$2)"
        )
        .bind(viewer.account_id())
        .bind(serde_json::to_value(&preview.entries).unwrap())
        .fetch_one(&pool)
        .await
        .unwrap()
    );
    let show = item(&pool, library_a, ItemKind::Series, "Seasons").await;
    let first = item(&pool, library_a, ItemKind::Episode, "First").await;
    rendition(
        &pool,
        first,
        edition(&pool, first).await,
        Content::AudioVideo,
        &[PartId::generate()],
    )
    .await;
    for (target, position) in [(first, 0), (movie, 1)] {
        sqlx::query("INSERT INTO catalog_placements(library_id,parent_id,child_id,scheme,position,local_sort)
          VALUES($1,$2,$3,'story',$4,$5)")
          .bind(library_a.0).bind(show.item.0).bind(target.item.0).bind(position).bind(position.to_string()).execute(&pool).await.unwrap();
    }
    let series = repo
        .detail(&viewer, show)
        .await
        .unwrap()
        .collection_video
        .unwrap();
    let parent = MediaID::Series(ferrex_core::types::SeriesID(series));
    let manual = ChannelPreviewRequest {
        title: "Story".into(),
        library_id: library_a,
        additional_library_ids: Vec::new(),
        source: ChannelSource::Manual {
            media_ids: vec![parent],
        },
        policy: Default::default(),
    };
    let order = channels
        .preview(viewer.account_id(), manual.clone())
        .await
        .unwrap();
    assert_eq!(order.entries.len(), 2);
    assert!(matches!(order.entries[0].media_id, MediaID::Episode(_)));
    assert_eq!(order.entries[1].media_id, media_id);
    assert_eq!(order.entries[1].source_media_id, parent);
    use ferrex_core::api::types::channels::{
        ChannelAdvanceReason, ChannelCommand, ChannelCommandRequest,
        ChannelPlaybackObservation, SaveChannelRequest,
    };
    let owner = viewer.account_id();
    let save = SaveChannelRequest {
        preview_id: order.preview_id,
        command_id: Uuid::now_v7(),
    };
    let channel = channels.save(owner, save.clone()).await.unwrap();
    assert_eq!(channels.save(owner, save.clone()).await.unwrap(), channel);
    assert!(
        PostgresChannelRepository::new(pool.clone())
            .save(owner, save)
            .await
            .is_err()
    );
    let device_id = Uuid::now_v7();
    let started = channels
        .command(
            owner,
            ChannelCommandRequest {
                command_id: Uuid::now_v7(),
                device_id,
                expected_mode_revision: channels
                    .mode(owner)
                    .await
                    .unwrap()
                    .mode
                    .revision,
                expected_definition_revision: None,
                expected_session_revision: Some(
                    channels.session(owner, channel.id).await.unwrap().revision,
                ),
                command: ChannelCommand::Start {
                    channel_id: channel.id,
                },
            },
        )
        .await
        .unwrap();
    let ticket = started.directive.unwrap();
    assert_eq!(ticket.media_id, order.entries[0].media_id);
    let eof = ChannelCommandRequest {
        command_id: Uuid::now_v7(),
        device_id,
        expected_mode_revision: started.mode.revision,
        expected_definition_revision: None,
        expected_session_revision: Some(started.session.unwrap().revision),
        command: ChannelCommand::Advance {
            ticket: ticket.clone(),
            reason: ChannelAdvanceReason::Eof,
            observation: Some(ChannelPlaybackObservation {
                ticket,
                local_engine_generation: 1,
                event_sequence: 1,
                position_ms: 42000,
                duration_ms: Some(42000),
            }),
        },
    };
    let playing = channels.command(owner, eof.clone()).await.unwrap();
    assert_eq!(playing.directive.as_ref().unwrap().media_id, media_id);
    assert_eq!(channels.command(owner, eof.clone()).await.unwrap(), playing);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM user_watch_progress WHERE user_id=$1"
        )
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap(),
        0
    );
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM catalog_viewers WHERE account_id=$1 AND item_id=$2")
         .bind(owner).bind(first.item.0).fetch_one(&pool).await.unwrap(),0);
    assert!(
        PostgresChannelRepository::new(pool.clone())
            .command(owner, eof.clone())
            .await
            .is_err()
    );
    assert!(
        PostgresChannelRepository::new(pool.clone())
            .preview(viewer.account_id(), manual.clone())
            .await
            .is_err()
    );
    sqlx::query("INSERT INTO catalog_viewers(account_id,library_id,item_id,finished,plays) VALUES($1,$2,$3,true,1)")
        .bind(viewer.account_id()).bind(library_a.0).bind(first.item.0).execute(&pool).await.unwrap();
    let rest = channels
        .preview(viewer.account_id(), manual.clone())
        .await
        .unwrap();
    assert_eq!(rest.entries.len(), 1);
    assert_eq!(rest.entries[0].media_id, media_id);

    let gated = PostgresCollectionRepository::new(pool.clone())
        .authorized(&viewer)
        .unwrap();
    assert!(
        gated
            .list_collection_items(
                collection,
                Default::default(),
                CollectionReadMode::Edit
            )
            .await
            .unwrap()
            .items
            .is_empty()
    );
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1")
        .bind(viewer.account_id()).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)")
        .bind(viewer.account_id()).bind(library_b.0).execute(&pool).await.unwrap();
    let current = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(viewer.account_id())
        .await
        .unwrap();
    assert!(channels.preview(viewer.account_id(), manual).await.is_err());
    assert!(channels.command(owner, eof).await.is_err());
    assert!(
        repo.collection_video(&viewer, media_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        repo.collection_video(&current, media_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .authorized(&current)
            .unwrap()
            .list_collection_items(
                collection,
                Default::default(),
                CollectionReadMode::Normal
            )
            .await
            .unwrap()
            .items
            .is_empty()
    );
}
