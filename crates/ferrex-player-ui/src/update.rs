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

use crate::common::focus::FocusMessage;
use crate::common::messages::{
    ContentTaskAuthority, DomainMessage, DomainUpdateResult,
};
use crate::domains::auth::update::update_auth;
use crate::domains::library::update::update_library;
use crate::domains::media::update::update_media;
use crate::domains::metadata::update::update_metadata;
use crate::domains::player::update::update_player;
use crate::domains::search::update as search_update;
use crate::domains::settings::update::update_settings;
use crate::domains::ui::update::update_ui;
use crate::domains::user_management::update::update_user_management;
use crate::state::State;
use iced::Task;

#[cfg(feature = "unimplemented")]
use crate::domains::streaming::update::update_streaming;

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

    // Process the message and collect any events
    let update_result = match message {
        // Route auth messages to the auth domain handler
        DomainMessage::Auth(auth_msg) => update_auth(state, auth_msg),

        // Route library messages to the library domain handler
        DomainMessage::Library(library_msg) => {
            update_library(state, library_msg)
        }

        // Route media messages to the media domain handler
        DomainMessage::Media(media_msg) => {
            update_media(&mut state.domains.media.state, media_msg)
        }

        // Route player messages to the player domain handler
        DomainMessage::Player(player_msg) => update_player(state, player_msg),

        // Route metadata messages to the metadata domain handler
        DomainMessage::Metadata(metadata_msg) => {
            update_metadata(state, metadata_msg)
        }

        // Route UI messages to the UI domain handler
        DomainMessage::Ui(ui_msg) => update_ui(state, ui_msg),

        // Route streaming messages to the streaming domain handler
        #[cfg(feature = "unimplemented")]
        DomainMessage::Streaming(streaming_msg) => {
            update_streaming(state, streaming_msg)
        }

        // Route settings messages to the settings domain handler
        DomainMessage::Settings(settings_msg) => {
            update_settings(state, settings_msg)
        }

        // Route user management messages to the user management domain handler
        DomainMessage::UserManagement(user_mgmt_msg) => {
            update_user_management(state, user_mgmt_msg)
        }

        // Route search messages to the search domain handler
        DomainMessage::Search(search_msg) => {
            search_update::update(state, search_msg)
        }

        // Handle global focus coordination
        DomainMessage::Focus(focus_msg) => {
            let task = match focus_msg {
                FocusMessage::Activate(area) => {
                    if let Some(id) = state.focus.activate(area) {
                        iced::widget::operation::focus(id)
                    } else {
                        Task::none()
                    }
                }
                FocusMessage::Clear => {
                    state.focus.clear();
                    Task::none()
                }
                FocusMessage::Traverse { backwards } => {
                    if !state.focus.allow_traversal() {
                        Task::none()
                    } else {
                        let generation = state.focus.generation();
                        match state.focus.active_field_ids() {
                            None => Task::none(),
                            Some(ids) if ids.len() <= 1 => ids
                                .into_iter()
                                .next()
                                .map(iced::widget::operation::focus)
                                .unwrap_or_else(Task::none),
                            Some(ids) => {
                                let probe_tasks = ids.into_iter().map(|id| {
                                    let id_for_query = id.clone();
                                    iced::widget::operation::is_focused(
                                        id_for_query,
                                    )
                                    .map(move |focused| (id.clone(), focused))
                                });

                                Task::batch(probe_tasks).collect().map(
                                    move |focused| {
                                        DomainMessage::Focus(
                                            FocusMessage::TraverseProbeResult {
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
                    generation,
                    backwards,
                    focused,
                } => {
                    if !state.focus.is_generation(generation) {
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
                            iced::widget::operation::focus(next)
                        } else {
                            Task::none()
                        }
                    }
                }
            };

            DomainUpdateResult::task(task)
        }

        DomainMessage::ContentScoped { .. } => {
            unreachable!("authority envelopes were unwrapped")
        }

        // Cross-domain messages
        DomainMessage::NoOp | DomainMessage::DesignPreview(_) => {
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

    if !state.interface_mode.is_tenfoot() && state.design_preview.is_none() {
        tasks.push(crate::domains::ui::exploration::initialize(state));
    }

    // Bind content results through reducer application, including responses
    // queued before an account change or known policy revocation.
    let tasks = Task::batch(tasks);
    if content_task
        && let Some(authority) = ContentTaskAuthority::capture(state)
    {
        tasks.map(move |message| DomainMessage::ContentScoped {
            authority: authority.clone(),
            message: Box::new(message),
        })
    } else {
        tasks
    }
}
