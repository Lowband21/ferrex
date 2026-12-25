//! Each native Search tree owns its measured scroll; the editor stays shared.
use crate::{
    common::messages::DomainMessage,
    domains::{
        search::{
            SearchMessage,
            types::{SearchMediaTab, SearchPresentation},
        },
        ui::{messages::UiMessage, search_sessions},
    },
    state::State,
};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    window: iced::window::Id,
    session: Uuid,
    generation: u64,
    tab: SearchMediaTab,
}

#[derive(Debug, Clone)]
pub enum Scroll {
    Results(f32),
    Viewport {
        offset: f32,
        near_end: bool,
        cursor: Option<String>,
    },
    Card(String, f32),
}

#[derive(Debug)]
pub(crate) struct DetachedViewport {
    identity: Identity,
    offsets: [f32; 2],
    cards: HashMap<String, f32>,
}

pub(crate) fn identity(state: &State) -> Option<Identity> {
    let search = &state.domains.search.state;
    Some(Identity {
        window: state.search_window_id?,
        session: state.domains.ui.state.search_sessions.active,
        generation: search.generation,
        tab: search.media_tab,
    })
}

impl Identity {
    fn same_editor(self, other: Self) -> bool {
        self.window == other.window
            && self.session == other.session
            && self.generation == other.generation
    }

    pub(crate) fn results_id(self) -> iced::widget::Id {
        // Parent return operations must not also scroll the retained child tree.
        iced::widget::Id::from(format!(
            "search-window-results:{:?}",
            self.window
        ))
    }

    pub(crate) fn bind(self, message: DomainMessage) -> DomainMessage {
        let scroll = match message {
            DomainMessage::Search(SearchMessage::ResultsScrolled(offset)) => {
                Scroll::Results(offset)
            }
            DomainMessage::Search(SearchMessage::ResultsViewport {
                offset,
                near_end,
                cursor,
                ..
            }) => Scroll::Viewport {
                offset,
                near_end,
                cursor,
            },
            DomainMessage::Search(SearchMessage::CardScrolled(key, offset)) => {
                Scroll::Card(key, offset)
            }
            message => return message,
        };
        DomainMessage::Ui(UiMessage::SearchSession(
            search_sessions::Message::Viewport {
                identity: self,
                scroll,
            },
        ))
    }
}

pub(crate) fn opened(state: &mut State) {
    let Some(identity) = identity(state) else {
        return;
    };
    if state
        .domains
        .ui
        .state
        .search_sessions
        .detached_viewport
        .as_ref()
        .is_some_and(|view| view.identity.same_editor(identity))
    {
        return;
    }
    let search = &state.domains.search.state;
    let mut offsets = search.tab_scroll_offsets;
    offsets[search.media_tab.index()] = search.window_scroll_offset;
    state.domains.ui.state.search_sessions.detached_viewport =
        Some(DetachedViewport {
            identity,
            offsets,
            cards: search.card_scroll_offsets.clone(),
        });
}

pub(crate) fn position(
    state: &State,
    identity: Identity,
) -> (f32, &HashMap<String, f32>) {
    if let Some(view) = state
        .domains
        .ui
        .state
        .search_sessions
        .detached_viewport
        .as_ref()
        .filter(|view| view.identity.same_editor(identity))
    {
        (view.offsets[identity.tab.index()], &view.cards)
    } else {
        let search = &state.domains.search.state;
        (search.window_scroll_offset, &search.card_scroll_offsets)
    }
}

/// Tab and page requests advance the response generation without a new editor.
/// Keep this window's independent positions while retiring its old callbacks.
pub(crate) fn request_changed(state: &mut State, previous: Identity) {
    let Some(current) = identity(state) else {
        return;
    };
    if current.window != previous.window
        || current.session != previous.session
        || current == previous
    {
        return;
    }
    if let Some(view) = state
        .domains
        .ui
        .state
        .search_sessions
        .detached_viewport
        .as_mut()
        .filter(|view| view.identity.same_editor(previous))
    {
        if state.domains.search.state.discovery.is_some()
            && previous.tab != current.tab
        {
            // Both alternative tabs sit beneath the same ranked draft.
            view.offsets[current.tab.index()] =
                view.offsets[previous.tab.index()];
        }
        view.identity = current;
    }
}

pub(crate) fn update(
    state: &mut State,
    token: Identity,
    scroll: Scroll,
) -> Option<SearchMessage> {
    if state.domains.search.state.presentation
        != SearchPresentation::DetachedWindow
        || identity(state) != Some(token)
    {
        return None;
    }
    let valid = match &scroll {
        Scroll::Results(offset) | Scroll::Viewport { offset, .. } => {
            offset.is_finite() && *offset >= 0.0
        }
        Scroll::Card(key, offset) => {
            offset.is_finite()
                && *offset >= 0.0
                && state.domains.search.state.results.iter().any(|result| {
                    key == &format!("search-reading:{}", result.group_id)
                        || key
                            == &format!("search-episodes:{}", result.group_id)
                })
        }
    };
    if !valid {
        return None;
    }
    opened(state);
    let view = state
        .domains
        .ui
        .state
        .search_sessions
        .detached_viewport
        .as_mut()
        .unwrap();
    match scroll {
        Scroll::Results(offset) => view.offsets[token.tab.index()] = offset,
        Scroll::Viewport {
            offset,
            near_end,
            cursor,
        } => {
            view.offsets[token.tab.index()] = offset;
            if near_end {
                return cursor.map(|cursor| SearchMessage::PrefetchMore {
                    generation: token.generation,
                    cursor,
                });
            }
        }
        Scroll::Card(key, offset) => {
            view.cards.insert(key, offset);
        }
    }
    None
}

pub(crate) fn results_id(state: &State, detached: bool) -> iced::widget::Id {
    if let Some(identity) = detached.then(|| identity(state)).flatten() {
        identity.results_id()
    } else {
        iced::widget::Id::from(
            crate::domains::search::types::SEARCH_RESULTS_SCROLL_ID,
        )
    }
}
