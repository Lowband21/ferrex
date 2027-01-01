//! The same library key reads legacy lists and the consented audio of an
//! ordinary collection. A different library can supply a saved occurrence,
//! but its track must never enter this key's public playlist.
use super::*;
use ferrex_core::{
    api::types::{
        catalog::{ItemId, ItemRef, LibraryId},
        collections::{
            CollectionId, CollectionListeningAction, CollectionTarget,
            EditOrderedCollection, LISTENING_PATH, ListeningPreview,
            OrderedCollectionEdit,
        },
    },
    database::repositories::{
        catalog::CatalogFeatures, collections::PostgresCollectionRepository,
    },
};
use uuid::Uuid;

pub(super) async fn prepare(
    pool: &PgPool,
    owner_list: Uuid,
    here: LibraryId,
    song: ItemId,
    elsewhere: LibraryId,
) -> Result<CollectionId> {
    let account: Uuid = sqlx::query_scalar(
        "SELECT owner_id FROM catalog_playlists WHERE id=$1 AND library_id=$2",
    )
    .bind(owner_list)
    .bind(here.0)
    .fetch_one(pool)
    .await?;
    let other:Uuid=sqlx::query_scalar("SELECT id FROM catalog_items WHERE library_id=$1 AND kind='music.recording'")
        .bind(elsewhere.0).fetch_one(pool).await?;
    let id = CollectionId::new();
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id,kind,source,visibility,presentation) VALUES($1,$2,'Shared collection','user',$3,'manual','manual','public','playlist')")
        .bind(id.0).bind(id.stable_key()).bind(account).execute(pool).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let features = CatalogFeatures {
        music: true,
        ..Default::default()
    };
    let page = repo.ordered_page(account, id, 0, features).await?;
    let track = ItemRef {
        library: here,
        item: song,
    };
    let hidden = ItemRef {
        library: elsewhere,
        item: ItemId(other),
    };
    let targets = [track, hidden, track, track]
        .map(|target| CollectionTarget::Catalog { target })
        .to_vec();
    let added = repo
        .edit_ordered(
            account,
            id,
            EditOrderedCollection {
                operation_id: Uuid::new_v4(),
                expected_revision: page.revision,
                observation: page.observation,
                keep_all: true,
                edits: vec![OrderedCollectionEdit::Append { targets }],
            },
            features,
        )
        .await?;
    assert_eq!(added.added.len(), 4);
    Ok(id)
}

pub(super) async fn publish(
    console: &Console,
    id: CollectionId,
    library: LibraryId,
    enable: bool,
) {
    let path = LISTENING_PATH.replace("{collection_id}", &id.0.to_string());
    let submit = async |action: CollectionListeningAction| {
        let (status, body) =
            console.send(Method::POST, &path, json!(action)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let page = data::<ListeningPreview>(body);
        assert!(page.valid(id) && page.bridge && page.public);
        page
    };
    let preview = submit(CollectionListeningAction::Inspect).await;
    assert_eq!(preview.entries, 4);
    assert_eq!(preview.projections.len(), 2);
    let visible = preview
        .projections
        .iter()
        .find(|p| p.library == library)
        .unwrap();
    assert_eq!(
        (visible.tracks, visible.included, visible.enabled),
        (3, 3, !enable)
    );
    let saved = submit(CollectionListeningAction::Update {
        operation_id: Uuid::new_v4(),
        revision: preview.revision,
        digest: preview.digest,
        record_listens: false,
        libraries: if enable { vec![library] } else { Vec::new() },
    })
    .await;
    assert!(!saved.record_listens);
    assert!(
        saved
            .projections
            .iter()
            .all(|p| p.enabled == (p.library == library && enable))
    );
}
