//! Focus is an explicit navigation effect, never an acknowledgement of an edit.
//!
//! Requests are bound to the resulting scene at the root reducer. Both the
//! message and the widget operation carry that scope, so a delayed request
//! cannot act on a replacement window or a reopened form with the same field ID.
use crate::domains::ui::windows::WindowKind;
use crate::{
    common::{focus::FocusMessage, messages::DomainMessage},
    state::State,
};
use iced::advanced::widget::{Id, Operation, operation};
use iced::{Rectangle, Task, window};

#[derive(Debug, Clone, Copy, Default)]
pub enum Placement {
    /// Keep selection when already focused; use Iced's default on first focus.
    #[default]
    Preserve,
    End,
    SelectAll,
}

/// Focus transfer and release share the same deferred lifetime binding.
#[derive(Debug, Clone)]
pub enum Action {
    Focus { target: Id, placement: Placement },
    Release { target: Id },
}
impl Action {
    pub fn operation(self) -> Box<dyn Operation> {
        match self {
            Self::Focus { target, placement } => {
                Box::new(ensure(target, placement))
            }
            Self::Release { target } => Box::new(Release(target)),
        }
    }
}

pub fn request(
    window: WindowKind,
    target: impl Into<Id>,
) -> Task<DomainMessage> {
    Task::done(DomainMessage::Focus(FocusMessage::Request {
        window,
        action: Action::Focus {
            target: target.into(),
            placement: Placement::Preserve,
        },
    }))
}

pub fn main(target: impl Into<Id>) -> Task<DomainMessage> {
    request(WindowKind::Main, target)
}

pub fn search_window(state: &State) -> WindowKind {
    if matches!(
        state.domains.search.state.presentation,
        crate::domains::search::types::SearchPresentation::Overlay
            | crate::domains::search::types::SearchPresentation::Page
    ) {
        WindowKind::Main
    } else {
        WindowKind::Search
    }
}

pub fn search(state: &State, target: impl Into<Id>) -> Task<DomainMessage> {
    request(search_window(state), target)
}

pub fn scope_id(window: window::Id, generation: u64) -> Id {
    Id::from(format!("input-scene:{window:?}:{generation}"))
}

/// Only structure/lifetime participates here, never draft text, loading or
/// validation feedback. Adding a new input-bearing route requires a scene key.
pub fn synchronize(state: &mut State) {
    use crate::domains::ui::types::ViewState;
    use ferrex_player_auth::types::AuthenticationFlow;
    let view = match &state.domains.ui.state.view {
        ViewState::Channels if !state.interface_mode.is_tenfoot()
            && !state.domains.ui.state.channels.personal_finite => {
            format!("personal:{:?}", state.domains.ui.state.channels.personal.focus_scene())
        }
        ViewState::Search(route) => format!("search:{:?}", route.session()),
        ViewState::MovieDetail { movie_id, .. } => {
            format!("movie:{movie_id:?}")
        }
        ViewState::SeriesDetail { series_id, .. } => {
            format!("series:{series_id:?}")
        }
        ViewState::SeasonDetail { season_id, .. } => {
            format!("season:{season_id:?}")
        }
        ViewState::EpisodeDetail { episode_id, .. } => {
            format!("episode:{episode_id:?}")
        }
        ViewState::CollectionDetail { collection_id } => {
            format!("collection:{collection_id:?}")
        }
        view => format!("{:?}", std::mem::discriminant(view)),
    };
    let auth = match &state.domains.auth.state.auth_flow {
        AuthenticationFlow::FirstRunSetup { current_step, .. } => {
            format!("setup:{current_step:?}")
        }
        AuthenticationFlow::EnteringCredentials {
            user, input_type, ..
        } => format!("credentials:{}:{input_type:?}", user.id),
        AuthenticationFlow::Authenticated { user, .. } => {
            format!("account:{}", user.id)
        }
        AuthenticationFlow::SettingUpPin { user, .. } => {
            format!("pin:{}", user.id)
        }
        flow => format!("{:?}", std::mem::discriminant(flow)),
    };
    let signature = format!(
        "{:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{}:{}:{:?}:{}",
        auth,
        view,
        state.domains.search.state.presentation,
        state.domains.settings.current_section,
        state.windows.get(WindowKind::Main),
        state.windows.get(WindowKind::Search),
        state.domains.settings.security.showing_password_change,
        state.domains.settings.security.showing_pin_change,
        state
            .domains
            .library
            .state
            .library_form_data
            .as_ref()
            .map(|form| form.id),
        state.focus.generation(),
    );
    let e = &state.domains.ui.state.exploration;
    let signature = format!(
        "{signature}:{}:{}:{}:{}:{}",
        state.domains.ui.state.collection_save.visible,
        e.journal.as_ref().is_some_and(|j| j.draft.is_some()),
        e.journal.as_ref().is_some_and(|j| j.save.is_some()),
        e.journal
            .as_ref()
            .and_then(|j| j.failed_attempt.as_ref())
            .is_some_and(|f| f.edited_prompt.is_some()),
        e.preview.is_some(),
    );
    let signature = format!(
        "{signature}:{}",
        crate::domains::ui::collections::authoring::browse_save_visible(state)
    );
    state.focus.synchronize_input_scene(signature);
}

/// Locate first, then transfer. Missing targets have no side effects; repeating
/// focus on the same input must not invoke Iced's caret-resetting `focus()`.
pub fn ensure(target: Id, placement: Placement) -> impl Operation {
    Locate {
        target,
        placement,
        present: false,
    }
}
struct Locate {
    target: Id,
    placement: Placement,
    present: bool,
}
impl Operation for Locate {
    fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
        f(self);
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        _: &mut dyn operation::Focusable,
    ) {
        self.present |= id == Some(&self.target);
    }
    fn finish(&self) -> operation::Outcome<()> {
        if self.present {
            operation::Outcome::Chain(Box::new(Transfer {
                target: self.target.clone(),
                placement: self.placement,
            }))
        } else {
            operation::Outcome::None
        }
    }
}
struct Transfer {
    target: Id,
    placement: Placement,
}
impl Operation for Transfer {
    fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
        f(self);
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        if id == Some(&self.target) {
            if !state.is_focused() {
                state.focus();
            }
        } else if state.is_focused() {
            state.unfocus();
        }
    }
    fn finish(&self) -> operation::Outcome<()> {
        // Placement runs after focus: TextInput::operate visits text_input first.
        match self.placement {
            Placement::Preserve => operation::Outcome::None,
            Placement::End => operation::Outcome::Chain(Box::new(
                operation::text_input::move_cursor_to_end(self.target.clone()),
            )),
            Placement::SelectAll => operation::Outcome::Chain(Box::new(
                operation::text_input::select_all(self.target.clone()),
            )),
        }
    }
}

/// Discover editing ownership through the widget protocol, including inputs
/// without IDs. Iced visits a text input's text_input/focusable pair in order.
#[derive(Debug, Default)]
pub struct TextInputFocus {
    pub focused: bool,
    pending: bool,
}
impl Operation for TextInputFocus {
    fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
        self.pending = false;
        f(self);
    }
    fn text_input(
        &mut self,
        _: Option<&Id>,
        _: Rectangle,
        _: &mut dyn operation::TextInput,
    ) {
        self.pending = true;
    }
    fn focusable(
        &mut self,
        _: Option<&Id>,
        _: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        if self.pending {
            self.focused |= state.is_focused();
        }
        self.pending = false;
    }
}

struct Release(Id);
impl Operation for Release {
    fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
        f(self);
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        if id == Some(&self.0) {
            state.unfocus();
        }
    }
}

/// Result navigation releases only the query, after the transition is bound.
pub fn blur_search(state: &State) -> Task<DomainMessage> {
    Task::done(DomainMessage::Focus(FocusMessage::Request {
        window: search_window(state),
        action: Action::Release {
            target: Id::from(
                crate::domains::ui::windows::focus::SEARCH_WINDOW_INPUT_ID,
            ),
        },
    }))
}
