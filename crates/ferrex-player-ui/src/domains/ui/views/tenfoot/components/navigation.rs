//! Shared focus primitive plus presentation-only viewport following for the
//! Library leaves. Every activation is rebuilt from current controller data.
use crate::{
    common::{
        focus::{
            FocusRect, SemanticFocusKey, SemanticFocusState, SpatialAction,
            SpatialDirection, SpatialFocusable,
        },
        input_focus,
        messages::{DomainMessage, DomainUpdateResult},
    },
    domains::ui::{
        library_ui::{self, LibraryUiMessage},
        menu::{MenuButton, PosterMenuMessage},
        messages::UiMessage,
        shell_ui::{
            UiShellMessage,
            tenfoot::{Message, leaving},
        },
        views::library_surface::{self, ItemKey, MediaKey, SurfaceId},
    },
    infra::shader_widgets::poster::PosterInstanceKey,
    state::State as AppState,
};
use ferrex_core::api::types::collections::{CollectionId, CollectionMemberKey};
use iced::{
    Task,
    widget::{operation::scroll_to, scrollable::AbsoluteOffset},
};

#[derive(Debug, Clone)]
pub struct State {
    pub focus: SemanticFocusState,
    pub selected_menu: MenuButton,
    /// One native title-height receipt; semantic focus remains the only owner.
    pub collection_title_measure: Option<(String, f32)>,
    modal_scene: Option<String>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            focus: SemanticFocusState::default(),
            selected_menu: MenuButton::Play,
            collection_title_measure: None,
            modal_scene: None,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    Browse(MediaKey),
    Member(CollectionId, CollectionMemberKey),
    Collection(CollectionId),
}
#[derive(Clone)]
pub struct MenuActions {
    pub media: ferrex_model::MediaID,
    pub poster: PosterInstanceKey,
    pub play: Option<UiMessage>,
    pub details: UiMessage,
    pub save: Option<UiMessage>,
}
impl MenuActions {
    pub fn message(
        &self,
        state: &AppState,
        button: MenuButton,
    ) -> Option<UiMessage> {
        match button {
            MenuButton::Play => self.play.clone(),
            MenuButton::Details => Some(self.details.clone()),
            MenuButton::Save => self.save.clone(),
            MenuButton::Connections => Some(
                crate::domains::ui::connections::poster(state, self.media)
                    .into(),
            ),
            MenuButton::Watched => None,
        }
    }
}
#[derive(Clone)]
pub struct Target {
    pub node: SpatialFocusable<SemanticFocusKey>,
    pub action: UiMessage,
    pub subject: Option<Subject>,
    /// Grid position before the extra Wide card actions are added.
    pub browse_position: Option<usize>,
    pub menu: Option<MenuActions>,
    pub item: Option<ItemKey>,
    /// Bounds in the scroll surface's content coordinates.
    pub scroll: Option<(f32, f32)>,
    /// Logical row ends. These stop a ragged grid from jumping diagonally when
    /// no candidate exists to the left/right in the current logical row.
    pub horizontal_ends: Option<(bool, bool)>,
    pub reveal: Option<(&'static str, bool, f32)>,
    pub parent: Option<SemanticFocusKey>,
}
impl Target {
    pub fn new(
        key: SemanticFocusKey,
        rect: FocusRect,
        action: UiMessage,
    ) -> Self {
        Self {
            node: SpatialFocusable::new(key, rect),
            action,
            subject: None,
            browse_position: None,
            menu: None,
            item: None,
            scroll: None,
            horizontal_ends: None,
            reveal: None,
            parent: None,
        }
    }
}
pub struct Scene {
    pub id: String,
    pub targets: Vec<Target>,
    pub surface: Option<SurfaceId>,
    pub modal_close: Option<UiMessage>,
}
pub fn key(
    region: impl Into<String>,
    entity: impl Into<String>,
    action: &str,
) -> SemanticFocusKey {
    SemanticFocusKey::new(region, entity, action)
}
pub fn widget_id(key: &SemanticFocusKey) -> String {
    format!(
        "tenfoot-library:{}:{}:{}",
        key.region, key.entity, key.action
    )
}
pub fn focused(state: &AppState, key: &SemanticFocusKey) -> bool {
    state.domains.ui.state.tenfoot_library.focus.focused() == Some(key)
        && state.domains.ui.state.tenfoot_shell.header_focus.is_none()
}
fn modal_targets(state: &AppState, menu: &MenuActions) -> Vec<Target> {
    MenuButton::TENFOOT_ACTIONS
        .into_iter()
        .filter_map(|button| {
            let action = menu.message(state, button)?;
            let name = match button {
                MenuButton::Play => "play",
                MenuButton::Details => "details",
                MenuButton::Save => "save",
                MenuButton::Connections => "connections",
                _ => unreachable!(),
            };
            Some(Target::new(
                key(
                    "poster-menu",
                    menu.poster
                        .item_identity
                        .clone()
                        .unwrap_or_else(|| menu.poster.media_id.to_string()),
                    name,
                ),
                FocusRect::new(
                    0.0,
                    button.shader_index() as f32 * 64.0,
                    240.0,
                    56.0,
                ),
                action,
            ))
        })
        .collect()
}
fn register(
    state: &mut AppState,
    scene: &Scene,
    targets: &[Target],
    modal: bool,
) {
    let nav = &mut state.domains.ui.state.tenfoot_library;
    // Compact collection cards put Play in the existing title menu. Preserve
    // the occurrence before generic ordinal fallback can choose a sibling.
    let replacement = nav.focus.focused().and_then(|key| {
        if !modal
            && key.region.starts_with("collection:")
            && key.action == "play"
            && !targets.iter().any(|target| target.node.id == *key)
        {
            let mut details = key.clone();
            details.action = "details".into();
            targets
                .iter()
                .any(|target| target.node.id == details)
                .then_some(details)
        } else {
            None
        }
    });
    if modal {
        if nav.modal_scene.as_deref() != Some(&scene.id) {
            if nav.focus.modal_open() {
                nav.focus.pop_modal();
            }
            nav.focus.push_modal(
                scene.id.clone(),
                targets.iter().map(|t| t.node.clone()).collect(),
            );
            nav.modal_scene = Some(scene.id.clone());
        } else {
            nav.focus.register(
                scene.id.clone(),
                targets.iter().map(|t| t.node.clone()).collect(),
            );
        }
    } else {
        while nav.focus.pop_modal() {}
        nav.modal_scene = None;
        nav.focus.register(
            scene.id.clone(),
            targets.iter().map(|t| t.node.clone()).collect(),
        );
    }
    if let Some(key) = replacement {
        nav.focus.focus(key);
    }
}
fn follow(
    state: &mut AppState,
    surface: Option<SurfaceId>,
    target: &Target,
) -> Task<DomainMessage> {
    let native_focus = input_focus::main(widget_id(&target.node.id));
    let focus = if let Some((id, horizontal, offset)) = target.reveal {
        Task::batch([
            native_focus,
            scroll_to(
                iced::widget::Id::new(id),
                AbsoluteOffset {
                    x: if horizontal { offset.max(0.0) } else { 0.0 },
                    y: if horizontal { 0.0 } else { offset.max(0.0) },
                },
            ),
        ])
    } else {
        native_focus
    };
    let Some(surface) = surface else {
        return focus;
    };
    if matches!(surface, SurfaceId::Library(_))
        && super::super::browse::constrained(state)
    {
        // The current native control/pane owns reveal at constrained heights.
        // Preserve the same occurrence/anchor without a competing card estimate.
        let retained =
            library_surface::retained_mut(state).surface_mut(surface);
        if let Some(item) = &target.item {
            retained.focused = Some(item.clone());
            retained.anchor = Some(item.clone());
        }
        return focus;
    }
    let browse_y = if matches!(surface, SurfaceId::Library(_)) {
        let old = library_surface::retained(state)
            .surfaces
            .get(&surface)
            .map_or(0.0, |value| value.scroll_y);
        target
            .scroll
            .map(|(top, _)| super::super::browse::follow_row(state, top, old))
    } else {
        None
    };
    let fallback_height = match surface {
        SurfaceId::Library(_) => super::super::browse::viewport_height(state),
        SurfaceId::Collections | SurfaceId::Collection(_) => {
            super::super::collections::viewport_height(state, surface)
        }
        _ => super::content_height(state),
    };
    let retained = library_surface::retained_mut(state).surface_mut(surface);
    if let Some(item) = &target.item {
        retained.focused = Some(item.clone());
        retained.anchor = Some(item.clone());
    }
    let Some((top, height)) = target.scroll else {
        return focus;
    };
    let viewport = fallback_height;
    let y = if let Some(y) = browse_y {
        y
    } else if top < retained.scroll_y {
        top.max(0.0)
    } else if top + height > retained.scroll_y + viewport {
        (top + height - viewport).max(0.0)
    } else {
        retained.scroll_y
    };
    if (y - retained.scroll_y).abs() < 0.5 {
        return focus;
    }
    retained.scroll_y = y;
    let scroll =
        scroll_to(retained.scroll_id.clone(), AbsoluteOffset { x: 0.0, y });
    // Only displacing the row window should restart the group indicator.
    // Focus can cross a group or a Wide action without moving the grid.
    if let SurfaceId::Library(id) = surface
        && let Some(position) = target.browse_position
    {
        super::super::browse::cursor_follow(state, id, position);
    }
    // A controller-driven scroll can be applied without a pointer viewport
    // event. Demand the new window while its last visible row still has focus.
    if matches!(surface, SurfaceId::Collection(_)) {
        return Task::batch([
            focus,
            scroll,
            crate::domains::ui::collections::presentation_changed(state),
        ]);
    }
    Task::batch([focus, scroll])
}

pub fn input(
    state: &mut AppState,
    action: SpatialAction,
    mut scene: Scene,
) -> DomainUpdateResult {
    let open = state.domains.ui.state.poster_menu_open.clone();
    let menu = open
        .as_ref()
        .and_then(|poster| {
            scene
                .targets
                .iter()
                .filter_map(|target| target.menu.as_ref())
                .find(|menu| menu.poster == *poster)
        })
        .cloned();
    // Nothing reads `scene.targets` after this point; move instead of cloning
    // every target (and its messages) on each D-pad input.
    let mut targets = std::mem::take(&mut scene.targets);
    if let Some(menu) = &menu {
        scene.id = format!("{}:menu:{:?}", scene.id, menu.poster);
        targets = modal_targets(state, menu);
    } else if let Some(poster) = open {
        // Removed or denied occurrences cannot leave an actionable stale menu.
        let result = crate::domains::ui::menu::poster_menu_update(
            state,
            PosterMenuMessage::Close(poster),
        );
        register(state, &scene, &targets, scene.modal_close.is_some());
        return result;
    }
    let modal = menu.is_some() || scene.modal_close.is_some();
    register(state, &scene, &targets, modal);
    let before = state
        .domains
        .ui
        .state
        .tenfoot_library
        .focus
        .focused()
        .cloned();
    match action {
        SpatialAction::Back => {
            let message = menu
                .map(|m| {
                    UiMessage::PosterMenu(PosterMenuMessage::Close(m.poster))
                })
                .or(scene.modal_close)
                .unwrap_or_else(|| leaving(state).into());
            if modal {
                state.domains.ui.state.tenfoot_library.focus.pop_modal();
                state.domains.ui.state.tenfoot_library.modal_scene = None;
            }
            return crate::domains::ui::update::update_ui(state, message);
        }
        SpatialAction::Search => {
            return crate::domains::ui::update::update_ui(
                state,
                UiShellMessage::OpenSearchOverlay.into(),
            );
        }
        SpatialAction::Move(direction) => {
            let current = targets
                .iter()
                .find(|target| Some(&target.node.id) == before.as_ref());
            let edge = current.and_then(|t| t.horizontal_ends).is_some_and(
                |(left, right)| {
                    (direction == SpatialDirection::Left && left)
                        || (direction == SpatialDirection::Right && right)
                },
            );
            if direction == SpatialDirection::Right
                && edge
                && !modal
                && let Some(SurfaceId::Library(id)) = scene.surface
                && let Some(current) = current
                && let Some(task) =
                    super::super::browse::enter_cursor(state, id, current)
            {
                return DomainUpdateResult::task(task);
            }
            if direction == SpatialDirection::Up
                && !modal
                && let Some(surface @ SurfaceId::Library(id)) = scene.surface
                && current.is_some_and(|target| {
                    target.parent.is_none()
                        && target.scroll.is_some_and(|(top, _)| top == 0.0)
                })
            {
                let retained =
                    library_surface::retained_mut(state).surface_mut(surface);
                if retained.scroll_y > 0.0 {
                    retained.scroll_y = 0.0;
                    let scroll = scroll_to(
                        retained.scroll_id.clone(),
                        AbsoluteOffset { x: 0.0, y: 0.0 },
                    );
                    if let Some(position) =
                        current.and_then(|t| t.browse_position)
                    {
                        super::super::browse::cursor_follow(
                            state, id, position,
                        );
                    }
                    return DomainUpdateResult::task(scroll);
                }
            }
            if direction == SpatialDirection::Up
                && current.and_then(|t| t.parent.as_ref()).is_some()
            {
                state
                    .domains
                    .ui
                    .state
                    .tenfoot_library
                    .focus
                    .focus(current.and_then(|t| t.parent.clone()).unwrap());
            } else if !edge {
                state
                    .domains
                    .ui
                    .state
                    .tenfoot_library
                    .focus
                    .move_focus(direction);
            }
            let after = state
                .domains
                .ui
                .state
                .tenfoot_library
                .focus
                .focused()
                .cloned();
            if direction == SpatialDirection::Left && before == after && !modal
            {
                return crate::domains::ui::update::update_ui(
                    state,
                    UiShellMessage::TenFoot(Message::FocusHeader).into(),
                );
            }
        }
        SpatialAction::Menu => {
            if !modal {
                if let Some(menu) = targets
                    .iter()
                    .find(|t| Some(&t.node.id) == before.as_ref())
                    .and_then(|t| t.menu.as_ref())
                {
                    return crate::domains::ui::menu::poster_menu_update(
                        state,
                        PosterMenuMessage::Open(menu.poster.clone()),
                    );
                }
            }
        }
        SpatialAction::Activate => {
            if let Some(target) = targets
                .iter()
                .find(|t| Some(&t.node.id) == before.as_ref())
                .cloned()
            {
                let scroll = follow(state, scene.surface, &target);
                let close = menu.map(|menu| {
                    crate::domains::ui::menu::poster_menu_update(
                        state,
                        PosterMenuMessage::Close(menu.poster),
                    )
                });
                if close.is_some() {
                    state.domains.ui.state.tenfoot_library.focus.pop_modal();
                    state.domains.ui.state.tenfoot_library.modal_scene = None;
                }
                let mut result =
                    crate::domains::ui::update::update_ui(state, target.action);
                result.task = Task::batch([
                    scroll,
                    result.task,
                    close.map_or_else(Task::none, |r| r.task),
                ]);
                return result;
            }
        }
    }
    if let Some(key) = state
        .domains
        .ui
        .state
        .tenfoot_library
        .focus
        .focused()
        .cloned()
    {
        if modal {
            state.domains.ui.state.tenfoot_library.selected_menu =
                match key.action.as_str() {
                    "details" => MenuButton::Details,
                    "save" => MenuButton::Save,
                    "connections" => MenuButton::Connections,
                    _ => MenuButton::Play,
                };
        }
        if let Some(target) = targets.iter().find(|t| t.node.id == key) {
            return DomainUpdateResult::task(follow(
                state,
                scene.surface,
                target,
            ));
        }
    }
    DomainUpdateResult::task(Task::none())
}

fn current_scene(state: &AppState) -> Option<Scene> {
    Some(match super::super::route(state) {
        Some(super::super::Route::Browse(_)) => {
            super::super::browse::scene(state)
        }
        Some(
            super::super::Route::Collections
            | super::super::Route::Collection(_),
        ) => super::super::collections::scene(state),
        _ => return None,
    })
}

pub(crate) fn back_to_top(state: &mut AppState) -> Task<DomainMessage> {
    let Some(scene) = current_scene(state) else {
        return Task::none();
    };
    // A grid can have pinned controls above its first row. Put the next
    // remote step on that row and replace the retained deep scroll anchor.
    let first = scene
        .targets
        .iter()
        .find(|t| t.item.is_some() || matches!(t.reveal, Some((_, false, 0.0))))
        .or_else(|| scene.targets.first());
    if let Some(surface) = scene.surface {
        let page = library_surface::retained_mut(state).surface_mut(surface);
        page.scroll_y = 0.0;
        page.focused = first.and_then(|t| t.item.clone());
        page.anchor = page.focused.clone();
    } else {
        crate::domains::ui::catalog::reset_grid_scroll(state);
    }
    register(state, &scene, &scene.targets, false);
    first.map_or_else(Task::none, |target| {
        let key = &target.node.id;
        state
            .domains
            .ui
            .state
            .tenfoot_library
            .focus
            .focus(key.clone());
        input_focus::main(widget_id(key))
    })
}

/// Explicit route entry/return registers a current graph and restores native
/// focus without changing an already-retained viewport or invoking an action.
pub fn prepare(state: &mut AppState) -> Task<DomainMessage> {
    if state.domains.ui.state.poster_menu_open.is_some()
        || state.domains.ui.state.collection_save.visible
    {
        return Task::none();
    }
    let Some(scene) = current_scene(state) else {
        return Task::none();
    };
    // A route entry restores native focus to a card or toolbar action.
    // Do not leave that command behind a previously focused scrollbar.
    library_surface::cursor::dismiss_remote(state);
    register(state, &scene, &scene.targets, scene.modal_close.is_some());
    state
        .domains
        .ui
        .state
        .tenfoot_library
        .focus
        .focused()
        .map_or_else(Task::none, |key| input_focus::main(widget_id(key)))
}

/// Shared root calls this before existing reducers capture a child caller.
/// Pointer activation joins the same semantic origin as remote activation;
/// pointer hover deliberately never changes the retained remote focus.
pub fn capture_action(state: &mut AppState, message: &UiMessage) {
    let subject = match message {
        UiMessage::Library(LibraryUiMessage::BrowseAction(
            library_ui::browse_actions::Message::Start(media, _),
        )) => Some(Subject::Browse(*media)),
        UiMessage::Collections(
            crate::domains::ui::collections::CollectionsMessage::MemberAction {
                collection_id,
                item_key,
                ..
            },
        ) => Some(Subject::Member(*collection_id, item_key.clone())),
        UiMessage::Shell(UiShellMessage::ViewCollection(id)) => {
            Some(Subject::Collection(*id))
        }
        _ => None,
    };
    let poster = match message {
        UiMessage::PosterMenu(
            PosterMenuMessage::Open(poster) | PosterMenuMessage::Start(poster),
        ) => Some(poster),
        _ => None,
    };
    if subject.is_none() && poster.is_none() {
        return;
    }
    let scene = match super::super::route(state) {
        Some(super::super::Route::Browse(_)) => {
            super::super::browse::scene(state)
        }
        Some(
            super::super::Route::Collections
            | super::super::Route::Collection(_),
        ) => super::super::collections::scene(state),
        _ => return,
    };
    let matches = |target: &&Target| {
        subject
            .as_ref()
            .is_some_and(|subject| target.subject.as_ref() == Some(subject))
            || poster.is_some_and(|poster| {
                target
                    .menu
                    .as_ref()
                    .is_some_and(|menu| menu.poster == *poster)
            })
    };
    let current = state.domains.ui.state.tenfoot_library.focus.focused();
    let target = scene
        .targets
        .iter()
        .filter(matches)
        .find(|target| Some(&target.node.id) == current)
        .or_else(|| scene.targets.iter().find(matches))
        .cloned();
    if let Some(target) = target {
        library_surface::cursor::dismiss_remote(state);
        if poster.is_some() {
            state.domains.ui.state.tenfoot_library.selected_menu =
                MenuButton::Play;
        }
        register(state, &scene, &scene.targets, false);
        state
            .domains
            .ui
            .state
            .tenfoot_library
            .focus
            .focus(target.node.id.clone());
        if let Some(surface) = scene.surface {
            let retained =
                library_surface::retained_mut(state).surface_mut(surface);
            retained.focused = target.item.clone();
            retained.anchor = target.item;
        }
    }
}
