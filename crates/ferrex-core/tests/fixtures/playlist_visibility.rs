use super::*;
use PlaylistAction as A;
use ferrex_core::{
    api::types::sharing::{
        ChannelProgress, SetVisibilityRequest, SharingVisibility as V,
    },
    database::repositories::catalog::CatalogFeatures,
    domain::users::rbac::{UserPermissions, permissions::USERS_SHARE_WITH},
};

pub(super) fn permissions(id: Uuid, can_share: bool) -> UserPermissions {
    UserPermissions {
        user_id: id,
        permissions: [(USERS_SHARE_WITH.to_string(), can_share)].into(),
        ..Default::default()
    }
}

pub(super) fn change(
    revision: i64,
    visibility: V,
    people: Vec<Uuid>,
) -> SetVisibilityRequest {
    SetVisibilityRequest {
        visibility,
        expected_revision: revision as u64,
        shared_user_ids: people,
        channel_progress: None,
        record_listens: None,
        music_assistant: None,
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn playlist_permissions_and_live_grants(pool: PgPool) {
    let lib = library(&pool, LibraryFamily::Music).await;
    let video = library(&pool, LibraryFamily::MixedVideo).await;
    let owner = account(&pool, "composer").await;
    let guest = account(&pool, "listener").await;
    let other = account(&pool, "neighbour").await;
    let author = permissions(owner.account_id(), true);
    let banned = permissions(owner.account_id(), false);
    let repo = PostgresCatalogRepository::new(pool.clone());
    let song = item(&pool, lib, ItemKind::Recording, "An overture").await;
    let create = |items| A::Create {
        name: "Tour".into(),
        items,
        rule: None,
    };
    let saved = repo
        .playlists(&owner, lib, &create(vec![song.item, song.item]))
        .await
        .unwrap()
        .lists
        .remove(0);
    let id = saved.key.id;
    let index = A::Index { after: None };
    let list = |revision| PlaylistKey { id, revision };
    let read = |revision| A::Read {
        list: list(revision),
        cursor: None,
    };
    let people = vec![guest.account_id()];
    assert_eq!(saved.access.unwrap().visibility, V::Private);
    assert_eq!(
        repo.playlist_update(&owner, lib, &index, false)
            .await
            .unwrap()
            .0
            .lists
            .len(),
        1
    );
    assert!(
        repo.playlists(&guest, lib, &index)
            .await
            .unwrap()
            .lists
            .is_empty()
    );
    for (audience, recipients) in
        [(V::Private, vec![]), (V::Shared, people.clone())]
    {
        let mut forbidden = change(1, audience, recipients);
        forbidden.music_assistant = Some(true);
        assert!(
            repo.playlist_sharing(&owner, &author, lib, id, Some(&forbidden))
                .await
                .is_err()
        );
    }
    let update = change(1, V::Shared, people.clone());
    let publish = async |request: SetVisibilityRequest| {
        repo.playlist_sharing(&owner, &author, lib, id, Some(&request))
            .await
    };
    assert!(
        repo.playlist_sharing(&owner, &banned, lib, id, Some(&update))
            .await
            .is_err()
    );
    assert!(publish(change(1, V::Shared, vec![])).await.is_err());
    assert!(
        publish(change(1, V::Shared, vec![guest.account_id(); 2]))
            .await
            .is_err()
    );
    assert!(
        publish(change(1, V::Shared, vec![owner.account_id()]))
            .await
            .is_err()
    );
    assert!(
        publish(change(
            1,
            V::Shared,
            vec![guest.account_id(), Uuid::new_v4()]
        ))
        .await
        .is_err()
    );
    let settings = publish(update).await.unwrap();
    assert_eq!(settings.shared_user_ids, people);
    for viewer in [&owner, &guest] {
        assert!(
            repo.playlist_update(viewer, lib, &index, false)
                .await
                .unwrap()
                .0
                .lists
                .is_empty()
        );
        assert!(
            repo.playlist_update(viewer, lib, &read(2), false)
                .await
                .is_err()
        );
    }
    assert_eq!(settings.channel_progress, Some(ChannelProgress::Shared));
    assert!(publish(change(1, V::Public, vec![])).await.is_err());
    let page = repo.playlists(&guest, lib, &read(2)).await.unwrap();
    assert_eq!(page.entries.len(), 2);
    assert_ne!(page.entries[0].id, page.entries[1].id);
    assert!(!page.lists[0].access.unwrap().is_owner);
    let body = serde_json::to_string(&page).unwrap();
    assert!(!body.contains(&owner.account_id().to_string()));
    assert!(!body.contains(&guest.account_id().to_string()));
    assert!(repo.playlists(&other, lib, &read(2)).await.is_err());
    assert!(
        repo.playlists(&guest, lib, &A::Delete { list: list(2) })
            .await
            .is_err()
    );
    assert!(
        repo.playlists(
            &guest,
            lib,
            &A::Append {
                list: list(2),
                items: vec![song.item]
            }
        )
        .await
        .is_err()
    );
    assert!(
        repo.playlist_sharing(
            &guest,
            &permissions(guest.account_id(), true),
            lib,
            id,
            None
        )
        .await
        .is_err()
    );
    assert!(
        repo.playlist_sharing(&guest, &author, lib, id, None)
            .await
            .is_err()
    );
    let disabled = repo.clone().with_features(CatalogFeatures::default());
    assert!(
        disabled
            .playlist_sharing(&owner, &author, lib, id, None)
            .await
            .is_err()
    );
    assert!(disabled.playlists(&guest, lib, &read(2)).await.is_err());
    let mut open = change(2, V::Public, vec![]);
    open.channel_progress = Some(ChannelProgress::Individual);
    open.record_listens = Some(false);
    assert_eq!(publish(open).await.unwrap().revision, 3);
    let account_later = account(&pool, "newcomer").await;
    let access = repo
        .playlists(&account_later, lib, &read(3))
        .await
        .unwrap()
        .lists[0]
        .access
        .unwrap();
    assert_eq!(access.visibility, V::Public);
    assert_eq!(access.progress, ChannelProgress::Individual);
    assert!(!access.record_listens);
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM catalog_playlist_recipients")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 0);
    assert!(repo.playlists(&guest, lib, &read(2)).await.is_err());
    let mixed = repo
        .playlists(&owner, video, &create(vec![]))
        .await
        .unwrap()
        .lists
        .remove(0);
    assert!(mixed.access.is_none());
    assert!(
        repo.playlist_sharing(
            &owner,
            &author,
            video,
            mixed.key.id,
            Some(&change(1, V::Public, vec![]))
        )
        .await
        .is_err()
    );
    repo.playlist_sharing(
        &owner,
        &banned,
        lib,
        id,
        Some(&change(3, V::Private, vec![])),
    )
    .await
    .unwrap();
    assert!(repo.playlists(&guest, lib, &read(4)).await.is_err());
    assert!(
        repo.playlists(&guest, lib, &index)
            .await
            .unwrap()
            .lists
            .is_empty()
    );
    publish(change(4, V::Shared, people)).await.unwrap();
    sqlx::query("UPDATE users SET is_active=false WHERE id=$1")
        .bind(owner.account_id())
        .execute(&pool)
        .await
        .unwrap();
    assert!(repo.playlists(&guest, lib, &read(5)).await.is_err());
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn smart_playlist_uses_publisher_filter_without_disclosing_it(
    pool: PgPool,
) {
    let lib = library(&pool, LibraryFamily::Music).await;
    let owner = account(&pool, "author").await;
    let guest = account(&pool, "guest").await;
    let repo = PostgresCatalogRepository::new(pool.clone());
    let a = item(&pool, lib, ItemKind::Recording, "Spring").await;
    let b = item(&pool, lib, ItemKind::Recording, "Winter").await;
    for target in [a, b] {
        let cut = edition(&pool, target).await;
        rendition(&pool, target, cut, Content::Audio, &[PartId::generate()])
            .await;
    }
    let rate = async |user: &AuthorizedCorpus, target, revision, rating| {
        repo.edit_viewer(
            user,
            &ViewerEdit {
                target,
                revision,
                favorite: true,
                rating,
                lyric_offset_ms: 0,
                watch_order: None,
                hide_episode_titles: None,
                dialogue: None,
            },
        )
        .await
        .unwrap();
    };
    rate(&owner, a, 0, 5).await;
    rate(&guest, b, 0, 5).await;
    let created = repo
        .playlists(
            &owner,
            lib,
            &A::Create {
                name: "Evening".into(),
                items: vec![],
                rule: Some(PlaylistRule {
                    filter: CatalogFilter {
                        view: "songs".into(),
                        query: String::new(),
                    },
                    minimum_rating: 4,
                    favorites_only: true,
                    unplayed_only: false,
                }),
            },
        )
        .await
        .unwrap()
        .lists
        .remove(0);
    let id = created.key.id;
    let settings = repo
        .playlist_sharing(
            &owner,
            &permissions(owner.account_id(), true),
            lib,
            id,
            Some(&change(1, V::Shared, vec![guest.account_id()])),
        )
        .await
        .unwrap();
    let read = A::Read {
        list: PlaylistKey {
            id,
            revision: settings.revision as i64,
        },
        cursor: None,
    };
    for action in [&A::Index { after: None }, &read] {
        let page = repo.playlists(&guest, lib, action).await.unwrap();
        assert!(page.lists[0].access.unwrap().smart);
        assert!(page.lists[0].rule.is_none());
        assert!(
            !serde_json::to_string(&page)
                .unwrap()
                .contains("minimum_rating")
        );
    }
    let songs = async || {
        repo.playlists(&guest, lib, &read)
            .await
            .unwrap()
            .entries
            .into_iter()
            .map(|entry| entry.title.target)
            .collect::<Vec<_>>()
    };
    assert_eq!(songs().await, vec![a]);
    use ferrex_core::database::repositories::catalog::PlaylistChange as C;
    let channel = created.access.unwrap().station;
    let resolve = async |change| {
        repo.playlist_programme(&guest, channel, change, &[])
            .await
            .unwrap()
            .unwrap()
    };
    let first = resolve(C::Start).await;
    assert_eq!(first.target, a);
    assert_eq!(first.entry, a.item.0);
    let compact: bool = sqlx::query_scalar(
        "SELECT entries IS NULL AND current_entry=current_item
        FROM catalog_playlist_runs WHERE occurrence=$1",
    )
    .bind(first.occurrence)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(compact);
    rate(&owner, a, 1, 3).await;
    assert!(songs().await.is_empty());
    assert_eq!(resolve(C::Current(first.occurrence)).await.target, a);
    assert!(
        repo.playlist_programme(&guest, channel, C::Start, &[])
            .await
            .unwrap()
            .is_none()
    );
    rate(&owner, b, 0, 4).await;
    assert_eq!(songs().await, vec![b]);
    let kept = resolve(C::Current(first.occurrence)).await;
    assert_eq!(kept.entry, first.entry);
    assert_eq!(kept.target, a);
    assert_eq!(
        repo.playlist_order_page(
            &guest,
            channel,
            first.occurrence,
            u32::MAX,
            12
        )
        .await
        .unwrap()
        .2,
        vec![(first.entry, "1 · Spring".into())]
    );
    let next = resolve(C::Start).await;
    assert_eq!(next.target, b);
    assert_ne!(next.occurrence, first.occurrence);
    // The published rule now matches both. Resolve a confirmed selection
    // in the new room using only the compact track order.
    rate(&owner, a, 2, 5).await;
    let both = resolve(C::Start).await;
    assert_eq!(both.target, a);
    let picked = resolve(C::Pick(both.occurrence, b.item.0)).await;
    assert_eq!(picked.target, b);
    let again = resolve(C::Previous(picked.occurrence)).await;
    assert_eq!(again.entry, first.entry);
    sqlx::query(
        "UPDATE catalog_assets SET media_type='audio/flac' WHERE library_id=$1",
    )
    .bind(lib.0)
    .execute(&pool)
    .await
    .unwrap();
    let mut opt = change(2, V::Public, vec![]);
    opt.music_assistant = Some(true);
    let rights = permissions(owner.account_id(), true);
    assert!(
        repo.playlist_sharing(
            &guest,
            &permissions(guest.account_id(), true),
            lib,
            id,
            Some(&opt)
        )
        .await
        .is_err()
    );
    repo.playlist_sharing(&owner, &rights, lib, id, Some(&opt))
        .await
        .unwrap();
    let selection = async || {
        repo.music_imports(&guest, lib, Some(id))
            .await
            .unwrap()
            .into_iter()
            .flat_map(|m| m.ids)
            .collect::<Vec<_>>()
    };
    assert_eq!(selection().await, vec![a.item.0, b.item.0]);
    let revision =
        repo.music_imports(&guest, lib, Some(id)).await.unwrap()[0].revision;
    assert!(
        repo.music_list_available(&guest, lib, id, revision)
            .await
            .unwrap()
    );
    let mut withdraw = change(revision, V::Public, vec![]);
    withdraw.music_assistant = Some(false);
    repo.playlist_sharing(&owner, &rights, lib, id, Some(&withdraw))
        .await
        .unwrap();
    assert!(selection().await.is_empty());
    assert!(
        !repo
            .music_list_available(&guest, lib, id, revision)
            .await
            .unwrap()
    );
    // An owner can publish again. A response begun before withdrawal
    // cannot splice in the new selection, even under the same list ID.
    opt.expected_revision = (revision + 1) as u64;
    repo.playlist_sharing(&owner, &rights, lib, id, Some(&opt))
        .await
        .unwrap();
    assert!(
        !repo
            .music_list_available(&guest, lib, id, revision)
            .await
            .unwrap()
    );
    let current =
        repo.music_imports(&guest, lib, Some(id)).await.unwrap()[0].revision;
    assert!(
        repo.music_list_available(&guest, lib, id, current)
            .await
            .unwrap()
    );
    rate(&owner, b, 1, 2).await;
    assert_eq!(selection().await, vec![a.item.0]);

    // Revising the saved smart source never rewrites a running group's
    // order or shares its predicate with a viewer. The public audio
    // projection and the next start both see the new revision.
    let mut winter = created.rule.clone().unwrap();
    winter.minimum_rating = 1;
    winter.filter.query = "Winter".into();
    let revise = A::ReviseRule {
        list: PlaylistKey {
            id,
            revision: current,
        },
        name: "Short nights".into(),
        rule: winter.clone(),
    };
    assert!(repo.playlists(&guest, lib, &revise).await.is_err());
    let updated = repo
        .playlists(&owner, lib, &revise)
        .await
        .unwrap()
        .lists
        .remove(0);
    assert_eq!(updated.key.id, id);
    assert_eq!(updated.key.revision, current + 1);
    assert_eq!(updated.name, "Short nights");
    assert_eq!(updated.rule.as_ref(), Some(&winter));
    assert_eq!(updated.access.unwrap().station, channel);
    assert!(repo.playlists(&owner, lib, &revise).await.is_err());
    assert_eq!(resolve(C::Current(first.occurrence)).await.target, a);
    assert_eq!(resolve(C::Start).await.target, b);
    let public = repo
        .playlists(
            &guest,
            lib,
            &A::Read {
                list: updated.key.clone(),
                cursor: None,
            },
        )
        .await
        .unwrap();
    assert!(public.lists[0].rule.is_none());
    assert_eq!(public.entries.len(), 1);
    assert_eq!(public.entries[0].title.target, b);
    assert!(public.lists[0].access.unwrap().smart);
    assert_eq!(selection().await, vec![b.item.0]);
    assert!(
        !repo
            .music_list_available(&guest, lib, id, current)
            .await
            .unwrap()
    );
    let current = updated.key.revision;
    assert!(
        repo.music_list_available(&guest, lib, id, current)
            .await
            .unwrap()
    );
    sqlx::query("UPDATE users SET is_active=false WHERE id=$1")
        .bind(owner.account_id())
        .execute(&pool)
        .await
        .unwrap();
    assert!(selection().await.is_empty());
    assert!(
        !repo
            .music_list_available(&guest, lib, id, current)
            .await
            .unwrap()
    );
}
