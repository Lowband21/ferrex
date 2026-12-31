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
pub fn release(
    window: WindowKind,
    target: impl Into<Id>,
) -> Task<DomainMessage> {
    Task::done(DomainMessage::Focus(FocusMessage::Request {
        window,
        action: Action::Release {
            target: target.into(),
        },
    }))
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

/// Tab goes to the next control of the open page and brings it into view.
/// After the last one comes the first.
pub(crate) fn walk(state: &State, backwards: bool) -> Task<DomainMessage> {
    use ferrex_player_kit::focus;
    let Some(window) = state.windows.get(WindowKind::Main) else {
        return Task::none();
    };
    let page = scope_id(window, state.focus.input_generation());
    let step: Box<dyn Operation<()>> = if backwards {
        Box::new(focus::previous())
    } else {
        Box::new(focus::next())
    };
    iced::advanced::widget::operate(operation::scope(page, step))
        .map(|()| DomainMessage::NoOp)
}

/// Whether all of the open page is laid out, so that [`walk`] can scroll it.
/// A long list of titles holds only the rows around the window, and a title
/// there would lose the keyboard if the list moved along with it.
pub(crate) fn is_whole(state: &State) -> bool {
    use crate::domains::ui::{shell_ui::Scope, types::ViewState};
    let ui = &state.domains.ui.state;
    match ui.view {
        ViewState::UserSettings
        | ViewState::LoadingVideo { .. }
        | ViewState::VideoError { .. } => true,
        ViewState::Library if ui.scope == Scope::Collections => true,
        ViewState::Library | ViewState::Player => {
            use crate::domains::ui::catalog;
            // A title's page is whole while it still loads, too.
            catalog::whole_page(state) || catalog::shows_a_page(state)
        }
        // The editor for artwork takes the place of the titles.
        ViewState::CollectionDetail { .. } | ViewState::Channels => {
            ui.artwork.editor.is_some()
        }
        _ => false,
    }
}

/// Only structure/lifetime participates here, never draft text, loading or
/// validation feedback. Adding a new input-bearing route requires a scene key.
pub fn synchronize(state: &mut State) {
    use crate::domains::ui::types::ViewState;
    use ferrex_player_auth::types::AuthenticationFlow;
    crate::domains::auth::server_recovery::synchronize(state);
    let view = match &state.domains.ui.state.view {
        ViewState::Channels
            if !state.interface_mode.is_tenfoot()
                && !state.domains.ui.state.channels.personal_finite =>
        {
            format!(
                "personal:{:?}",
                state.domains.ui.state.channels.personal.focus_scene()
            )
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
        "{:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{}:{}:{}",
        auth,
        view,
        state.domains.search.state.presentation,
        state.domains.settings.current_section,
        state.windows.get(WindowKind::Main),
        state.windows.get(WindowKind::Search),
        state.domains.settings.security.showing_password_change,
        state.domains.settings.security.showing_pin_change,
        state.focus.generation(),
    );
    let signature = format!(
        "{:?}:{}:{signature}",
        state.interface_mode,
        state.connection.epoch()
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
    let signature = format!(
        "{signature}:{:?}:{:?}",
        crate::domains::ui::views::tenfoot::access::keyboard_visit(state),
        crate::domains::ui::views::tenfoot::access::server_visit(state),
    );
    let signature = format!(
        "{signature}:{:?}",
        crate::domains::auth::server_recovery::current(state)
            .map(|draft| draft.visit),
    );
    let w = &state.domains.settings.workspace;
    let signature = format!(
        "{signature}:{:?}:{:?}:{}",
        w.identity,
        w.route,
        w.confirm.is_some()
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
    /// Whether an input holds the keyboard.
    pub focused: bool,
    /// Whether anything holds it, an input or another control.
    pub taken: bool,
    /// The ID of what holds it.
    pub holder: Option<Id>,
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
        id: Option<&Id>,
        _: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        if state.is_focused() {
            self.focused |= self.pending;
            self.taken = true;
            self.holder = id.cloned();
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

/// Stable semantic target; reducer admission checks the current selected control.
pub(crate) fn reveal_id(key: &crate::common::focus::SemanticFocusKey) -> Id {
    Id::from(format!("control-reveal:{key:?}"))
}

#[derive(Debug, Clone)]
pub struct RevealMeasurement {
    window: window::Id,
    generation: u64,
    pub y: f32,
    pub viewport_height: f32,
    pub x: f32,
    pub viewport_width: f32,
}
impl RevealMeasurement {
    pub fn is_current(&self, state: &State) -> bool {
        state.windows.get(WindowKind::Main) == Some(self.window)
            && state.focus.input_generation() == self.generation
    }
    pub fn apply(&self, state: &State, scrollable: Id) -> Task<DomainMessage> {
        self.apply_axis(state, scrollable, false)
    }
    pub fn apply_horizontal(
        &self,
        state: &State,
        scrollable: Id,
    ) -> Task<DomainMessage> {
        self.apply_axis(state, scrollable, true)
    }
    fn apply_axis(
        &self,
        state: &State,
        scrollable: Id,
        horizontal: bool,
    ) -> Task<DomainMessage> {
        if !self.is_current(state) {
            return Task::none();
        }
        iced::advanced::widget::operate(operation::scope(
            scope_id(self.window, self.generation),
            operation::scrollable::scroll_to::<()>(
                scrollable,
                operation::scrollable::AbsoluteOffset {
                    x: horizontal.then_some(self.x),
                    y: (!horizontal).then_some(self.y),
                },
            ),
        ))
        .map(|()| DomainMessage::NoOp)
    }
}

/// Read the rendered control and its actual current scroll viewport. No scale
/// constants, text-height estimates or field-index offsets participate.
pub fn measure_reveal(
    state: &State,
    target: Id,
    scrollable: Id,
) -> Task<RevealMeasurement> {
    measure_reveal_from(state, target, scrollable, None)
}

/// Returning to a row can start at its saved page and row offsets. Check the
/// live bounds first. Resizing or a new ordering can put the target outside
/// the old viewport, in which case it still has to be brought into view.
pub(crate) fn measure_reveal_from(
    state: &State,
    target: Id,
    scrollable: Id,
    preferred: Option<iced::Vector>,
) -> Task<RevealMeasurement> {
    measure_group_from(state, target, None, scrollable, preferred)
}

/// Keep context around a target when it fits. If wrapping or a short
/// viewport makes the group too tall, the target itself takes priority.
pub(crate) fn measure_group_from(
    state: &State,
    target: Id,
    group: Option<Id>,
    scrollable: Id,
    preferred: Option<iced::Vector>,
) -> Task<RevealMeasurement> {
    let Some(window) = state.windows.get(WindowKind::Main) else {
        return Task::none();
    };
    let generation = state.focus.input_generation();
    iced::advanced::widget::operate(operation::scope(
        scope_id(window, generation),
        MeasureReveal {
            group,
            together: None,
            preferred,
            target,
            scrollable,
            window,
            generation,
            bounds: None,
            region: None,
        },
    ))
}
/// Measure the rows a ten-foot details page keeps on screen (`rows`, the first
/// and last; none for the top of the page) and the control that has focus, and
/// answer with the shared rule's scroll position.
pub fn measure_rows(
    state: &State,
    rows: Option<(Id, Id)>,
    focus: Id,
    scrollable: Id,
    margin: f32,
) -> Task<RevealMeasurement> {
    let Some(window) = state.windows.get(WindowKind::Main) else {
        return Task::none();
    };
    let generation = state.focus.input_generation();
    iced::advanced::widget::operate(operation::scope(
        scope_id(window, generation),
        MeasureRows {
            rows,
            focus,
            scrollable,
            margin,
            window,
            generation,
            bounds: [None; 3],
            region: None,
        },
    ))
}
struct MeasureRows {
    rows: Option<(Id, Id)>,
    focus: Id,
    scrollable: Id,
    margin: f32,
    window: window::Id,
    generation: u64,
    /// The first row's, the last row's and the focused control's.
    bounds: [Option<Rectangle>; 3],
    region: Option<(Rectangle, Rectangle, iced::Vector)>,
}
impl Operation<RevealMeasurement> for MeasureRows {
    fn traverse(
        &mut self,
        operate: &mut dyn FnMut(&mut dyn Operation<RevealMeasurement>),
    ) {
        operate(self);
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        let Some(id) = id else { return };
        if let Some((first, last)) = &self.rows {
            if id == first {
                self.bounds[0] = Some(bounds);
            }
            if id == last {
                self.bounds[1] = Some(bounds);
            }
        }
        if *id == self.focus {
            self.bounds[2] = Some(bounds);
        }
    }
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: iced::Vector,
        _: &mut dyn operation::Scrollable,
    ) {
        if id == Some(&self.scrollable) {
            self.region = Some((bounds, content, translation));
        }
    }
    fn finish(&self) -> operation::Outcome<RevealMeasurement> {
        use ferrex_presentation::couch_detail::{CouchSpan, scroll_to};
        let (Some((viewport, content, translation)), [first, last, focus]) =
            (self.region, self.bounds)
        else {
            return operation::Outcome::None;
        };
        let span = |from: Rectangle, to: Rectangle| CouchSpan {
            top: f64::from(from.y - content.y),
            bottom: f64::from(to.y + to.height - content.y),
        };
        let rows = match (&self.rows, first.zip(last)) {
            (None, _) => CouchSpan::default(),
            (Some(_), Some((first, last))) => span(first, last),
            (Some(_), None) => return operation::Outcome::None,
        };
        let Some(focus) = focus.map(|focus| span(focus, focus)) else {
            return operation::Outcome::None;
        };
        let y = scroll_to(
            rows,
            focus,
            f64::from(viewport.height),
            f64::from(self.margin),
        )
        .round() as f32;
        if !y.is_finite() {
            return operation::Outcome::None;
        }
        operation::Outcome::Some(RevealMeasurement {
            window: self.window,
            generation: self.generation,
            y: y.clamp(0.0, (content.height - viewport.height).max(0.0)),
            viewport_height: viewport.height,
            x: translation.x,
            viewport_width: viewport.width,
        })
    }
}
struct MeasureReveal {
    group: Option<Id>,
    together: Option<Rectangle>,
    preferred: Option<iced::Vector>,
    target: Id,
    scrollable: Id,
    window: window::Id,
    generation: u64,
    bounds: Option<Rectangle>,
    region: Option<(Rectangle, Rectangle, iced::Vector)>,
}
impl Operation<RevealMeasurement> for MeasureReveal {
    fn traverse(
        &mut self,
        operate: &mut dyn FnMut(&mut dyn Operation<RevealMeasurement>),
    ) {
        operate(self);
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if self.group.is_some() && id == self.group.as_ref() {
            self.together = Some(bounds);
        }
        if id == Some(&self.target) {
            self.bounds = Some(bounds);
        }
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _: &mut dyn operation::Focusable,
    ) {
        if id == Some(&self.target) {
            self.bounds = Some(bounds);
        }
    }
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: iced::Vector,
        _: &mut dyn operation::Scrollable,
    ) {
        if id == Some(&self.scrollable) {
            self.region = Some((bounds, content, translation));
        }
    }
    fn finish(&self) -> operation::Outcome<RevealMeasurement> {
        let (Some(target), Some((viewport, content, translation))) =
            (self.bounds, self.region)
        else {
            return operation::Outcome::None;
        };
        let target = self
            .together
            .filter(|group| group.height <= viewport.height)
            .unwrap_or(target);
        let maximum = (content.height - viewport.height).max(0.0);
        let top = (target.y - content.y).max(0.0);
        let old = self
            .preferred
            .map(|v| v.y)
            .filter(|y| y.is_finite())
            .unwrap_or(translation.y)
            .clamp(0.0, maximum);
        // Pinned Iced rounds scroll translation to whole logical pixels.
        // Round toward revealing the edge so a fractional row stays complete.
        let y = if target.height > viewport.height || top < old {
            top.floor()
        } else if top + target.height > old + viewport.height {
            (top + target.height - viewport.height).ceil()
        } else {
            old
        };
        let maximum_x = (content.width - viewport.width).max(0.0);
        let left = (target.x - content.x).max(0.0);
        let old_x = self
            .preferred
            .map(|v| v.x)
            .filter(|x| x.is_finite())
            .unwrap_or(translation.x)
            .clamp(0.0, maximum_x);
        let x = if target.width > viewport.width || left < old_x {
            left.floor()
        } else if left + target.width > old_x + viewport.width {
            (left + target.width - viewport.width).ceil()
        } else {
            old_x
        };
        if ![
            maximum,
            top,
            y,
            viewport.height,
            target.height,
            maximum_x,
            left,
            x,
            viewport.width,
            target.width,
        ]
        .iter()
        .all(|v| v.is_finite())
        {
            return operation::Outcome::None;
        }
        operation::Outcome::Some(RevealMeasurement {
            window: self.window,
            generation: self.generation,
            y: y.clamp(0.0, maximum),
            viewport_height: viewport.height,
            x: x.clamp(0.0, maximum_x),
            viewport_width: viewport.width,
        })
    }
}

#[test]
fn a_returned_row_preserves_the_film_position_within_the_live_bounds() {
    let measure = |preferred_x: Option<f32>, x, width| {
        let viewport = Rectangle {
            x: 0.,
            y: 0.,
            width,
            height: 300.,
        };
        let target = Rectangle {
            x,
            y: 285.,
            width: 140.,
            height: 220.,
        };
        let region = (
            viewport,
            Rectangle {
                width: 1200.,
                height: 720.,
                ..viewport
            },
            iced::Vector::new(146., 0.),
        );
        let operation = MeasureReveal {
            group: None,
            together: None,
            preferred: preferred_x.map(|x| iced::Vector::new(x, x)),
            target: Id::from("film"),
            scrollable: Id::from("rail"),
            window: window::Id::unique(),
            generation: 12,
            bounds: Some(target),
            region: Some(region),
        };
        let operation::Outcome::Some(revealed) = operation.finish() else {
            panic!("measured film")
        };
        (revealed.x, revealed.y)
    };
    assert_eq!(measure(Some(251.), 460., 480.), (251., 251.));
    assert_eq!(measure(Some(287.), 460., 290.), (310., 285.));
    assert_eq!(measure(Some(287.), 92.5, 480.), (92., 285.));
    assert_eq!(measure(Some(f32::NAN), 460., 480.), (146., 205.));
    assert_eq!(measure(None, 460., 480.), (146., 205.));
}
