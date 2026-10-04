//! Small preview controller; canonical Save and detail navigation own their state.
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        collection_save::{CollectionSaveMessage, CollectionSaveOutcome},
        shell_ui::UiShellMessage,
        types::ViewState,
    },
    infra::design_preview::atmosphere::Action,
    state::State,
};
use ferrex_model::MediaID;
use iced::{
    Task,
    widget::{operation::scroll_to, scrollable::AbsoluteOffset},
};
pub(crate) fn update(state: &mut State, action: Action) -> Task<DomainMessage> {
    let Some(s) = state
        .design_preview
        .as_mut()
        .and_then(|p| p.atmosphere.as_mut())
    else {
        return Task::none();
    };
    if state.domains.ui.state.collection_save.visible
        || state.domains.search.state.presentation.is_open()
    {
        return Task::none();
    }
    match action {
        Action::Explore => {
            s.exploring = true;
            s.notice = None;
        }
        Action::Browse => {
            s.exploring = false;
        }
        Action::Direction(i) => {
            s.direction = i.min(2);
            s.notice = None;
        }
        Action::Scrolled(y) => s.scroll_y = y,
        Action::ExpandRegion(i) => {
            if i < 3 {
                s.expanded_region = Some(i);
                return scroll_to(
                    crate::infra::design_preview::atmosphere::region_scroll_id(
                        i, true,
                    ),
                    AbsoluteOffset {
                        x: 0.,
                        y: s.expanded_offsets[i],
                    },
                );
            }
        }
        Action::CollapseRegion => {
            s.expanded_region = None;
            return Task::batch((0..3).map(|i| {
                scroll_to(
                    crate::infra::design_preview::atmosphere::region_scroll_id(
                        i, false,
                    ),
                    AbsoluteOffset {
                        x: 0.,
                        y: s.overview_offsets[i],
                    },
                )
            }));
        }
        Action::RegionScrolled {
            region,
            expanded,
            y,
        } => {
            if region < 3 && y.is_finite() {
                if expanded && s.expanded_region == Some(region) {
                    s.expanded_offsets[region] = y;
                } else if !expanded && s.expanded_region.is_none() {
                    s.overview_offsets[region] = y;
                }
            }
        }
        Action::Inspect(id) => {
            if !s.works.iter().any(|w| w.id == id) {
                return Task::none();
            }
            let action = match id {
                MediaID::Movie(id) => UiShellMessage::ViewMovieDetails(id),
                MediaID::Series(id) => UiShellMessage::ViewTvShow(id),
                _ => return Task::none(),
            };
            return crate::update::update(
                state,
                DomainMessage::Ui(action.into()),
            );
        }
        Action::Save(id) => {
            if !s.works.iter().any(|w| w.id == id) {
                return Task::none();
            }
            return crate::update::update(
                state,
                DomainMessage::Ui(CollectionSaveMessage::Open(id).into()),
            );
        }
    }
    Task::none()
}
pub(crate) fn after_navigation(
    state: &mut State,
    returned: bool,
) -> Task<DomainMessage> {
    let save = &state.domains.ui.state.collection_save;
    let change = if save.selected
        == Some(crate::app::presets::atmosphere::collection_id())
    {
        save.media_id.and_then(|id| match save.outcome {
            Some(
                CollectionSaveOutcome::Added
                | CollectionSaveOutcome::AlreadyPresent
                | CollectionSaveOutcome::PresentAfterUncertain,
            ) => Some((id, true)),
            Some(
                CollectionSaveOutcome::Removed
                | CollectionSaveOutcome::AbsentAfterUncertain,
            ) => Some((id, false)),
            _ => None,
        })
    } else {
        None
    };
    let Some(s) = state
        .design_preview
        .as_mut()
        .and_then(|p| p.atmosphere.as_mut())
    else {
        return Task::none();
    };
    if let Some((id, present)) = change {
        if present {
            if !s.saved.contains(&id) {
                s.saved.push(id);
            }
        } else {
            s.saved.retain(|old| *old != id);
        }
    }
    if returned && matches!(state.domains.ui.state.view, ViewState::Library) {
        let mut tasks = vec![scroll_to(
            "atmosphere-library",
            AbsoluteOffset {
                x: 0.,
                y: s.scroll_y,
            },
        )];
        if let Some(i) = s.expanded_region {
            tasks.push(scroll_to(
                crate::infra::design_preview::atmosphere::region_scroll_id(
                    i, true,
                ),
                AbsoluteOffset {
                    x: 0.,
                    y: s.expanded_offsets[i],
                },
            ));
        } else {
            tasks.extend((0..3).map(|i| {
                scroll_to(
                    crate::infra::design_preview::atmosphere::region_scroll_id(
                        i, false,
                    ),
                    AbsoluteOffset {
                        x: 0.,
                        y: s.overview_offsets[i],
                    },
                )
            }));
        }
        return Task::batch(tasks);
    }
    Task::none()
}
