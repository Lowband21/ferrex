use super::*;
use ferrex_core::player_prelude::{
    Library, LibraryType, Media, MediaIDLike, MediaOps, MovieBatchId,
};
use ferrex_model::LibraryLikeMut;
use ferrex_player_api::{
    media_references::HydratedReference,
    testing::media_fixtures::movie_reference,
};
use ferrex_player_repository::{CatalogueOrigin, CatalogueReceipt, MediaRepo};
use std::collections::HashMap;

async fn fixture(count: usize, viewport: f32) -> State {
    let mut state = super::super::tests::state().await;
    let grant = state.content_access.clone().unwrap();
    let mut library = Library::new(
        "All reference fixture".into(),
        LibraryType::Movies,
        vec![],
    );
    library.id = grant.permitted_library_ids[0];
    let mut repo = MediaRepo::new(
        rkyv::to_bytes::<rkyv::rancor::Error>(&vec![library.clone()]).unwrap(),
    )
    .unwrap();
    repo.set_catalogue_receipts(HashMap::from([(
        library.id,
        CatalogueReceipt {
            origin: CatalogueOrigin::Online,
            authority: Some(grant.snapshot().clone()),
            ..Default::default()
        },
    )]));
    *state.media_repo.write() = Some(repo);
    state.window_size = iced::Size::new(1440.0, 900.0);
    library_surface::retained_mut(&mut state)
        .surface_mut(SurfaceId::BrowseAll)
        .viewport_height = viewport;
    drop(reconcile(&mut state));
    let mut response = super::super::tests::response(&state);
    response.items = (1..=count)
        .map(|i| CatalogIndexEntry {
            media_id: MediaID::Movie(ferrex_core::player_prelude::MovieID(
                Uuid::from_u128(10_000 + i as u128),
            )),
            library_id: library.id,
        })
        .collect();
    response.movies = (0..count as u32).collect();
    response.series.clear();
    response.counts = CatalogPartitionCounts {
        movies: CatalogPartitionCount {
            total: count,
            matched: count,
        },
        series: CatalogPartitionCount {
            total: 0,
            matched: 0,
        },
    };
    let ids = response
        .items
        .iter()
        .map(|entry| entry.media_id)
        .collect::<Vec<_>>();
    let observation = response.observation.as_mut().unwrap();
    observation.member_count = count;
    observation.ordered_membership_hash =
        ferrex_core::application::lab_selection::canonical_hash(&ids).unwrap();
    let authority = ContentTaskAuthority::capture(&state).unwrap();
    drop(super::super::loaded(
        &mut state,
        response.request_id,
        authority,
        Ok(response),
    ));
    assert!(applied(&state).is_some());
    state
}
fn response(flight: &ReferenceFlight) -> ReferenceHydrationResponse {
    ReferenceHydrationResponse {
        request_id: flight.request.request_id,
        authority: flight.request.authority.clone(),
        session_fence: None,
        items: flight
            .media
            .iter()
            .map(|key| {
                let index = key.media_id.to_uuid().as_u128() as u64 - 10_000;
                let media = Media::Movie(Box::new(movie_reference(
                    key.library_id,
                    MovieBatchId::new(1).unwrap(),
                    index,
                )));
                assert_eq!(media.media_id(), key.media_id);
                HydratedReference {
                    media_id: key.media_id,
                    library_id: Some(key.library_id),
                    media: Some(media),
                }
            })
            .collect(),
    }
}
fn flight(state: &State) -> ReferenceFlight {
    retained(state).references.flight.clone().unwrap()
}
fn present(state: &State, flight: &ReferenceFlight) -> usize {
    let queries = flight
        .media
        .iter()
        .map(|key| QualifiedMediaQuery {
            media_id: key.media_id,
            expected_library: Some(key.library_id),
        })
        .collect::<Vec<_>>();
    state
        .domains
        .ui
        .state
        .repo_accessor
        .qualified_media(&flight.request.authority, None, &queries)
        .unwrap()
        .records
        .iter()
        .filter(|record| record.is_some())
        .count()
}

#[tokio::test]
async fn fifty_thousand_index_demands_only_visible_metadata_and_reuses_warm_records()
 {
    let mut state = fixture(50_000, 900.0).await;
    drop(ensure(&mut state));
    let first = flight(&state);
    assert!(
        !first.media.is_empty() && first.media.len() <= MAX_REFERENCE_HYDRATION
    );
    for _ in 0..30 {
        drop(ensure(&mut state));
        assert_eq!(flight(&state).request.request_id, first.request.request_id);
    }
    drop(loaded(&mut state, first.clone(), Ok(response(&first))));
    assert_eq!(present(&state, &first), first.media.len());
    assert!(retained(&state).references.flight.is_none());
    for _ in 0..30 {
        drop(reconcile(&mut state));
        assert!(retained(&state).references.flight.is_none());
    }
    library_surface::retained_mut(&mut state)
        .surface_mut(SurfaceId::BrowseAll)
        .scroll_y = 20_000.0;
    drop(ensure(&mut state));
    let next = flight(&state);
    assert!(
        !next.media.is_empty() && next.media.len() <= MAX_REFERENCE_HYDRATION
    );
    assert!(next.media.iter().any(|key| !first.media.contains(key)));
}
#[tokio::test]
async fn cached_first_batch_does_not_starve_remaining_visible_titles() {
    let mut state = fixture(5_000, 16_000.0).await;
    drop(ensure(&mut state));
    let first = flight(&state);
    assert_eq!(first.media.len(), MAX_REFERENCE_HYDRATION);
    drop(loaded(&mut state, first.clone(), Ok(response(&first))));
    let next = flight(&state);
    assert_eq!(next.media.len(), MAX_REFERENCE_HYDRATION);
    assert!(next.media.iter().all(|key| !first.media.contains(key)));
}
#[tokio::test]
async fn invalid_authority_index_and_typed_owner_responses_never_install() {
    for case in 0..4 {
        let mut state = fixture(10, 900.0).await;
        drop(ensure(&mut state));
        let first = flight(&state);
        let mut result = response(&first);
        match case {
            0 => ferrex_player_api::testing::stubs::api::edit_receipt(
                state.content_access.as_mut().unwrap(),
                |a| a.policy_revision += 1,
            ),
            1 => retained_mut(&mut state).applied = None,
            2 => {
                result.items[0].media_id =
                    MediaID::Series(ferrex_core::player_prelude::SeriesID(
                        first.media[0].media_id.to_uuid(),
                    ))
            }
            _ => {
                result.items[0].library_id =
                    Some(first.request.authority.permitted_library_ids[1])
            }
        }
        crate::connection::testing::bind(&mut state);
        drop(loaded(&mut state, first.clone(), Ok(result)));
        // Query with the original grant directly: stale application must have
        // performed no writes, even when the response was already decoded.
        assert_eq!(present(&state, &first), 0, "case {case}");
    }
}
#[tokio::test]
async fn failed_metadata_waits_for_explicit_retry_instead_of_redraw_requests() {
    let mut state = fixture(10, 900.0).await;
    drop(ensure(&mut state));
    let first = flight(&state);
    drop(loaded(&mut state, first.clone(), Err("unavailable".into())));
    assert!(retained(&state).references.flight.is_none());
    for _ in 0..30 {
        drop(reconcile(&mut state));
        assert!(retained(&state).references.flight.is_none());
    }
    assert!(failed(&state, first.media[0]));
    drop(retry(&mut state, first.media[0]));
    assert_eq!(flight(&state).media, vec![first.media[0]]);
}

#[tokio::test]
async fn repeated_catalogue_generation_changes_retry_twice_then_wait_for_user()
{
    let mut state = fixture(10, 900.0).await;
    drop(ensure(&mut state));
    let first = flight(&state);
    for attempt in 0..3 {
        let current = flight(&state);
        let unrelated = Media::Movie(Box::new(movie_reference(
            first.media[0].library_id,
            MovieBatchId::new(1).unwrap(),
            90_000,
        )));
        state
            .domains
            .library
            .state
            .repo_accessor
            .upsert(unrelated, &first.media[0].library_id)
            .unwrap();
        drop(loaded(&mut state, current.clone(), Ok(response(&current))));
        assert_eq!(present(&state, &first), 0);
        assert_eq!(retained(&state).references.flight.is_some(), attempt < 2);
    }
    for _ in 0..30 {
        drop(reconcile(&mut state));
        assert!(retained(&state).references.flight.is_none());
    }
    assert!(failed(&state, first.media[0]));
}

#[tokio::test]
async fn successful_transport_and_upsert_with_missing_or_stale_receipt_waits_for_retry()
 {
    for stale in [false, true] {
        let mut state = fixture(10, 900.0).await;
        let mut grant = state.content_access.clone().unwrap();
        let receipts = if stale {
            ferrex_player_api::testing::stubs::api::edit_receipt(
                &mut grant,
                |a| a.policy_revision += 1,
            );
            HashMap::from([(
                grant.permitted_library_ids[0],
                CatalogueReceipt {
                    origin: CatalogueOrigin::Online,
                    authority: Some(grant.snapshot().clone()),
                    ..Default::default()
                },
            )])
        } else {
            HashMap::new()
        };
        state
            .media_repo
            .write()
            .as_mut()
            .unwrap()
            .set_catalogue_receipts(receipts);
        drop(ensure(&mut state));
        let pending = flight(&state);
        drop(loaded(&mut state, pending.clone(), Ok(response(&pending))));
        assert_eq!(present(&state, &pending), 0);
        assert!(pending.media.iter().all(|key| failed(&state, *key)));
        for _ in 0..30 {
            drop(reconcile(&mut state));
            assert!(
                retained(&state).references.flight.is_none(),
                "stale={stale}"
            );
        }
    }
}
