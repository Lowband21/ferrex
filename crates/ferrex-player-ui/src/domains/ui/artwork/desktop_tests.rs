//! The desktop's editor for artwork, used like a person would.
use super::{native_input::session, *};
use crate::testing::{stage::Stage, tour::Tour};
use ferrex_player_kit::focus;
use iced::{
    Element, Rectangle, Size,
    advanced::widget::{Id, Operation, operation::Focusable},
    keyboard::{Modifiers, key::Named},
};

const SEARCH: Uuid = Uuid::from_u128(1);

fn picture(at: u128) -> Id {
    let iid = Uuid::from_u128(100 + at);
    Id::from(format!("artwork-candidate:{SEARCH}:{iid}"))
}

/// Somebody looks for another backdrop for a collection.
async fn searched() -> State {
    use crate::domains::ui::collections::hydration::tests::fixture;
    let (mut state, collection, _) = fixture(0).await;
    let session = session(&mut state).await;
    let authority = ContentTaskAuthority::capture(&state).unwrap();
    let generation = Uuid::new_v4();
    let mut editor = search_editor(Entity::Collection(collection.0));
    editor.variant = Variant::Backdrop;
    editor.error = None;
    editor.search = candidates::Search {
        query: "Neon".into(),
        request: Some(candidates::Request {
            id: SEARCH,
            generation,
            visit: editor.visit,
            entity: editor.entity,
            variant: editor.variant,
            authority: authority.clone(),
        }),
        choices: (0..12)
            .map(|at| candidates::Choice {
                title: format!("Neon {at}"),
                iid: Uuid::from_u128(100 + at),
                category: ArtworkImageCategory::Backdrop,
            })
            .collect(),
        more: true,
        ..candidates::Search::default()
    };
    state.domains.ui.state.artwork = ArtworkState {
        authority: Some(authority),
        generation,
        session: Some(session),
        editor: Some(editor),
        ..ArtworkState::default()
    };
    state
}

fn view(state: &State) -> Element<'_, UiMessage> {
    editor_view(state).expect("the editor is open")
}

/// Upload recovery is in the window's alert, above the artwork editor.
fn window(state: &State) -> Element<'_, DomainMessage> {
    use crate::domains::ui::{feedback_ui::alerts, windows::WindowKind};
    alerts::compose(state, WindowKind::Main, view(state).map(DomainMessage::Ui))
}

fn editor(state: &mut State) -> &mut Editor {
    let editor = state.domains.ui.state.artwork.editor.as_mut();
    editor.expect("the editor is open")
}

/// Presses a control with the keyboard, and does what the app does when it
/// hears of it.
fn press(
    stage: &mut Stage,
    state: &mut State,
    control: impl Into<Id> + 'static,
) -> Vec<Message> {
    stage.operate(view(state), focus::on::<()>(control));
    let said = stage.key(view(state), Named::Enter, Modifiers::empty());
    let said = said.into_iter().map(|one| match one {
        UiMessage::Artwork(one) => one,
        one => panic!("{}", one.name()),
    });
    let said: Vec<Message> = said.collect();
    for one in &said {
        drop(update(state, one.clone()));
    }
    said
}

/// The control that holds the keyboard, and how large it is.
#[derive(Default)]
struct Holder(Option<(Option<Id>, Size)>);

impl Operation for Holder {
    fn traverse(&mut self, children: &mut dyn FnMut(&mut dyn Operation)) {
        children(self);
    }

    fn focusable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        control: &mut dyn Focusable,
    ) {
        if control.is_focused() {
            assert!(self.0.is_none(), "only one has it");
            self.0 = Some((id.cloned(), bounds.size()));
        }
    }
}

fn holder(stage: &mut Stage, state: &State) -> Option<(Option<Id>, Size)> {
    let mut holder = Holder::default();
    stage.with(window(state), |page, renderer, _| {
        page.operate(renderer, &mut holder);
    });
    holder.0
}

/// Every control that Tab reaches, in this order. All of it is in sight once
/// the keyboard is there.
fn reached(stage: &mut Stage, state: &State) -> Vec<Id> {
    let mut all = Vec::new();
    for _ in 0..40 {
        stage.operate(window(state), focus::next::<()>());
        let Some((id, size)) = holder(stage, state) else {
            return all;
        };
        let id = id.expect("a control with a name");
        if all.first() == Some(&id) {
            return all;
        }
        let seen = stage.find(window(state), id.clone());
        let whole = seen.is_some_and(|seen| {
            (seen.width - size.width).abs() < 1.0
                && (seen.height - size.height).abs() < 1.0
        });
        assert!(whole, "{id:?} is {size:?} large: {seen:?}");
        all.push(id);
    }
    panic!("Tab never comes back to the first: {all:?}");
}

#[tokio::test]
async fn tab_reaches_everything_and_brings_it_into_sight() {
    let mut state = searched().await;
    let mut all: Vec<Id> = [
        "artwork-Close",
        "artwork-Reset all to automatic",
        "artwork-Poster",
        "artwork-Backdrop",
        "artwork-Thumbnail",
        "artwork-zoom",
        "artwork-horizontal",
        "artwork-vertical",
        "artwork-Use automatic",
        "artwork-Use current image",
        "artwork-Upload image",
        "artwork-query",
    ]
    .map(Id::new)
    .into();
    all.extend((0..12).map(picture));
    // Two panes, two that scroll as one page, and one below the other.
    for (size, scale) in [
        (Size::new(1280.0, 800.0), 1.0),
        (Size::new(1280.0, 720.0), 1.5),
        (Size::new(700.0, 480.0), 1.5),
    ] {
        state.domains.ui.state.scaling_context.set_user_scale(scale);
        crate::domains::settings::update::refresh_scaled_runtime(&mut state);
        let mut stage = Stage::new(size.width, size.height);
        assert_eq!(reached(&mut stage, &state), all, "{size:?} at {scale}");
    }
}

#[tokio::test]
async fn the_editor_can_be_used_with_the_keyboard_alone() {
    let mut state = searched().await;
    let mut tour = Tour::new();
    tour.visit(&mut state, "Crop and position");
    tour.end();
}

#[tokio::test]
async fn a_picture_from_the_library_is_chosen_saved_and_taken_back() {
    let mut state = searched().await;
    let mut stage = Stage::new(1280.0, 800.0);
    assert_eq!(stage.find(view(&state), "Changed"), None);
    let said = press(&mut stage, &mut state, "artwork-Save artwork");
    assert!(said.is_empty(), "there is nothing to save: {said:?}");
    let said = press(&mut stage, &mut state, picture(7));
    assert!(matches!(said[..], [Message::Select(_)]), "{said:?}");
    assert!(stage.find(view(&state), "Changed").is_some());
    let said = press(&mut stage, &mut state, "artwork-Save artwork");
    assert!(matches!(said[..], [Message::Save]), "{said:?}");
    let said = press(&mut stage, &mut state, "artwork-Use current image");
    assert!(matches!(said[..], [Message::Current]), "{said:?}");
    assert_eq!(stage.find(view(&state), "Changed"), None);
}

/// The window gets the focus back after a file was chosen, fills the screen or
/// changes its size. A picture that is not saved yet outlives all of that.
#[tokio::test]
async fn only_leaving_the_page_closes_the_editor() {
    use crate::domains::ui::{
        shell_ui::UiShellMessage as Shell, update::update_ui,
        window_ui::WindowUiMessage,
    };
    let mut state = searched().await;
    let mut stage = Stage::new(1280.0, 800.0);
    press(&mut stage, &mut state, picture(7));
    let id = iced::window::Id::unique();
    let size = Size::new(1000.0, 700.0);
    let passing: [UiMessage; 5] = [
        Shell::MainWindowOpened(id).into(),
        Shell::MainWindowUnfocused.into(),
        Shell::MainWindowFocused.into(),
        Shell::ToggleFullscreen.into(),
        WindowUiMessage::MainWindowResized { id, size }.into(),
    ];
    for message in passing {
        let name = message.name();
        drop(update_ui(&mut state, message));
        assert!(!editor(&mut state).busy, "{name} closes the editor");
        assert!(stage.find(view(&state), "Changed").is_some(), "{name}");
    }
    stage.reset(size);
    assert!(stage.find(view(&state), "Changed").is_some());
    drop(update_ui(&mut state, Shell::NavigateBack.into()));
    assert!(editor(&mut state).busy, "the editor begins to close");
}

#[tokio::test]
async fn a_failed_search_is_only_repeated_when_that_can_help() {
    let mut state = searched().await;
    let mut stage = Stage::new(1280.0, 800.0);
    let search = &mut editor(&mut state).search;
    search.choices.clear();
    search.error = Some("The server did not answer.".into());
    let said = press(&mut stage, &mut state, "artwork-Retry search");
    assert!(matches!(said[..], [Message::RetrySearch]), "{said:?}");
    assert!(editor(&mut state).search.loading);
    let words = "a".repeat(257);
    drop(update(&mut state, Message::Query(words)));
    let why = stage.find(view(&state), "Use at most 256 characters.");
    assert!(why.is_some());
    assert_eq!(stage.find(view(&state), "Retry search"), None);
}

#[tokio::test]
async fn an_upload_that_is_repeated_keeps_the_keyboard() {
    let mut state = searched().await;
    let mut stage = Stage::new(1280.0, 800.0);
    let one = editor(&mut state);
    one.error = Some("The upload wasn’t confirmed. Try it again.".into());
    one.pending_upload = Some(image());
    stage.wait(window(&state), 16);
    stage.key(window(&state), Named::Tab, Modifiers::empty());
    let (id, _) = holder(&mut stage, &state).expect("a focused control");
    assert_eq!(id, Some(Id::new("artwork-Retry upload")));
    let said = stage.key(window(&state), Named::Enter, Modifiers::empty());
    assert!(
        matches!(
            said[..],
            [DomainMessage::Ui(UiMessage::Artwork(Message::RetryUpload))]
        ),
        "{said:?}"
    );
    drop(update(&mut state, Message::RetryUpload));
    assert!(editor(&mut state).busy);
    assert!(stage.find(window(&state), "Uploading…").is_some());
    assert!(stage.find(window(&state), "Retry upload").is_none());
    let again = stage.key(window(&state), Named::Enter, Modifiers::empty());
    assert!(again.is_empty(), "it is uploading already: {again:?}");
}

/// A picture from a file.
fn image() -> files::LocalImage {
    files::LocalImage {
        id: Uuid::new_v4(),
        bytes: Arc::new(Vec::new()),
        preview: Handle::from_rgba(1, 1, vec![0; 4]),
    }
}

#[tokio::test]
async fn only_the_way_on_is_open_while_something_waits_for_an_answer() {
    let mut state = searched().await;
    let mut stage = Stage::new(1280.0, 800.0);
    let ids = |ids: &[&'static str]| -> Vec<Id> {
        ids.iter().copied().map(Id::new).collect()
    };
    let one = editor(&mut state);
    one.unknown = true;
    one.command = Some(UpdateArtworkRequest {
        command_id: Uuid::new_v4(),
        expected_revision: one.base.revision,
        poster: None,
        backdrop: one.overrides[1].clone(),
        thumbnail: None,
    });
    assert_eq!(
        reached(&mut stage, &state),
        ids(&[
            "artwork-Check save and close",
            "artwork-Retry original save"
        ])
    );
    let one = editor(&mut state);
    (one.unknown, one.command) = (false, None);
    one.pending_upload = Some(image());
    let mut stage = Stage::new(1280.0, 800.0);
    assert_eq!(
        reached(&mut stage, &state),
        ids(&["alert-dismiss", "artwork-Retry upload"])
    );
    editor(&mut state).busy = true;
    let mut stage = Stage::new(1280.0, 800.0);
    assert_eq!(reached(&mut stage, &state), ids(&[]));
}
