//! Collection continuation composes below production navigation and Save.
use ferrex_model::MediaID;
use ferrex_player_ui::{
    common::messages::{CrossDomainEvent, DomainMessage},
    domains::ui::{
        collection_save::{CollectionSaveMessage, SavePresence},
        messages::UiMessage,
        shell_ui::UiShellMessage,
        tabs::TabState,
        types::ViewState,
    },
    infra::design_preview::{DesignPreviewMessage, collection_continuation::*},
    state::State,
};
use iced::{
    Task,
    widget::{operation::scroll_to, scrollable::AbsoluteOffset},
};
use uuid::Uuid;
pub(crate) fn message(action: Action) -> DomainMessage {
    DomainMessage::DesignPreview(DesignPreviewMessage::CollectionContinuation(
        action,
    ))
}
fn session(s: &State) -> Option<&Session> {
    s.design_preview.as_ref()?.continuation.as_ref()
}
fn session_mut(s: &mut State) -> Option<&mut Session> {
    s.design_preview.as_mut()?.continuation.as_mut()
}
fn account(state: &State) -> String {
    use ferrex_player_auth::types::AuthenticationFlow;
    let user = match &state.domains.auth.state.auth_flow {
        AuthenticationFlow::Authenticated { user, .. } => Some(user.id),
        _ => None,
    };
    format!(
        "{user:?}:{}:{:p}:{}",
        state.server_url,
        std::sync::Arc::as_ptr(&state.api_service),
        state.is_authenticated
    )
}
fn fingerprint(state: &State) -> String {
    let ui = &state.domains.ui.state;
    format!(
        "{:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{}",
        ui.scope,
        state.tab_manager.active_tab_id(),
        ui.sort_by,
        ui.sort_order,
        ui.selected_genres,
        ui.selected_decade,
        state.domains.search.state.query
    )
}
fn capture(state: &State) -> BrowseContext {
    let ui = &state.domains.ui.state;
    let (scroll, home_carousel) = match state.tab_manager.active_tab() {
        TabState::Collections(tab) => (
            if let ViewState::CollectionDetail { collection_id } = ui.view {
                Some((ferrex_player_ui::domains::ui::collections::collection_detail_scroll_id(collection_id),tab.detail_scroll.get(&collection_id).copied().unwrap_or(0.0)))
            } else {
                None
            },
            None,
        ),
        TabState::Home(home) => (
            Some((home.focus.scrollable_id.clone(), home.focus.scroll_y)),
            home.focus.active_carousel.clone(),
        ),
        tab => (
            tab.grid_state()
                .map(|g| (g.scrollable_id.clone(), g.scroll_position)),
            None,
        ),
    };
    BrowseContext {
        view: ui.view.clone(),
        depth: ui.navigation.depth(),
        scope: ui.scope,
        tab: state.tab_manager.active_tab_id(),
        library: ui.current_library_id,
        background: ui.background_shader_state.clone(),
        focus: ui.carousel_focus.clone(),
        home_carousel,
        scroll,
        fingerprint: fingerprint(state),
        sort_by: ui.sort_by,
        sort_order: ui.sort_order,
        genres: ui.selected_genres.clone(),
        decade: ui.selected_decade,
        query: state.domains.search.state.query.clone(),
    }
}
fn restore(state: &mut State) -> Task<DomainMessage> {
    let Some(origin) = session(state).and_then(|s| s.origin.clone()) else {
        return Task::none();
    };
    state.tab_manager.set_active_tab(origin.tab);
    let ui = &mut state.domains.ui.state;
    ui.view = origin.view;
    ui.scope = origin.scope;
    ui.current_library_id = origin.library;
    ui.background_shader_state = origin.background;
    ui.carousel_focus = origin.focus;
    ui.sort_by = origin.sort_by;
    ui.sort_order = origin.sort_order;
    ui.selected_genres = origin.genres;
    ui.selected_decade = origin.decade;
    state.domains.search.state.query = origin.query;
    ui.hovered_media_id = None;
    ui.poster_menu_open = None;
    match state.tab_manager.get_tab_mut(origin.tab) {
        Some(TabState::Home(home)) => {
            home.focus.active_carousel = origin.home_carousel;
            if let Some((_, y)) = &origin.scroll {
                home.focus.scroll_y = *y;
            }
        }
        Some(TabState::Library(lib)) => {
            if let Some((_, y)) = &origin.scroll {
                lib.grid_state.scroll_position = *y;
                lib.grid_state.calculate_visible_range();
            }
        }
        Some(TabState::Collections(tab)) => {
            if let ViewState::CollectionDetail { collection_id } =
                state.domains.ui.state.view
            {
                if let Some((_, y)) = &origin.scroll {
                    tab.detail_scroll.insert(collection_id, *y);
                }
            }
        }
        _ => {}
    }
    origin
        .scroll
        .map(|(id, y)| scroll_to(id, AbsoluteOffset { x: 0.0, y }))
        .unwrap_or_else(Task::none)
}

fn restore_workspace(state: &mut State) -> Task<DomainMessage> {
    let y = session(state).map(|s| s.scroll).unwrap_or(0.);
    Task::batch([
        restore(state),
        scroll_to(
            "collection-continuation-candidates",
            AbsoluteOffset { x: 0., y },
        ),
        ferrex_player_ui::common::input_focus::blur_search(state),
    ])
}
fn sync_account(state: &mut State) -> bool {
    let key = account(state);
    let authenticated = state.is_authenticated;
    let Some(s) = session_mut(state) else {
        return false;
    };
    if s.account.is_empty() {
        s.account = key;
        return authenticated;
    }
    if s.account != key || !authenticated {
        s.invalidate();
        s.route = Route::Away;
        s.origin = None;
        s.reference_search = None;
        s.membership.clear();
        s.unresolved.clear();
        s.review_save = None;
        s.notice = Some("Preview account changed. Reset to continue.".into());
        return false;
    }
    true
}
fn modal_open(state: &State) -> bool {
    state.domains.ui.state.collection_save.visible
        || state.domains.search.state.presentation.is_open()
}
fn run_ui(state: &mut State, message: UiShellMessage) -> Task<DomainMessage> {
    crate::update::update(state, DomainMessage::Ui(message.into()))
}
pub(crate) fn update(state: &mut State, action: Action) -> Task<DomainMessage> {
    update_scoped(state, action, false)
}
fn update_scoped(
    state: &mut State,
    action: Action,
    fenced: bool,
) -> Task<DomainMessage> {
    if !sync_account(state) {
        return Task::none();
    }
    if let Action::AtRevision {
        session: id,
        generation,
        revision,
        action,
    } = action
    {
        if session(state).unwrap().id != id
            || session(state).unwrap().generation != generation
            || session(state).unwrap().pool_revision != revision
        {
            return Task::none();
        }
        return update_scoped(state, *action, true);
    }
    if !fenced
        && matches!(
            action,
            Action::Save(_)
                | Action::Play(_)
                | Action::ReviewSave { .. }
                | Action::Inspect(_)
                | Action::Skip(_)
                | Action::Retain(_)
                | Action::SelectFeedback { .. }
                | Action::UseReference(_)
        )
    {
        return Task::none();
    }
    if matches!(action, Action::UseReference(_))
        && state.domains.ui.state.collection_save.visible
    {
        return Task::none();
    }
    if modal_open(state)
        && !matches!(action, Action::Received { .. } | Action::UseReference(_))
    {
        return Task::none();
    }
    if matches!(
        action,
        Action::Save(_)
            | Action::Inspect(_)
            | Action::Skip(_)
            | Action::Retain(_)
            | Action::Play(_)
            | Action::SelectFeedback {
                occurrence: Some(_),
                ..
            }
    ) {
        if let Some(index) = session(state)
            .unwrap()
            .controls()
            .iter()
            .position(|(_, a)| a == &action)
        {
            session_mut(state).unwrap().focus = index;
        }
    }
    match action {
        Action::BeginReference(reference) => {
            let s = session(state).unwrap();
            if !matches!(state.domains.ui.state.view,ViewState::CollectionDetail{collection_id}if collection_id==s.destination)
                || !s.is_member(reference)
                || s.work(reference).is_none()
            {
                return Task::none();
            }
            let origin = capture(state);
            let s = session_mut(state).unwrap();
            s.origin = Some(origin);
            s.route = Route::Exploration;
            s.pending_reference = Some(reference);
            s.references.clear();
        }
        Action::ReviewSave { media, destination } => {
            if !session(state)
                .unwrap()
                .unresolved
                .contains(&(media, destination))
            {
                return Task::none();
            }
            session_mut(state).unwrap().review_save =
                Some((media, destination));
            return crate::update::update(
                state,
                DomainMessage::Ui(CollectionSaveMessage::Open(media).into()),
            );
        }
        Action::Begin { reference, aspect } => {
            let s = session(state).unwrap();
            if !matches!(state.domains.ui.state.view,ViewState::CollectionDetail{collection_id}if collection_id==s.destination)
                || s.work(reference).is_none()
                || !s.is_member(reference)
                || !s.facets.iter().any(|f| f.id == aspect)
            {
                return Task::none();
            }
            let origin = capture(state);
            let s = session_mut(state).unwrap();
            s.origin = Some(origin);
            s.references = vec![Reference {
                media: reference,
                aspect,
            }];
            s.route = Route::Exploration;
            return update_scoped(
                state,
                Action::Request(Operation::Initial),
                true,
            );
        }
        Action::Request(op) => {
            if session(state).unwrap().route != Route::Exploration
                || (op == Operation::Initial
                    && session(state).unwrap().references.is_empty())
            {
                return Task::none();
            }
            let generation = state.design_preview.as_ref().unwrap().generation;
            let Some((ticket, result)) = session_mut(state).unwrap().begin(op)
            else {
                return Task::none();
            };
            return crate::design_preview::fence(
                Task::perform(
                    async move {
                        tokio::time::sleep(std::time::Duration::from_millis(
                            220,
                        ))
                        .await;
                        (ticket, result)
                    },
                    |(ticket, result)| {
                        message(Action::Received { ticket, result })
                    },
                ),
                generation,
            );
        }
        Action::Received { ticket, result } => {
            let anchor = if session(state).unwrap().pending.as_ref()
                == Some(&ticket)
                && let Operation::ReplaceOccurrence(id) = ticket.operation
            {
                Some(id)
            } else {
                None
            };
            session_mut(state).unwrap().receive(ticket, result);
            if let Some(id) = anchor {
                let s = session_mut(state).unwrap();
                if let Some(index) = s
                    .controls()
                    .iter()
                    .position(|(_, a)| *a == Action::Inspect(id))
                {
                    s.focus = index;
                }
            }
        }
        Action::Retry => {
            let op = session(state).unwrap().last_operation.clone();
            return update_scoped(state, Action::Request(op), true);
        }
        Action::Cancel => {
            let s = session_mut(state).unwrap();
            let selected=s.pending.as_ref().is_some_and(|t|matches!(t.operation,Operation::ReplaceOccurrence(id) if s.draft.as_ref().is_some_and(|d|d.occurrence==Some(id))));
            s.invalidate();
            s.scope_open = selected;
        }
        Action::CancelScope => {
            let s = session_mut(state).unwrap();
            s.invalidate();
            s.scope_open = false;
            s.pending_reference = None;
        }
        Action::SetOutcome(outcome) => {
            session_mut(state).unwrap().next_outcome = outcome
        }
        Action::Skip(id) => {
            session_mut(state).unwrap().decide(id, Decision::Skipped)
        }
        Action::Retain(id) => {
            session_mut(state).unwrap().decide(id, Decision::Retained)
        }
        Action::Undo => {
            session_mut(state).unwrap().undo();
        }
        Action::SelectFeedback {
            occurrence,
            facet,
            direction,
        } => {
            let s = session_mut(state).unwrap();
            if !s.facets.iter().any(|f| f.id == facet)
                || occurrence.is_some_and(|id| s.occurrence(id).is_none())
            {
                return Task::none();
            }
            s.draft = Some(Feedback {
                occurrence,
                facet,
                direction,
                scope: Scope::NextSuggestions,
            });
            s.scope_open = true;
        }
        Action::ChooseScope(scope) => {
            let s = session_mut(state).unwrap();
            let Some(d) = s.draft.as_mut() else {
                return Task::none();
            };
            if let Scope::ThisSuggestion(id) = scope {
                if d.occurrence != Some(id) {
                    return Task::none();
                }
            }
            d.scope = scope.clone();
            s.scope_open = false;
            let operation = match scope {
                Scope::ThisSuggestion(id) => {
                    Some(Operation::ReplaceOccurrence(id))
                }
                Scope::RemainingSuggestions => Some(Operation::ReviseRemaining),
                Scope::NextSuggestions => None,
            };
            if let Some(op) = operation {
                return update_scoped(state, Action::Request(op), true);
            }
            let d = s.draft.take().unwrap();
            s.future_facet = Some(d.facet.clone());
            s.feedback.push(d);
        }
        Action::ApplyRemaining => session_mut(state).unwrap().apply_remaining(),
        Action::Play(id) => {
            let Some(media) =
                session(state).unwrap().occurrence(id).map(|o| o.media)
            else {
                return Task::none();
            };
            use ferrex_player_ui::domains::ui::playback_ui::PlaybackMessage;
            let action = match media {
                MediaID::Movie(_) => PlaybackMessage::PlayMediaWithId(media),
                MediaID::Series(id) => {
                    PlaybackMessage::PlaySeriesNextEpisode(id)
                }
                _ => return Task::none(),
            };
            session_mut(state).unwrap().invalidate();
            session_mut(state).unwrap().route = Route::Away;
            return crate::update::update(
                state,
                DomainMessage::Ui(action.into()),
            );
        }
        Action::Save(id) => {
            let Some(media) =
                session(state).unwrap().occurrence(id).map(|o| o.media)
            else {
                return Task::none();
            };
            return crate::update::update(
                state,
                DomainMessage::Ui(CollectionSaveMessage::Open(media).into()),
            );
        }
        Action::Inspect(id) => {
            let Some(media) =
                session(state).unwrap().occurrence(id).map(|o| o.media)
            else {
                return Task::none();
            };
            let s = session_mut(state).unwrap();
            s.invalidate();
            s.route = Route::Inspect;
            let action = match media {
                MediaID::Movie(id) => UiShellMessage::ViewMovieDetails(id),
                MediaID::Series(id) => UiShellMessage::ViewTvShow(id),
                _ => return Task::none(),
            };
            return run_ui(state, action);
        }
        Action::ViewCollection => {
            let s = session_mut(state).unwrap();
            if s.route == Route::Exploration {
                s.collection_return_focus = Some(s.focus);
            }
            s.invalidate();
            s.reference_search = None;
            s.route = Route::Collection;
            let id = s.destination;
            let restore_task = restore(state);
            let open = run_ui(state, UiShellMessage::ViewCollection(id));
            // Save owns the acknowledged membership, while this collection's
            // original loaded cache can still contain the entry-time members.
            // Revisit through the existing account/generation-fenced reads;
            // never restore cached items from the captured browse origin.
            let detail =
                ferrex_player_ui::domains::ui::collections::start_collection_detail_load(
                    state, id,
                );
            let items =
                ferrex_player_ui::domains::ui::collections::start_collection_items_load(
                    state, id, None, false,
                );
            return Task::batch([restore_task,open,detail,items,ferrex_player_ui::domains::ui::collections::restore_collection_detail_scroll(state,id)]);
        }
        Action::Resume | Action::Return => {
            let s = session_mut(state).unwrap();
            if s.origin.is_none()
                || (s.pool.is_empty() && s.pending_reference.is_none())
            {
                return Task::none();
            }
            s.invalidate();
            s.reference_search = None;
            if s.route == Route::Collection {
                s.focus = s.collection_return_focus.take().unwrap_or(s.focus);
            }
            s.route = Route::Exploration;
            return restore_workspace(state);
        }
        Action::OpenReferenceSearch(query) => {
            if session(state).unwrap().route != Route::Exploration {
                return Task::none();
            }
            session_mut(state).unwrap().invalidate();
            let task = ferrex_player_ui::update::update(
                state,
                DomainMessage::Ui(
                    UiShellMessage::OpenSearchOverlayWithSeed(query).into(),
                ),
            );
            let search = state.domains.search.state.clone();
            let s = session_mut(state).unwrap();
            s.route = Route::ReferenceSearch;
            s.reference_search = Some(ReferenceSearch {
                session: s.id,
                account: s.account.clone(),
                generation: s.generation,
                search,
                selected: None,
            });
            return task;
        }
        Action::UseReference(media) => {
            let s = session(state).unwrap();
            let Some(context) = &s.reference_search else {
                return Task::none();
            };
            if s.route != Route::ReferenceSearch
                || context.session != s.id
                || context.account != s.account
                || context.generation != s.generation
                || s.work(media).is_none()
            {
                return Task::none();
            }
            let valid = if state.domains.search.state.presentation.is_open() {
                state.domains.search.state.results.iter().any(|r| {
                    r.media_ref.as_ref().and_then(
                        ferrex_player_ui::domains::ui::collection_save::search_media_id,
                    ) == Some(media)
                })
            } else {
                context.selected == Some(media)
                    && matches!(state.domains.ui.state.view,ViewState::MovieDetail{movie_id,..}if MediaID::Movie(movie_id)==media)
                    || context.selected == Some(media)
                        && matches!(state.domains.ui.state.view,ViewState::SeriesDetail{series_id,..}if MediaID::Series(series_id)==media)
            };
            if !valid {
                return Task::none();
            }
            let close = ferrex_player_ui::update::update(
                state,
                DomainMessage::Ui(UiShellMessage::CloseSearch.into()),
            );
            let s = session_mut(state).unwrap();
            s.pending_reference = Some(media);
            s.route = Route::Exploration;
            return Task::batch([close, restore_workspace(state)]);
        }
        Action::ChooseReferenceAspect(aspect) => {
            let s = session_mut(state).unwrap();
            if !s.facets.iter().any(|f| f.id == aspect) {
                return Task::none();
            }
            let Some(media) = s.pending_reference.take() else {
                return Task::none();
            };
            s.future_facet = Some(aspect.clone());
            s.references.push(Reference { media, aspect });
            s.reference_search = None;
            if s.pool.is_empty() {
                return update_scoped(
                    state,
                    Action::Request(Operation::Initial),
                    true,
                );
            }
        }
        Action::Traverse(backward) => {
            let s = session_mut(state).unwrap();
            let count = s.controls().len();
            if count > 0 {
                s.focus = if backward {
                    (s.focus + count - 1) % count
                } else {
                    (s.focus + 1) % count
                }
            }
        }
        Action::Activate => {
            let s = session(state).unwrap();
            let controls = s.controls();
            if let Some((_, action)) =
                controls.get(s.focus % controls.len().max(1))
            {
                return update_scoped(state, action.clone(), true);
            }
        }
        Action::Scroll(y) => session_mut(state).unwrap().scroll = y.max(0.),
        Action::AtRevision { .. } => unreachable!(),
    }
    Task::none()
}
#[derive(Debug, Clone)]
pub(crate) struct ReturnTicket {
    session: Uuid,
    back: bool,
    modal: bool,
}
pub(crate) fn return_ticket(
    state: &State,
    message: &DomainMessage,
) -> Option<ReturnTicket> {
    Some(ReturnTicket {
        session: session(state)?.id,
        back: matches!(
            message,
            DomainMessage::Ui(UiMessage::Shell(UiShellMessage::NavigateBack))
        ),
        modal: modal_open(state),
    })
}
pub(crate) fn before_navigation(
    state: &mut State,
    message: &DomainMessage,
) -> Option<Task<DomainMessage>> {
    if session(state).is_none() || !sync_account(state) {
        return None;
    }
    let route = session(state)?.route;
    if let ViewState::CollectionDetail { collection_id } =
        state.domains.ui.state.view
    {
        let media = match message {
            DomainMessage::Ui(UiMessage::Shell(
                UiShellMessage::ViewMovieDetails(id),
            )) => Some(MediaID::Movie(*id)),
            DomainMessage::Ui(UiMessage::Shell(
                UiShellMessage::ViewTvShow(id),
            )) => Some(MediaID::Series(*id)),
            _ => None,
        };
        if let Some(media) = media {
            ferrex_player_ui::domains::ui::collections::remember_collection_member_focus(
                state,
                collection_id,
                media,
            );
        }
    }
    match message {
        DomainMessage::Ui(UiMessage::CollectionSave(
            CollectionSaveMessage::Choose(_)
            | CollectionSaveMessage::Activate(
                ferrex_player_ui::domains::ui::collection_save::SaveActionKind::ChangeDestination,
            )
            | CollectionSaveMessage::Dismiss,
        )) => {
            session_mut(state)?.review_save = None;
        }
        DomainMessage::Ui(UiMessage::Shell(
            UiShellMessage::OpenSearchOverlay
            | UiShellMessage::OpenSearchOverlayWithSeed(_),
        )) => {
            let s = session_mut(state)?;
            s.invalidate();
            s.reference_search = None;
            if s.route == Route::ReferenceSearch {
                s.route = Route::Exploration;
            }
        }
        DomainMessage::Search(
            ferrex_player_ui::domains::search::SearchMessage::SelectCurrent,
        ) if route == Route::ReferenceSearch
            && !state.domains.search.state.save_focused =>
        {
            let selected =
                state
                    .domains
                    .search
                    .state
                    .get_selected()
                    .and_then(|result| {
                        result.media_ref.as_ref().and_then(
                        ferrex_player_ui::domains::ui::collection_save::search_media_id,
                    )
                    });
            let search = state.domains.search.state.clone();
            if let Some(context) = session_mut(state)?.reference_search.as_mut()
            {
                context.selected = selected;
                context.search = search;
            }
        }
        DomainMessage::Search(
            ferrex_player_ui::domains::search::SearchMessage::SelectResult(media),
        ) if route == Route::ReferenceSearch => {
            let selected =
                ferrex_player_ui::domains::ui::collection_save::search_media_id(media);
            let search = state.domains.search.state.clone();
            if let Some(context) = session_mut(state)?.reference_search.as_mut()
            {
                context.selected = selected;
                context.search = search;
            }
        }
        DomainMessage::Ui(UiMessage::Shell(UiShellMessage::CloseSearch))
            if route == Route::ReferenceSearch
                && session(state)?
                    .reference_search
                    .as_ref()
                    .is_some_and(|c| c.selected.is_none()) =>
        {
            let s = session_mut(state)?;
            s.reference_search = None;
            s.route = Route::Exploration;
        }
        DomainMessage::Event(CrossDomainEvent::NavigateToMedia(media))
        | DomainMessage::Event(CrossDomainEvent::RequestMediaDetails(media))
            if route == Route::ReferenceSearch =>
        {
            let selected =
                ferrex_player_ui::domains::ui::collection_save::search_media_id(media);
            let search = state.domains.search.state.clone();
            if let Some(context) = session_mut(state)?.reference_search.as_mut()
            {
                if context.selected.is_none() {
                    context.selected = selected;
                    context.search = search;
                }
            }
        }
        DomainMessage::Ui(UiMessage::Shell(
            UiShellMessage::ViewMovieDetails(_) | UiShellMessage::ViewTvShow(_),
        )) if route == Route::Exploration && !modal_open(state) => {
            let s = session_mut(state)?;
            s.invalidate();
            s.route = Route::Inspect;
        }
        DomainMessage::Ui(UiMessage::Shell(UiShellMessage::NavigateBack))
            if route == Route::Exploration && !modal_open(state) =>
        {
            return Some(update_scoped(state, Action::ViewCollection, true));
        }
        DomainMessage::Ui(UiMessage::CollectionSave(
            CollectionSaveMessage::Activate(
                ferrex_player_ui::domains::ui::collection_save::SaveActionKind::ViewCollection,
            ),
        )) if state.domains.ui.state.collection_save.visible
            && state.domains.ui.state.collection_save.offers(
                ferrex_player_ui::domains::ui::collection_save::SaveActionKind::ViewCollection,
            ) =>
        {
            let id = state
                .domains
                .ui
                .state
                .collection_save
                .projection()
                .and_then(|p| p.destination);
            let s = session_mut(state)?;
            if s.route == Route::Exploration {
                s.collection_return_focus = Some(s.focus);
            }
            s.invalidate();
            s.reference_search = None;
            s.route = if id == Some(s.destination) {
                Route::Collection
            } else {
                Route::Away
            };
        }
        DomainMessage::Ui(UiMessage::Shell(
            UiShellMessage::ViewCollection(id),
        )) => {
            let s = session_mut(state)?;
            s.invalidate();
            s.reference_search = None;
            s.route = if *id == s.destination {
                Route::Collection
            } else {
                Route::Away
            };
        }
        DomainMessage::Ui(UiMessage::Shell(
            UiShellMessage::NavigateHome
            | UiShellMessage::SelectScope(_)
            | UiShellMessage::SelectLibraryAndMode(_),
        )) => {
            let s = session_mut(state)?;
            s.invalidate();
            s.reference_search = None;
            s.route = Route::Away;
        }
        _ => {}
    }
    None
}
pub(crate) fn after_navigation(
    state: &mut State,
    ticket: Option<ReturnTicket>,
) -> Task<DomainMessage> {
    if session(state).is_none() || !sync_account(state) {
        return Task::none();
    }
    let projection = state
        .domains
        .ui
        .state
        .collection_save
        .projection()
        .and_then(|p| Some((p.media, p.destination?, p.presence)))
        .and_then(|(media, destination, presence)| {
            let presence = match presence {
                Some(SavePresence::Unconfirmed) => Some(Presence::Unconfirmed),
                Some(SavePresence::Present) => Some(Presence::Present),
                Some(SavePresence::Absent) => Some(Presence::Absent),
                None => None,
            };
            presence.map(|presence| (media, destination, presence))
        });
    if let Some((m, d, p)) = projection {
        let s = session_mut(state).unwrap();
        let controls = s.controls();
        let previous = (s.route == Route::Exploration)
            .then(|| {
                controls
                    .get(s.focus % controls.len().max(1))
                    .map(|(_, a)| a.clone())
            })
            .flatten();
        s.observe_membership(m, d, p);
        if let Some(previous) = previous {
            let controls = s.controls();
            let fallback = match previous {
                Action::Save(id) | Action::Skip(id) => Action::Inspect(id),
                ref a => a.clone(),
            };
            if let Some(index) = controls
                .iter()
                .position(|(_, a)| *a == previous)
                .or_else(|| controls.iter().position(|(_, a)| *a == fallback))
            {
                s.focus = index;
            }
        }
    }
    if let Some((media, destination)) = session(state).unwrap().review_save {
        let save = &state.domains.ui.state.collection_save;
        let visible = save.visible;
        let next = save.offers(
            ferrex_player_ui::domains::ui::collection_save::SaveActionKind::NextPage,
        );
        let projection = save.projection().filter(|p| {
            p.media == media && p.choosing && p.destination != Some(destination)
        });
        if !visible {
            session_mut(state).unwrap().review_save = None;
        } else if let Some(p) = projection {
            // The chooser pages on the controller; walk forward to the reviewed destination.
            let message = if p.rows.contains(&destination) {
                session_mut(state).unwrap().review_save = None;
                CollectionSaveMessage::Choose(destination)
            } else if next {
                CollectionSaveMessage::Activate(ferrex_player_ui::domains::ui::collection_save::SaveActionKind::NextPage)
            } else {
                session_mut(state).unwrap().review_save = None;
                return Task::none();
            };
            return Task::done(DomainMessage::Ui(message.into()));
        }
    }
    let collection_back = ticket.as_ref().is_some_and(|t| t.back && !t.modal);
    if let Some(t) = ticket {
        let s = session(state).unwrap();
        if t.session == s.id
            && t.back
            && !t.modal
            && s.origin.as_ref().is_some_and(|o| {
                format!("{:?}", o.view)
                    == format!("{:?}", state.domains.ui.state.view)
                    && o.depth == state.domains.ui.state.navigation.depth()
            })
        {
            if s.route == Route::Inspect {
                return update_scoped(state, Action::Return, true);
            }
            if s.route == Route::ReferenceSearch {
                if let Some(context) = s.reference_search.clone() {
                    let y = context.search.window_scroll_offset;
                    let escape_pending = context.search.escape_pending;
                    state.domains.search.state = context.search;
                    let focus = if escape_pending {
                        ferrex_player_ui::common::input_focus::blur_search(
                            state,
                        )
                    } else {
                        ferrex_player_ui::domains::ui::windows::focus::focus_active_search_input(state)
                    };
                    return Task::batch([scroll_to(ferrex_player_ui::domains::search::types::SEARCH_RESULTS_SCROLL_ID,AbsoluteOffset{x:0.0,y}),focus]);
                }
            }
        }
    }
    if collection_back {
        if let ViewState::CollectionDetail { collection_id } =
            state.domains.ui.state.view
        {
            return Task::batch([ferrex_player_ui::domains::ui::collections::restore_collection_detail_scroll(state,collection_id),ferrex_player_ui::domains::ui::collections::restore_collection_member_focus(state,collection_id)]);
        }
    }
    Task::none()
}
pub(crate) fn owns_keyboard(state: &State) -> bool {
    session(state).is_some_and(|s| s.route == Route::Exploration)
        && !modal_open(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{
            AppConfig,
            presets::{PlayerScenario, collection_continuation as fixture},
        },
        design_preview::{DesignPreviewConfig, boot_from_preset},
    };
    use ferrex_player_ui::domains::search::{
        SearchMessage, SearchResponse, types::SearchMediaTab,
    };
    use ferrex_player_ui::domains::ui::shell_ui::navigation;
    fn state() -> State {
        // Navigation and selection use the real catalog without the visual preview's local posters.
        let config = AppConfig::new("http://127.0.0.1:9").with_test_stubs(true);
        let (mut state, _) = fixture::fixture_with_posters(&config, false);
        // Give the detail its real navigation frame so Back can restore it.
        let detail = state.domains.ui.state.view.clone();
        state.domains.ui.state.view = ViewState::Library;
        let _ = navigation::open(&mut state, detail, None)
            .expect("open the collection frame");
        boot_from_preset(
            (state, Task::none()),
            &DesignPreviewConfig {
                bundle: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../design/tokens.json"),
                scenario: PlayerScenario::DesktopCollectionContinuation,
                viewport: iced::Size::new(1440., 1000.),
                capture_dir: std::env::temp_dir()
                    .join("ferrex-continuation-controller"),
                auto_capture: false,
                session_checkpoint: None,
            },
        )
        .0
    }
    async fn complete(s: &mut State, task: Task<DomainMessage>) {
        use iced::futures::StreamExt;
        let mut tasks = vec![task];
        let mut delivered = 0;
        while let Some(task) = tasks.pop() {
            if let Some(mut stream) =
                iced_test::runtime::task::into_stream(task)
            {
                while let Some(action) = stream.next().await {
                    if let iced_test::runtime::Action::Output(message) = action
                    {
                        delivered += 1;
                        assert!(
                            delivered < 64,
                            "bounded production completion chain"
                        );
                        tasks.push(crate::update::update(s, message));
                    }
                }
            }
        }
    }

    fn begin(s: &mut State) {
        let a = Action::Begin {
            reference: fixture::media_id("movie-09"),
            aspect: "world-rules".into(),
        };
        let _ = update(s, a);
        let ticket = session(s).unwrap().pending.clone().unwrap();
        let results = session(s)
            .unwrap()
            .authored_routes
            .iter()
            .find(|r| r.operation == OperationKind::Initial)
            .unwrap()
            .results
            .clone();
        let _ = update(
            s,
            Action::Received {
                ticket,
                result: Ok(results),
            },
        );
    }
    #[test]
    fn continuation_stale_pointer_and_account_replacement_are_fenced() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _cx = rt.enter();
        let mut s = state();
        begin(&mut s);
        let id = session(&s).unwrap().pool[0].id;
        let old = session(&s).unwrap().bind(Action::Save(id));
        session_mut(&mut s).unwrap().generation += 1;
        let _ = update(&mut s, old);
        assert!(!s.domains.ui.state.collection_save.visible);
        let _ = update(&mut s, Action::Request(Operation::Append));
        let ticket = session(&s).unwrap().pending.clone().unwrap();
        s.api_service = std::sync::Arc::new(
            ferrex_player_ui::infra::testing::stubs::TestApiService::new(
                "http://127.0.0.1:9",
            ),
        );
        let _ = update(
            &mut s,
            Action::Received {
                ticket,
                result: Ok(vec![]),
            },
        );
        assert_eq!(session(&s).unwrap().route, Route::Away);
        assert!(session(&s).unwrap().pending.is_none());
        assert!(session(&s).unwrap().origin.is_none());
    }
    #[test]
    fn continuation_reference_detail_back_retains_exact_search_without_membership()
     {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _cx = rt.enter();
        let mut s = state();
        begin(&mut s);
        let _ = update(&mut s, Action::OpenReferenceSearch("Castle".into()));
        let id = fixture::media_id("series-10");
        let media = s.domains.library.state.repo_accessor.get(&id).unwrap();
        s.domains.search.state.query = "Castle".into();
        s.domains.search.state.set_media_tab(SearchMediaTab::Series);
        drop(
            ferrex_player_ui::domains::ui::search_sessions::result_route(
                &mut s, true,
            ),
        );
        s.domains.search.state.results = vec![SearchResponse {
            media_ref: Some(media.clone()),
            title: "Castle".into(),
            subtitle: None,
            year: Some(2009),
            poster_url: None,
            match_label: "Fixture title match".into(),
            search_match: None,
            group_id: format!("series:{}", id.as_uuid()),
            is_episode_match: false,
            discovery_facts: Vec::new(),
            discovery_interpretation: None,
            discovery_selection_rationale: None,
            match_field: ferrex_core::query::types::SearchField::All,
            library_id: None,
        }];
        s.domains.search.state.selected_index = Some(0);
        s.domains.search.state.window_scroll_offset = 37.;
        let members = session(&s).unwrap().membership.len();
        let selection = crate::update::update(
            &mut s,
            DomainMessage::Search(SearchMessage::SelectCurrent),
        );
        let context = session(&s).unwrap().reference_search.as_ref().unwrap();
        assert_eq!(context.selected, Some(id));
        assert_eq!(context.search.window_scroll_offset, 37.);
        let MediaID::Series(series_id) = id else {
            panic!()
        };
        // Follow the scoped detail task produced by the search result. A
        // separate CloseSearch here would dismiss the frame Back must restore.
        rt.block_on(complete(&mut s, selection));
        assert!(matches!(
            s.domains.ui.state.view,
            ViewState::SeriesDetail { series_id: actual } if actual == series_id
        ));
        assert!(!s.domains.search.state.presentation.is_open());
        let back = crate::update::update(
            &mut s,
            DomainMessage::Ui(UiShellMessage::NavigateBack.into()),
        );
        rt.block_on(complete(&mut s, back));
        assert!(
            s.domains.search.state.presentation.is_open(),
            "Expected the reference search above {:?}, depth {}, route {:?}",
            s.domains.ui.state.view,
            s.domains.ui.state.navigation.depth(),
            session(&s).unwrap().route,
        );
        assert_eq!(s.domains.search.state.query, "Castle");
        assert_eq!(s.domains.search.state.window_scroll_offset, 37.);
        assert_eq!(s.domains.search.state.selected_index, Some(0));
        assert_eq!(session(&s).unwrap().membership.len(), members);
        assert!(
            session(&s)
                .unwrap()
                .references
                .iter()
                .all(|r| r.media != id)
        );
        let _ = crate::update::update(
            &mut s,
            DomainMessage::Ui(UiShellMessage::OpenSearchOverlay.into()),
        );
        assert!(session(&s).unwrap().reference_search.is_none());
        let action = session(&s).unwrap().bind(Action::UseReference(id));
        let _ = update(&mut s, action);
        assert!(session(&s).unwrap().pending_reference.is_none());
    }
    #[test]
    fn continuation_leave_resume_keeps_pool_and_collection_scroll() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _cx = rt.enter();
        let mut s = state();
        let destination = session(&s).unwrap().destination;
        let _=crate::update::update(&mut s,DomainMessage::Ui(ferrex_player_ui::domains::ui::collections::CollectionsMessage::DetailScrolled(destination,91.).into()));
        begin(&mut s);
        let pool = session(&s).unwrap().pool.clone();
        session_mut(&mut s).unwrap().focus = 3;
        let _ = update(&mut s, Action::Request(Operation::Append));
        let ticket = session(&s).unwrap().pending.clone().unwrap();
        let _ = update(&mut s, Action::ViewCollection);
        let _ = update(&mut s, Action::Traverse(false));
        let _ = update(
            &mut s,
            Action::Received {
                ticket,
                result: Ok(vec![]),
            },
        );
        let _ = update(&mut s, Action::Resume);
        assert_eq!(session(&s).unwrap().pool, pool);
        assert_eq!(session(&s).unwrap().route, Route::Exploration);
        assert_eq!(session(&s).unwrap().focus, 3);
        assert_eq!(
            ferrex_player_ui::domains::ui::collections::collections_tab(&s)
                .unwrap()
                .detail_scroll
                .get(&destination),
            Some(&91.)
        );
        assert!(session(&s).unwrap().pending.is_none());
    }
    #[test]
    fn continuation_initial_reference_is_explicit_and_unknown_recovery_survives_replacement()
     {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _cx = rt.enter();
        let mut s = state();
        let lego = fixture::media_id("movie-09");
        let action = session(&s).unwrap().bind(Action::BeginReference(lego));
        let _ = update(&mut s, action);
        assert_eq!(session(&s).unwrap().pending_reference, Some(lego));
        assert!(session(&s).unwrap().references.is_empty());
        assert!(session(&s).unwrap().pending.is_none());
        let action = session(&s)
            .unwrap()
            .bind(Action::ChooseReferenceAspect("world-rules".into()));
        let _ = update(&mut s, action);
        assert_eq!(session(&s).unwrap().references[0].media, lego);
        assert!(session(&s).unwrap().pending.is_some());
        let ticket = session(&s).unwrap().pending.clone().unwrap();
        let results = session(&s)
            .unwrap()
            .authored_routes
            .iter()
            .find(|r| r.operation == OperationKind::Initial)
            .unwrap()
            .results
            .clone();
        let _ = update(
            &mut s,
            Action::Received {
                ticket,
                result: Ok(results),
            },
        );
        let occurrence = session(&s).unwrap().pool[0].clone();
        let destination = session(&s).unwrap().destination;
        session_mut(&mut s).unwrap().observe_membership(
            occurrence.media,
            destination,
            Presence::Unconfirmed,
        );
        session_mut(&mut s).unwrap().pool[0].media =
            fixture::media_id("series-11");
        session_mut(&mut s).unwrap().pool[0].revision += 1;
        assert!(
            session(&s)
                .unwrap()
                .pool
                .iter()
                .all(|o| o.media != occurrence.media)
        );
        let action = session(&s).unwrap().bind(Action::ReviewSave {
            media: occurrence.media,
            destination,
        });
        let _ = update(&mut s, action);
        assert_eq!(
            s.domains
                .ui
                .state
                .collection_save
                .projection()
                .map(|p| p.media),
            Some(occurrence.media)
        );
        assert!(s.domains.ui.state.collection_save.visible);
        assert_eq!(
            session(&s).unwrap().review_save,
            Some((occurrence.media, destination))
        );
    }

    #[test]
    fn continuation_selected_cancel_retains_scope_and_stale_reply_keeps_focus()
    {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _cx = rt.enter();
        let mut s = state();
        begin(&mut s);
        let slot = session(&s)
            .unwrap()
            .pool
            .iter()
            .find(|o| o.media == fixture::media_id("series-07"))
            .unwrap()
            .id;
        let pool = session(&s).unwrap().pool.clone();
        let action = session(&s).unwrap().bind(Action::SelectFeedback {
            occurrence: Some(slot),
            facet: "animation".into(),
            direction: Direction::Less,
        });
        let _ = update(&mut s, action);
        let _ =
            update(&mut s, Action::ChooseScope(Scope::ThisSuggestion(slot)));
        let ticket = session(&s).unwrap().pending.clone().unwrap();
        let _ = update(&mut s, Action::Cancel);
        assert!(session(&s).unwrap().scope_open);
        assert!(session(&s).unwrap().pending.is_none());
        assert_eq!(
            session(&s).unwrap().draft.as_ref().unwrap().occurrence,
            Some(slot)
        );
        assert_eq!(session(&s).unwrap().pool, pool);
        let _ = update(&mut s, Action::CancelScope);
        let _ = update(&mut s, Action::Traverse(false));
        let focus = session(&s).unwrap().focus;
        let _ = update(
            &mut s,
            Action::Received {
                ticket,
                result: Ok(vec![fixture::media_id("series-11")]),
            },
        );
        assert_eq!(session(&s).unwrap().focus, focus);
        assert_eq!(session(&s).unwrap().pool, pool);
        assert!(!session(&s).unwrap().scope_open);
        let old = session(&s).unwrap().bind(Action::Save(slot));
        let _ =
            update(&mut s, Action::ChooseScope(Scope::ThisSuggestion(slot)));
        let ticket = session(&s).unwrap().pending.clone().unwrap();
        let _ = update(
            &mut s,
            Action::Received {
                ticket,
                result: Ok(vec![fixture::media_id("series-11")]),
            },
        );
        let _ = update(&mut s, old);
        assert!(
            !s.domains.ui.state.collection_save.visible,
            "stale poster Save cannot target replacement media"
        );
    }

    #[test]
    fn continuation_canonical_save_revisit_refreshes_loaded_cache_and_resumes_focus()
     {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _cx = rt.enter();
        let mut s = state();
        begin(&mut s);
        let occurrence = session(&s).unwrap().pool[0].clone();
        let destination = session(&s).unwrap().destination;
        let action = session(&s).unwrap().bind(Action::Save(occurrence.id));
        let task = update(&mut s, action);
        rt.block_on(complete(&mut s, task));
        for message in [
            CollectionSaveMessage::Choose(destination),
            CollectionSaveMessage::Activate(
                ferrex_player_ui::domains::ui::collection_save::SaveActionKind::Submit,
            ),
        ] {
            let task = crate::update::update(
                &mut s,
                DomainMessage::Ui(message.into()),
            );
            rt.block_on(complete(&mut s, task));
        }
        assert_eq!(
            s.domains
                .ui
                .state
                .collection_save
                .projection()
                .and_then(|p| p.presence),
            Some(SavePresence::Present)
        );
        assert!(
            s.domains.ui.state.collection_save.offers(
                ferrex_player_ui::domains::ui::collection_save::SaveActionKind::Undo,
            )
        );
        let focus = session(&s).unwrap().focus;
        let task = crate::update::update(
            &mut s,
            DomainMessage::Ui(
                CollectionSaveMessage::Activate(
                    ferrex_player_ui::domains::ui::collection_save::SaveActionKind::ViewCollection,
                )
                .into(),
            ),
        );
        assert_eq!(session(&s).unwrap().route, Route::Collection);
        let tab =
            ferrex_player_ui::domains::ui::collections::collections_tab(&s)
                .unwrap();
        assert!(matches!(
            tab.detail_state(destination),
            ferrex_player_ui::domains::ui::tabs::state::CollectionDetailLoadState::Loading
        ));
        assert!(matches!(
            tab.item_state(destination).load_state,
            ferrex_player_ui::domains::ui::tabs::state::CollectionItemsLoadState::Loading
        ));
        assert_eq!(
            s.domains.ui.state.collection_save.view.recent.len(),
            1,
            "the saved operation stays in the recent list"
        );
        assert!(!s.domains.ui.state.collection_save.visible);
        rt.block_on(complete(&mut s, task));
        let items =
            &ferrex_player_ui::domains::ui::collections::collections_tab(&s)
                .unwrap()
                .item_state(destination)
                .items;
        assert_eq!(
            items.len(),
            3,
            "canonical Save revisit loads acknowledged member beside two seeds"
        );
        assert!(items.iter().any(|item| item.media_id == occurrence.media));
        let _ = update(&mut s, Action::Traverse(false));
        let _ = update(&mut s, Action::Resume);
        assert_eq!(session(&s).unwrap().focus, focus);
    }
}
