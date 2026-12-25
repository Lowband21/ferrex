use super::*;
use ferrex_core::domain::content_access::ContentAccessSnapshot;

#[path = "desktop_tests.rs"]
mod desktop_tests;
#[path = "native_input_tests.rs"]
mod native_input;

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
        authority: ferrex_presentation::Authority {
            account: ferrex_presentation::AccountKey(account.to_string()),
            server: ferrex_presentation::ServerKey("http://qa.invalid".into()),
            epoch: 1,
            corpus_revision: 1,
        },
        snapshot: Some(ferrex_player_api::testing::stubs::api::access_receipt(
            ContentAccessSnapshot {
                account_id: account,
                server_id: server,
                policy_revision: 1,
                corpus_revision: 1,
                permitted_library_ids: vec![],
                verified_at: now,
                expires_at: now + chrono::Duration::hours(1),
            },
        )),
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
            search: candidates::Search::default(),
            known_sources: [None; 3],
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
            image_source: None,
            crop: record.command.poster.as_ref().unwrap().crop,
        }),
        backdrop: None,
        thumbnail: None,
    }
}

// Local, unsaved backdrop. No session or journal can issue a request.
pub(in crate::domains::ui) fn seed_channel_artwork(root: &mut State, id: Uuid) {
    let mut e = search_editor(Entity::Channel(id));
    e.error = None;
    e.title = "Evening mysteries".into();
    e.variant = Variant::Backdrop;
    let upload_id = Uuid::new_v4();
    let pixels: Vec<u8> = (0..90)
        .flat_map(|y| {
            (0..160).flat_map(move |x| {
                if (x / 20 + y / 15) % 2 == 0 {
                    [23, 89, 108, 255]
                } else {
                    [37, 151, 144, 255]
                }
            })
        })
        .collect();
    e.uploads = vec![Staged {
        upload: ArtworkUpload {
            upload_id,
            iid: Uuid::new_v4(),
            width: 160,
            height: 90,
            expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
        },
        preview: Some(Handle::from_rgba(160, 90, pixels)),
    }];
    e.overrides[1] = Some(ArtworkOverride {
        source: ArtworkSelection::Upload { upload_id },
        crop: ArtworkCrop::default(),
    });
    root.domains.ui.state.artwork = ArtworkState {
        authority: ContentTaskAuthority::capture(root),
        generation: Uuid::new_v4(),
        negotiated: true,
        editor: Some(e),
        route: Some(Entity::Channel(id)),
        ..Default::default()
    };
}

fn search_editor(entity: Entity) -> Editor {
    let base = ArtworkPresentation {
        revision: 3,
        backdrop: Some(ArtworkVariant {
            iid: Uuid::new_v4(),
            origin: ArtworkOrigin::Selected,
            image_source: None,
            crop: ArtworkCrop {
                x: 100,
                y: 200,
                width: 5000,
                height: 6000,
            },
        }),
        ..Default::default()
    };
    Editor {
        entity,
        return_entity: entity,
        title: "QA".into(),
        visit: Uuid::new_v4(),
        overrides: overrides(&base),
        base,
        variant: Variant::Poster,
        search: candidates::Search::default(),
        known_sources: [None; 3],
        uploads: vec![],
        pending_upload: None,
        command: None,
        busy: false,
        unknown: false,
        conflict: false,
        error: Some("Preserved mutation notice".into()),
    }
}
fn opened_artwork() -> (tempfile::TempDir, ArtworkState) {
    let (root, mut art, identity, _) = pending(Uuid::new_v4(), Uuid::new_v4());
    art.journal
        .as_ref()
        .unwrap()
        .complete(identity.command.command_id)
        .unwrap();
    art.recovery = None;
    art.editor = Some(search_editor(identity.entity));
    (root, art)
}

#[test]
fn clean_artwork_cannot_prepare_a_new_save_for_any_saved_origin() {
    let (_root, mut art) = opened_artwork();
    for origin in [
        None,
        Some(ArtworkOrigin::Automatic),
        Some(ArtworkOrigin::Selected),
        Some(ArtworkOrigin::Uploaded),
    ] {
        let saved = || {
            origin.map(|origin| ArtworkVariant {
                iid: Uuid::new_v4(),
                origin,
                crop: ArtworkCrop {
                    x: 100,
                    y: 200,
                    width: 5000,
                    height: 6000,
                },
                image_source: Some(ArtworkImageSource::AttachedBlob),
            })
        };
        let base = ArtworkPresentation {
            revision: 7,
            poster: saved(),
            backdrop: saved(),
            thumbnail: saved(),
        };
        let editor = art.editor.as_mut().unwrap();
        editor.base = base.clone();
        editor.overrides = overrides(&base);
        editor.variant = Variant::Thumbnail;
        editor.search.query = "A local search is not an artwork edit".into();
        assert!(!editor.can_save(), "untouched {origin:?}");
        assert!(prepare_save(&mut art).is_none(), "untouched {origin:?}");
        let editor = art.editor.as_ref().unwrap();
        assert!(editor.command.is_none());
        assert!(!editor.busy);
        assert_eq!(editor.base, base);
        assert_eq!(editor.overrides, overrides(&base));
        assert!(art.journal.as_ref().unwrap().load().unwrap().is_none());
    }
}

#[tokio::test]
async fn guide_covers_need_current_access_and_never_replace_board_or_editor_reads()
 {
    use crate::domains::ui::channels::authoring::personal::{
        guide::Facts, model::ChannelRow,
    };
    let (mut state, _, _) =
        crate::domains::ui::collections::hydration::tests::fixture(0).await;
    state.domains.ui.state.view = ViewState::Channels;
    let ids = [1, 2, 3, 4, 5, 6, 7, 8].map(Uuid::from_u128);
    let [
        empty,
        selected,
        invalid,
        old,
        board,
        pending,
        legacy,
        editing,
    ] = ids.map(Entity::Channel);
    let automatic = ArtworkPresentation {
        revision: 2,
        poster: Some(ArtworkVariant {
            iid: Uuid::new_v4(),
            crop: ArtworkCrop {
                x: 10,
                width: 9000,
                ..Default::default()
            },
            origin: ArtworkOrigin::Automatic,
            image_source: Some(ArtworkImageSource::Catalog {
                category: ArtworkImageCategory::Poster,
            }),
        }),
        ..Default::default()
    };
    let ui = &mut state.domains.ui.state;
    for id in ids {
        ui.channels.personal.channels.push(ChannelRow {
            id,
            title: "guide".into(),
            personal: true,
            archived: false,
        });
        let mut facts = Facts::new(1, 1);
        facts.artwork = Some(automatic.clone());
        ui.channels.personal.guide.facts.insert(id, facts);
    }
    let facts = &mut ui.channels.personal.guide.facts;
    facts.get_mut(&ids[0]).unwrap().artwork = Some(Default::default());
    facts
        .get_mut(&ids[2])
        .unwrap()
        .artwork
        .as_mut()
        .unwrap()
        .poster
        .as_mut()
        .unwrap()
        .crop
        .width = 0;
    facts.get_mut(&ids[6]).unwrap().artwork = None;
    let art = &mut ui.artwork;
    art.presentations.insert(
        old,
        ArtworkPresentation {
            revision: 3,
            ..Default::default()
        },
    );
    art.route = Some(board);
    art.editor = Some(search_editor(editing));
    art.failed.insert(empty);
    art.pending.insert(pending);
    ui.channels.personal_content = None;
    take_guide_covers(&mut state);
    assert_eq!(state.domains.ui.state.artwork.presentations.len(), 1);
    let scope = ContentTaskAuthority::capture(&state).unwrap();
    let mut stale = scope.clone();
    stale.server_url.push_str("/retired");
    state.domains.ui.state.channels.personal_content = Some(stale);
    take_guide_covers(&mut state);
    assert_eq!(state.domains.ui.state.artwork.presentations.len(), 1);
    let mut stale = scope.clone();
    let mut snapshot = stale.snapshot.as_deref().unwrap().clone();
    snapshot.policy_revision += 1;
    stale.snapshot = Some(
        ferrex_player_api::testing::stubs::api::access_receipt(snapshot),
    );
    state.domains.ui.state.channels.personal_content = Some(stale);
    take_guide_covers(&mut state);
    assert_eq!(state.domains.ui.state.artwork.presentations.len(), 1);
    state.domains.ui.state.channels.personal_content = Some(scope);
    take_guide_covers(&mut state);
    let art = &mut state.domains.ui.state.artwork;
    assert!(!art.failed.contains(&empty));
    assert_eq!(art.presentations[&empty], Default::default());
    assert_eq!(art.presentations[&selected], automatic);
    assert_eq!(art.presentations[&old].revision, 3);
    for no in [invalid, board, pending, legacy, editing] {
        assert!(!art.presentations.contains_key(&no));
    }
    art.route = None;
    art.editor = None;
    art.pending.clear();
    art.presentations.clear();
    take_guide_covers(&mut state);
    assert!(state.domains.ui.state.artwork.presentations.is_empty());
}

#[tokio::test]
async fn directory_covers_respect_authorized_empty_and_cross_slot_artwork() {
    use crate::domains::ui::{collections, shell_ui::Scope};
    use ferrex_core::api::types::artwork::{
        ArtworkImageCategory, ArtworkImageSource,
    };
    use ferrex_model::{ImageRequest, ImageSize};
    let (mut state, id, _) = collections::hydration::tests::fixture(0).await;
    state.domains.ui.state.view = ViewState::Library;
    state.domains.ui.state.scope = Scope::Home;
    drop(synchronize(&mut state));
    assert!(!state.domains.ui.state.artwork.negotiating);
    state.domains.ui.state.scope = Scope::Collections;
    drop(synchronize(&mut state));
    assert!(state.domains.ui.state.artwork.negotiating);
    crate::infra::service_registry::init_registry(state.image_service.clone());
    let mut row = collections::collections_tab(&state)
        .unwrap()
        .summary(id)
        .unwrap()
        .clone();
    let old = Uuid::new_v4();
    let current = Uuid::new_v4();
    let presentation = ArtworkPresentation {
        poster: Some(ArtworkVariant {
            iid: old,
            origin: ArtworkOrigin::Uploaded,
            crop: ArtworkCrop::default(),
            image_source: Some(ArtworkImageSource::AttachedBlob),
        }),
        ..Default::default()
    };
    state
        .domains
        .ui
        .state
        .artwork
        .presentations
        .insert(Entity::Collection(id.0), presentation);
    let render =
        |row: &ferrex_core::api::types::collections::CollectionSummary| {
            drop(collection_cover(&state, row, Some(old), 120., 180.));
        };
    row.artwork.presentation = Some(ArtworkPresentation::default());
    render(&row);
    assert_eq!(
        state.image_service.queue_len(),
        0,
        "empty wins over both cached and legacy art"
    );
    row.artwork.presentation.as_mut().unwrap().poster = Some(ArtworkVariant {
        iid: current,
        origin: ArtworkOrigin::Automatic,
        crop: ArtworkCrop::default(),
        image_source: Some(ArtworkImageSource::Catalog {
            category: ArtworkImageCategory::Backdrop,
        }),
    });
    render(&row);
    assert_eq!(
        state.image_service.get_next_request(),
        Some(ImageRequest::new(
            current,
            ArtworkImageCategory::Backdrop.image_size()
        ))
    );
    row.artwork.presentation = None;
    render(&row);
    assert_eq!(
        state.image_service.get_next_request(),
        Some(ImageRequest::new(old, ImageSize::poster()))
    );
}

#[tokio::test]
async fn artwork_selection_crop_and_reset_save_only_changed_intent() {
    let (mut state, _, _) =
        super::super::collections::hydration::tests::fixture(0).await;
    let (root, mut art) = opened_artwork();
    let authority = ContentTaskAuthority::capture(&state).unwrap();
    art.journal = Some(
        journal::Journal::at(
            root.path().join("current"),
            journal::Scope::of(&authority).unwrap(),
        )
        .unwrap(),
    );
    art.authority = Some(authority);
    let editor = art.editor.as_mut().unwrap();
    editor.entity = Entity::Channel(Uuid::new_v4());
    editor.return_entity = editor.entity;
    editor.base.poster = Some(ArtworkVariant {
        iid: Uuid::new_v4(),
        origin: ArtworkOrigin::Automatic,
        crop: ArtworkCrop::default(),
        image_source: None,
    });
    editor.overrides = overrides(&editor.base);
    let original = editor.overrides.clone();
    let revision = editor.base.revision;
    state.domains.ui.state.artwork = art;

    // Pinning the same automatic image changes intent; returning to automatic
    // removes that edit without creating a command.
    drop(update(&mut state, Message::Current));
    assert!(
        state
            .domains
            .ui
            .state
            .artwork
            .editor
            .as_ref()
            .unwrap()
            .can_save()
    );
    drop(update(&mut state, Message::Automatic));
    assert!(prepare_save(&mut state.domains.ui.state.artwork).is_none());

    // Crop edits are meaningful, but choosing the exact saved image/crop again
    // returns the whole editor to its original clean baseline.
    drop(update(&mut state, Message::Variant(Variant::Backdrop)));
    drop(update(&mut state, Message::Zoom(2.0)));
    drop(update(&mut state, Message::Horizontal(0.2)));
    drop(update(&mut state, Message::Vertical(0.3)));
    assert!(
        state
            .domains
            .ui
            .state
            .artwork
            .editor
            .as_ref()
            .unwrap()
            .can_save()
    );
    drop(update(&mut state, Message::Current));
    assert_eq!(
        state
            .domains
            .ui
            .state
            .artwork
            .editor
            .as_ref()
            .unwrap()
            .overrides,
        original
    );
    assert!(prepare_save(&mut state.domains.ui.state.artwork).is_none());

    drop(update(&mut state, Message::Reset));
    assert!(
        state
            .domains
            .ui
            .state
            .artwork
            .editor
            .as_ref()
            .unwrap()
            .can_save()
    );
    let (identity, record) =
        prepare_save(&mut state.domains.ui.state.artwork).unwrap();
    assert_eq!(identity.command.expected_revision, revision);
    assert_eq!(record.command, identity.command);
    assert!(identity.command.poster.is_none());
    assert!(identity.command.backdrop.is_none());
    assert!(identity.command.thumbnail.is_none());
}

#[tokio::test]
async fn clean_legacy_recovery_retries_its_original_command_and_revision() {
    let (mut state, _, _) =
        super::super::collections::hydration::tests::fixture(0).await;
    let session = native_input::session(&mut state).await;
    let authority = ContentTaskAuthority::capture(&state).unwrap();
    let scope = journal::Scope::of(&authority).unwrap();
    let (root, mut art) = opened_artwork();
    let journal =
        journal::Journal::at(root.path().join("current"), scope.clone())
            .unwrap();
    let mut editor = art.editor.take().unwrap();
    editor.base.poster = Some(ArtworkVariant {
        iid: Uuid::new_v4(),
        origin: ArtworkOrigin::Uploaded,
        crop: ArtworkCrop::default(),
        image_source: Some(ArtworkImageSource::AttachedBlob),
    });
    editor.overrides = overrides(&editor.base);
    let original = UpdateArtworkRequest {
        command_id: Uuid::new_v4(),
        expected_revision: editor.base.revision,
        poster: editor.overrides[0].clone(),
        backdrop: editor.overrides[1].clone(),
        thumbnail: editor.overrides[2].clone(),
    };
    let record = journal::Record::new(scope, &editor, original.clone());
    journal.prepare(&record).unwrap();
    art.authority = Some(authority);
    art.session = Some(session);
    art.journal = Some(journal.clone());
    art.recovery = journal.load().unwrap();
    state.domains.ui.state.artwork = art;

    // Reopen through the real recovery reducer, including legacy clean saves.
    drop(update(
        &mut state,
        Message::Open(editor.entity, editor.title),
    ));
    let recovered = state.domains.ui.state.artwork.editor.as_ref().unwrap();
    assert!(
        recovered.unknown && !recovered.has_changes() && recovered.can_save()
    );
    let (identity, retry_record) =
        prepare_save(&mut state.domains.ui.state.artwork).unwrap();
    assert_eq!(identity.command, original);
    assert_eq!(retry_record, record);
    drop(update(
        &mut state,
        Message::StorageFailed(identity, "Unconfirmed storage outcome".into()),
    ));
    let recovered = state.domains.ui.state.artwork.editor.as_ref().unwrap();
    assert!(
        recovered.unknown && !recovered.has_changes() && recovered.can_save()
    );
    let (retry, retry_record) =
        prepare_save(&mut state.domains.ui.state.artwork).unwrap();
    assert_eq!(retry.command, original);
    journal.prepare(&retry_record).unwrap();
    assert_eq!(journal.load().unwrap(), Some(record));
}

fn search_page(
    mut media: ferrex_model::Media,
    grant: &ContentAccessSnapshot,
    poster: Uuid,
) -> ferrex_core::api::types::search::GlobalSearchResponse {
    use ferrex_core::{api::types::search::*, player_prelude::MediaOps};
    if let ferrex_model::Media::Movie(movie) = &mut media {
        movie.id = ferrex_model::MovieID(Uuid::new_v4());
        movie.details.primary_poster_iid = Some(poster);
    }
    let id = media.media_id();
    GlobalSearchResponse {
        groups: vec![GlobalSearchGroup {
            id: format!("{id:?}"),
            card: GlobalSearchCard {
                id: format!("{id:?}"),
                media_id: id,
                library_id: grant.permitted_library_ids[0],
                title: "Unrelated authorized QA title".into(),
                subtitle: None,
                year: None,
                poster_iid: Some(poster),
                poster_path: Some("ignored-public-path".into()),
                media,
            },
            primary_match: None,
            episodes: vec![],
            total_matching_episodes: 0,
        }],
        total_groups: 1,
        next_cursor: None,
        policy_revision: grant.policy_revision,
        group_type: None,
    }
}

#[tokio::test]
async fn candidate_search_admits_unrelated_cold_cache_source_without_changing_other_crops_or_members()
 {
    use ferrex_core::player_prelude::MediaOps;
    let (mut state, collection, media) =
        super::super::collections::hydration::tests::fixture(1).await;
    let authority = ContentTaskAuthority::capture(&state).unwrap();
    let grant = authority.snapshot.as_ref().unwrap();
    let poster = Uuid::new_v4();
    let response = search_page(media[0].clone(), grant, poster);
    let unrelated = response.groups[0].card.media_id;
    assert_ne!(unrelated, media[0].media_id());
    assert!(
        state
            .domains
            .ui
            .state
            .repo_accessor
            .get_movie_yoke(&unrelated)
            .is_err()
    );
    let page = candidates::project(response, grant, Variant::Poster).unwrap();
    let mut editor = search_editor(Entity::Collection(collection.0));
    let original_base = editor.base.clone();
    let original_backdrop = editor.overrides[1].clone();
    let generation = Uuid::new_v4();
    let request = candidates::Request {
        id: Uuid::new_v4(),
        generation,
        visit: editor.visit,
        entity: editor.entity,
        variant: editor.variant,
        authority: authority.clone(),
    };
    let token = CandidateSelection {
        request: request.id,
        visit: editor.visit,
        variant: Variant::Poster,
        iid: poster,
    };
    editor.search.request = Some(request.clone());
    editor.search.loading = true;
    state.domains.ui.state.artwork = ArtworkState {
        authority: Some(authority),
        generation,
        editor: Some(editor),
        ..Default::default()
    };
    drop(update(
        &mut state,
        Message::CandidatesLoaded(request, Ok(page)),
    ));
    let editor = state.domains.ui.state.artwork.editor.as_ref().unwrap();
    assert_eq!(editor.search.choices[0].iid, poster);
    assert_eq!(editor.base, original_base);
    assert_eq!(editor.overrides[1], original_backdrop);
    assert!(!editor.can_save());
    assert_eq!(editor.error.as_deref(), Some("Preserved mutation notice"));
    drop(update(&mut state, Message::Select(token)));
    let editor = state.domains.ui.state.artwork.editor.as_ref().unwrap();
    assert_eq!(
        editor.overrides[0].as_ref().unwrap().source,
        ArtworkSelection::Existing { iid: poster }
    );
    assert_eq!(editor.overrides[1], original_backdrop);
    assert!(editor.can_save());
    assert!(
        state
            .domains
            .ui
            .state
            .repo_accessor
            .get_movie_yoke(&unrelated)
            .is_err()
    );
    let members = super::super::collections::collections_tab(&state)
        .unwrap()
        .workspaces[&collection]
        .published()
        .unwrap();
    assert_eq!(members.members.len(), 1);
    assert_eq!(members.members[0].media_id, media[0].media_id());
}

#[tokio::test]
async fn candidate_search_refuses_retired_requests_foreign_libraries_and_policy_changes()
 {
    let (mut state, collection, media) =
        super::super::collections::hydration::tests::fixture(1).await;
    let authority = ContentTaskAuthority::capture(&state).unwrap();
    let grant = authority.snapshot.as_ref().unwrap();
    let poster = Uuid::new_v4();
    let valid = search_page(media[0].clone(), grant, poster);
    let mut foreign = valid.clone();
    foreign.groups[0].card.library_id = ferrex_model::LibraryId(Uuid::new_v4());
    assert!(candidates::project(foreign, grant, Variant::Poster).is_err());
    let mut newer = valid.clone();
    newer.policy_revision += 1;
    assert!(matches!(
        candidates::project(newer, grant, Variant::Poster),
        Err(candidates::Failure::NewPolicy)
    ));
    let mut editor = search_editor(Entity::Collection(collection.0));
    let generation = Uuid::new_v4();
    let old = candidates::Request {
        id: Uuid::new_v4(),
        generation,
        visit: editor.visit,
        entity: editor.entity,
        variant: editor.variant,
        authority: authority.clone(),
    };
    let mut fresh = old.clone();
    fresh.id = Uuid::new_v4();
    editor.search.request = Some(fresh.clone());
    editor.search.loading = true;
    let original = editor.overrides.clone();
    state.domains.ui.state.artwork = ArtworkState {
        authority: Some(authority.clone()),
        generation,
        editor: Some(editor),
        ..Default::default()
    };
    drop(update(
        &mut state,
        Message::CandidatesLoaded(
            old.clone(),
            candidates::project(valid.clone(), grant, Variant::Poster),
        ),
    ));
    assert!(
        state
            .domains
            .ui
            .state
            .artwork
            .editor
            .as_ref()
            .unwrap()
            .search
            .choices
            .is_empty()
    );
    drop(update(
        &mut state,
        Message::Select(CandidateSelection {
            request: old.id,
            visit: old.visit,
            variant: old.variant,
            iid: poster,
        }),
    ));
    assert_eq!(
        state
            .domains
            .ui
            .state
            .artwork
            .editor
            .as_ref()
            .unwrap()
            .overrides,
        original
    );
    // A real grant change: an answer naming a newer access policy asks the
    // lifecycle to verify access at once (D6 `AccessStale`), under the epoch
    // the request was sent with, and the newer policy starts a new epoch.
    let mut stale = valid.clone();
    stale.policy_revision += 1;
    let reported = update(
        &mut state,
        Message::CandidatesLoaded(
            fresh.clone(),
            candidates::project(stale, grant, Variant::Poster),
        ),
    );
    let mut reported = iced_runtime::task::into_stream(reported.task)
        .expect("the stale answer is reported");
    let Some(iced_runtime::Action::Output(report)) =
        futures::StreamExt::next(&mut reported).await
    else {
        panic!("an AccessStale report");
    };
    assert!(matches!(
        report,
        DomainMessage::Connection(crate::connection::Message::AccessStale { epoch })
            if epoch == authority.authority.epoch
    ));
    drop(crate::update::update(&mut state, report));
    assert_eq!(
        crate::connection::testing::requested(&state),
        Some("verify")
    );
    let mut changed = state.content_access.as_deref().cloned().unwrap();
    changed.policy_revision += 1;
    let server = crate::connection::server_key(&state.server_url).unwrap();
    drop(crate::connection::testing::answer_pending(
        &mut state,
        &server,
        &authority.authority.account,
        Ok(changed),
    ));
    assert!(state.connection.epoch() > authority.authority.epoch);
    assert!(!authority.is_current(&state));
    // Even a valid page for the newest request cannot cross that change.
    drop(update(
        &mut state,
        Message::CandidatesLoaded(
            fresh,
            candidates::project(valid, grant, Variant::Poster),
        ),
    ));
    assert!(
        state
            .domains
            .ui
            .state
            .artwork
            .editor
            .as_ref()
            .unwrap()
            .search
            .choices
            .is_empty()
    );
    assert_eq!(
        state
            .domains
            .ui
            .state
            .artwork
            .editor
            .as_ref()
            .unwrap()
            .overrides,
        original
    );
}

#[tokio::test]
async fn candidate_search_cannot_rewrite_unknown_command_or_recovery_journal() {
    let (mut state, _, media) =
        super::super::collections::hydration::tests::fixture(1).await;
    state.server_url = "http://qa.invalid".into();
    let authority = ContentTaskAuthority::capture(&state).unwrap();
    let grant = authority.snapshot.as_ref().unwrap();
    let (_root, mut art, identity, original) =
        pending(grant.account_id, grant.server_id);
    art.authority = Some(authority.clone());
    let editor = art.editor.as_mut().unwrap();
    let poster = Uuid::new_v4();
    let request = candidates::Request {
        id: Uuid::new_v4(),
        generation: art.generation,
        visit: editor.visit,
        entity: editor.entity,
        variant: editor.variant,
        authority: authority.clone(),
    };
    let token = CandidateSelection {
        request: request.id,
        visit: editor.visit,
        variant: editor.variant,
        iid: poster,
    };
    editor.search.request = Some(request.clone());
    editor.search.choices.push(candidates::Choice {
        title: "Search result".into(),
        iid: poster,
        category: ArtworkImageCategory::Poster,
    });
    assert!(editor.search.accepts(token, editor.visit, editor.variant));
    assert!(art.accepts_save(&identity));
    state.domains.ui.state.artwork = art;
    // A valid current source cannot edit or replace the exact unconfirmed save.
    let page = candidates::project(
        search_page(media[0].clone(), grant, poster),
        grant,
        Variant::Poster,
    )
    .unwrap();
    drop(update(
        &mut state,
        Message::CandidatesLoaded(request, Ok(page)),
    ));
    drop(update(&mut state, Message::Select(token)));
    drop(update(
        &mut state,
        Message::Query("Replacement source".into()),
    ));
    let art = &state.domains.ui.state.artwork;
    assert!(art.accepts_save(&identity));
    assert_eq!(
        art.editor.as_ref().unwrap().command.as_ref(),
        Some(&original.command)
    );
    assert_eq!(
        art.journal
            .as_ref()
            .unwrap()
            .load()
            .unwrap()
            .unwrap()
            .command,
        original.command
    );
    assert_eq!(
        art.editor.as_ref().unwrap().overrides[0],
        original.command.poster
    );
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

#[test]
fn source_metadata_selects_intrinsic_size_and_keeps_legacy_known_sources() {
    use ferrex_model::ImageSize;
    let iid = Uuid::new_v4();
    let mut variant = ArtworkVariant {
        iid,
        origin: ArtworkOrigin::Selected,
        crop: ArtworkCrop {
            x: 3334,
            y: 3334,
            width: 3333,
            height: 3333,
        },
        image_source: None,
    };
    assert_eq!(
        variant.image_size(ArtworkImageCategory::Poster, None, false),
        Some(ImageSize::poster())
    );
    assert!(
        variant
            .image_size(ArtworkImageCategory::Thumbnail, None, false)
            .is_none()
    );
    assert!(
        variant
            .image_size(
                ArtworkImageCategory::Thumbnail,
                Some((Uuid::new_v4(), ArtworkImageCategory::Poster)),
                true
            )
            .is_none()
    );
    assert_eq!(
        variant.image_size(
            ArtworkImageCategory::Thumbnail,
            Some((iid, ArtworkImageCategory::Poster)),
            true
        ),
        Some(ImageSize::poster())
    );
    for category in [
        ArtworkImageCategory::Poster,
        ArtworkImageCategory::Backdrop,
        ArtworkImageCategory::Thumbnail,
    ] {
        variant.image_source = Some(ArtworkImageSource::Catalog { category });
        for frame in [
            ArtworkImageCategory::Poster,
            ArtworkImageCategory::Backdrop,
            ArtworkImageCategory::Thumbnail,
        ] {
            assert_eq!(
                variant.image_size(frame, None, true),
                Some(category.image_size())
            );
        }
    }
    variant.image_source = Some(ArtworkImageSource::AttachedBlob);
    assert_eq!(
        variant.image_size(ArtworkImageCategory::Thumbnail, None, true),
        Some(ImageSize::thumbnail())
    );
    variant.image_source = None;
    for origin in [ArtworkOrigin::Automatic, ArtworkOrigin::Uploaded] {
        variant.origin = origin;
        assert!(
            variant
                .image_size(ArtworkImageCategory::Thumbnail, None, false)
                .is_some()
        );
    }
}

#[test]
fn source_metadata_journal_keeps_legacy_bytes_integrity_and_original_command() {
    let (_root, art, _, original) = pending(Uuid::new_v4(), Uuid::new_v4());
    let mut editor = art.editor.clone().unwrap();
    editor.base.thumbnail = Some(ArtworkVariant {
        iid: Uuid::new_v4(),
        origin: ArtworkOrigin::Selected,
        crop: ArtworkCrop::default(),
        image_source: None,
    });
    let scope = journal::Scope::of(art.authority.as_ref().unwrap()).unwrap();
    let legacy =
        journal::Record::new(scope.clone(), &editor, original.command.clone());
    editor.base.thumbnail.as_mut().unwrap().image_source =
        Some(ArtworkImageSource::Catalog {
            category: ArtworkImageCategory::Poster,
        });
    let enriched =
        journal::Record::new(scope, &editor, original.command.clone());
    assert_eq!(
        serde_json::to_vec(&enriched).unwrap(),
        serde_json::to_vec(&legacy).unwrap()
    );
    assert!(
        !String::from_utf8(serde_json::to_vec(&enriched).unwrap())
            .unwrap()
            .contains("image_source")
    );
    let target = tempfile::tempdir().unwrap();
    let journal = journal::Journal::at(
        target.path().to_owned(),
        journal::Scope::of(art.authority.as_ref().unwrap()).unwrap(),
    )
    .unwrap();
    journal.prepare(&enriched).unwrap();
    let loaded = journal.load().unwrap().unwrap();
    assert_eq!(
        serde_json::to_vec(&loaded.command).unwrap(),
        serde_json::to_vec(&original.command).unwrap()
    );
    assert!(
        editor
            .base
            .thumbnail
            .as_ref()
            .unwrap()
            .image_source
            .is_some()
    );
}
