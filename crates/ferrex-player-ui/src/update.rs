//! Root-level update function that routes domain messages to appropriate handlers
//!
//! ## Message Routing Architecture
//!
//! This module implements a domain-driven message routing system with two types of messages:
//!
//! ### 1. Direct Domain Messages
//! Messages targeted at a specific domain are routed directly without broadcasting:
//! - `DomainMessage::Auth(_)` → Auth domain handler
//! - `DomainMessage::Library(_)` → Library domain handler
//! - `DomainMessage::Media(_)` → Media domain handler
//! - etc.
//!
//! Direct messages provide:
//! - Type safety: Only valid messages can be sent to each domain
//! - Performance: No unnecessary broadcasting or filtering
//! - Clear intent: Message destination is explicit in the type
//!
//! ### 2. Cross-Domain Events
//! Events that multiple domains need to react to are broadcast via `DomainMessage::Event(_)`:
//! - Authentication state changes
//! - Media playback state changes
//! - Library updates
//! - etc.
//!
//! ### Message Ordering
//! Message ordering is preserved through:
//! - Sequential processing in the update function
//! - Task batching for multiple resulting tasks
//! - FIFO queue semantics in the Iced runtime
//!
//! ### Performance Optimizations
//! - Direct routing avoids unnecessary domain checks
//! - Events from DomainUpdateResult are batched
//! - Profiling tracks message processing time

use crate::common::messages::{
    ContentTaskAuthority, DomainMessage, DomainUpdateResult,
};
use crate::common::{focus::FocusMessage, input_focus};
use crate::domains::auth::update::update_auth;
use crate::domains::library::update::update_library;
use crate::domains::media::{messages::MediaMessage, update::update_media};
use crate::domains::metadata::update::update_metadata;
use crate::domains::player::update::update_player;
use crate::domains::search::update as search_update;
use crate::domains::settings::update::update_settings;
use crate::domains::ui::update::update_ui;
use crate::state::State;
use iced::Task;

/// Domain-aware update function that routes messages to appropriate handlers
/// and collects events from DomainUpdateResult for cross-domain communication
#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn update(
    state: &mut State,
    message: DomainMessage,
) -> Task<DomainMessage> {
    #[cfg(any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ))]
    {
        // Call finish_frame for puffin to mark frame boundaries
        profiling::finish_frame!();
    }

    let Some(message) =
        crate::endpoint::admit(message, state.connection.epoch())
    else {
        return Task::none();
    };
    if let DomainMessage::WindowFocusObserved { window, focused } = &message {
        return crate::domains::ui::windows::observe_window_focus(
            state, *window, *focused,
        );
    }
    // Most ticker samples find nothing due: skip the reconcilers for them.
    if let DomainMessage::Connection(crate::connection::Message::Clock {
        boot_us,
        mono_us,
    }) = &message
        && !crate::connection::clock_acts(state, *boot_us, *mono_us)
    {
        return Task::none();
    }
    let mut message = message;
    while let DomainMessage::ContentScoped {
        authority,
        message: inner,
    } = message
    {
        if !authority.is_current(state) {
            return Task::none();
        }
        message = *inner;
    }
    #[cfg(all(feature = "desktop-integration", target_os = "linux"))]
    if let DomainMessage::MediaControl(request) = message {
        let Some(accepted) = crate::media_keys::admit(state, request) else {
            return Task::none();
        };
        message = accepted;
    }
    // A late acknowledgment is as unsafe as the original unkeyed write.
    // The compatibility adapter validates its own delivery before dispatch.
    if let DomainMessage::Media(
        MediaMessage::SendProgressUpdateWithData(media, ..)
        | MediaMessage::ProgressUpdateSent(media, ..),
    ) = &message
        && crate::domains::ui::playback_ui::ordinary::refuses_unkeyed_progress(
            state, *media,
        )
    {
        return Task::none();
    }
    crate::domains::player::cut::local_input(state, &mut message);
    crate::domains::player::story::local_input(state, &mut message);
    if crate::remote::controller::is_open(state) && matches!(&message,
        DomainMessage::Player(crate::domains::player::messages::PlayerMessage::NavigateBack | crate::domains::player::messages::PlayerMessage::NavigateHome)
        | DomainMessage::Ui(crate::domains::ui::messages::UiMessage::Shell(crate::domains::ui::shell_ui::UiShellMessage::NavigateBack))) {
        return crate::remote::update(state,crate::remote::controller::back_message(state));
    }
    let local_start = if let DomainMessage::Player(input @ crate::domains::player::messages::PlayerMessage::PlaybackEnded { .. }) = &message {
        crate::remote::party::terminal(state,input)
    } else if matches!(&message, DomainMessage::Player(crate::domains::player::messages::PlayerMessage::Stop | crate::domains::player::messages::PlayerMessage::StopForNavigation | crate::domains::player::messages::PlayerMessage::NavigateBack | crate::domains::player::messages::PlayerMessage::NavigateHome)) { crate::remote::local_start(state) } else { Task::none() };
    let applied = state.domains.ui.state.channels.upcoming_applied;
    let collection_before = match &state.domains.ui.state.view {
        crate::domains::ui::types::ViewState::CollectionDetail {
            collection_id,
        } => Some(*collection_id),
        _ => None,
    };
    let content_task = matches!(
        &message,
        DomainMessage::Library(_)
            | DomainMessage::Ui(_)
            | DomainMessage::Metadata(_)
            | DomainMessage::Player(_)
            | DomainMessage::Media(_)
            | DomainMessage::Search(_)
            | DomainMessage::Focus(_)
    );
    let refresh_personal = personal_sources_changed(&message) || matches!(
        &message,
        DomainMessage::Event(crate::common::messages::CrossDomainEvent::MediaListChanged)
            | DomainMessage::Media(crate::domains::media::messages::MediaMessage::ProgressUpdateSent(..))
    );

    if matches!(
        &message,
        DomainMessage::Media(
            crate::domains::media::messages::MediaMessage::ProgressUpdateSent(
                ..
            )
        )
    ) {
        crate::domains::ui::library_ui::all_libraries::invalidate(state);
    }

    // Get message name for profiling and debug logging
    let message_name = message.name();

    // Profile specific message processing
    #[cfg(any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ))]
    profiling::function_scope!(message_name);

    // Log direct message routing for validation
    #[cfg(debug_assertions)]
    match &message {
        DomainMessage::Event(_) => {
            log::trace!("[Router] Broadcasting cross-domain event");
        }
        _ => {
            log::trace!("[Router] Direct message to {}", message_name);
        }
    }

    if matches!(
        &message,
        DomainMessage::Auth(
            crate::domains::auth::messages::AuthMessage::Logout
        )
    ) {
        let _ = crate::remote::revoke(state);
    }

    // Process the message and collect any events
    let was_authenticated = state.is_authenticated;
    let update_result = match message {
        DomainMessage::Remote(message) => {
            DomainUpdateResult::task(crate::remote::update(state, message))
        }
        DomainMessage::LiveTarget(message) => {
            DomainUpdateResult::task(crate::live_target::update(state, message))
        }
        DomainMessage::Connection(message) => {
            crate::connection::update(state, message)
        }
        DomainMessage::CompanionBoundary(message) => DomainUpdateResult::task(
            crate::companion_receiver_root::normal::update(state, message),
        ),
        #[cfg(all(feature = "desktop-integration", target_os = "linux"))]
        DomainMessage::MediaControl(_) => {
            DomainUpdateResult::task(Task::none())
        }
        DomainMessage::CompanionReceiverTick => DomainUpdateResult::task(
            crate::companion_receiver_root::tick(state),
        ),
        DomainMessage::CompanionReceiver(message) => DomainUpdateResult::task(
            crate::companion_receiver_root::update(state, message),
        ),
        // Route auth messages to the auth domain handler
        DomainMessage::Auth(auth_msg) => update_auth(state, auth_msg),

        // Route library messages to the library domain handler
        DomainMessage::Library(library_msg) => {
            update_library(state, library_msg)
        }

        DomainMessage::LibraryStartup(message) => DomainUpdateResult::task(
            crate::domains::library::startup::update(state, message),
        ),

        DomainMessage::LibrarySeries(message) => DomainUpdateResult::task(
            crate::domains::library::series::update(state, message),
        ),

        // Route media messages to the media domain handler
        DomainMessage::Media(media_msg) => {
            update_media(&mut state.domains.media.state, media_msg)
        }

        // Route player messages to the player domain handler
        DomainMessage::Player(player_msg) => {
            use crate::domains::player::messages::PlayerMessage;
            if matches!(
                player_msg,
                PlayerMessage::NavigateBack | PlayerMessage::NavigateHome
            ) && let Some(task) =
                crate::domains::ui::playback_ui::background::back(
                    state,
                    matches!(player_msg, PlayerMessage::NavigateHome),
                )
            {
                DomainUpdateResult::task(task)
            } else if let Some(task) =
                crate::remote::party::intercept(state, &player_msg)
            {
                DomainUpdateResult::task(task)
            } else {
                crate::remote::observe_input(state, &player_msg);
                if crate::playback_runtime::dispatch_live_control(
                    state,
                    &player_msg,
                ) {
                    DomainUpdateResult::task(Task::none())
                } else {
                    update_player(state, player_msg)
                }
            }
        }

        // Route metadata messages to the metadata domain handler
        DomainMessage::Metadata(metadata_msg) => {
            update_metadata(state, metadata_msg)
        }

        // Route UI messages to the UI domain handler
        DomainMessage::Ui(ui_msg) => update_ui(state, ui_msg),

        // Route settings messages to the settings domain handler
        DomainMessage::Settings(settings_msg) => {
            update_settings(state, settings_msg)
        }

        DomainMessage::Console(message) => DomainUpdateResult::task(
            crate::domains::console::update(state, message),
        ),

        // Route search messages to the search domain handler
        DomainMessage::Search(search_msg) => {
            search_update::update(state, search_msg)
        }

        // Handle global focus coordination
        DomainMessage::Focus(focus_msg) => {
            let task = match focus_msg {
                FocusMessage::Request { window, action } => {
                    // Direct requests (including isolated domain adapters) are
                    // explicit navigation in the current scene.
                    input_focus::synchronize(state);
                    state.windows.get(window).map_or_else(
                        Task::none,
                        |window| {
                            iced::advanced::widget::operate(
                                iced::advanced::widget::operation::scope(
                                    input_focus::scope_id(
                                        window,
                                        state.focus.input_generation(),
                                    ),
                                    action.operation(),
                                ),
                            )
                            .map(|()| DomainMessage::NoOp)
                        },
                    )
                }
                FocusMessage::Apply { scope, action } => {
                    iced::advanced::widget::operate(
                        iced::advanced::widget::operation::scope(
                            scope,
                            action.operation(),
                        ),
                    )
                    .map(|()| DomainMessage::NoOp)
                }
                FocusMessage::Activate(area) => {
                    if let Some(id) = state.focus.activate(area) {
                        input_focus::main(id)
                    } else {
                        Task::none()
                    }
                }
                FocusMessage::Clear => {
                    state.focus.clear();
                    Task::none()
                }
                FocusMessage::Traverse { backwards } => {
                    use crate::domains::auth::{
                        self, AuthenticationFlow as Flow,
                    };
                    // Tab follows the visible fields and enabled form actions.
                    // The editor and recovery surfaces own separate focus groups.
                    if !state.interface_mode.is_tenfoot()
                        && !state.is_authenticated
                        && auth::server_recovery::current(state).is_none()
                        && !auth::update::lifecycle_screen(state)
                        && matches!(
                            &state.domains.auth.state.auth_flow,
                            Flow::FirstRunSetup { .. }
                                | Flow::PreAuthLogin { .. }
                                | Flow::SelectingUser { .. }
                                | Flow::EnteringCredentials { .. }
                                | Flow::SettingUpPin { .. }
                        )
                    {
                        crate::domains::ui::views::browse_controls::traverse_task(state,backwards)
                    } else if matches!(
                        state.domains.ui.state.view,
                        crate::domains::ui::types::ViewState::Console
                    ) {
                        crate::domains::console::walk(backwards)
                    } else if !state.focus.allow_traversal() {
                        use crate::domains::ui::{
                            channels, types::ViewState, views::browse_controls,
                        };
                        let search = &state.domains.search.state.presentation;
                        let saves =
                            state.domains.ui.state.collection_save.visible;
                        // Native desktop targets share the current input scope.
                        // Keep managed fields and overlay traversal with their owners.
                        if state.interface_mode.is_tenfoot()
                            || search.is_open()
                            || saves
                        {
                            Task::none()
                        } else if input_focus::is_whole(state) {
                            input_focus::walk(state, backwards)
                        } else if matches!(
                            state.domains.ui.state.view,
                            ViewState::Library
                                | ViewState::MovieDetail { .. }
                                | ViewState::SeriesDetail { .. }
                                | ViewState::SeasonDetail { .. }
                                | ViewState::EpisodeDetail { .. }
                                | ViewState::CollectionDetail { .. }
                        ) || channels::finite_review_tab_active(state)
                        {
                            browse_controls::traverse_task(state, backwards)
                        } else {
                            Task::none()
                        }
                    } else {
                        let generation = state.focus.generation();
                        let input_generation = state.focus.input_generation();
                        match state.focus.active_field_ids() {
                            None => Task::none(),
                            Some(ids) if ids.len() <= 1 => ids
                                .into_iter()
                                .next()
                                .map(input_focus::main)
                                .unwrap_or_else(Task::none),
                            Some(ids) => {
                                let Some(window) = state.windows.get(crate::domains::ui::windows::WindowKind::Main) else {
                                    return Task::none();
                                };
                                let scope = input_focus::scope_id(
                                    window,
                                    input_generation,
                                );
                                let probe_tasks = ids.into_iter().map(|id| {
                                    let id_for_query = id.clone();
                                    iced::advanced::widget::operate(
                                        iced::advanced::widget::operation::scope(
                                            scope.clone(),
                                            iced::advanced::widget::operation::focusable::is_focused(id_for_query),
                                        ),
                                    )
                                    .map(move |focused| (id.clone(), focused))
                                });

                                Task::batch(probe_tasks).collect().map(
                                    move |focused| {
                                        DomainMessage::Focus(
                                            FocusMessage::TraverseProbeResult {
                                                input_generation,
                                                generation,
                                                backwards,
                                                focused,
                                            },
                                        )
                                    },
                                )
                            }
                        }
                    }
                }
                FocusMessage::TraverseProbeResult {
                    input_generation,
                    generation,
                    backwards,
                    focused,
                } => {
                    if !state.focus.is_generation(generation)
                        || input_generation != state.focus.input_generation()
                    {
                        Task::none()
                    } else {
                        let present: Vec<iced::widget::Id> =
                            focused.iter().map(|(id, _)| id.clone()).collect();

                        let focused_id =
                            focused.iter().find_map(|(id, is_focused)| {
                                (*is_focused).then_some(id.clone())
                            });

                        if let Some(next) =
                            state.focus.resolve_traverse_present(
                                backwards,
                                focused_id.as_ref(),
                                &present,
                            )
                        {
                            input_focus::main(next)
                        } else {
                            Task::none()
                        }
                    }
                }
            };

            DomainUpdateResult::task(task)
        }

        DomainMessage::ContentScoped { .. }
        | DomainMessage::EndpointScoped { .. } => {
            unreachable!("authority envelopes were unwrapped")
        }

        // Cross-domain messages
        DomainMessage::NoOp
        | DomainMessage::DesignPreview(_)
        | DomainMessage::Endpoint(_)
        | DomainMessage::QuitRequested { .. }
        | DomainMessage::AppQuit(_)
        | DomainMessage::WindowFocusObserved { .. } => {
            DomainUpdateResult::task(Task::none())
        }

        DomainMessage::ClearError => {
            state.domains.ui.state.error_message = None;
            DomainUpdateResult::task(Task::none())
        }

        DomainMessage::Event(event) => {
            // Process cross-domain events and trigger appropriate domain actions
            log::info!("[Update] Processing cross-domain event: {:?}", event);
            DomainUpdateResult::task(
                crate::common::messages::cross_domain::handle_event(
                    state, event,
                ),
            )
        }

        DomainMessage::Tick => {
            // Periodic tick for UI updates or polling
            DomainUpdateResult::task(Task::none())
        }
    };

    // Process any events that were collected
    let mut tasks = vec![update_result.task];

    // If there are events to broadcast, handle them
    for event in update_result.events {
        //log::debug!("[Update] Broadcasting event from DomainUpdateResult: {:?}", event);
        tasks.push(crate::common::messages::cross_domain::handle_event(
            state, event,
        ));
    }

    if state.design_preview.is_none() {
        use crate::domains::ui::{exploration, search_sessions};
        tasks.push(search_sessions::initialize(state));
        tasks.push(search_sessions::reconcile(state));
        let sessions = &state.domains.ui.state.search_sessions;
        // Read the pre-session recovery journal on startup. Fresh lookups
        // don't need model availability, proposal readback or a draft store.
        if sessions.legacy || sessions.workspace.builder() {
            let id = sessions.active;
            tasks.push(
                exploration::initialize(state)
                    .map(move |m| search_sessions::bind(id, m)),
            );
        }
    }

    let collection_after = match &state.domains.ui.state.view {
        crate::domains::ui::types::ViewState::CollectionDetail {
            collection_id,
        } => Some(*collection_id),
        _ => None,
    };
    if collection_before.is_some() && collection_before != collection_after {
        crate::domains::ui::collections::member_media_route_left(state);
    }

    crate::domains::ui::settings_ui::update::reconcile(state);
    tasks.push(crate::domains::library::startup::reconcile(state));
    tasks.push(crate::domains::library::series::reconcile(state));
    tasks.push(crate::domains::ui::channels::personal_root::synchronize(
        state,
    ));
    tasks.push(crate::domains::ui::shell_ui::tenfoot::synchronize_follow(
        state,
    ));
    tasks.push(crate::domains::ui::catalog::synchronize(state));
    tasks.push(crate::domains::ui::playback_ui::orders::synchronize(state));
    let in_step = crate::activity::in_step(state);
    let together = crate::activity::together(state);
    state.domains.player.state.in_step = in_step;
    state.domains.player.state.watch_together(together);
    tasks.push(crate::domains::player::cut::synchronize(state));
    tasks.push(crate::domains::player::story::synchronize(state));
    tasks.push(crate::domains::ui::playback_ui::ordinary::synchronize(
        state,
    ));
    tasks.push(bind_controllers(state));
    tasks.push(crate::domains::ui::playback_ui::trailers::reconcile(state));
    tasks.push(crate::domains::ui::playback_ui::plays_from::reconcile(
        state,
    ));
    // An address editor that closed without a choice closes the
    // lifecycle's server picker (D6).
    let cancelled = crate::domains::auth::server_recovery::reconcile(state);
    tasks.push(crate::connection::settle(state, cancelled));
    if refresh_personal {
        tasks.push(crate::domains::ui::channels::personal_root::invalidate(
            state,
        ));
    }
    crate::domains::ui::views::browse_controls::synchronize(state);
    if was_authenticated && !state.is_authenticated {
        // Session expiry/revocation has the same callback boundary as logout.
        tasks.push(crate::remote::revoke(state));
    }
    tasks.push(local_start);
    tasks.push(
        crate::domains::ui::views::library_surface::card_summaries::reconcile(
            state,
        ),
    );
    tasks.push(crate::domains::ui::home_rows::runtime::reconcile(state));
    crate::domains::ui::home_rows::runtime::prefetch(state);
    crate::domains::ui::views::library_surface::wide_images::prefetch(
        state,
        std::time::Instant::now(),
    );

    tasks.push(crate::domains::ui::library_ui::query_state::reconcile(
        state,
    ));
    tasks.push(crate::domains::ui::views::library_surface::card_summaries::ensure_browse(state));
    tasks.push(crate::domains::ui::library_ui::all_libraries::reconcile(
        state,
    ));

    // Bind content results through reducer application, including responses
    // queued before an account change or known policy revocation.
    crate::domains::ui::shell_ui::tenfoot::synchronize(state);
    input_focus::synchronize(state);
    crate::domains::ui::shell_ui::search_keyboard::synchronize(state);
    if !applied && state.domains.ui.state.channels.upcoming_applied {
        state.domains.ui.state.toast_manager.success("Upcoming changes applied to this session. The saved channel program is unchanged.");
    }
    tasks.push(crate::remote::explain_wait(state));
    crate::domains::ui::feedback_ui::alerts::reconcile(state);
    crate::domains::ui::shell_ui::tenfoot::synchronize_controller(state);
    let generation = state.focus.input_generation();
    let main = state
        .windows
        .get(crate::domains::ui::windows::WindowKind::Main);
    let search = state
        .windows
        .get(crate::domains::ui::windows::WindowKind::Search);
    let tasks = Task::batch(tasks).map(move |message| {
        if let DomainMessage::Focus(FocusMessage::Request { window, action }) =
            message
        {
            let window = match window {
                crate::domains::ui::windows::WindowKind::Main => main,
                crate::domains::ui::windows::WindowKind::Search => search,
                crate::domains::ui::windows::WindowKind::PlayerOverlay => None,
            };
            window.map_or(DomainMessage::NoOp, |window| {
                DomainMessage::Focus(FocusMessage::Apply {
                    scope: input_focus::scope_id(window, generation),
                    action,
                })
            })
        } else {
            message
        }
    });
    if content_task
        && let Some(authority) = ContentTaskAuthority::capture(state)
    {
        tasks.map(move |message| {
            if message.owns_completion_scope() {
                message
            } else {
                DomainMessage::ContentScoped {
                    authority: authority.clone(),
                    message: Box::new(message),
                }
            }
        })
    } else {
        tasks
    }
}

/// Bind the lifecycle's authority to the navigation controller, then report
/// Back and authority changes to the play-intent controller, before any later
/// result reaches either. Runs after every message, and after test support
/// binds a fixture session outside an update.
pub(crate) fn bind_controllers(state: &mut State) -> Task<DomainMessage> {
    let bound = crate::domains::ui::shell_ui::navigation::synchronize(state);
    crate::domains::ui::playback_ui::intent::synchronize(state);
    bound
}

fn personal_sources_changed(message: &DomainMessage) -> bool {
    use crate::domains::ui::{
        collections::CollectionsMessage as C, messages::UiMessage,
    };
    fn completed(value: &C) -> bool {
        match value {
            C::RequestCompleted { completion, .. } => completed(completion),
            C::CreateCompleted(Ok(_))
            | C::MetadataSaved { result: Ok(_), .. }
            | C::ArchiveCompleted { result: Ok(_), .. }
            | C::PickerItemAdded { result: Ok(_), .. }
            | C::ItemRemoved { result: Ok(_), .. }
            | C::ItemReordered { result: Ok(_), .. } => true,
            C::EditsCompleted {
                result: Ok(outcome),
                ..
            }
            | C::BrowseSaveCompleted {
                result: Ok(outcome),
                ..
            } => matches!(
                outcome.result,
                crate::domains::ui::collections::authoring::WriteResult::Saved(
                    _
                )
            ),
            _ => false,
        }
    }
    matches!(message, DomainMessage::Ui(UiMessage::Collections(value)) if completed(value))
}
