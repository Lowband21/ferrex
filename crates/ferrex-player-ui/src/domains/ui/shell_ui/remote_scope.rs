//! Measured native focus and reveal for Search/Channels presentation leaves.
//! Domain actions stay on their existing KeyboardAction widgets.
use crate::{
    common::{
        focus::{
            FocusRect, SpatialDirection, SpatialFocusState, SpatialFocusable,
        },
        messages::DomainMessage,
    },
    domains::{
        search::{SearchMessage, keyboard::TenFootKeyboardDirection},
        ui::shell_ui::{
            UiShellMessage,
            tenfoot::{Message, RemotePoint},
        },
    },
    state::State,
};
use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, input_method, layout, overlay,
        renderer,
        widget::{Id, Operation, Tree, operation, tree},
    },
    keyboard::{self, Key, key::Named},
    mouse,
};

pub fn scope<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
    scene: String,
    preferred: Option<Id>,
    search: bool,
) -> Element<'a, DomainMessage> {
    Element::new(scope_widget(state, content, scene, preferred, search))
}
/// The remote controller has no content-admission dependency; its actions are
/// resolved solely by the live hub. Reuse measured native focus without domain reads.
pub fn controller_scope<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let mut scope = scope_widget(
        state,
        content,
        crate::remote::controller::scene(state).into(),
        Some(if crate::remote::party::is_open(state) {
            crate::remote::party::preferred_focus(state)
        } else if crate::remote::controller::queue_is_open(state) {
            Id::from("remote-queue-close")
        } else {
            Id::from("remote-close")
        }),
        false,
    );
    scope.modal = true;
    // Each modal owns Tab and its own focus target. A saved row from an
    // earlier visit must never preselect a confirmation or a different room.
    scope.local_traversal = true;
    // The invite keypad and host card sit side by side. Elsewhere each
    // controller page is a column of actions with a fixed header and footer.
    scope.panel_rows = scope.scene != "party-lobby"
        && !crate::remote::controller::queue_is_open(state);
    scope.saved = None;
    scope
        .card_ids
        .extend(crate::remote::controller::card_ids(state));
    scope.authority = None;
    scope.allow_header = false;
    scope.header = false;
    scope.reveal_on_layout = true;
    scope.reveal_on_reflow = true;
    scope.back =
        DomainMessage::Remote(crate::remote::controller::back_message(state));
    Element::new(scope)
}
pub fn controller_input(
    state: &State,
    action: crate::common::focus::SpatialAction,
) -> crate::common::messages::DomainUpdateResult {
    use crate::common::{focus::SpatialAction, messages::DomainUpdateResult};
    if action == SpatialAction::Back {
        return DomainUpdateResult::task(iced::Task::done(
            DomainMessage::Remote(crate::remote::controller::back_message(
                state,
            )),
        ));
    }
    if !matches!(action, SpatialAction::Move(_) | SpatialAction::Activate) {
        return DomainUpdateResult::task(iced::Task::none());
    }
    let Some(window) = state.windows.focused.or_else(|| {
        state
            .windows
            .get(crate::domains::ui::windows::WindowKind::Main)
    }) else {
        return DomainUpdateResult::task(iced::Task::none());
    };
    let task = iced::advanced::widget::operate(operation::scope(
        crate::common::input_focus::scope_id(
            window,
            state.focus.input_generation(),
        ),
        NativeOperation {
            id: Id::from(format!(
                "native-input:{}:{}",
                crate::remote::controller::scene(state),
                state.domains.ui.state.tenfoot_shell.controller_epoch.0,
            )),
            action,
            result: None,
        },
    ))
    .then(|outcome| {
        iced::Task::batch(outcome.messages.into_iter().map(iced::Task::done))
    });
    DomainUpdateResult::task(task)
}
/// The player recovery overlay uses the same measured actions on desktop and ten-foot.
/// Header/background focus is excluded; Back belongs to the channel owner.
pub fn player_recovery<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
    preferred: Id,
    back: DomainMessage,
) -> Element<'a, DomainMessage> {
    let mut native = scope_widget(
        state,
        content,
        crate::domains::ui::channels::recovery_scene(state),
        Some(preferred),
        false,
    );
    native.header = false;
    native.allow_header = false;
    native.modal = true;
    native.local_traversal = true;
    // Returning from a confirmation should never re-arm Skip on the next OK.
    native.saved = None;
    native.back = back;
    Element::new(native)
}
fn scope_widget<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
    scene: String,
    preferred: Option<Id>,
    search: bool,
) -> RemoteScope<'a> {
    let directory = state.interface_mode.is_tenfoot()
        && !state.domains.search.state.presentation.is_open()
        && matches!(
            state.domains.ui.state.view,
            crate::domains::ui::types::ViewState::Channels
        )
        && !state.domains.ui.state.channels.personal_finite
        && matches!(
            state.domains.ui.state.channels.personal.presentation.route,
            crate::domains::ui::channels::authoring::personal::model::Route::Directory
        );
    let content = if search {
        content.map(move |message| {
            super::search_keyboard::bind_native_message(state, message)
        })
    } else {
        content
    };
    RemoteScope {
        content,
        saved: state
            .domains
            .ui
            .state
            .tenfoot_shell
            .remote
            .get(&scene)
            .cloned(),
        scene,
        preferred,
        header: state.domains.ui.state.tenfoot_shell.header_focus.is_some()
            && (!search
                || (super::search_keyboard::child(state).is_none()
                    && !state.domains.search.state.tenfoot_keyboard.is_open()))
            && (!search
                || matches!(
                    state.domains.ui.state.view,
                    crate::domains::ui::types::ViewState::Search(_)
                )),
        allow_header: !search
            || (super::search_keyboard::child(state).is_none()
                && !state.domains.search.state.tenfoot_keyboard.is_open()
                && matches!(
                    state.domains.ui.state.view,
                    crate::domains::ui::types::ViewState::Search(_)
                )),
        keyboard: search
            && state.domains.search.state.tenfoot_keyboard.is_open()
            && !state.domains.ui.state.search_sessions.confirm_clear
            && !matches!(
                state.domains.ui.state.view,
                crate::domains::ui::types::ViewState::Search(
                    crate::domains::ui::search_sessions::Route::History
                )
            ),
        keyboard_token: search
            .then(|| super::search_keyboard::token(state))
            .flatten(),
        keyboard_model: search
            .then(|| state.domains.search.state.tenfoot_keyboard.clone()),
        keyboard_keys_focused: search
            && super::search_keyboard::keys_focused(state),
        keyboard_openers: if search {
            super::search_keyboard::Field::ALL
                .into_iter()
                .filter_map(|field| {
                    super::search_keyboard::capture(state, field)
                        .map(|token| (field.id(), token))
                })
                .collect()
        } else {
            Default::default()
        },
        active_owner: if search {
            super::search_keyboard::child(state).map(|field| {
                Id::from(
                    if field == super::search_keyboard::Field::FailedPrompt {
                        "exploration-failed-editor"
                    } else {
                        "exploration-inspector"
                    },
                )
            })
        } else {
            None
        },
        search,
        card_ids: if search {
            (0..state.domains.search.state.results.len())
                .map(|index| Id::from(format!("search-result:{index}")))
                .chain(
                    state
                        .domains
                        .ui
                        .state
                        .exploration
                        .displayed_considered_results()
                        .iter()
                        .map(|(id, _)| {
                            Id::from(format!("considered-candidate:{id}"))
                        }),
                )
                .collect()
        } else {
            Default::default()
        },
        reveal_on_layout: search || directory,
        reveal_on_reflow: directory,
        epoch: state.domains.ui.state.tenfoot_shell.controller_epoch.0,
        session: search
            .then_some(state.domains.ui.state.search_sessions.active),
        local_traversal: false,
        panel_rows: false,
        modal: search && state.domains.ui.state.search_sessions.confirm_clear,
        back: if search && state.domains.ui.state.search_sessions.confirm_clear
        {
            DomainMessage::Ui(
                crate::domains::ui::messages::UiMessage::SearchSession(
                    crate::domains::ui::search_sessions::Message::CancelClear,
                ),
            )
        } else if search
            && state
                .domains
                .ui
                .state
                .exploration
                .journal
                .as_ref()
                .is_some_and(|journal| journal.save.is_some())
        {
            crate::domains::ui::exploration::message(
                crate::domains::ui::exploration::Message::CloseSave,
            )
        } else if search
            && state
                .domains
                .ui
                .state
                .exploration
                .journal
                .as_ref()
                .is_some_and(|journal| journal.draft.is_some())
        {
            crate::domains::ui::exploration::message(
                crate::domains::ui::exploration::Message::CloseRefine,
            )
        } else if search
            && super::search_keyboard::child(state)
                == Some(super::search_keyboard::Field::FailedPrompt)
        {
            crate::domains::ui::exploration::message(
                crate::domains::ui::exploration::Message::CancelFailedEdit,
            )
        } else {
            DomainMessage::Ui(
                crate::domains::ui::messages::UiMessage::SearchSession(
                    crate::domains::ui::search_sessions::Message::Back,
                ),
            )
        },
        authority: crate::common::messages::ContentTaskAuthority::capture(
            state,
        ),
        detail: None,
        detail_binding: None,
    }
}
#[derive(Clone, Copy)]
struct DetailControls {
    media: ferrex_core::player_prelude::MediaID,
    allowed: bool,
    active: bool,
}
#[derive(Clone)]
struct DetailBinding {
    window: iced::window::Id,
    generation: u64,
    epoch: uuid::Uuid,
    scene: String,
    authority: crate::common::messages::ContentTaskAuthority,
    media: ferrex_core::player_prelude::MediaID,
    require_active: bool,
}
impl DetailBinding {
    fn message(&self, message: DomainMessage) -> DomainMessage {
        let reveal = match &message {
            DomainMessage::Ui(
                crate::domains::ui::messages::UiMessage::Shell(
                    UiShellMessage::TenFoot(Message::RememberRemote {
                        point,
                        ..
                    }),
                ),
            ) => point.focus.clone(),
            _ => None,
        };
        DomainMessage::Ui(
            UiShellMessage::TenFoot(Message::NativeInputApplied {
                window: self.window,
                generation: self.generation,
                epoch: self.epoch,
                scene: self.scene.clone(),
                authority: self.authority.clone(),
                outcome: NativeOutcome {
                    messages: vec![message],
                    detail: Some((self.media, self.require_active)),
                    reveal,
                },
            })
            .into(),
        )
    }
}
fn detail_message(
    message: crate::domains::ui::views::tenfoot::detail::TenFootDetailMessage,
) -> DomainMessage {
    DomainMessage::Ui(crate::domains::ui::messages::UiMessage::TenFootDetail(
        message,
    ))
}
pub(crate) fn detail_scene_key(
    state: &State,
    media: ferrex_core::player_prelude::MediaID,
) -> String {
    format!(
        "detail-controls:{media:?}:{}",
        state.domains.ui.state.channels.epoch
    )
}
fn detail_scene(
    state: &State,
) -> Option<(ferrex_core::player_prelude::MediaID, String)> {
    if !state.interface_mode.is_tenfoot() {
        return None;
    }
    let media = super::tenfoot::current_detail_context(state)?;
    if crate::domains::ui::views::tenfoot::detail::channel_controls_target(
        state,
    ) != Some(media)
    {
        return None;
    }
    let authority =
        crate::common::messages::ContentTaskAuthority::capture(state)?;
    let channels = &state.domains.ui.state.channels;
    let bound = channels.personal.authority.as_ref()?;
    if bound.epoch != channels.epoch
        || bound.account_id != authority.account_id
        || bound.server != authority.server_url
        || bound.api_identity
            != std::sync::Arc::as_ptr(&state.api_service) as *const () as usize
    {
        return None;
    }
    Some((media, detail_scene_key(state, media)))
}

/// Measured native child region inside Library's existing Detail focus graph.
/// Context, actions and caller remain owned by their original feature/leaf.
pub fn detail_controls<'a>(
    state: &'a State,
    media: ferrex_core::player_prelude::MediaID,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let current = detail_scene(state).filter(|(target, _)| *target == media);
    let allowed = current.is_some();
    let scene = current
        .map(|(_, scene)| scene)
        .unwrap_or_else(|| format!("inactive-detail-controls:{media:?}"));
    let binding = state
        .windows
        .get(crate::domains::ui::windows::WindowKind::Main)
        .zip(crate::common::messages::ContentTaskAuthority::capture(
            state,
        ))
        .filter(|_| allowed)
        .map(|(window, authority)| DetailBinding {
            window,
            generation: state.focus.input_generation(),
            epoch: state.domains.ui.state.tenfoot_shell.controller_epoch.0,
            scene: scene.clone(),
            authority,
            media,
            require_active: crate::domains::ui::views::tenfoot::detail::channel_controls_active(state, media),
        });
    let content = if let Some(binding) = binding.clone() {
        content.map(move |message| {
            // Only an actual feature action claims Library's semantic region
            // and caller. Geometry/RememberRemote/native envelopes do not.
            let message = detail_message(
                crate::domains::ui::views::tenfoot::detail::TenFootDetailMessage::ChannelCommand {
                    media,
                    message: Box::new(message),
                },
            );
            binding.message(message)
        })
    } else {
        content
    };
    let mut native = scope_widget(state, content, scene, None, false);
    native.header = false;
    native.allow_header = false;
    native.detail = Some(DetailControls {
        media,
        allowed,
        active: allowed && crate::domains::ui::views::tenfoot::detail::channel_controls_active(state, media),
    });
    native.detail_binding = binding;
    Element::new(native)
}
struct RemoteScope<'a> {
    content: Element<'a, DomainMessage>,
    scene: String,
    epoch: uuid::Uuid,
    saved: Option<RemotePoint>,
    preferred: Option<Id>,
    header: bool,
    allow_header: bool,
    keyboard: bool,
    keyboard_token: Option<super::search_keyboard::Token>,
    keyboard_model:
        Option<crate::domains::search::keyboard::TenFootKeyboardState>,
    keyboard_keys_focused: bool,
    keyboard_openers:
        std::collections::HashMap<Id, super::search_keyboard::Token>,
    active_owner: Option<Id>,
    search: bool,
    card_ids: std::collections::HashSet<Id>,
    // Directory reflow must reveal its retained opener just as Search does.
    // Other channel boards, admin and settings retain their existing behavior.
    reveal_on_layout: bool,
    reveal_on_reflow: bool,
    session: Option<uuid::Uuid>,
    modal: bool,
    local_traversal: bool,
    panel_rows: bool,
    back: DomainMessage,
    authority: Option<crate::common::messages::ContentTaskAuthority>,
    detail: Option<DetailControls>,
    detail_binding: Option<DetailBinding>,
}
#[derive(Default)]
struct Local {
    scene: String,
    focus: SpatialFocusState<Id>,
    panel_rows: Vec<Vec<(Id, f32)>>,
    composing: bool,
    restore: bool,
    last_move: Option<std::time::Instant>,
    last_point: Option<RemotePoint>,
    last_detail_bounds: Option<Rectangle>,
    viewport: Option<Size>,
    last_reveal_bounds: Option<Rectangle>,
    keyboard_model:
        Option<crate::domains::search::keyboard::TenFootKeyboardState>,
}
impl Local {
    fn move_focus(&mut self, direction: SpatialDirection) {
        let Some(current) = self.focus.focused() else {
            self.focus.move_focus(direction);
            return;
        };
        let Some((row, index)) =
            self.panel_rows
                .iter()
                .enumerate()
                .find_map(|(row, actions)| {
                    actions
                        .iter()
                        .position(|(id, _)| id == current)
                        .map(|i| (row, i))
                })
        else {
            self.focus.move_focus(direction);
            return;
        };
        let actions = &self.panel_rows[row];
        let x = actions[index].1;
        let nearest = |actions: &[(Id, f32)]| {
            actions
                .iter()
                .min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs()))
                .map(|(id, _)| id.clone())
        };
        let next = match direction {
            SpatialDirection::Up => row
                .checked_sub(1)
                .and_then(|i| nearest(&self.panel_rows[i])),
            SpatialDirection::Down => self
                .panel_rows
                .get(row + 1)
                .and_then(|actions| nearest(actions)),
            SpatialDirection::Left => {
                index.checked_sub(1).map(|i| actions[i].0.clone())
            }
            SpatialDirection::Right => {
                actions.get(index + 1).map(|a| a.0.clone())
            }
        };
        if let Some(id) = next {
            self.focus.focus(id);
        }
    }
}
#[derive(Clone)]
struct Region {
    id: Option<Id>,
    bounds: Rectangle,
    content: Rectangle,
    translation: Vector,
}
#[derive(Clone)]
struct HitArea {
    bounds: Rectangle,
    regions: Vec<Region>,
}
fn clipped_bounds(
    bounds: Rectangle,
    regions: &[Region],
    viewport: Rectangle,
) -> Option<Rectangle> {
    let shifted = |bounds: Rectangle, translation: Vector| Rectangle {
        x: bounds.x - translation.x,
        y: bounds.y - translation.y,
        ..bounds
    };
    let mut clip = viewport;
    let mut translation = Vector::ZERO;
    for region in regions {
        clip = clip.intersection(&shifted(region.bounds, translation))?;
        translation += region.translation;
    }
    clip.intersection(&shifted(bounds, translation))
}
impl HitArea {
    fn contains(&self, position: iced::Point, viewport: Rectangle) -> bool {
        clipped_bounds(self.bounds, &self.regions, viewport)
            .is_some_and(|bounds| bounds.contains(position))
    }
}
struct Node {
    id: Id,
    bounds: Rectangle,
    focused: bool,
    regions: Vec<Region>,
    owners: Vec<Id>,
    card: Option<HitArea>,
}
impl Node {
    fn contains(&self, position: iced::Point, viewport: Rectangle) -> bool {
        clipped_bounds(self.bounds, &self.regions, viewport)
            .is_some_and(|bounds| bounds.contains(position))
    }
}
#[derive(Default)]
struct Measure {
    nodes: Vec<Node>,
    regions: Vec<Region>,
    pending: Option<Region>,
    ancestors: Vec<Region>,
    inputs: std::collections::HashSet<Id>,
    pending_owner: Option<Id>,
    owners: Vec<Id>,
    containers: std::collections::HashMap<Id, HitArea>,
    actions: std::collections::HashMap<Id, DomainMessage>,
    card_ids: std::collections::HashSet<Id>,
}
impl Operation for Measure {
    fn custom(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        state: &mut dyn std::any::Any,
    ) {
        use crate::domains::ui::widgets::keyboard_action::NativeAction;
        // A mapped personal form exposes its native actions before Iced
        // applies Element::map. Resolve its typed message just as a click does.
        use crate::domains::ui::channels::{
            ChannelsMessage, authoring::personal,
        };
        let message = state.downcast_ref::<NativeAction<DomainMessage>>().map(|a| a.message.clone())
            .or_else(|| state.downcast_ref::<NativeAction<crate::domains::ui::messages::UiMessage>>().map(|a| DomainMessage::Ui(a.message.clone())))
            .or_else(|| state.downcast_ref::<NativeAction<personal::Message>>()
                .map(|a| DomainMessage::Ui(ChannelsMessage::Personal(a.message.clone()).into())));
        if let (Some(id), Some(message)) = (id, message) {
            self.actions.insert(id.clone(), message);
        }
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        self.pending_owner = id.cloned();
        if let Some(id) = id {
            self.containers.insert(
                id.clone(),
                HitArea {
                    bounds,
                    regions: self.ancestors.clone(),
                },
            );
        }
    }
    fn text_input(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        _: &mut dyn operation::TextInput,
    ) {
        if let Some(id) = id {
            self.inputs.insert(id.clone());
        }
    }
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        let owner = self.pending_owner.take();
        if let Some(owner) = &owner {
            self.owners.push(owner.clone());
        }
        let nested = self.pending.take();
        if let Some(region) = &nested {
            self.ancestors.push(region.clone());
        }
        operate(self);
        if nested.is_some() {
            self.ancestors.pop();
        }
        if owner.is_some() {
            self.owners.pop();
        }
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        if let Some(id) = id {
            self.nodes.push(Node {
                id: id.clone(),
                bounds,
                focused: state.is_focused(),
                regions: self.ancestors.clone(),
                owners: self.owners.clone(),
                card: self
                    .owners
                    .iter()
                    .rev()
                    .find(|owner| self.card_ids.contains(*owner))
                    .and_then(|owner| self.containers.get(owner))
                    .cloned(),
            });
        }
    }
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        _: &mut dyn operation::Scrollable,
    ) {
        let region = Region {
            id: id.cloned(),
            bounds,
            content,
            translation,
        };
        self.regions.push(region.clone());
        self.pending = Some(region);
    }
}
struct SetFocus {
    id: Id,
}
#[derive(Debug, Clone)]
pub struct NativeOutcome {
    pub messages: Vec<DomainMessage>,
    /// A measured Detail operation belongs to its current semantic region.
    pub detail: Option<(ferrex_core::player_prelude::MediaID, bool)>,
    /// Actual selected child ID; the root measures the outer Detail viewport.
    pub reveal: Option<Id>,
}
struct NativeRequest {
    action: Option<crate::common::focus::SpatialAction>,
}
struct NativeOperation {
    id: Id,
    action: crate::common::focus::SpatialAction,
    result: Option<NativeOutcome>,
}
// Native operations and the rendered scope must agree, including on the
// confirmation and the guide keyboard. Text never belongs in a scene ID.
fn channel_scene(
    personal: &crate::domains::ui::channels::authoring::personal::PersonalState,
) -> String {
    let base = format!("channels:{:?}", personal.presentation.route);
    if let Some(input)=personal.keypad() {
        format!("{base}:input:{}",input.id)
    } else if let Some((id,generation))=personal.discard {
        format!("{base}:discard:{id:?}:{generation}")
    } else if personal.episodes.is_some() {
        format!("{base}:episodes")
    } else if personal.guide.finding.is_some() {
        format!("{base}:find")
    } else if let Some((id,_))=&personal.guide.follow_choice {
        format!("{base}:follow:{id}")
    } else if let Some(pending) = personal.guide.confirm {
        format!("{base}:confirm:{}", pending.id)
    } else if personal.channels.is_empty() && matches!(personal.presentation.route,crate::domains::ui::channels::authoring::personal::model::Route::Directory) {
        format!("{base}:empty")
    } else if personal.guide.creating {
        format!("{base}:create")
    } else {
        base
    }
}
pub fn visibility(state: &State) -> Option<Element<'_, DomainMessage>> {
    use crate::domains::ui::sharing;
    let scene = sharing::remote_scene(state)?;
    let content = sharing::editor_view(state)?.map(DomainMessage::Ui);
    let mut native = scope_widget(
        state,
        content,
        scene,
        Some(Id::from("sharing-Close")),
        false,
    );
    native.header = false;
    native.allow_header = false;
    native.modal = true;
    native.local_traversal = true;
    native.back = DomainMessage::Ui(sharing::Message::Close.into());
    native.reveal_on_layout = true;
    native.reveal_on_reflow = true;
    Some(Element::new(native))
}

pub fn current_scene(state: &State) -> Option<String> {
    if let Some(scene) = crate::domains::ui::sharing::remote_scene(state) {
        return Some(scene);
    }
    if crate::domains::ui::channels::player_recovery_visible(state) {
        return Some(crate::domains::ui::channels::recovery_scene(state));
    }

    if crate::domains::ui::collections::authoring::browse_save_visible(state) {
        return crate::domains::ui::collections::collections_tab(state)
            .and_then(|t| t.browse_save.as_ref())
            .map(|d| format!("browse-save:{}", d.generation));
    }
    if state.domains.search.state.presentation.is_open() {
        return Some(search_parameters(state).0);
    }
    if let Some((_, scene)) = detail_scene(state) {
        return Some(scene);
    }
    if !matches!(
        state.domains.ui.state.view,
        crate::domains::ui::types::ViewState::Channels
    ) {
        return None;
    }
    if let Some((scene, _, _)) =
        crate::domains::ui::artwork::remote::scope(state)
    {
        return Some(scene);
    }
    let channels = &state.domains.ui.state.channels;
    Some(if channels.personal_finite {
        finite_channel_scene(channels)
    } else {
        channel_scene(&channels.personal)
    })
}
pub fn input(
    state: &State,
    action: crate::common::focus::SpatialAction,
) -> Option<crate::common::messages::DomainUpdateResult> {
    if !matches!(
        action,
        crate::common::focus::SpatialAction::Move(_)
            | crate::common::focus::SpatialAction::Activate
    ) && !(crate::domains::ui::channels::player_recovery_visible(state)
        && action == crate::common::focus::SpatialAction::Back)
    {
        return None;
    }
    let scene = current_scene(state)?;
    if let Some((media, _)) = detail_scene(state)
        && !crate::domains::ui::views::tenfoot::detail::channel_controls_active(
            state, media,
        )
    {
        return None;
    }
    let window = state
        .windows
        .get(crate::domains::ui::windows::WindowKind::Main)?;
    let generation = state.focus.input_generation();
    let authority =
        crate::common::messages::ContentTaskAuthority::capture(state)?;
    let epoch = state.domains.ui.state.tenfoot_shell.controller_epoch.0;
    let id = Id::from(format!("native-input:{scene}:{epoch}"));
    Some(crate::common::messages::DomainUpdateResult::task(
        iced::advanced::widget::operate(operation::scope(
            crate::common::input_focus::scope_id(window, generation),
            NativeOperation {
                id,
                action,
                result: None,
            },
        ))
        .map(move |outcome| {
            DomainMessage::Ui(
                UiShellMessage::TenFoot(Message::NativeInputApplied {
                    window,
                    generation,
                    epoch,
                    scene: scene.clone(),
                    authority: authority.clone(),
                    outcome,
                })
                .into(),
            )
        }),
    ))
}
#[derive(Default)]
struct FocusedAction {
    message: Option<DomainMessage>,
}
impl Operation<NativeOutcome> for FocusedAction {
    fn traverse(
        &mut self,
        operate: &mut dyn FnMut(&mut dyn Operation<NativeOutcome>),
    ) {
        operate(self);
    }
    fn custom(
        &mut self,
        _: Option<&Id>,
        _: Rectangle,
        state: &mut dyn std::any::Any,
    ) {
        use crate::domains::ui::{
            messages::UiMessage, widgets::keyboard_action::NativeAction,
        };
        if let Some(action) =
            state.downcast_ref::<NativeAction<DomainMessage>>()
            && action.focused
        {
            self.message = Some(action.message.clone());
        }
        if let Some(action) = state.downcast_ref::<NativeAction<UiMessage>>()
            && action.focused
        {
            self.message = Some(DomainMessage::Ui(action.message.clone()));
        }
    }
    fn finish(&self) -> operation::Outcome<NativeOutcome> {
        self.message
            .clone()
            .map_or(operation::Outcome::None, |message| {
                operation::Outcome::Some(NativeOutcome {
                    messages: vec![message],
                    detail: None,
                    reveal: None,
                })
            })
    }
}

/// Browse naming already owns its text and enabled native buttons. Controller
/// traversal uses that exact modal graph; activation reads its current button.
pub fn browse_save_input(
    state: &mut State,
    action: crate::common::focus::SpatialAction,
) -> Option<crate::common::messages::DomainUpdateResult> {
    use crate::common::{
        focus::{SpatialAction, SpatialDirection},
        messages::DomainUpdateResult,
    };
    use crate::domains::ui::{
        collections::{self, CollectionsMessage},
        windows::WindowKind,
    };
    if !collections::authoring::browse_save_visible(state) {
        return None;
    }
    if action == SpatialAction::Back {
        return Some(collections::authoring::update_browse(
            state,
            CollectionsMessage::CancelBrowseSave,
        ));
    }
    let Some(window) = state.windows.get(WindowKind::Main) else {
        return Some(DomainUpdateResult::task(iced::Task::none()));
    };
    let generation = state.focus.input_generation();
    let content_id = Id::from("collection-browse-modal-content");
    let scope = crate::common::input_focus::scope_id(window, generation);
    let task = match action {
        SpatialAction::Move(direction) => {
            let traversal: Box<dyn Operation> = if matches!(
                direction,
                SpatialDirection::Up | SpatialDirection::Left
            ) {
                Box::new(operation::focusable::focus_previous())
            } else {
                Box::new(operation::focusable::focus_next())
            };
            iced::advanced::widget::operate(operation::scope(
                scope,
                operation::scope(content_id, traversal),
            ))
            .map(|()| DomainMessage::NoOp)
        }
        SpatialAction::Activate => {
            let Some(authority) =
                crate::common::messages::ContentTaskAuthority::capture(state)
                    .filter(|a| a.is_current(state))
            else {
                return Some(DomainUpdateResult::task(iced::Task::none()));
            };
            let scene =
                current_scene(state).expect("visible naming modal has a scene");
            let epoch = state.domains.ui.state.tenfoot_shell.controller_epoch.0;
            iced::advanced::widget::operate(operation::scope(
                scope,
                operation::scope(content_id, FocusedAction::default()),
            ))
            .map(move |outcome| {
                DomainMessage::Ui(
                    UiShellMessage::TenFoot(Message::NativeInputApplied {
                        window,
                        generation,
                        epoch,
                        scene: scene.clone(),
                        authority: authority.clone(),
                        outcome,
                    })
                    .into(),
                )
            })
        }
        _ => iced::Task::none(),
    };
    Some(DomainUpdateResult::task(task))
}

impl Operation<NativeOutcome> for NativeOperation {
    fn traverse(
        &mut self,
        operate: &mut dyn FnMut(&mut dyn Operation<NativeOutcome>),
    ) {
        operate(self);
    }
    fn custom(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        state: &mut dyn std::any::Any,
    ) {
        if id != Some(&self.id) {
            return;
        }
        if let Some(request) = state.downcast_mut::<NativeRequest>() {
            request.action = Some(self.action);
        }
        if let Some(outcome) = state.downcast_ref::<NativeOutcome>() {
            self.result = Some(outcome.clone());
        }
    }
    fn finish(&self) -> operation::Outcome<NativeOutcome> {
        self.result
            .clone()
            .map_or(operation::Outcome::None, operation::Outcome::Some)
    }
}
impl Operation for SetFocus {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        if id == Some(&self.id) {
            if !state.is_focused() {
                state.focus();
            }
        } else if state.is_focused() {
            state.unfocus();
        }
    }
}
impl RemoteScope<'_> {
    fn detail_boundary(
        &self,
        direction: SpatialDirection,
    ) -> Option<DomainMessage> {
        let detail = self
            .detail
            .filter(|detail| detail.allowed && detail.active)?;
        matches!(direction, SpatialDirection::Up | SpatialDirection::Down).then(|| {
            detail_message(crate::domains::ui::views::tenfoot::detail::TenFootDetailMessage::LeaveChannelControls {
                media: detail.media,
                direction,
            })
        })
    }
    fn bind_detail_outcome(&self, message: DomainMessage) -> DomainMessage {
        // Both keyboard/pointer messages use the same original root admission
        // as controller operations; a cached tree grants no current action.
        if let Some(binding) = &self.detail_binding {
            binding.message(message)
        } else {
            message
        }
    }
    fn publish_point(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        shell: &mut Shell<'_, DomainMessage>,
    ) {
        let measure = self.measure(tree, layout, renderer);
        let focused = measure
            .nodes
            .iter()
            .find(|node| node.focused)
            .map(|node| node.id.clone());
        if let Some(id) = focused.as_ref() {
            tree.state.downcast_mut::<Local>().focus.focus(id.clone());
        }
        let point = RemotePoint {
            focus: focused,
            offsets: measure
                .regions
                .iter()
                .filter_map(|region| {
                    Some((
                        region.id.clone()?,
                        iced::widget::scrollable::AbsoluteOffset {
                            x: region.translation.x,
                            y: region.translation.y,
                        },
                    ))
                })
                .collect(),
        };
        let local = tree.state.downcast_mut::<Local>();
        if self.detail.is_some_and(|detail| detail.active)
            && local.last_detail_bounds != Some(layout.bounds())
        {
            // A changed actual native band layout needs fresh outer reveal.
            // Retain the same native focus point; no estimated scroll geometry.
            local.last_detail_bounds = Some(layout.bounds());
            local.last_point = None;
        }
        if local.last_point.as_ref() != Some(&point) {
            local.last_point = Some(point.clone());
            shell.publish(
                self.bind_detail_outcome(DomainMessage::Ui(
                    UiShellMessage::TenFoot(Message::RememberRemote {
                        scene: self.scene.clone(),
                        point,
                        authority: self.authority.clone(),
                    })
                    .into(),
                )),
            );
        }
    }
    fn move_keyboard(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        direction: TenFootKeyboardDirection,
    ) {
        let Some(model) =
            tree.state.downcast_mut::<Local>().keyboard_model.as_mut()
        else {
            return;
        };
        model.move_focus(direction);
        let focus = model.focus();
        let id = crate::domains::ui::views::tenfoot::search::keyboard::key_id(
            focus.row,
            focus.column,
        );
        self.focus(tree, layout, renderer, id.clone());
        tree.state.downcast_mut::<Local>().focus.focus(id.clone());
        let measured = self.measure(tree, layout, renderer);
        if let Some(node) = measured.nodes.iter().find(|node| node.id == id) {
            self.reveal(tree, layout, renderer, node);
        }
    }
    fn native_action(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        action: crate::common::focus::SpatialAction,
    ) -> NativeOutcome {
        use crate::common::focus::{SpatialAction, SpatialDirection};
        let mut messages = vec![];
        if tree.state.downcast_ref::<Local>().composing {
            return NativeOutcome {
                messages,
                detail: self.detail.map(|d| (d.media, d.active)),
                reveal: None,
            };
        }
        match action {
            SpatialAction::Move(direction) if self.keyboard => {
                let direction = match direction {
                    SpatialDirection::Up => TenFootKeyboardDirection::Up,
                    SpatialDirection::Down => TenFootKeyboardDirection::Down,
                    SpatialDirection::Left => TenFootKeyboardDirection::Left,
                    SpatialDirection::Right => TenFootKeyboardDirection::Right,
                };
                self.move_keyboard(tree, layout, renderer, direction);
                messages.push(
                    self.keyboard_token
                        .as_ref()
                        .map(|token| {
                            super::search_keyboard::message(
                                super::search_keyboard::Message::Move(
                                    token.clone(),
                                    direction,
                                ),
                            )
                        })
                        .unwrap_or_else(|| {
                            crate::domains::ui::search_sessions::bind(
                                self.session
                                    .expect("search keyboard has a session"),
                                DomainMessage::Search(
                                    SearchMessage::TenFootKeyboardMove(
                                        direction,
                                    ),
                                ),
                            )
                        }),
                );
            }
            SpatialAction::Move(direction) => {
                let local = tree.state.downcast_mut::<Local>();
                let before = local.focus.focused().cloned();
                local.move_focus(direction);
                let next = local.focus.focused().cloned();
                if (before == next || next.is_none())
                    && let Some(message) = self.detail_boundary(direction)
                {
                    messages.push(message);
                } else if before == next
                    && direction == SpatialDirection::Left
                    && self.allow_header
                    && !self.modal
                {
                    messages.push(DomainMessage::Ui(
                        UiShellMessage::TenFoot(Message::FocusHeader).into(),
                    ));
                } else if let Some(id) = next {
                    self.focus(tree, layout, renderer, id.clone());
                    let measured = self.measure(tree, layout, renderer);
                    if let Some(node) =
                        measured.nodes.iter().find(|node| node.id == id)
                    {
                        self.reveal(tree, layout, renderer, node);
                    }
                }
            }
            SpatialAction::Activate => {
                let measured = self.measure(tree, layout, renderer);
                if let Some(id) =
                    tree.state.downcast_ref::<Local>().focus.focused()
                {
                    if let Some(binding) = self.keyboard_openers.get(id) {
                        messages.push(super::search_keyboard::message(
                            super::search_keyboard::Message::Open(
                                binding.clone(),
                            ),
                        ));
                    } else if let Some(message) = measured.actions.get(id) {
                        let message = if let Some(token) = &self.keyboard_token
                            && let DomainMessage::Search(
                                SearchMessage::TenFootKeyboardPress(key),
                            ) = message
                        {
                            super::search_keyboard::message(
                                super::search_keyboard::Message::Key(
                                    token.clone(),
                                    *key,
                                ),
                            )
                        } else {
                            message.clone()
                        };
                        messages.push(
                            self.session
                                .map(|session| {
                                    crate::domains::ui::search_sessions::bind(
                                        session,
                                        message.clone(),
                                    )
                                })
                                .unwrap_or(message),
                        );
                    }
                }
            }
            SpatialAction::Back => messages.push(self.back.clone()),
            _ => {}
        }
        let measured = self.measure(tree, layout, renderer);
        let point = RemotePoint {
            focus: tree.state.downcast_ref::<Local>().focus.focused().cloned(),
            offsets: measured
                .regions
                .iter()
                .filter_map(|region| {
                    Some((
                        region.id.clone()?,
                        iced::widget::scrollable::AbsoluteOffset {
                            x: region.translation.x,
                            y: region.translation.y,
                        },
                    ))
                })
                .collect(),
        };
        messages.push(DomainMessage::Ui(
            UiShellMessage::TenFoot(Message::RememberRemote {
                scene: self.scene.clone(),
                point,
                authority: self.authority.clone(),
            })
            .into(),
        ));
        NativeOutcome {
            messages,
            detail: self.detail.map(|d| (d.media, d.active)),
            reveal: self.detail.and_then(|_| {
                tree.state.downcast_ref::<Local>().focus.focused().cloned()
            }),
        }
    }
    fn measure(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
    ) -> Measure {
        let mut measured = Measure {
            card_ids: self.card_ids.clone(),
            ..Measure::default()
        };
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            &mut measured,
        );
        measured.nodes.retain(|node| {
            if self.keyboard
                && (super::search_keyboard::is_key_id(&node.id)
                    || (self.keyboard_token.is_some()
                        && node.id
                            == Id::from(super::search_keyboard::TOGGLE_ID)))
            {
                return true;
            }
            if let Some(owner) = &self.active_owner {
                return node.owners.contains(owner);
            }
            !self.keyboard
                || self
                    .keyboard_token
                    .as_ref()
                    .is_some_and(|token| token.field.id() == node.id)
        });
        measured
    }
    fn focus(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        id: Id,
    ) {
        // Virtual key selection belongs to the core/spatial model. The one
        // canonical editor keeps native text/IME focus, so hardware Space and
        // letters cannot activate a highlighted key. SetFocus does not refocus
        // an already-focused input or replace its retained caret/selection.
        let id = if self.keyboard {
            self.keyboard_token
                .as_ref()
                .map(|token| token.field.id())
                .unwrap_or(id)
        } else {
            id
        };
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            &mut SetFocus { id },
        );
    }
    fn reveal(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        node: &Node,
    ) {
        let mut row = node.bounds;
        for region in node.regions.iter().rev() {
            // Result actions sit below their title/artwork. Revealing only
            // the button leaves that context above the viewport on Up. Reveal
            // the measured card in its own scroller when it fits; smaller
            // viewports still prioritize the actionable control. Inner copy
            // and episode scrollers retain their independent focus reveal.
            if let Some(card) = &node.card
                && card
                    .regions
                    .last()
                    .is_some_and(|outer| outer.id == region.id)
                && card.bounds.height <= region.bounds.height
            {
                row = card.bounds;
            }
            let Some(id) = &region.id else {
                row.y -= region.translation.y;
                continue;
            };
            let maximum =
                (region.content.height - region.bounds.height).max(0.0);
            let old = region.translation.y.clamp(0.0, maximum);
            let top = (row.y - region.content.y).max(0.0);
            // Native scroll translations round to a pixel. Round toward the
            // outside edge so a fractional line height never clips focus.
            let y = if row.height > region.bounds.height || top < old {
                top.floor()
            } else if top + row.height > old + region.bounds.height {
                (top + row.height - region.bounds.height).ceil()
            } else {
                old
            };
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout,
                renderer,
                &mut operation::scrollable::scroll_to::<()>(
                    id.clone(),
                    operation::scrollable::AbsoluteOffset {
                        x: Some(region.translation.x),
                        y: Some(y.clamp(0.0, maximum)),
                    },
                ),
            );
            row.y -= y.clamp(0.0, maximum);
        }
    }
}
impl Widget<DomainMessage, Theme, Renderer> for RemoteScope<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Local>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Local::default())
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let node = self.content.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            limits,
        );
        let local = tree.state.downcast_mut::<Local>();
        if local.scene != self.scene {
            *local = Local {
                scene: self.scene.clone(),
                restore: true,
                ..Default::default()
            };
        }
        local.keyboard_model = self.keyboard_model.clone();
        if local.restore
            && let Some(saved) = &self.saved
        {
            for (id, offset) in &saved.offsets {
                self.content.as_widget_mut().operate(
                    &mut tree.children[0],
                    Layout::new(&node),
                    renderer,
                    &mut operation::scrollable::scroll_to::<()>(
                        id.clone(),
                        (*offset).into(),
                    ),
                );
            }
        }
        let measured = self.measure(tree, Layout::new(&node), renderer);
        if self
            .detail
            .is_some_and(|detail| !detail.active || !detail.allowed)
        {
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                Layout::new(&node),
                renderer,
                &mut SetFocus {
                    id: Id::from("inactive-detail-controls"),
                },
            );
            return node;
        }
        let local = tree.state.downcast_mut::<Local>();
        let old = local.focus.focused().cloned();
        let previous = old.clone();
        let entering_or_resized =
            local.restore || local.viewport != Some(node.bounds().size());
        // The scroller reports document bounds. The pinned footer reports
        // viewport bounds, which can overlap the middle of a long document.
        // Use measured rows in traversal order so Down never skips devices
        // to reach an aligned footer and Left/Right stay on this device.
        local.panel_rows.clear();
        if self.panel_rows {
            local.panel_rows.extend(
                measured
                    .nodes
                    .chunk_by(|a, b| {
                        a.regions.last().map(|r| &r.id)
                            == b.regions.last().map(|r| &r.id)
                            && (a.bounds.center_y() - b.bounds.center_y()).abs()
                                < a.bounds.height.max(b.bounds.height) * 0.5
                    })
                    .map(|row| {
                        row.iter()
                            .map(|n| (n.id.clone(), n.bounds.center_x()))
                            .collect()
                    }),
            );
        }
        local.focus.set_focusables(
            measured
                .nodes
                .iter()
                .map(|node| {
                    SpatialFocusable::new(
                        node.id.clone(),
                        FocusRect::new(
                            node.bounds.x,
                            node.bounds.y,
                            node.bounds.width,
                            node.bounds.height,
                        ),
                    )
                })
                .collect(),
        );
        // Opening the keyboard also focuses its canonical editor for caret
        // operations. Its native key focus still comes from the core model.
        let chosen = if self.keyboard {
            self.preferred.clone().or(old)
        } else if local.restore {
            self.saved
                .as_ref()
                .and_then(|saved| saved.focus.clone())
                .or_else(|| self.preferred.clone())
        } else {
            measured
                .nodes
                .iter()
                .find(|node| node.focused)
                .map(|node| node.id.clone())
                .or(old)
        };
        if let Some(chosen) = chosen {
            local.focus.focus(chosen);
        }
        local.restore = false;
        local.viewport = Some(node.bounds().size());
        let selected = local.focus.focused().cloned();
        let target = selected.as_ref().and_then(|id| {
            measured.nodes.iter().find(|target| &target.id == id)
        });
        let bounds = target.map(|target| target.bounds);
        // Directory refresh completion can remove a Loading row above the
        // same retained opener. Compare document geometry, not scroll
        // translation, so an unchanged layout preserves manual scrolling.
        let reflowed =
            self.reveal_on_reflow && local.last_reveal_bounds != bounds;
        local.last_reveal_bounds = bounds;
        if let Some(id) = selected.clone() {
            self.focus(tree, Layout::new(&node), renderer, id.clone());
            if self.reveal_on_layout
                && (entering_or_resized || previous != selected || reflowed)
                && let Some(target) = target
            {
                self.reveal(tree, Layout::new(&node), renderer, target);
            }
        }
        if self.keyboard
            && entering_or_resized
            && let Some(editor) =
                self.keyboard_token.as_ref().map(|token| token.field.id())
            && let Some(target) =
                measured.nodes.iter().find(|target| target.id == editor)
        {
            // Editor and virtual keys have independent bounded scroll regions.
            self.reveal(tree, Layout::new(&node), renderer, target);
        }
        node
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let id =
            Id::from(format!("native-input:{}:{}", self.scene, self.epoch));
        let mut request = NativeRequest { action: None };
        operation.custom(Some(&id), layout.bounds(), &mut request);
        if let Some(action) = request.action
            && self
                .detail
                .is_none_or(|detail| detail.active && detail.allowed)
        {
            let mut outcome =
                self.native_action(tree, layout, renderer, action);
            operation.custom(Some(&id), layout.bounds(), &mut outcome);
        }
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            operation,
        );
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, DomainMessage>,
        viewport: &Rectangle,
    ) {
        if self.detail.is_some_and(|detail| !detail.allowed) {
            return;
        }
        if self.detail.is_some_and(|detail| !detail.active)
            && matches!(event, Event::Keyboard(_))
        {
            return;
        }
        if matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
        ) && let Some(position) = cursor.position()
        {
            let measured = self.measure(tree, layout, renderer);
            if let Some(id) = measured
                .nodes
                .iter()
                .filter(|node| node.contains(position, *viewport))
                .min_by(|a, b| {
                    (a.bounds.width * a.bounds.height)
                        .total_cmp(&(b.bounds.width * b.bounds.height))
                })
                .map(|node| node.id.clone())
            {
                self.focus(tree, layout, renderer, id.clone());
                tree.state.downcast_mut::<Local>().focus.focus(id.clone());
                if let Some(token) = self.keyboard_token.as_ref()
                    && self.keyboard
                    && id == token.field.id()
                    && measured.inputs.contains(&id)
                {
                    // Keep this pointer event for the actual input's caret.
                    // Its modal close is scoped to the rendered editor/visit.
                    shell.publish(super::search_keyboard::message(
                        super::search_keyboard::Message::Close(token.clone()),
                    ));
                }
                if let Some(detail) = self.detail {
                    shell.publish(self.bind_detail_outcome(detail_message(crate::domains::ui::views::tenfoot::detail::TenFootDetailMessage::Focus(
                        crate::domains::ui::views::tenfoot::detail::TenFootDetailFocusId::ChannelControls(detail.media),
                    ))));
                }
            }
        }
        if (self.active_owner.is_some() || self.keyboard)
            && matches!(event, Event::Mouse(_))
            && let Some(position) = cursor.position()
        {
            let measured = self.measure(tree, layout, renderer);
            let in_owner = self
                .active_owner
                .as_ref()
                .and_then(|owner| measured.containers.get(owner))
                .is_some_and(|bounds| bounds.contains(position, *viewport));
            if !in_owner
                && !measured
                    .nodes
                    .iter()
                    .any(|node| node.contains(position, *viewport))
            {
                shell.capture_event();
                return;
            }
        }
        if let Event::InputMethod(input_method::Event::Preedit(text, _)) = event
        {
            tree.state.downcast_mut::<Local>().composing = !text.is_empty();
        }
        // Native editing explicitly takes Return back from virtual key
        // navigation. Keep the canonical editor's existing caret/IME focus.
        let native_edit = matches!(
            event,
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Character(_)
                    | Key::Named(
                        Named::Space
                            | Named::Backspace
                            | Named::Delete
                            | Named::Home
                            | Named::End
                    ),
                ..
            })
        ) || matches!(event,
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(Named::ArrowLeft | Named::ArrowRight), modifiers, ..
            }) if modifiers.control() || modifiers.logo() || modifiers.shift()
        ) || matches!(event, Event::InputMethod(input_method::Event::Preedit(text, _) | input_method::Event::Commit(text)) if !text.is_empty());
        if self.keyboard
            && native_edit
            && let Some(token) = &self.keyboard_token
        {
            self.keyboard_keys_focused = false;
            shell.publish(super::search_keyboard::message(
                super::search_keyboard::Message::NativeEditor(token.clone()),
            ));
        }
        if self.header && matches!(event, Event::Keyboard(_)) {
            return;
        }
        if let Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            repeat,
            ..
        }) = event
            && !modifiers.control()
            && !modifiers.alt()
            && !modifiers.logo()
            && !tree.state.downcast_ref::<Local>().composing
        {
            if self.local_traversal && matches!(key, Key::Named(Named::Tab)) {
                if !*repeat {
                    let measured = self.measure(tree, layout, renderer);
                    if !measured.nodes.is_empty() {
                        let current = measured
                            .nodes
                            .iter()
                            .position(|node| node.focused)
                            .unwrap_or(0);
                        let next = if modifiers.shift() {
                            (current + measured.nodes.len() - 1)
                                % measured.nodes.len()
                        } else {
                            (current + 1) % measured.nodes.len()
                        };
                        let id = measured.nodes[next].id.clone();
                        self.focus(tree, layout, renderer, id.clone());
                        tree.state.downcast_mut::<Local>().focus.focus(id);
                        self.reveal(
                            tree,
                            layout,
                            renderer,
                            &measured.nodes[next],
                        );
                        shell.request_redraw();
                    }
                }
                shell.capture_event();
                return;
            }
            if self.local_traversal && matches!(key, Key::Named(Named::Escape))
            {
                if !*repeat {
                    shell.publish(self.back.clone());
                }
                shell.capture_event();
                return;
            }
            let direction = match key {
                Key::Named(Named::ArrowUp) => Some(SpatialDirection::Up),
                Key::Named(Named::ArrowDown) => Some(SpatialDirection::Down),
                Key::Named(Named::ArrowLeft) => Some(SpatialDirection::Left),
                Key::Named(Named::ArrowRight) => Some(SpatialDirection::Right),
                _ => None,
            };
            if (!self.keyboard || !self.keyboard_keys_focused)
                && matches!(
                    direction,
                    Some(SpatialDirection::Left | SpatialDirection::Right)
                )
            {
                let measure = self.measure(tree, layout, renderer);
                if measure.nodes.iter().any(|node| {
                    node.focused && measure.inputs.contains(&node.id)
                }) {
                    self.content.as_widget_mut().update(
                        &mut tree.children[0],
                        event,
                        layout,
                        cursor,
                        renderer,
                        clipboard,
                        shell,
                        viewport,
                    );
                    return;
                }
            }
            if let Some(direction) = direction
                && !crate::common::controller_input::admit_repeat(
                    crate::common::focus::SpatialAction::Move(direction),
                    *repeat,
                    &mut tree.state.downcast_mut::<Local>().last_move,
                    std::time::Instant::now(),
                )
            {
                shell.capture_event();
                return;
            }
            if self.keyboard {
                let message = if let Some(direction) = direction {
                    Some(DomainMessage::Search(
                        SearchMessage::TenFootKeyboardMove(match direction {
                            SpatialDirection::Up => {
                                TenFootKeyboardDirection::Up
                            }
                            SpatialDirection::Down => {
                                TenFootKeyboardDirection::Down
                            }
                            SpatialDirection::Left => {
                                TenFootKeyboardDirection::Left
                            }
                            SpatialDirection::Right => {
                                TenFootKeyboardDirection::Right
                            }
                        }),
                    ))
                } else if matches!(key, Key::Named(Named::Enter))
                    && (self.keyboard_keys_focused || {
                        let measured = self.measure(tree, layout, renderer);
                        !measured.nodes.iter().any(|node| {
                            node.focused && measured.inputs.contains(&node.id)
                        })
                    })
                {
                    Some(if *repeat {
                        DomainMessage::NoOp
                    } else {
                        DomainMessage::Search(
                            SearchMessage::TenFootKeyboardActivate,
                        )
                    })
                } else if matches!(key, Key::Named(Named::Escape)) {
                    Some(if *repeat {
                        DomainMessage::NoOp
                    } else {
                        DomainMessage::Search(
                            SearchMessage::HideTenFootKeyboard,
                        )
                    })
                } else {
                    None
                };
                if let Some(message) = message {
                    if let DomainMessage::Search(
                        SearchMessage::TenFootKeyboardMove(direction),
                    ) = &message
                    {
                        self.move_keyboard(tree, layout, renderer, *direction);
                        self.keyboard_keys_focused = true;
                    }
                    self.publish_point(tree, layout, renderer, shell);
                    let bound = self
                        .keyboard_token
                        .as_ref()
                        .map(|token| match message {
                            DomainMessage::Search(
                                SearchMessage::TenFootKeyboardMove(direction),
                            ) => super::search_keyboard::message(
                                super::search_keyboard::Message::Move(
                                    token.clone(),
                                    direction,
                                ),
                            ),
                            DomainMessage::Search(
                                SearchMessage::TenFootKeyboardActivate,
                            ) => super::search_keyboard::message(
                                super::search_keyboard::Message::Activate(
                                    token.clone(),
                                ),
                            ),
                            DomainMessage::Search(
                                SearchMessage::HideTenFootKeyboard,
                            ) => super::search_keyboard::message(
                                super::search_keyboard::Message::Close(
                                    token.clone(),
                                ),
                            ),
                            message => message,
                        })
                        .unwrap_or(DomainMessage::NoOp);
                    shell.publish(bound);
                    shell.capture_event();
                    return;
                }
            }
            if let Some(direction) = direction {
                let local = tree.state.downcast_mut::<Local>();
                let before = local.focus.focused().cloned();
                local.move_focus(direction);
                let next = local.focus.focused().cloned();
                if (before == next || next.is_none())
                    && let Some(message) = self.detail_boundary(direction)
                {
                    shell.publish(self.bind_detail_outcome(message));
                } else if before == next
                    && direction == SpatialDirection::Left
                    && !self.modal
                    && self.allow_header
                {
                    shell.publish(DomainMessage::Ui(
                        UiShellMessage::TenFoot(Message::FocusHeader).into(),
                    ));
                } else if let Some(id) = next {
                    self.focus(tree, layout, renderer, id.clone());
                    let measure = self.measure(tree, layout, renderer);
                    if let Some(node) =
                        measure.nodes.iter().find(|node| node.id == id)
                    {
                        self.reveal(tree, layout, renderer, node);
                    }
                }
                shell.capture_event();
            } else if *repeat
                && (matches!(key, Key::Named(Named::Enter | Named::Escape))
                    || (!self.keyboard
                        && matches!(key, Key::Named(Named::Space))))
            {
                shell.capture_event();
                return;
            } else if matches!(key, Key::Named(Named::Escape))
                && (self.search || self.modal)
            {
                shell.publish(self.back.clone());
                shell.capture_event();
            } else if matches!(key, Key::Named(Named::Escape)) {
                shell.publish(
                    self.bind_detail_outcome(DomainMessage::Ui(
                        UiShellMessage::TenFoot(Message::Input(
                            crate::common::focus::SpatialAction::Back,
                        ))
                        .into(),
                    )),
                );
                shell.capture_event();
            } else {
                self.content.as_widget_mut().update(
                    &mut tree.children[0],
                    event,
                    layout,
                    cursor,
                    renderer,
                    clipboard,
                    shell,
                    viewport,
                );
            }
        } else {
            self.content.as_widget_mut().update(
                &mut tree.children[0],
                event,
                layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
        if matches!(
            event,
            Event::Keyboard(_) | Event::Mouse(_) | Event::Touch(_)
        ) || (self.detail.is_some_and(|detail| detail.active)
            && matches!(
                event,
                Event::Window(iced::window::Event::RedrawRequested(_))
            ))
        {
            self.publish_point(tree, layout, renderer, shell);
        }
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, DomainMessage, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

pub fn search<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let (scene, preferred) = search_parameters(state);
    scope(state, content, scene, preferred, true)
}
fn search_parameters(state: &State) -> (String, Option<Id>) {
    use crate::domains::ui::{
        search_sessions::{Focus, Route},
        types::ViewState,
        windows::focus::SEARCH_WINDOW_INPUT_ID,
    };
    let sessions = &state.domains.ui.state.search_sessions;
    let history = matches!(
        state.domains.ui.state.view,
        ViewState::Search(Route::History)
    );
    let mut scene = format!(
        "search:{}:history={history}:confirmation={}",
        sessions.active, sessions.confirm_clear
    );
    let child = if !history && !sessions.confirm_clear {
        super::search_keyboard::child(state)
    } else {
        None
    };
    if let Some(child) = child {
        scene.push_str(&format!(
            ":child={child:?}:epoch={}:input={}",
            state.domains.ui.state.exploration.epoch,
            state.focus.input_generation()
        ));
    }
    if let Some(visit) = super::search_keyboard::visit(state) {
        scene.push_str(&format!(":keyboard={visit}"));
    }
    let preferred = if state.domains.search.state.tenfoot_keyboard.is_open() {
        let focus = state.domains.search.state.tenfoot_keyboard.focus();
        Some(
            crate::domains::ui::views::tenfoot::search::keyboard::key_id(
                focus.row,
                focus.column,
            ),
        )
    } else if sessions.confirm_clear {
        Some(Focus::Cancel.id())
    } else if history {
        sessions.focused.as_ref().map(Focus::id)
    } else if let Some(child) = child {
        Some(child.id())
    } else {
        Some(Id::from(SEARCH_WINDOW_INPUT_ID))
    };
    (scene, preferred)
}

fn finite_channel_scene(
    channels: &crate::domains::ui::channels::ChannelsState,
) -> String {
    if let Some((scene, _)) = channels.editor_scene() {
        return scene;
    }
    if let Some(draft) = &channels.upcoming {
        return format!(
            "finite-order:{}:{}:{}:{}",
            channels.epoch,
            draft.id,
            draft.is_reviewed(),
            draft.discarding()
        );
    }
    format!(
        "finite-channel:{:?}:{}:{}:{:?}",
        channels.selected,
        channels.epoch,
        channels.reviewing_saved_order().is_some(),
        channels.ending_lineup()
    )
}

pub fn channels<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    use crate::domains::ui::channels::authoring::personal;
    if let Some((scene, preferred, back)) =
        crate::domains::ui::artwork::remote::scope(state)
    {
        let mut native =
            scope_widget(state, content, scene, Some(preferred), false);
        native.header = false;
        native.allow_header = false;
        native.modal = true;
        native.back = back;
        native.reveal_on_layout = true;
        native.reveal_on_reflow = true;
        return Element::new(native);
    }
    let channels = &state.domains.ui.state.channels;
    if channels.personal_finite {
        if let Some((scene, preferred)) = channels.editor_scene() {
            let mut native =
                scope_widget(state, content, scene, Some(preferred), false);
            if channels.lineup.pending.is_some() {
                native.saved = None;
            }
            native.reveal_on_layout = true;
            native.reveal_on_reflow = true;
            native.back = DomainMessage::Ui(channels.editor_back().into());
            native.modal = true;
            native.header = false;
            native.allow_header = false;
            return Element::new(native);
        }
        let editor = channels.selected.and_then(|id| {
            let target = super::tenfoot::EditorTarget::FiniteChannel(id);
            super::tenfoot::editor_available(state, target).then(|| {
                DomainMessage::Ui(
                    UiShellMessage::OpenDesktopEditor(target).into(),
                )
            })
        });
        let scene = finite_channel_scene(channels);
        let preferred = Some(
            crate::domains::ui::channels::finite_tenfoot_preferred_focus(
                channels, editor,
            ),
        );
        let mut native = scope_widget(state, content, scene, preferred, false);
        if channels.upcoming.is_some() {
            native.reveal_on_layout = true;
            native.reveal_on_reflow = true;
        }
        // Opening a review again must not restore focus to Apply or Start.
        // Keep the previous focus and offset in the editable list itself.
        if channels
            .upcoming
            .as_ref()
            .is_some_and(|draft| draft.is_reviewed() || draft.discarding())
            || channels.reviewing_saved_order().is_some()
        {
            native.saved = None;
        }
        return Element::new(native);
    }
    let current = &state.domains.ui.state.channels.personal;
    let scene = channel_scene(current);
    let preferred =
        if crate::domains::ui::channels::playback_recovery_available(state) {
            Some(crate::domains::ui::channels::playback_recovery_id())
        } else if current.keypad().is_some() {
            Some(Id::from("channel-entry:0:0"))
        } else if let Some(id) = current.editor_focus() {
            Some(id)
        } else if current.guide.finding.is_some() {
            Some(Id::from("channel-guide-key:0:0"))
        } else if personal::standard::following_picker(current) {
            let focus = if current.guide.follow_choice.is_some() {
                personal::Message::Guide(personal::guide::Action::Cancel)
            } else if personal::standard::pending_follow(current) {
                personal::Message::Back
            } else {
                personal::Message::Guide(personal::guide::Action::Find)
            };
            Some(personal::action_id(&focus))
        } else if current.guide.confirm.is_some()
            && matches!(
                current.presentation.route,
                personal::model::Route::Directory
            )
        {
            Some(personal::action_id(&personal::Message::Guide(
                personal::guide::Action::Cancel,
            )))
        } else if matches!(
            current.presentation.route,
            personal::model::Route::Directory
        ) && (current.guide.creating || current.channels.is_empty())
        {
            Some(Id::from(if current.draft.is_some() {
                "tenfoot-channels-retained-draft"
            } else if current.limits.is_some() {
                "tenfoot-personal-editor"
            } else {
                "tenfoot-lineup-editor"
            }))
        } else if current.current_board().is_some()
            && current.section != personal::programme::Section::Programme
        {
            Some(personal::action_id(&personal::Message::Programme(
                personal::programme::Action::Switch {
                    scene: current.scene,
                    section: current.section,
                },
            )))
        } else if let Some(board) = current.current_board() {
            if board.sources.is_empty()
                && board.current.is_none()
                && !board.has_started
                && board.status
                    != personal::model::PlaybackStatus::NeedsAttention
                && !current.takeover_offered(board.channel_id)
            {
                Some(personal::action_id(&personal::Message::Edit(
                    board.channel_id,
                )))
            } else {
                Some(personal::action_id(&personal::Message::Play(
                    board.channel_id,
                )))
            }
        } else if matches!(
            current.presentation.route,
            personal::model::Route::Directory
        ) {
            // Keep the last opener when returning from its board. On first
            // entry use the selected programme at the top of the guide.
            let rows = current.guide.rows(&current.channels);
            let mut available = rows.iter().copied().filter(|row| {
                !row.archived && (!row.personal || current.limits.is_some())
            });
            let first = available.next();
            let last = match current.presentation.focus {
                Some(personal::model::FocusKey::Channel(id)) => Some(id),
                _ => None,
            };
            available
                .find(|row| Some(row.id) == last)
                .or(first)
                .map(|row| {
                    personal::focus_id(&personal::model::FocusKey::Channel(
                        row.id,
                    ))
                })
                .or_else(|| {
                    rows.first().and_then(|row| current.guide.offer(row)).map(
                        |change| {
                            personal::action_id(&personal::Message::Guide(
                                personal::guide::Action::Ask(change),
                            ))
                        },
                    )
                })
                .or_else(|| {
                    Some(personal::action_id(&personal::Message::Guide(
                        personal::guide::Action::Show(current.guide.filter),
                    )))
                })
        } else {
            current.presentation.focus.as_ref().map(personal::focus_id)
        };
    let mut native = scope_widget(state, content, scene, preferred, false);
    if current.guide.confirm.is_some() {
        // The same channel can be archived or restored repeatedly. Always
        // enter its confirmation at Cancel, including after pressing Back.
        native.saved = None;
    }
    if matches!(
        current.presentation.route,
        personal::model::Route::Sources(_)
            | personal::model::Route::TurnSettings(_)
            | personal::model::Route::SourceSettings(..)
            | personal::model::Route::Picker(_)
    ) {
        native.reveal_on_layout = true;
        native.reveal_on_reflow = true;
        if current.keypad().is_some() || current.discard.is_some() {
            // Reopening a discard prompt must always start at Keep editing.
            native.saved = None;
            native.back = DomainMessage::Ui(
                crate::domains::ui::channels::ChannelsMessage::Personal(
                    personal::Message::Back,
                )
                .into(),
            );
            native.modal = true;
            native.header = false;
            native.allow_header = false;
        }
    }
    Element::new(native)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::{
        auth::types::{AuthenticationFlow, AuthenticationMode},
        ui::{
            messages::UiMessage,
            widgets::keyboard_action::keyboard_action_with_id,
        },
    };
    use ferrex_player_api::{
        services::api::ApiService, testing::TestApiService,
    };
    use iced::widget::{button, column, scrollable, text};
    use std::sync::Arc;

    #[tokio::test]
    async fn completion_scrolled_native_pointer_remembers_the_visible_clicked_action()
     {
        let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let user = api.fetch_current_user().await.unwrap();
        let mut state = State::new("http://127.0.0.1:9".into());
        state.api_service = api;
        state.is_authenticated = true;
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        state.domains.auth.state.auth_flow =
            AuthenticationFlow::Authenticated {
                user,
                mode: AuthenticationMode::Online,
            };
        crate::connection::testing::bind(&mut state);
        for unnamed in [false, true] {
            let mut rows = column![].spacing(16);
            for index in 0..12 {
                let message = DomainMessage::Ui(
                    UiShellMessage::ViewMovieDetails(
                        ferrex_core::player_prelude::MovieID(
                            uuid::Uuid::from_u128(index + 1),
                        ),
                    )
                    .into(),
                );
                rows = rows.push(keyboard_action_with_id(
                    button(text(format!("Item {index}")))
                        .width(320)
                        .height(100)
                        .on_press(message.clone()),
                    message,
                    1.0,
                    Id::from(format!("scroll-action:{index}")),
                ));
            }
            let content: Element<'_, DomainMessage> = if unnamed {
                scrollable(column![
                    scrollable(rows).width(320).height(360),
                    iced::widget::Space::new().height(200)
                ])
                .id("scrolled-native")
                .width(320)
                .height(360)
                .into()
            } else {
                scrollable(rows)
                    .id("scrolled-native")
                    .width(320)
                    .height(360)
                    .into()
            };
            let scene = format!("scrolled-native-scene:{unnamed}");
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                Size::new(320.0, 360.0),
                scope(
                    &state,
                    content,
                    scene.clone(),
                    Some(Id::from("scroll-action:0")),
                    false,
                ),
            );
            ui.point_at(iced::Point::new(160.0, 180.0));
            ui.simulate([Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -240.0 },
            })]);
            ui.click("Item 3").unwrap();
            let messages = ui.into_messages().collect::<Vec<_>>();
            assert!(messages.iter().any(|message| matches!(message, DomainMessage::Ui(UiMessage::Shell(UiShellMessage::ViewMovieDetails(id))) if id.0 == uuid::Uuid::from_u128(4))), "the translated visible production button activates");
            for message in messages {
                if let DomainMessage::Ui(UiMessage::Shell(
                    UiShellMessage::TenFoot(Message::RememberRemote { .. }),
                )) = &message
                {
                    drop(crate::update::update(&mut state, message));
                }
            }
            let point = state
                .domains
                .ui
                .state
                .tenfoot_shell
                .remote
                .get(&scene)
                .unwrap();
            assert_eq!(
                point.focus,
                Some(Id::from("scroll-action:3")),
                "the pointer focus receipt must belong to that same visible action, not an offscreen raw rectangle"
            );
            assert_eq!(
                point.offsets.len(),
                1,
                "geometry includes unnamed ancestors, while restoration retains only the existing named region"
            );
            if !unnamed {
                assert!(point.offsets.values().any(|offset| offset.y > 0.0));
            }
        }
    }
}

#[cfg(test)]
#[path = "remote_scope/controller_tests.rs"]
mod controller_tests;
