//! The page of one collection, used like a person would.
use super::*;
use crate::{
    domains::ui::{
        collections::{
            candidates::CandidateAction,
            collection_action_focus_id, collections_tab, collections_tab_mut,
            hydration,
            readback::{ReadbackStatus, SavedContext},
            update_collections_ui,
        },
        menu::PosterMenuMessage,
        tabs::CollectionPickerItem,
        update::update_ui,
    },
    infra::service_registry::init_registry,
    testing::stage::Stage,
};
use ferrex_core::api::types::collections::{
    CollectionMediaKind, CollectionPageInfo,
};
use ferrex_model::{ImageRequest, Media};
use ferrex_player_api::collection_authoring::CollectionAuthoringReceipt;
use ferrex_player_kit::focus;
use iced::{
    Point,
    keyboard::{Modifiers, key::Named},
    widget::image::Handle,
};

/// Somebody edits a collection with so many titles, whose details are not
/// here.
async fn editing(
    count: usize,
    mode: ViewMode,
) -> (State, CollectionId, Vec<Media>) {
    let (mut state, id, media) = hydration::tests::fixture(count).await;
    state.domains.auth.state.user_permissions =
        Some(state.api_service.fetch_my_permissions().await.unwrap());
    library_surface::retained_mut(&mut state)
        .preferences
        .set(SurfaceId::Collection(id), mode);
    let edit = CollectionsMessage::Workspace {
        collection_id: id,
        command: C::BeginEdit,
    };
    hear(&mut state, vec![edit.into()]);
    assert!(workspace(&state, id).is_editing());
    (state, id, media)
}

fn workspace(state: &State, id: CollectionId) -> &CollectionWorkspace {
    &collections_tab(state).unwrap().workspaces[&id]
}

fn page(state: &State, id: CollectionId) -> Element<'_, UiMessage> {
    let detail = &workspace(state, id).published().unwrap().detail;
    let items = collections_tab(state).unwrap().item_states.get(&id);
    let bounds = state.window_size;
    collection_content_at(state, detail, items, None, bounds, false)
}

/// Presses a key. How far the page is scrolled is not worth telling.
fn press(
    stage: &mut Stage,
    state: &State,
    id: CollectionId,
    key: Named,
) -> Vec<UiMessage> {
    let mut said = stage.key(page(state, id), key, Modifiers::empty());
    said.retain(|one| {
        !matches!(
            one,
            UiMessage::Collections(CollectionsMessage::MemberMediaScrolled(..))
        )
    });
    said
}

/// Clicks somewhere on the page, which hears where the pointer is.
fn click(
    stage: &mut Stage,
    state: &mut State,
    id: CollectionId,
    at: Point,
) -> Vec<UiMessage> {
    for one in stage.point(page(state, id), at.x, at.y) {
        drop(update_ui(state, one));
    }
    let mut said = stage.press(page(state, id));
    said.extend(stage.release(page(state, id)));
    said.retain(|one| !matches!(one, UiMessage::Interaction(_)));
    said
}

/// Does what the app does when it hears about collections.
fn hear(state: &mut State, said: Vec<UiMessage>) {
    for one in said {
        if let UiMessage::Collections(one) = one {
            drop(update_collections_ui(state, one));
        }
    }
}

#[tokio::test]
async fn choosing_a_title_keeps_the_keyboard_on_it() {
    for mode in [ViewMode::Wide, ViewMode::Posters] {
        let (mut state, id, _) = editing(60, mode).await;
        let size = state.window_size;
        let mut stage = Stage::new(size.width, size.height);
        let key = CollectionMemberKey::new("saved-occurrence-1");
        let select = focus::on::<()>(select_id(id, &key));
        stage.operate(page(&state, id), select);
        for on in [true, false] {
            let said = press(&mut stage, &state, id, Named::Space);
            hear(&mut state, said);
            assert_eq!(workspace(&state, id).is_selected(&key), on, "{mode:?}");
        }
        // Another title has its place in the list now, and not the keyboard.
        let height = geometry(&state, mode).row_height;
        library_surface::retained_mut(&mut state)
            .surface_mut(SurfaceId::Collection(id))
            .scroll_y = 4.0 * height;
        let said = press(&mut stage, &state, id, Named::Space);
        assert!(said.is_empty(), "{mode:?}: {said:?}");
    }
}

#[tokio::test]
async fn a_title_that_can_be_added_says_what_it_is() {
    let (mut state, id, media) = editing(1, ViewMode::Wide).await;
    let [Media::Movie(film)] = &media[..] else {
        panic!("one film: {media:?}");
    };
    // Its details are here.
    state
        .domains
        .library
        .state
        .repo_accessor
        .upsert(Media::Movie(film.clone()), &film.library_id)
        .unwrap();
    let open = CollectionsMessage::Candidates {
        collection_id: id,
        action: CandidateAction::Open,
    };
    hear(&mut state, vec![open.into()]);
    let search = workspace(&state, id).candidates.as_ref().unwrap();
    let found = CollectionsMessage::CandidatesLoaded {
        collection_id: id,
        generation: search.generation,
        query: String::new(),
        result: Ok(vec![CollectionPickerItem {
            media_id: MediaID::Movie(film.id),
            title: "Night train".into(),
            subtitle: None,
            media_kind: CollectionMediaKind::Movie,
            library_id: Some(film.library_id),
        }]),
    };
    hear(&mut state, vec![found.into()]);
    let size = state.window_size;
    let mut stage = Stage::new(size.width, size.height);
    assert!(stage.find(page(&state, id), "Night train").is_some());
    // It is not known yet whether it can be played, and nobody asked.
    assert!(stage.find(page(&state, id), "Movie").is_some());
}

#[tokio::test]
async fn a_cover_without_a_picture_leads_to_its_title_while_editing() {
    let (mut state, id, _) = editing(2, ViewMode::Posters).await;
    let size = state.window_size;
    let mut stage = Stage::new(size.width, size.height);
    let member = &workspace(&state, id).published().unwrap().members[0];
    let (key, media) = (member.item_key.clone(), member.media_id);
    let cover = collection_action_focus_id(id, &key, false);
    for failed in [false, true] {
        if failed {
            let tab = collections_tab_mut(&mut state);
            let workspace = tab.workspaces.get_mut(&id).unwrap();
            let failures = &mut workspace.media_hydration.failures;
            failures.insert(media, "No answer".into());
        }
        stage.operate(page(&state, id), focus::on::<()>(cover.clone()));
        let said = press(&mut stage, &state, id, Named::Enter);
        assert!(
            matches!(
                &said[..],
                [UiMessage::Collections(CollectionsMessage::MemberAction {
                    item_key,
                    play: false,
                    ..
                })] if *item_key == key
            ),
            "{said:?}"
        );
        let again = stage.find(page(&state, id), "Retry");
        assert_eq!(again.is_some(), failed);
    }
}

#[tokio::test]
async fn a_warning_can_be_reopened_without_covering_edit_in_a_small_window() {
    use crate::{
        common::messages::DomainMessage,
        domains::ui::{
            feedback_ui::{self, FeedbackMessage, alerts},
            windows::WindowKind,
        },
    };
    let (mut state, id, _) = hydration::tests::fixture(2).await;
    state.domains.auth.state.user_permissions =
        Some(state.api_service.fetch_my_permissions().await.unwrap());
    let detail = workspace(&state, id).published().unwrap().detail.clone();
    let tab = collections_tab_mut(&mut state);
    tab.mark_detail_loaded(detail);
    tab.workspaces.get_mut(&id).unwrap().error = Some("Try again".into());
    alerts::reconcile(&mut state);
    let warning = alerts::collection_review(&state).unwrap();
    // Once a toast goes away, the review control stays until the error
    // clears. It used to intercept clicks on Edit at this exact width.
    drop(feedback_ui::update_feedback_ui(
        &mut state,
        FeedbackMessage::DismissAlert(warning),
    ));
    alerts::reconcile(&mut state);
    state.window_size = Size::new(400., 360.);
    let mut stage = Stage::new(400., 360.);
    for scale in [1.5, 1.] {
        state.domains.ui.state.scaling_context.set_user_scale(scale);
        crate::domains::settings::update::refresh_scaled_runtime(&mut state);
        let screen = || {
            let tab = collections_tab(&state).unwrap();
            let detail = &workspace(&state, id).published().unwrap().detail;
            let content = collection_detail_content(
                &state,
                detail,
                tab.item_states.get(&id),
                None,
            );
            let header = Space::new().height(64. * scale);
            alerts::compose(
                &state,
                WindowKind::Main,
                Element::from(iced::widget::column![header, content])
                    .map(DomainMessage::Ui),
            )
        };
        let mut click_control = |name: &'static str| {
            let at = stage.find(screen(), Id::new(name)).expect(name).center();
            stage.point(screen(), at.x, at.y);
            let mut messages = stage.press(screen());
            messages.extend(stage.release(screen()));
            messages
        };
        let edit = click_control("collection-toolbar-edit");
        let [
            DomainMessage::Ui(UiMessage::Collections(
                CollectionsMessage::LoadEditSnapshot(target),
            )),
        ] = &edit[..]
        else {
            panic!("Edit at {scale}: {edit:?}");
        };
        assert_eq!(*target, id);
        let review = click_control("alert-reopen");
        let [
            DomainMessage::Ui(UiMessage::Feedback(
                FeedbackMessage::ReviewAlert(key),
            )),
        ] = &review[..]
        else {
            panic!("Review at {scale}: {review:?}");
        };
        assert_eq!(*key, warning);
    }
}

#[tokio::test]
async fn trying_again_does_what_did_not_work() {
    use crate::{
        common::messages::DomainMessage,
        domains::ui::{
            collections::state::EDIT_SOURCE_CHANGED, feedback_ui::alerts,
            types::ViewState, windows::WindowKind,
        },
    };
    let (mut state, id, _) = hydration::tests::fixture(2).await;
    state.is_authenticated = true;
    state.domains.ui.state.view =
        ViewState::CollectionDetail { collection_id: id };
    let size = state.window_size;
    let mut stage = Stage::new(size.width, size.height);
    let mut asked = |state: &mut State,
                     shown: [&str; 2],
                     control: &'static str| {
        // With readable titles the shell shows a quiet notification. Open
        // its review, where the heading and keyboard retry action live.
        alerts::reconcile(state);
        assert!(alerts::can_review(state));
        alerts::review(state);
        let window = || {
            alerts::compose(
                state,
                WindowKind::Main,
                page(state, id).map(DomainMessage::Ui),
            )
        };
        for words in shown {
            assert!(stage.find(window(), words).is_some(), "{words}");
        }
        stage.operate(window(), focus::on::<()>(control));
        let said = stage.key(window(), Named::Enter, Modifiers::empty());
        let [DomainMessage::Ui(UiMessage::Collections(one))] = &said[..] else {
            panic!("{shown:?}: {said:?}");
        };
        one.name()
    };
    let again = "Try again";
    let edit = "The collection cannot be edited right now";
    let reload = "UI::CollectionsRetry";
    for (why, name, does) in [
        ("No answer", again, "UI::CollectionEditSnapshot"),
        (EDIT_SOURCE_CHANGED, "Reload", reload),
    ] {
        let tab = collections_tab_mut(&mut state);
        tab.workspaces.get_mut(&id).unwrap().error = Some(why.into());
        assert_eq!(asked(&mut state, [edit, name], "collection-reload"), does);
    }

    // The changes are on the server, only their titles did not come back.
    let tab = collections_tab_mut(&mut state);
    let workspace = tab.workspaces.get_mut(&id).unwrap();
    workspace.error = Some("Saved. Titles could not be updated.".into());
    workspace.saved_context = Some(SavedContext {
        receipt: CollectionAuthoringReceipt {
            schema_version: 1,
            operation_id: Uuid::new_v4(),
            payload_hash: "payload".into(),
            collection_id: id,
            base_revision: None,
            result_revision: 2,
            definition_hash: "definition".into(),
            membership_hash: "titles".into(),
            member_count: 2,
            outcomes: Vec::new(),
            live_version: None,
            available: true,
            replayed: false,
        },
        status: ReadbackStatus::Updating,
        generation: Uuid::new_v4(),
        edit_epoch: None,
    });
    let shown = ["Titles could not be updated.", again];
    let does = asked(&mut state, shown, "collection-reload");
    assert_eq!(does, "UI::CollectionReadSavedTitles");

    let tab = collections_tab_mut(&mut state);
    let workspace = tab.workspaces.get_mut(&id).unwrap();
    workspace.error = None;
    let members = workspace.published().unwrap().members.clone();
    let retry = "UI::CollectionItemsRetry";
    let more = "UI::CollectionItemsLoadMore";
    for (next, words, does) in [
        (None, "The titles did not load", retry),
        (Some("2"), "The next titles did not load", more),
    ] {
        let tab = collections_tab_mut(&mut state);
        let items = tab.item_states.entry(id).or_default();
        items.items = members.clone();
        items.page = Some(CollectionPageInfo {
            next_cursor: next.map(str::to_owned),
            ..Default::default()
        });
        let failed = CollectionItemsLoadState::Error("No answer".into());
        items.load_state = failed;
        let shown = [words, again];
        assert_eq!(asked(&mut state, shown, "collection-retry-titles"), does);
    }
}

#[tokio::test]
async fn a_mark_on_a_poster_does_what_it_shows_and_nothing_else() {
    let (mut state, id, media) = hydration::tests::fixture(1).await;
    let [Media::Movie(film)] = &media[..] else {
        panic!("one film: {media:?}");
    };
    // Its details and its picture are here.
    let (library, cover) = (film.library_id, Uuid::from_u128(1));
    let mut film = film.clone();
    film.details.primary_poster_iid = Some(cover);
    let known = &state.domains.library.state.repo_accessor;
    known.upsert(Media::Movie(film), &library).unwrap();
    let display = &mut state.domains.settings.display;
    display.reduce_poster_motion = true;
    let size = ImageSize::Poster(display.library_poster_quality);
    let picture = Handle::from_rgba(2, 3, vec![255; 24]);
    let images = &state.image_service;
    images.mark_loaded(&ImageRequest::new(cover, size), picture, 24);
    init_registry(images.clone());
    library_surface::retained_mut(&mut state)
        .preferences
        .set(SurfaceId::Collection(id), ViewMode::Posters);

    let size = state.window_size;
    let mut stage = Stage::new(size.width, size.height);
    let key = &workspace(&state, id).published().unwrap().members[0].item_key;
    let card = collections::collection_occurrence_focus_id(id, key);
    let card = stage.find(page(&state, id), card).unwrap();
    let layout = &state.domains.ui.state.scaled_layout;
    let size = Size::new(layout.poster_width, layout.poster_height);
    let place = |x: f32, y: f32| {
        Point::new(card.x + size.width * x, card.y + size.height * y)
    };
    for (at, starts) in [
        (place(0.5, 0.5), true),
        (place(0.3, 0.85), false),
        (place(0.85, 0.15), false),
    ] {
        let said = click(&mut stage, &mut state, id, at);
        assert!(
            matches!(
                &said[..],
                [UiMessage::Collections(CollectionsMessage::MemberAction {
                    play,
                    ..
                })] if *play == starts
            ),
            "{said:?}"
        );
    }
    let at = place(0.85, 0.85);
    for escape in [true, false] {
        let mut said = click(&mut stage, &mut state, id, at);
        let turn = said.pop();
        assert!(said.is_empty(), "{said:?}");
        assert!(
            matches!(
                &turn,
                Some(UiMessage::PosterMenu(PosterMenuMessage::Open(_)))
            ),
            "{turn:?}"
        );
        drop(update_ui(&mut state, turn.unwrap()));
        assert!(state.domains.ui.state.poster_menu_open.is_some());
        // The press gave the card the keyboard.
        let said = if escape {
            press(&mut stage, &state, id, Named::Escape)
        } else {
            click(&mut stage, &mut state, id, place(3.0, 0.5))
        };
        for one in said {
            drop(update_ui(&mut state, one));
        }
        assert!(state.domains.ui.state.poster_menu_open.is_none());
    }
    let turn = click(&mut stage, &mut state, id, at).pop().unwrap();
    drop(update_ui(&mut state, turn.clone()));
    assert!(state.domains.ui.state.poster_menu_open.is_some());
    drop(library_surface::change_browse_mode(
        &mut state,
        SurfaceId::Collection(id),
        ViewMode::Wide,
    ));
    assert!(state.domains.ui.state.poster_menu_open.is_none());
    drop(update_ui(&mut state, turn));
    assert!(state.domains.ui.state.poster_menu_open.is_none());
    assert!(state.domains.ui.state.poster_menu_states.is_empty());
}

#[tokio::test]
async fn a_wide_collection_uses_the_inline_library_actions_for_the_saved_occurrence()
 {
    use crate::domains::ui::collection_save::CollectionSaveMessage;
    let (mut state, id, media) = hydration::tests::fixture(1).await;
    let Media::Movie(film) = &media[0] else {
        unreachable!()
    };
    state
        .domains
        .library
        .state
        .repo_accessor
        .upsert(media[0].clone(), &film.library_id)
        .unwrap();
    library_surface::retained_mut(&mut state)
        .preferences
        .set(SurfaceId::Collection(id), ViewMode::Wide);
    let member = &workspace(&state, id).published().unwrap().members[0];
    let key = member.item_key.clone();
    let target = member.media_id;
    let mut stage = Stage::new(1260., 860.);
    state.window_size = Size::new(1260., 860.);
    for (name, action) in [
        ("Play", collection_action_focus_id(id, &key, true)),
        ("Details", collection_action_focus_id(id, &key, false)),
        ("Save", Id::from(format!("collection-save:{id}:{key}"))),
    ] {
        let rect = stage
            .find(page(&state, id), action)
            .unwrap_or_else(|| panic!("{name}"));
        let mut replies = click(&mut stage, &mut state, id, rect.center());
        replies.extend(press(&mut stage, &state, id, Named::ContextMenu));
        replies.extend(press(&mut stage, &state, id, Named::Enter));
        let actions = replies
            .into_iter()
            .filter_map(|message| match message {
                UiMessage::PosterMenu(_) => panic!("wide artwork has no back"),
                UiMessage::Collections(CollectionsMessage::MemberAction {
                    collection_id,
                    item_key,
                    play,
                }) => {
                    assert_eq!(collection_id, id);
                    assert_eq!(item_key, key);
                    Some(if play { "Play" } else { "Details" })
                }
                UiMessage::CollectionSave(CollectionSaveMessage::Open(
                    media,
                )) => {
                    assert_eq!(media, target);
                    Some("Save")
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(actions, [name, name]);
    }

    // Back builds a fresh grid. The shared wide buttons carry the focus IDs
    // directly, while a poster has one keyboard stop for both mouse targets.
    use crate::domains::ui::interaction_ui::InteractionMessage;
    use futures::StreamExt;
    for play in [false, true] {
        stage.reset(state.window_size);
        collections_tab_mut(&mut state)
            .workspaces
            .get_mut(&id)
            .unwrap()
            .return_action = Some((key.clone(), play));
        let restore = collections::restore_collection_member_focus(&state, id);
        let mut actions = iced_runtime::task::into_stream(restore).unwrap();
        while let Some(action) = actions.next().await {
            if let iced_runtime::Action::Widget(mut op) = action {
                stage.with(page(&state, id), |ui, renderer, _| {
                    ui.operate(renderer, op.as_mut())
                });
            }
        }
        let said = press(&mut stage, &state, id, Named::Enter);
        assert!(
            matches!(
                &said[..],
                [
                    UiMessage::Interaction(InteractionMessage::MediaFocus(focused)),
                    UiMessage::Collections(CollectionsMessage::MemberAction {
                        collection_id, item_key, play: starts
                    })
                ] if focused == &collection_action_focus_id(id, &key, play)
                    && *collection_id == id && *item_key == key && *starts == play
            ),
            "Enter after Back must use the same action: {said:?}"
        );
    }
}

#[tokio::test]
async fn repeated_titles_keep_their_own_actions_and_return_point() {
    use crate::domains::ui::{collections::member_media, menu::MenuButton};
    let (mut state, id, media) = hydration::tests::fixture(2).await;
    let Media::Movie(film) = &media[0] else {
        unreachable!()
    };
    state
        .domains
        .library
        .state
        .repo_accessor
        .upsert(media[0].clone(), &film.library_id)
        .unwrap();
    let w = collections_tab_mut(&mut state)
        .workspaces
        .get_mut(&id)
        .unwrap();
    let members = &mut w.published.as_mut().unwrap().members;
    let same = members[0].media_id;
    members[1].media_id = same;
    let key = members[1].item_key.clone();
    w.source_changed();
    let instance = PosterInstanceKey::standalone(*same.as_uuid())
        .with_owner(PosterOwner::Collection)
        .with_item_identity(Some(format!("collection:{id}:{key}")));
    let local = instance.clone().with_owner(PosterOwner::Local);
    assert!(member_media::poster_target(&state, &local).is_none());
    for button in [MenuButton::Play, MenuButton::Details] {
        let Some(UiMessage::Collections(message)) =
            member_media::poster_message(&state, &instance, button)
        else {
            panic!("missing action")
        };
        let play = button == MenuButton::Play;
        assert!(
            matches!(&message, CollectionsMessage::MemberAction {item_key,play: starts,..} if item_key==&key && *starts==play)
        );
        drop(update_collections_ui(&mut state, message));
        assert_eq!(
            workspace(&state, id).return_action,
            Some((key.clone(), play))
        );
        assert_eq!(
            library_surface::retained(&state).surfaces
                [&SurfaceId::Collection(id)]
                .focused,
            Some(ItemKey(format!("collection:{id}:{key}")))
        );
    }
    collections_tab_mut(&mut state).toggle_details(id);
    assert!(
        member_media::poster_message(&state, &instance, MenuButton::Play)
            .is_none()
    );
    collections_tab_mut(&mut state).toggle_details(id);
    drop(update_collections_ui(
        &mut state,
        CollectionsMessage::Workspace {
            collection_id: id,
            command: C::Query("title 0".into()),
        },
    ));
    assert!(
        member_media::poster_message(&state, &instance, MenuButton::Play)
            .is_none()
    );
}

#[tokio::test]
async fn an_episode_with_just_a_still_keeps_the_episode_action_in_both_layouts()
{
    use crate::domains::ui::home_rows::runtime::layout::tests::episode_reference;
    let (mut state, id, media) = hydration::tests::fixture(1).await;
    let Media::Movie(movie) = &media[0] else {
        unreachable!()
    };
    let Media::Episode(mut episode) = episode_reference(20) else {
        unreachable!()
    };
    let still = Uuid::new_v4();
    episode.library_id = movie.library_id;
    episode.details.primary_still_iid = Some(still);
    let media = MediaID::Episode(episode.id);
    state
        .domains
        .library
        .state
        .repo_accessor
        .upsert(Media::Episode(episode), &movie.library_id)
        .unwrap();
    let workspace = collections_tab_mut(&mut state)
        .workspaces
        .get_mut(&id)
        .unwrap();
    let source = workspace.published.as_mut().unwrap();
    source.detail.summary.media_scope =
        ferrex_core::api::types::collections::CollectionMediaScope::All;
    let member = &mut source.members[0];
    member.media_id = media;
    member.media_type = CollectionMediaKind::Episode;
    let key = member.item_key.clone();
    workspace.source_changed();
    let local = collections::member_media::part(&state, id, media).unwrap();
    assert_eq!(
        (local.still, local.poster, local.backdrop),
        (Some(still), None, None)
    );
    for mode in [ViewMode::Posters, ViewMode::Wide] {
        library_surface::retained_mut(&mut state)
            .preferences
            .set(SurfaceId::Collection(id), mode);
        let size = state.window_size;
        let mut stage = Stage::new(size.width, size.height);
        let target = collection_action_focus_id(id, &key, false);
        assert!(stage.find(page(&state, id), target).is_some(), "{mode:?}");
        let play = collection_action_focus_id(id, &key, true);
        assert!(stage.find(page(&state, id), play).is_none());
        assert!(
            stage
                .find(page(&state, id), "Waiting for details")
                .is_none()
        );
    }
    assert_eq!(
        state.image_service.get_next_request(),
        Some(ImageRequest::new(still, ImageSize::thumbnail()))
    );
}
