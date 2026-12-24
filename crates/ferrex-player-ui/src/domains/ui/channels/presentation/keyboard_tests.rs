//! Actual Review widgets, root Tab admission and native overlay event routing.
use super::*;
use crate::{
    common::{focus::FocusMessage, input_focus, messages::DomainMessage},
    domains::ui::{messages::UiMessage, windows::WindowKind},
    infra::design_tokens::{ScalingContext, SizeProvider},
};
use futures::StreamExt;
use iced::{
    Event, Rectangle, Vector,
    advanced::{
        renderer::Headless,
        widget::{Id, Operation, operation},
    },
    keyboard::{Key, key::Named},
    mouse,
};
use iced_runtime::{UserInterface, user_interface::Cache};
use std::collections::HashMap;

#[derive(Clone)]
struct Region {
    bounds: Rectangle,
    translation: Vector,
}
struct Hit {
    id: Id,
    bounds: Rectangle,
    focused: bool,
    regions: Vec<Region>,
}
#[derive(Default)]
struct Targets {
    nodes: Vec<Hit>,
    actions: HashMap<Id, UiMessage>,
    path: Vec<Region>,
    pending: Option<Region>,
}
impl Operation for Targets {
    fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
        let pending = self.pending.take();
        if let Some(region) = pending.clone() {
            self.path.push(region);
        }
        f(self);
        if pending.is_some() {
            self.path.pop();
        }
    }
    fn scrollable(
        &mut self,
        _: Option<&Id>,
        bounds: Rectangle,
        _: Rectangle,
        translation: Vector,
        _: &mut dyn operation::Scrollable,
    ) {
        self.pending = Some(Region {
            bounds,
            translation,
        });
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        if let Some(id) = id {
            self.nodes.push(Hit {
                id: id.clone(),
                bounds,
                focused: state.is_focused(),
                regions: self.path.clone(),
            });
        }
    }
    fn custom(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        value: &mut dyn std::any::Any,
    ) {
        if let (Some(id), Some(action)) = (id, value.downcast_ref::<crate::domains::ui::widgets::keyboard_action::NativeAction<UiMessage>>()) {
            self.actions.insert(id.clone(), action.message.clone());
        }
    }
}
impl Targets {
    fn focused(&self) -> &Hit {
        self.nodes
            .iter()
            .find(|hit| hit.focused)
            .expect("a current enabled native target is focused")
    }
    fn visible(&self, hit: &Hit, size: Size) {
        let mut clip = Rectangle::with_size(size);
        let mut translation = Vector::ZERO;
        for region in &hit.regions {
            let bounds = Rectangle {
                x: region.bounds.x - translation.x,
                y: region.bounds.y - translation.y,
                ..region.bounds
            };
            clip = clip
                .intersection(&bounds)
                .expect("focus has a visible scroll viewport");
            translation += region.translation;
        }
        let bounds = Rectangle {
            x: hit.bounds.x - translation.x,
            y: hit.bounds.y - translation.y,
            ..hit.bounds
        };
        let visible = clip.intersection(&bounds).expect("focus is visible");
        assert!(
            (visible.width - bounds.width).abs() < 0.5
                && (visible.height - bounds.height).abs() < 0.5,
            "entire action/focus ring must be visible: {bounds:?} / {visible:?}"
        );
    }
}
struct Frame {
    state: State,
    renderer: iced::Renderer,
    cache: Cache,
    size: Size,
}
fn review_view(state: &State) -> Element<'_, DomainMessage> {
    let content: Element<'_, UiMessage> = iced::widget::column![
        crate::domains::ui::views::header::view_header(state),
        super::super::view(state)
    ]
    .height(Length::Fill)
    .into();
    container(content.map(DomainMessage::Ui))
        .id(input_focus::scope_id(
            state.windows.get(WindowKind::Main).unwrap(),
            state.focus.input_generation(),
        ))
        .into()
}
impl Frame {
    async fn new() -> Self {
        let mut state =
            crate::domains::ui::home_rows::runtime::layout::tests::fixture()
                .await;
        state.interface_mode = crate::state::InterfaceMode::Desktop;
        state.domains.ui.state.view = super::super::ViewState::Channels;
        crate::domains::library::startup::fixture_rich_ready(&mut state);
        state
            .windows
            .set(WindowKind::Main, iced::window::Id::unique());
        drop(super::super::personal_root::synchronize(&mut state));
        let library =
            state.content_access.as_ref().unwrap().permitted_library_ids[0];
        let media = ferrex_model::MediaID::Movie(ferrex_model::MovieID(
            uuid::Uuid::new_v4(),
        ));
        let request =
            ferrex_core::api::types::channels::ChannelPreviewRequest {
                title: "Keyboard Review".into(),
                library_id: library,
                additional_library_ids: vec![],
                source:
                    ferrex_core::api::types::channels::ChannelSource::Manual {
                        media_ids: vec![media],
                    },
                policy: Default::default(),
            };
        let s = &mut state.domains.ui.state.channels;
        s.personal_finite = true;
        s.available = true;
        s.draft = Some(super::super::ChannelDraft {
            item_libraries: Default::default(),
            editing: None,
            title: request.title.clone(),
            library_id: library,
            additional_library_ids: vec![],
            manual: true,
            items: vec![(media, "Current programme".into())],
            genre: String::new(),
            max_runtime: String::new(),
            filter_title: String::new(),
            policy: request.policy.clone(),
            original_source: None,
        });
        s.preview = Some(ChannelPreview {
            preview_id: uuid::Uuid::new_v4(),
            schema_version: 1,
            expires_at: i64::MAX,
            content_hash: "review-fixture".into(),
            request,
            entries: vec![ChannelEntry {
                occurrence_id: uuid::Uuid::new_v4(),
                media_id: media,
                title: "A programme row that can scroll".into(),
                duration_ms: Some(60_000),
                resume_position_ms: 0,
                source_media_id: media,
                locked: false,
            }],
            warnings: vec![],
            authoring_provenance: None,
            collection_source: None,
        });
        let renderer = <iced::Renderer as Headless>::new(
            Font::DEFAULT,
            iced::Pixels(16.0),
            None,
        )
        .await
        .unwrap();
        let mut frame = Self {
            state,
            renderer,
            cache: Cache::default(),
            size: Size::new(960.0, 540.0),
        };
        frame.resize(Size::new(960.0, 540.0), 2.0);
        frame
    }
    fn resize(&mut self, size: Size, scale: f32) {
        self.size = size;
        self.state.window_size = size;
        self.state.domains.ui.state.scaling_context =
            ScalingContext::new().with_user_scale(scale);
        self.state.domains.ui.state.size_provider =
            SizeProvider::new(self.state.domains.ui.state.scaling_context);
        input_focus::synchronize(&mut self.state);
    }
    fn operate(&mut self, op: &mut dyn Operation) {
        let mut ui = UserInterface::build(
            review_view(&self.state),
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        ui.operate(&self.renderer, op);
        self.cache = ui.into_cache();
    }
    fn targets(&mut self) -> Targets {
        let mut targets = Targets::default();
        self.operate(&mut targets);
        targets
    }
    async fn drain(&mut self, task: iced::Task<DomainMessage>) {
        let mut tasks = vec![task];
        let mut count = 0;
        while let Some(task) = tasks.pop() {
            if let Some(mut stream) = iced_runtime::task::into_stream(task) {
                while let Some(action) = stream.next().await {
                    count += 1;
                    assert!(count < 40, "bounded real focus/menu effects");
                    match action {
                        iced_runtime::Action::Widget(mut op) => loop {
                            self.operate(op.as_mut());
                            match op.finish() {
                                operation::Outcome::Chain(next) => op = next,
                                _ => break,
                            }
                        },
                        iced_runtime::Action::Output(message) => {
                            tasks.push(self.output(message))
                        }
                        other => panic!("unexpected effect {other:?}"),
                    }
                }
            }
        }
    }
    fn output(&mut self, message: DomainMessage) -> iced::Task<DomainMessage> {
        let task = match message {
            DomainMessage::ContentScoped { authority, message } => {
                if authority.is_current(&self.state) {
                    return self.output(*message);
                }
                return iced::Task::none();
            }
            DomainMessage::LibraryStartup(message) => {
                crate::domains::library::startup::update(
                    &mut self.state,
                    message,
                )
            }
            DomainMessage::Focus(message) => crate::update::update(
                &mut self.state,
                DomainMessage::Focus(message),
            ),
            DomainMessage::Ui(message) => {
                assert!(
                    !matches!(
                        message,
                        UiMessage::Channels(ChannelsMessage::Save)
                    ),
                    "this journey never submits Save"
                );
                crate::domains::ui::update::update_ui(&mut self.state, message)
                    .task
            }
            DomainMessage::NoOp => iced::Task::none(),
            other => panic!("unexpected output {other:?}"),
        };
        input_focus::synchronize(&mut self.state);
        task
    }
    async fn key(&mut self, key: Named, shift: bool) -> iced::event::Status {
        let mut event = iced_test::simulator::press_key(Key::Named(key), None);
        if let Event::Keyboard(iced::keyboard::Event::KeyPressed {
            modifiers,
            ..
        }) = &mut event
        {
            *modifiers = if shift {
                iced::keyboard::Modifiers::SHIFT
            } else {
                iced::keyboard::Modifiers::empty()
            };
        }
        let (status, messages) = {
            let mut ui = UserInterface::build(
                review_view(&self.state),
                self.size,
                std::mem::take(&mut self.cache),
                &mut self.renderer,
            );
            let mut messages = vec![];
            let (_, statuses) = ui.update(
                &[event],
                mouse::Cursor::Unavailable,
                &mut self.renderer,
                &mut iced_test::core::clipboard::Null,
                &mut messages,
            );
            self.cache = ui.into_cache();
            (statuses[0], messages)
        };
        for message in messages {
            let task = self.output(message);
            self.drain(task).await;
        }
        if key == Named::Tab && status == iced::event::Status::Ignored {
            let task =
                self.output(DomainMessage::Focus(FocusMessage::Traverse {
                    backwards: shift,
                }));
            self.drain(task).await;
        }
        status
    }
}

#[tokio::test]
async fn visible_collection_picker_retries_within_the_editor_and_can_restore_the_manual_order()
 {
    use super::super::lineup::collection::Message as Picker;
    use ferrex_core::api::types::collections::*;
    use ferrex_player_api::{
        services::api::ApiService, testing::TestApiService,
    };

    let mut frame = Frame::new().await;
    let owner = frame.state.content_access.as_ref().unwrap().account_id;
    let api = std::sync::Arc::new(TestApiService::new(
        frame.state.server_url.clone(),
    ));
    let source = api
        .list_collections(ListCollectionsRequest::default())
        .await
        .unwrap()
        .collections
        .pop()
        .unwrap();
    let owned = CollectionId::new();
    let shared = CollectionId::new();
    let public = CollectionId::new();
    for (id, account, visibility) in [
        (owned, Some(owner), CollectionVisibility::Private),
        (shared, None, CollectionVisibility::Shared),
        (public, None, CollectionVisibility::Public),
        (
            CollectionId::new(),
            Some(uuid::Uuid::new_v4()),
            CollectionVisibility::Private,
        ),
    ] {
        let mut summary = source.clone();
        summary.identity = CollectionIdentity::for_id(id);
        summary.owner = CollectionOwner {
            user_id: account,
            owner_type: CollectionOwnerType::User,
            ..Default::default()
        };
        summary.visibility = visibility;
        api.upsert_collection(
            CollectionDetail {
                summary,
                rule: None,
                items_preview: vec![],
                shelf_placements: vec![],
            },
            vec![],
        );
    }
    api.fail_next_collection_query("offline");
    let draft = frame.state.domains.ui.state.channels.draft.take();
    frame.state.api_service = api;
    crate::connection::testing::bind(&mut frame.state);
    crate::domains::library::startup::fixture_rich_ready(&mut frame.state);
    drop(super::super::personal_root::synchronize(&mut frame.state));
    let s = &mut frame.state.domains.ui.state.channels;
    s.available = true;
    s.draft = draft;
    s.draft_generation = uuid::Uuid::new_v4();
    s.personal_finite = true;
    s.collection_supported = true;
    s.preview = None;
    let original = s.draft.as_ref().unwrap().request().unwrap();
    frame.resize(Size::new(890., 600.), 1.);
    let actions = |frame: &mut Frame| {
        frame
            .targets()
            .actions
            .into_iter()
            .filter_map(|(id, action)| match action {
                UiMessage::Channels(ChannelsMessage::Collection(m)) => {
                    Some((id, m))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    for step in 0..4 {
        let available = actions(&mut frame);
        let (target, _) = available
            .iter()
            .find(|(_, action)| match (step, action) {
                (0, Picker::Begin(_))
                | (1, Picker::More(_))
                | (3, Picker::Undo(_)) => true,
                (2, Picker::Use(_, id)) => *id == shared,
                _ => false,
            })
            .unwrap_or_else(|| {
                panic!(
                    "missing collection action at step {step}: {available:?}"
                )
            });
        if step == 2 {
            let choices = available
                .iter()
                .filter_map(|(_, action)| {
                    if let Picker::Use(_, id) = action {
                        Some(*id)
                    } else {
                        None
                    }
                })
                .collect::<std::collections::HashSet<_>>();
            assert_eq!(
                choices,
                std::collections::HashSet::from([owned, shared, public])
            );
        } else if step == 3 {
            assert!(
                matches!(frame.state.domains.ui.state.channels.draft.as_ref().unwrap().request().unwrap().source,ferrex_core::api::types::channels::ChannelSource::Collection{collection_id} if collection_id==shared)
            );
        }
        frame.drain(input_focus::main(target.clone())).await;
        let nodes = frame.targets();
        assert_eq!(nodes.focused().id, *target);
        nodes.visible(nodes.focused(), frame.size);
        frame.key(Named::Enter, false).await;
    }
    let s = &frame.state.domains.ui.state.channels;
    assert_eq!(s.draft.as_ref().unwrap().request().unwrap(), original);
    assert!(s.preview.is_none() && s.save_attempt.is_none());
}

fn is_save(message: &UiMessage) -> bool {
    matches!(message, UiMessage::Channels(ChannelsMessage::Save))
}

#[tokio::test]
async fn a_verified_lineup_can_be_reviewed_during_catalogue_startup_but_not_after_access_is_lost()
 {
    use crate::domains::library::startup;
    let mut frame = Frame::new().await;
    startup::invalidate(&mut frame.state);
    assert!(!startup::poster_ready(&frame.state));
    assert!(finite_review_tab_active(&frame.state));
    frame.key(Named::Tab, false).await;
    let targets = frame.targets();
    let save = targets.focused();
    assert!(is_save(&targets.actions[&save.id]));
    targets.visible(save, frame.size);
    frame.state.content_access = None;
    assert!(!finite_review_tab_active(&frame.state));
    assert!(!frame.targets().actions.values().any(is_save));
}

#[tokio::test]
async fn short_saved_lineup_returns_focus_and_ignores_a_pick_from_an_older_revision()
 {
    use super::super::FiniteReviewMenuMessage as M;
    let mut frame = Frame::new().await;
    let s = &mut frame.state.domains.ui.state.channels;
    let id = uuid::Uuid::new_v4();
    s.draft = None;
    s.selected = Some(id);
    s.definitions.push(ChannelDefinition {
        id,
        revision: 1,
        schema_version: 1,
        archived: false,
        collection_source_state: None,
        preview: s.preview.take().unwrap(),
    });
    frame.drain(input_focus::main(REVIEW_ACTIONS)).await;
    assert_eq!(frame.targets().focused().id, Id::new(REVIEW_ACTIONS));
    frame.key(Named::Enter, false).await;
    let choices = frame.targets();
    choices.visible(choices.focused(), frame.size);
    assert!(matches!(&choices.actions[&choices.focused().id],
        UiMessage::Channels(ChannelsMessage::FiniteReviewMenu(M::Pick(_,pick)))
            if matches!(**pick,ChannelsMessage::Edit)
    ));
    frame.key(Named::Escape, false).await;
    assert_eq!(frame.targets().focused().id, Id::new(REVIEW_ACTIONS));
    frame.key(Named::Enter, false).await;
    let old = menu_scene(&frame.state).unwrap();
    frame.state.domains.ui.state.channels.definitions[0].revision += 1;
    let task = frame.output(DomainMessage::Ui(
        ChannelsMessage::FiniteReviewMenu(M::Pick(
            old,
            Box::new(ChannelsMessage::Edit),
        ))
        .into(),
    ));
    frame.drain(task).await;
    assert!(frame.state.domains.ui.state.channels.draft.is_none());
    frame.drain(input_focus::main(REVIEW_ACTIONS)).await;
    frame.key(Named::Enter, false).await;
    frame.key(Named::Enter, false).await;
    assert!(frame.state.domains.ui.state.channels.draft.is_some());
}

#[tokio::test]
async fn finite_review_native_tab_menu_and_disabled_actions_use_current_visible_targets()
 {
    let mut frame = Frame::new().await;
    let preview = frame
        .state
        .domains
        .ui
        .state
        .channels
        .preview
        .as_ref()
        .unwrap()
        .preview_id;
    frame.key(Named::Tab, false).await;
    let targets = frame.targets();
    let save = targets.focused();
    assert!(is_save(&targets.actions[&save.id]));
    targets.visible(save, frame.size);
    // Global tools remain reachable even though a fresh review starts
    // at its primary action.
    frame.key(Named::Tab, true).await;
    let header = frame.targets();
    let previous = header.focused();
    assert!(!matches!(
        header.actions[&previous.id],
        UiMessage::Channels(_)
    ));
    header.visible(previous, frame.size);
    frame.key(Named::Tab, false).await;
    assert_eq!(frame.targets().focused().id, save.id);
    frame.key(Named::Tab, false).await;
    let targets = frame.targets();
    assert_eq!(targets.focused().id, Id::new(REVIEW_ACTIONS));
    targets.visible(targets.focused(), frame.size);
    frame.key(Named::Tab, true).await;
    let targets = frame.targets();
    assert!(is_save(&targets.actions[&targets.focused().id]));
    targets.visible(targets.focused(), frame.size);
    frame.key(Named::Tab, false).await;
    frame.key(Named::Enter, false).await;
    assert!(
        frame
            .state
            .domains
            .ui
            .state
            .channels
            .finite_review_menu
            .is_some()
    );
    let targets = frame.targets();
    assert!(!targets.actions.values().any(is_save));
    let first = targets.focused().id.clone();
    targets.visible(targets.focused(), frame.size);
    assert_eq!(
        frame.key(Named::Tab, false).await,
        iced::event::Status::Captured
    );
    let targets = frame.targets();
    assert_ne!(targets.focused().id, first);
    targets.visible(targets.focused(), frame.size);
    assert_eq!(
        frame.key(Named::Tab, true).await,
        iced::event::Status::Captured
    );
    let targets = frame.targets();
    assert_eq!(targets.focused().id, first);
    assert_eq!(
        frame.key(Named::Escape, false).await,
        iced::event::Status::Captured
    );
    assert!(
        frame
            .state
            .domains
            .ui
            .state
            .channels
            .finite_review_menu
            .is_none()
    );
    assert_eq!(frame.targets().focused().id, Id::new(REVIEW_ACTIONS));
    // Current enablement also fences a queued menu choice; no hidden disabled action mounts.
    frame.key(Named::Enter, false).await;
    let scene = review_scene(&frame.state).unwrap();
    frame.state.domains.ui.state.channels.busy = true;
    let stale = frame.output(DomainMessage::Ui(
        ChannelsMessage::FiniteReviewMenu(
            super::super::FiniteReviewMenuMessage::Pick(
                scene,
                Box::new(ChannelsMessage::Cancel),
            ),
        )
        .into(),
    ));
    frame.drain(stale).await;
    assert!(frame.state.domains.ui.state.channels.draft.is_some());
    assert!(!frame.targets().actions.values().any(is_save));
    frame.state.domains.ui.state.channels.busy = false;
    frame.key(Named::Escape, false).await;
    frame.resize(Size::new(1440.0, 900.0), 1.0);
    let targets = frame.targets();
    assert_eq!(
        targets
            .actions
            .values()
            .filter(|m| matches!(
                m,
                UiMessage::Channels(
                    ChannelsMessage::Save
                        | ChannelsMessage::EditDraft
                        | ChannelsMessage::Preview
                        | ChannelsMessage::Cancel
                )
            ))
            .count(),
        4
    );
    assert_eq!(
        frame
            .state
            .domains
            .ui
            .state
            .channels
            .preview
            .as_ref()
            .unwrap()
            .preview_id,
        preview
    );
    assert!(frame.state.domains.ui.state.channels.save_attempt.is_none());
    let scene = review_scene(&frame.state).unwrap();
    // A Search child hides Review even while its immutable programme is retained.
    frame.state.domains.search.state.presentation =
        crate::domains::search::types::SearchPresentation::Overlay;
    assert!(!finite_review_tab_active(&frame.state));
    let task = frame.output(DomainMessage::Ui(
        ChannelsMessage::FiniteReviewMenu(
            super::super::FiniteReviewMenuMessage::Toggle(scene.clone()),
        )
        .into(),
    ));
    frame.drain(task).await;
    assert!(
        frame
            .state
            .domains
            .ui
            .state
            .channels
            .finite_review_menu
            .is_none()
    );
    frame.state.domains.search.state.presentation =
        crate::domains::search::types::SearchPresentation::Hidden;
    // All channels retains the finite draft/preview, but revokes its action scene.
    frame.state.domains.ui.state.channels.personal_io = None;
    frame.state.domains.ui.state.channels.personal_runtime = None;
    let task = frame
        .output(DomainMessage::Ui(ChannelsMessage::PersonalDirectory.into()));
    frame.drain(task).await;
    assert!(!finite_review_tab_active(&frame.state));
    assert!(
        frame
            .targets()
            .actions
            .values()
            .all(|message| !is_save(message))
    );
    for message in [
        super::super::FiniteReviewMenuMessage::Toggle(scene.clone()),
        super::super::FiniteReviewMenuMessage::Pick(
            scene.clone(),
            Box::new(ChannelsMessage::Cancel),
        ),
    ] {
        let task = frame.output(DomainMessage::Ui(
            ChannelsMessage::FiniteReviewMenu(message).into(),
        ));
        frame.drain(task).await;
    }
    assert!(
        frame
            .state
            .domains
            .ui
            .state
            .channels
            .finite_review_menu
            .is_none()
    );
    assert!(frame.state.domains.ui.state.channels.draft.is_some());
    assert_eq!(
        frame
            .state
            .domains
            .ui
            .state
            .channels
            .preview
            .as_ref()
            .unwrap()
            .preview_id,
        preview
    );
}
