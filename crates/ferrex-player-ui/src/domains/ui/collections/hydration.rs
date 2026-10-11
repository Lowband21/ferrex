//! Missing metadata reads run in the reducer, never in view construction.
use super::{CollectionsMessage as M, collections_tab, collections_tab_mut};
use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    state::State,
};
use ferrex_core::api::types::collections::{
    CollectionId, CollectionMemberAvailabilityStatus as Availability,
    CollectionMemberKey,
};
use ferrex_core::player_prelude::MediaIDLike;
use ferrex_model::MediaID;
use ferrex_player_api::media_references::{
    MAX_REFERENCE_HYDRATION, ReferenceHydrationRequest,
    ReferenceHydrationResponse,
};
use ferrex_player_repository::QualifiedMediaQuery;
use iced::Task;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

#[derive(Debug, Clone, Default)]
pub(crate) struct HydrationState {
    pub failures: HashMap<MediaID, String>,
    pub flight: Option<HydrationFlight>,
    pub action: Option<(CollectionMemberKey, bool)>,
    pub generation_retries: u8,
    pub visit: Uuid,
}
#[derive(Debug, Clone)]
pub struct HydrationFlight {
    pub request: ReferenceHydrationRequest,
    pub authority: ContentTaskAuthority,
    pub generation: u64,
    pub occurrences: HashMap<CollectionMemberKey, MediaID>,
    purpose: HydrationPurpose,
}

#[derive(Debug, Clone, Copy)]
enum HydrationPurpose {
    PassiveFallback,
    Action,
}

pub(crate) fn label(
    state: &State,
    id: CollectionId,
    media: MediaID,
) -> &'static str {
    let Some(hydration) = collections_tab(state)
        .and_then(|t| t.workspaces.get(&id))
        .map(|w| &w.media_hydration)
    else {
        return "Details not loaded";
    };
    if hydration
        .flight
        .as_ref()
        .is_some_and(|f| f.request.media_ids.contains(&media))
    {
        "Loading details…"
    } else if hydration.failures.contains_key(&media) {
        "Details could not be loaded"
    } else {
        "Details not loaded"
    }
}

/// Temporary presentation fallback, replaced only when summary binding is released.
pub(crate) fn start_passive(
    state: &mut State,
    id: CollectionId,
) -> Task<DomainMessage> {
    start(state, id, HydrationPurpose::PassiveFallback)
}

/// Full references are demanded for the clicked occurrence only. A pending
/// passive request may finish first, but cannot expand this action's demand.
pub(crate) fn start_action(
    state: &mut State,
    id: CollectionId,
    item_key: CollectionMemberKey,
    play: bool,
) -> Task<DomainMessage> {
    if !on_route(state, id) {
        return Task::none();
    }
    discard_stale_flight(state, id);
    if let Some(w) = collections_tab_mut(state).workspaces.get_mut(&id) {
        w.media_hydration.action = Some((item_key, play));
        w.media_hydration.generation_retries = 0;
    }
    start(state, id, HydrationPurpose::Action)
}

fn on_route(state: &State, id: CollectionId) -> bool {
    matches!(state.domains.ui.state.view, crate::domains::ui::types::ViewState::CollectionDetail { collection_id } if collection_id == id)
}

fn discard_stale_flight(state: &mut State, id: CollectionId) {
    let stale = collections_tab(state)
        .and_then(|t| t.workspaces.get(&id))
        .and_then(|w| w.media_hydration.flight.as_ref())
        .is_some_and(|f| {
            !f.authority.is_current(state)
                || !f.request.authority.is_current_at(chrono::Utc::now())
        });
    if stale {
        if let Some(w) = collections_tab_mut(state).workspaces.get_mut(&id) {
            w.media_hydration.flight = None;
            w.media_hydration.action = None;
        }
    }
}

fn start(
    state: &mut State,
    id: CollectionId,
    purpose: HydrationPurpose,
) -> Task<DomainMessage> {
    if !matches!(state.domains.ui.state.view, crate::domains::ui::types::ViewState::CollectionDetail { collection_id } if collection_id == id)
    {
        return Task::none();
    }
    discard_stale_flight(state, id);
    if collections_tab(state)
        .and_then(|t| t.workspaces.get(&id))
        .is_some_and(|w| w.media_hydration.flight.is_some())
    {
        return Task::none();
    }
    let Some(authority) =
        ContentTaskAuthority::capture(state).filter(|a| a.is_current(state))
    else {
        return Task::none();
    };
    let Some(grant) = authority.snapshot.clone() else {
        return Task::none();
    };
    let Some(workspace) =
        collections_tab(state).and_then(|t| t.workspaces.get(&id))
    else {
        return Task::none();
    };
    let Some(input) = workspace.library_input() else {
        return Task::none();
    };
    let rows = input.rows;
    let surface_id =
        crate::domains::ui::views::library_surface::SurfaceId::Collection(id);
    let fallback =
        crate::domains::ui::views::library_surface::SurfaceState::default();
    let retained = crate::domains::ui::views::library_surface::retained(state);
    let surface = retained.surfaces.get(&surface_id).unwrap_or(&fallback);
    let layout = &state.domains.ui.state.scaled_layout;
    let geometry =
        crate::domains::ui::views::library_surface::SurfaceGeometry::new(
            retained.preferences.mode(surface_id),
            state.window_size.width - 32.0,
            layout.scale,
            layout.container_width,
            layout.poster_total_height + 2.0 * layout.v_animation_padding,
        );
    let visible = geometry.visible(rows.len(), surface);
    let action_key = workspace
        .media_hydration
        .action
        .as_ref()
        .map(|(key, _)| key);
    let force = action_key.and_then(|key| {
        rows.get_by_key(key)
            .filter(|m| m.availability.status == Availability::Available)
            .map(|m| m.media_id)
    });
    if action_key.is_some() && force.is_none() {
        if let Some(w) = collections_tab_mut(state).workspaces.get_mut(&id) {
            w.media_hydration.action = None;
        }
        return Task::none();
    }
    let purpose = if force.is_some() {
        HydrationPurpose::Action
    } else {
        purpose
    };
    let expected_library = super::member_media::expected_library(state, id);
    let mut seen = HashSet::new();
    let mut occurrences = HashMap::new();
    // Action requests select one occurrence, including outside the viewport.
    // Passive fallback preserves the rendered window before status filtering.
    let action_member = if matches!(purpose, HydrationPurpose::Action) {
        action_key.and_then(|key| rows.get_by_key(key))
    } else {
        None
    };
    let window = if matches!(purpose, HydrationPurpose::PassiveFallback)
        && action_key.is_none()
    {
        visible
    } else {
        0..0
    };
    let ordered = action_member.into_iter().chain(rows.window(window));
    let queries: Vec<_> = ordered
        .filter(|m| {
            m.availability.status == Availability::Available
                && (Some(m.media_id) == force
                    || !workspace
                        .media_hydration
                        .failures
                        .contains_key(&m.media_id))
        })
        .filter_map(|m| {
            occurrences.insert(m.item_key.clone(), m.media_id);
            seen.insert(m.media_id).then_some(QualifiedMediaQuery {
                media_id: m.media_id,
                expected_library,
            })
        })
        .collect();
    if queries.is_empty() {
        return Task::none();
    }
    let Ok(local) = state
        .domains
        .ui
        .state
        .repo_accessor
        .qualified_media(&grant, None, &queries)
    else {
        return Task::none();
    };
    if force.is_some_and(|media| {
        queries
            .iter()
            .zip(&local.records)
            .any(|(query, record)| query.media_id == media && record.is_some())
    }) {
        if let Some(workspace) =
            collections_tab_mut(state).workspaces.get_mut(&id)
            && let Some((item_key, play)) =
                workspace.media_hydration.action.take()
        {
            return Task::done(DomainMessage::Ui(
                M::HydratedMemberAction {
                    collection_id: id,
                    item_key,
                    play,
                    visit: workspace.media_hydration.visit,
                }
                .into(),
            ));
        }
    }
    let media_ids: Vec<_> = queries
        .iter()
        .zip(local.records)
        .filter_map(|(query, record)| {
            record.is_none().then_some(query.media_id)
        })
        .take(MAX_REFERENCE_HYDRATION)
        .collect();
    if media_ids.is_empty() {
        return Task::none();
    }
    occurrences.retain(|_, media| media_ids.contains(media));
    let request = ReferenceHydrationRequest {
        request_id: Uuid::new_v4(),
        authority: grant,
        media_ids,
    };
    let flight = HydrationFlight {
        request: request.clone(),
        authority,
        generation: local.generation,
        occurrences,
        purpose,
    };
    if let Some(workspace) = collections_tab_mut(state).workspaces.get_mut(&id)
    {
        for media in &request.media_ids {
            workspace.media_hydration.failures.remove(media);
        }
        workspace.media_hydration.flight = Some(flight.clone());
    }
    let read = state.api_service.hydrate_media_references(request);
    Task::perform(
        async move {
            read.await.map_err(|_| {
                "Details could not be loaded. Retry details.".to_string()
            })
        },
        move |result| {
            DomainMessage::Ui(
                M::MemberMediaLoaded {
                    collection_id: id,
                    flight: flight.clone(),
                    result,
                }
                .into(),
            )
        },
    )
}

pub(crate) fn loaded(
    state: &mut State,
    id: CollectionId,
    flight: HydrationFlight,
    result: Result<ReferenceHydrationResponse, String>,
) -> DomainUpdateResult {
    let current = collections_tab(state)
        .and_then(|t| t.workspaces.get(&id))
        .and_then(|w| w.media_hydration.flight.as_ref())
        .is_some_and(|f| f.request.request_id == flight.request.request_id);
    if !current {
        return DomainUpdateResult::task(Task::none());
    }
    if !flight.authority.is_current(state) {
        if let Some(w) = collections_tab_mut(state).workspaces.get_mut(&id) {
            w.media_hydration.flight = None;
            w.media_hydration.action = None;
        }
        return DomainUpdateResult::task(Task::none());
    }
    let valid = result.and_then(|response| {
        flight.request.validate_response(&response).map_err(|_| {
            "Details changed while loading. Retry details.".to_string()
        })?;
        Ok(response)
    });
    if valid.is_ok()
        && state
            .domains
            .ui
            .state
            .repo_accessor
            .qualified_media(
                &flight.request.authority,
                Some(flight.generation),
                &[],
            )
            .is_err()
    {
        let retry = if let Some(w) =
            collections_tab_mut(state).workspaces.get_mut(&id)
        {
            w.media_hydration.flight = None;
            w.media_hydration.generation_retries += 1;
            if w.media_hydration.generation_retries <= 2 {
                true
            } else {
                w.media_hydration.action = None;
                for media in &flight.request.media_ids {
                    w.media_hydration.failures.insert(*media, "Library metadata changed while loading. Retry details.".into());
                }
                false
            }
        } else {
            false
        };
        return DomainUpdateResult::task(if retry {
            continue_demand(state, id, flight.purpose)
        } else {
            Task::none()
        });
    }
    // Resolve only this bounded flight and queued action's occurrences.
    let current_members: HashMap<_, _> = collections_tab(state)
        .and_then(|t| t.workspaces.get(&id))
        .and_then(|w| {
            w.library_input().map(|input| {
                flight
                    .occurrences
                    .keys()
                    .chain(
                        w.media_hydration.action.as_ref().map(|(key, _)| key),
                    )
                    .filter_map(|key| input.rows.get_by_key(key))
                    .filter(|m| {
                        m.availability.status == Availability::Available
                    })
                    .map(|m| (m.item_key.clone(), m.media_id))
                    .collect()
            })
        })
        .unwrap_or_default();
    let eligible: HashSet<_> = flight
        .occurrences
        .iter()
        .filter_map(|(key, media)| {
            (current_members.get(key) == Some(media)).then_some(*media)
        })
        .collect();
    let mut failures = HashMap::new();
    match valid {
        Ok(response) => {
            for item in response.items {
                if !eligible.contains(&item.media_id) {
                    continue;
                }
                let result = item
                    .media
                    .zip(item.library_id)
                    .ok_or_else(|| {
                        "Details are unavailable for this title. Retry details."
                            .to_string()
                    })
                    .and_then(|(media, library)| {
                        state
                            .domains
                            .library
                            .state
                            .repo_accessor
                            .upsert(media, &library)
                            .map_err(|_| {
                                "Details could not be installed. Retry details."
                                    .to_string()
                            })
                    });
                if let Err(error) = result {
                    failures.insert(item.media_id, error);
                } else if super::member_media::resolve(state, id, item.media_id)
                    .is_none()
                {
                    failures.insert(
                        item.media_id,
                        "Details could not be verified. Retry details.".into(),
                    );
                } else {
                    match item.media_id {
                        MediaID::Movie(m) => {
                            state
                                .domains
                                .ui
                                .state
                                .movie_yoke_cache
                                .remove(&m.to_uuid());
                        }
                        MediaID::Series(m) => {
                            state
                                .domains
                                .ui
                                .state
                                .series_yoke_cache
                                .remove(&m.to_uuid());
                        }
                        _ => {}
                    }
                }
            }
        }
        Err(error) => {
            for media in &flight.request.media_ids {
                if eligible.contains(media) {
                    failures.insert(*media, error.clone());
                }
            }
        }
    }
    let (action, visit) = if let Some(workspace) =
        collections_tab_mut(state).workspaces.get_mut(&id)
    {
        workspace.media_hydration.flight = None;
        workspace.media_hydration.generation_retries = 0;
        workspace.media_hydration.failures.extend(failures);
        (
            workspace.media_hydration.action.take(),
            workspace.media_hydration.visit,
        )
    } else {
        (None, Uuid::nil())
    };
    if let Some((item_key, play)) = action {
        if let Some(media) = current_members.get(&item_key) {
            if super::member_media::resolve(state, id, *media).is_some() {
                return DomainUpdateResult::task(Task::done(
                    DomainMessage::Ui(
                        M::HydratedMemberAction {
                            collection_id: id,
                            item_key,
                            play,
                            visit,
                        }
                        .into(),
                    ),
                ));
            }
            if !flight.request.media_ids.contains(media) {
                return DomainUpdateResult::task(start_action(
                    state, id, item_key, play,
                ));
            }
        }
    }
    DomainUpdateResult::task(continue_demand(state, id, flight.purpose))
}

fn continue_demand(
    state: &mut State,
    id: CollectionId,
    purpose: HydrationPurpose,
) -> Task<DomainMessage> {
    if collections_tab(state)
        .and_then(|t| t.workspaces.get(&id))
        .is_some_and(|w| w.media_hydration.action.is_some())
    {
        start(state, id, HydrationPurpose::Action)
    } else {
        match purpose {
            HydrationPurpose::PassiveFallback => {
                super::member_media::ensure_presentation(state, id)
            }
            HydrationPurpose::Action => Task::none(),
        }
    }
}

#[cfg(test)]
#[path = "hydration_tests.rs"]
pub(crate) mod tests;
