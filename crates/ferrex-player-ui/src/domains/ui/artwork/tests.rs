use super::*;
use ferrex_core::domain::content_access::ContentAccessSnapshot;

fn pending(
    account: Uuid,
    server: Uuid,
) -> (
    tempfile::TempDir,
    ArtworkState,
    SaveIdentity,
    journal::Record,
) {
    let root = tempfile::tempdir().unwrap();
    let now = chrono::Utc::now();
    let authority = ContentTaskAuthority {
        account_id: account,
        server_url: "http://qa.invalid".into(),
        api_identity: 1,
        snapshot: Some(ContentAccessSnapshot {
            account_id: account,
            server_id: server,
            policy_revision: 1,
            corpus_revision: 1,
            permitted_library_ids: vec![],
            verified_at: now,
            expires_at: now + chrono::Duration::hours(1),
        }),
    };
    let journal = journal::Journal::at(
        root.path().to_owned(),
        journal::Scope::of(&authority).unwrap(),
    )
    .unwrap();
    let entity = Entity::Collection(Uuid::new_v4());
    let upload = ArtworkUpload {
        upload_id: Uuid::new_v4(),
        iid: Uuid::new_v4(),
        width: 800,
        height: 1200,
        expires_at: now + chrono::Duration::hours(24),
    };
    let crop = ArtworkCrop {
        x: 500,
        y: 1000,
        width: 5000,
        height: 6000,
    };
    let mut art = ArtworkState {
        authority: Some(authority),
        generation: Uuid::new_v4(),
        journal: Some(journal.clone()),
        editor: Some(Editor {
            entity,
            return_entity: entity,
            title: "Disposable QA".into(),
            visit: Uuid::new_v4(),
            base: ArtworkPresentation {
                revision: 7,
                ..Default::default()
            },
            overrides: [
                Some(ArtworkOverride {
                    source: ArtworkSelection::Upload {
                        upload_id: upload.upload_id,
                    },
                    crop,
                }),
                None,
                None,
            ],
            variant: Variant::Poster,
            candidates: vec![],
            query: String::new(),
            uploads: vec![Staged {
                upload,
                preview: None,
            }],
            pending_upload: None,
            command: None,
            busy: false,
            unknown: true,
            conflict: false,
            error: None,
        }),
        ..Default::default()
    };
    let (identity, record) = prepare_save(&mut art).unwrap();
    journal.prepare(&record).unwrap();
    art.recovery = Some(record.clone());
    (root, art, identity, record)
}
fn acknowledged(record: &journal::Record) -> ArtworkPresentation {
    ArtworkPresentation {
        revision: record.command.expected_revision + 1,
        poster: Some(ArtworkVariant {
            iid: record.uploads[0].iid,
            origin: ArtworkOrigin::Uploaded,
            crop: record.command.poster.as_ref().unwrap().crop,
        }),
        backdrop: None,
        thumbnail: None,
    }
}

#[test]
fn old_saved_completion_cannot_retire_new_account_recovery_or_new_editor_command()
 {
    let server = Uuid::new_v4();
    let (_old_root, old, old_identity, old_record) =
        pending(Uuid::new_v4(), server);
    // The old task already retired only its original on-disk command, then its
    // reducer completion arrives after a different account's recovery loads.
    old.journal
        .as_ref()
        .unwrap()
        .complete(old_identity.command.command_id)
        .unwrap();
    let (_new_root, mut current, current_identity, current_record) =
        pending(Uuid::new_v4(), server);
    let editor = current.editor.take().unwrap();
    let old_result = acknowledged(&old_record);
    let (_, reload) = apply_saved(
        &mut current,
        old_identity.clone(),
        Ok(old_result.clone()),
        Some(old_result.clone()),
        Some(Ok(())),
    );
    assert!(reload.is_none());
    assert_eq!(current.recovery, Some(current_record.clone()));
    assert_eq!(
        current.journal.as_ref().unwrap().load().unwrap(),
        Some(current_record.clone())
    );
    assert!(current.presentations.is_empty());
    current.editor = Some(editor);

    // Each captured identity is required even if every other field matches.
    // In particular, a matching current root authority cannot validate an old
    // task merely because it now sees a matching visit or command ID.
    let mut wrong_scope = current_identity.clone();
    wrong_scope.scope = old_identity.scope;
    let mut wrong_generation = current_identity.clone();
    wrong_generation.generation = Uuid::new_v4();
    let mut wrong_visit = current_identity.clone();
    wrong_visit.visit = Uuid::new_v4();
    let mut wrong_payload = current_identity.clone();
    wrong_payload.command.poster.as_mut().unwrap().crop.x += 1;
    let mut wrong_entity = current_identity.clone();
    wrong_entity.entity = Entity::Collection(Uuid::new_v4());
    for stale in [
        wrong_scope,
        wrong_generation,
        wrong_visit,
        wrong_payload,
        wrong_entity,
    ] {
        let (_, reload) = apply_saved(
            &mut current,
            stale,
            Ok(old_result.clone()),
            Some(old_result.clone()),
            Some(Ok(())),
        );
        assert!(reload.is_none());
        assert_eq!(current.recovery, Some(current_record.clone()));
        assert_eq!(
            current.editor.as_ref().unwrap().command.as_ref(),
            Some(&current_record.command)
        );
        assert!(current.editor.as_ref().unwrap().busy);
        assert!(current.presentations.is_empty());
    }
    // The current exact completion still retires its own recovery normally.
    current
        .journal
        .as_ref()
        .unwrap()
        .complete(current_identity.command.command_id)
        .unwrap();
    let result = acknowledged(&current_record);
    let (_, reload) = apply_saved(
        &mut current,
        current_identity,
        Ok(result.clone()),
        Some(result.clone()),
        Some(Ok(())),
    );
    assert!(reload.is_some());
    assert!(current.recovery.is_none());
    assert!(current.editor.as_ref().unwrap().command.is_none());
    assert_eq!(
        current.presentations.get(&current_record.entity),
        Some(&result)
    );
}

#[test]
fn retirement_sync_failure_republishes_and_retries_the_original_command() {
    let (_root, mut art, identity, record) =
        pending(Uuid::new_v4(), Uuid::new_v4());
    let journal = art.journal.clone().unwrap();
    let result = acknowledged(&record);
    journal.fail_next_retirement_sync();
    let error = journal.complete(identity.command.command_id).unwrap_err();
    // Inject precisely after unlink succeeds, before directory fsync succeeds.
    assert!(journal.load().unwrap().is_none());
    let (_, reload) = apply_saved(
        &mut art,
        identity.clone(),
        Ok(result.clone()),
        Some(result.clone()),
        Some(Err(error)),
    );
    assert!(reload.is_none());
    let editor = art.editor.as_ref().unwrap();
    assert!(editor.unknown && !editor.busy);
    assert_eq!(editor.command.as_ref(), Some(&record.command));
    assert_eq!(art.recovery, Some(record.clone()));

    // Use production request preparation, rather than constructing a retry in
    // the test: it must preserve the command ID, expected revision and upload.
    let (retry, retry_record) = prepare_save(&mut art).unwrap();
    assert_eq!(retry.command, identity.command);
    assert_eq!(retry_record, record);
    journal.prepare(&retry_record).unwrap();
    assert_eq!(journal.load().unwrap(), Some(record.clone()));
    journal.complete(retry.command.command_id).unwrap();
    let (_, reload) = apply_saved(
        &mut art,
        retry,
        Ok(result.clone()),
        Some(result),
        Some(Ok(())),
    );
    assert!(reload.is_some());
    assert!(journal.load().unwrap().is_none());
    assert!(art.recovery.is_none());
    assert!(art.editor.as_ref().unwrap().command.is_none());
}

#[tokio::test]
async fn existing_artwork_uses_admitted_card_without_archive_and_refuses_stale_authority()
 {
    use crate::domains::ui::{
        library_ui::LibraryUiMessage,
        views::library_surface::card_summaries as cards,
    };
    use ferrex_core::{
        api::types::{
            catalog_indices::AllLibraryIndexStamp,
            home_rows::{HomeRowKey, HomeRowMember},
            media_cards::MediaCardSummary,
        },
        player_prelude::MediaOps,
    };
    use ferrex_player_api::testing::stubs::api::{
        HomeRowFixture, HomeRowsFixture, TestApiService,
    };
    use futures::StreamExt;

    async fn card_output(task: Task<DomainMessage>) -> cards::Message {
        let mut stream =
            iced_runtime::task::into_stream(task).expect("card request");
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(DomainMessage::Ui(
                UiMessage::Library(LibraryUiMessage::CardSummaries(message)),
            )) = action
            {
                return message;
            }
        }
        panic!("card request completed without response");
    }

    let (mut state, collection, media) =
        super::super::collections::hydration::tests::fixture(1).await;
    let member = media[0].media_id();
    let grant = state.content_access.clone().unwrap();
    let poster = Uuid::new_v4();
    let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
    api.set_home_rows_fixture(HomeRowsFixture {
        stamp: AllLibraryIndexStamp {
            account_id: grant.account_id,
            server_id: grant.server_id,
            policy_revision: grant.policy_revision,
            corpus_revision: grant.corpus_revision,
            catalog_sequence: 7,
            watch_sequence: 8,
        },
        rows: vec![HomeRowFixture {
            key: HomeRowKey::RecentlyAddedMovies,
            query: None,
            members: vec![HomeRowMember {
                media_id: member,
                library_id: grant.permitted_library_ids[0],
                summary: Some(MediaCardSummary {
                    title: "Saved title 0".into(),
                    year: Some(2026),
                    synopsis: None,
                    poster_iid: Some(poster),
                    backdrop_iid: None,
                    theme_color: None,
                    available_seasons: None,
                    number_of_seasons: None,
                }),
                watch: None,
                playback: None,
            }],
        }],
    });
    state.api_service = api;
    let message = card_output(cards::reconcile(&mut state)).await;
    drop(cards::update(&mut state, message));
    let message = card_output(cards::ensure(&mut state, vec![member])).await;
    drop(cards::update(&mut state, message));

    assert!(
        state
            .domains
            .ui
            .state
            .repo_accessor
            .get_movie_yoke(&member)
            .is_err()
    );
    assert_eq!(
        cards::lookup(&state, member, Some(grant.permitted_library_ids[0]))
            .and_then(|card| card.summary)
            .and_then(|summary| summary.poster_iid),
        Some(poster),
        "the same admitted summary already renders the collection poster"
    );
    assert_eq!(
        candidates(&state, Entity::Collection(collection.0)),
        vec![("Saved title 0".into(), poster)]
    );

    state.content_access.as_mut().unwrap().policy_revision += 1;
    assert!(candidates(&state, Entity::Collection(collection.0)).is_empty());
}
