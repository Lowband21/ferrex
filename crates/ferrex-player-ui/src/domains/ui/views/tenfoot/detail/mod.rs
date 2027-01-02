//! The ten-foot details page: a title, its watch bar, a series' seasons and
//! episodes, its people, and everything else about it.
//!
//! The shared [`CouchDetail`] controller owns the rows and the focus, as on
//! Android TV: it decides where the remote goes, where focus lands and what
//! stays on screen. This module lists the rows the page draws, carries out the
//! controller's effects and scrolls to what it names.

mod data;
#[cfg(test)]
pub(crate) mod tests;
mod view;

pub(crate) use view::view_with_reports;

pub fn view_tenfoot_detail(state: &State) -> iced::Element<'_, UiMessage> {
    view_with_reports(state, &mut None)
}
use crate::domains::ui::feedback_ui::alerts::Alert;
#[cfg(test)]
pub(crate) use view::{focus_id, option_id};

use super::components::measure::LayoutWitness;
use crate::domains::ui::connections::{self, credits};
use crate::{
    common::{
        focus::SpatialDirection,
        input_focus::RevealMeasurement,
        messages::{DomainMessage, DomainUpdateResult},
    },
    domains::ui::{
        messages::UiMessage,
        playback_ui::PlaybackMessage,
        shell_ui::{UiShellMessage, tenfoot::leaving},
        views::detail::page::{self, DetailSite, Gate},
    },
    state::State,
};
use data::{Cards, Control, Page};
use ferrex_core::player_prelude::MediaID;
use ferrex_presentation::{
    Controller, Now,
    couch_detail::{
        CouchDetail, CouchDirection, CouchEffect, CouchEvent, CouchFocus,
        CouchReveal, CouchRow, CouchView,
    },
    detail_page::SectionKind,
    watch_bar::{BarIcon, BarPlace},
};
use iced::{Task, widget::scrollable};

/// One visit to a details page.
#[derive(Debug, Clone)]
pub struct TenFootDetailState {
    pub scrollable_id: iced::widget::Id,
    pub scroll_y: f32,
    pub viewport_height: f32,
    couch: CouchDetail,
    /// The first card each rail draws.
    windows: Vec<(SectionKind, usize)>,
    /// An open panel.
    options: Option<Options>,
    /// The height of About, for reading it a screenful at a time.
    about: Option<(MediaID, u32, f32)>,
}

impl Default for TenFootDetailState {
    fn default() -> Self {
        Self {
            scrollable_id: iced::widget::Id::unique(),
            scroll_y: 0.0,
            viewport_height: 0.0,
            couch: CouchDetail::new(),
            windows: Vec::new(),
            options: None,
            about: None,
        }
    }
}

impl TenFootDetailState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Where the remote is, once the page has taken input.
    pub fn focus(&self) -> Option<CouchFocus> {
        self.couch.view().focus
    }

    pub(crate) fn options_open(&self) -> bool {
        self.options.is_some()
    }

    fn window(&self, kind: SectionKind) -> usize {
        self.windows
            .iter()
            .find(|(rail, _)| *rail == kind)
            .map_or(0, |(_, first)| *first)
    }
}

/// What a panel over the page lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Panel {
    /// What waits behind `⋯`, and Connections after it.
    More,
    /// The shown season's own controls.
    Season,
    Trailers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Options {
    panel: Panel,
    index: usize,
}

impl Options {
    fn slots<'a>(&self, page: &'a Page) -> Vec<(BarIcon, &'a Control)> {
        match (self.panel, &page.seasons) {
            (Panel::More, _) => page.bar.more(),
            (Panel::Season, Some(seasons)) => seasons.bar.all(),
            (Panel::Season, None) => Vec::new(),
            (Panel::Trailers, _) => page.bar.trailers(),
        }
    }
}

/// The revisions a press was made on: the page's controls and the season's.
#[derive(Debug, Clone, Copy, Default)]
pub struct Drawn {
    credit: Option<(uuid::Uuid, usize, bool, usize)>,
    page: Option<Gate>,
    season: Option<Gate>,
}

impl Drawn {
    fn current(state: &State) -> Self {
        Self {
            credit: credits::row(state)
                .map(|r| (r.ticket, r.films.len(), r.retry(), r.offset())),
            page: page::shown_gate(state, DetailSite::TenFoot),
            season: page::shown_gate(state, DetailSite::TenFootSeason),
        }
    }
}

#[derive(Debug, Clone)]
pub enum TenFootDetailMessage {
    Move(SpatialDirection),
    /// OK on what has focus.
    Activate,
    /// Menu: the row's own options, or Play on an episode.
    Menu,
    Back,
    /// A dialog retry still checks the title and original action gate.
    Retry {
        index: usize,
        drawn: Drawn,
    },
    /// A pointer press, on the view it was drawn in.
    Press {
        focus: CouchFocus,
        drawn: Drawn,
    },
    Connections(ferrex_presentation::navigation::CallerToken),
    /// A pointer press in the open panel.
    PressOption {
        index: usize,
        drawn: Drawn,
    },
    CloseOptions,
    /// What has focus was laid out.
    LayoutReady {
        focus: CouchFocus,
        witness: LayoutWitness,
    },
    /// Where the page scrolls to show it.
    Revealed {
        focus: CouchFocus,
        witness: LayoutWitness,
        measurement: RevealMeasurement,
    },
    /// Where the season tabs scroll to show the focused one.
    TabRevealed {
        witness: LayoutWitness,
        measurement: RevealMeasurement,
    },
    /// Where the open panel scrolls to show its focused option.
    OptionRevealed(RevealMeasurement),
    AboutMeasured {
        media: MediaID,
        width: u32,
        height: f32,
    },
    Scrolled(scrollable::Viewport),
}

impl From<TenFootDetailMessage> for UiMessage {
    fn from(message: TenFootDetailMessage) -> Self {
        UiMessage::TenFootDetail(message)
    }
}

pub fn is_tenfoot_detail_route(state: &State) -> bool {
    use crate::domains::ui::types::ViewState;
    state.interface_mode.is_tenfoot()
        && state.is_authenticated
        && matches!(
            state.domains.ui.state.view,
            ViewState::MovieDetail { .. }
                | ViewState::SeriesDetail { .. }
                | ViewState::SeasonDetail { .. }
                | ViewState::EpisodeDetail { .. }
        )
}

/// The page, not something over it, takes input.
fn presentation_active(state: &State) -> bool {
    is_tenfoot_detail_route(state)
        && !state.domains.search.state.presentation.is_open()
        && !state.domains.ui.state.collection_save.visible
        && !crate::domains::ui::collections::authoring::browse_save_visible(
            state,
        )
        && !state.domains.ui.state.tenfoot_shell.confirm_sign_out
        && !super::access::server_editing(state)
        && !crate::domains::ui::shell_ui::tenfoot::editor_active(state)
        && state.windows.player_overlay_state()
            == crate::domains::ui::windows::PlayerOverlayWindowState::Closed
}

pub(crate) fn alerts(state: &State) -> Vec<Alert> {
    if !presentation_active(state)
        || state.domains.ui.state.tenfoot_detail.options.is_some()
    {
        return Vec::new();
    }
    reports(state, &Page::read(state))
}

fn reports(state: &State, page: &Page) -> Vec<Alert> {
    if !presentation_active(state)
        || state.domains.ui.state.tenfoot_detail.options.is_some()
    {
        return Vec::new();
    }
    let mut retry = 0;
    page.notices
        .iter()
        .map(|notice| {
            let mut alert = Alert::new(
                notice.title,
                notice.message.as_deref().unwrap_or_default(),
            )
            .about((page.media, retry));
            if notice.retry.is_some() {
                let message = TenFootDetailMessage::Retry {
                    index: retry,
                    drawn: Drawn::current(state),
                };
                alert = alert.ui("Try again", "detail-retry", message);
                retry += 1;
            }
            if notice.failed_action {
                alert
            } else if notice.retry.is_some() {
                alert.rereads()
            } else {
                alert.quietly()
            }
        })
        .collect()
}

/// The controller reads no clock for this page.
const NOW: Now = Now {
    mono_us: 0,
    unix_ms: 0,
};

/// The visit's controller, shown the rows `page` draws now.
fn couch(state: &State, page: &Page) -> CouchDetail {
    let mut couch = state.domains.ui.state.tenfoot_detail.couch.clone();
    couch.step(
        CouchEvent::Show {
            rows: page.rows(about_pages(state, page)),
        },
        NOW,
    );
    couch
}

pub(crate) fn back_to_top(state: &mut State) {
    // Ask the controller for this title's first available action, keeping
    // the selected season and the windows of the horizontal rails.
    let page = Page::read(state);
    let ui = &mut state.domains.ui.state;
    ui.tenfoot_detail.scroll_y = 0.0;
    ui.background_shader_state.set_vertical_scroll_px(0.0);
    ui.tenfoot_detail.couch = CouchDetail::new();
    let first = couch(state, &page);
    settle(state, &page, first);
}

/// How many screenfuls About takes, by its measured height.
fn about_pages(state: &State, page: &Page) -> u32 {
    let detail = &state.domains.ui.state.tenfoot_detail;
    let sizes = view::Metrics::new(state);
    detail
        .about
        .filter(|(media, width, _)| {
            Some(*media) == page.media && *width == sizes.width.to_bits()
        })
        .map_or(1, |(_, _, height)| {
            (height / sizes.about_page()).ceil().max(1.0) as u32
        })
}

/// The first card of a rail of `total` that keeps `focus` on screen with a
/// neighbour on each side, moving no further than it must.
fn window_start(
    first: usize,
    focus: usize,
    total: usize,
    visible: usize,
) -> usize {
    let visible = visible.max(1);
    let side = usize::from(visible > 2);
    let lowest = (focus + side + 1).saturating_sub(visible);
    first
        .clamp(lowest, focus.saturating_sub(side).max(lowest))
        .min(total.saturating_sub(visible))
}

/// Keep the controller's answer: where focus is, and each rail's window.
fn settle(state: &mut State, page: &Page, couch: CouchDetail) {
    let metrics = view::Metrics::new(state);
    let focus = couch.view().focus;
    let detail = &mut state.domains.ui.state.tenfoot_detail;
    for rail in &page.rails {
        // Before the remote has been in a rail, it opens on its own choice.
        let known = detail.windows.iter().any(|(kind, _)| *kind == rail.kind);
        let target = focus
            .filter(|focus| focus.row == CouchRow::Section { kind: rail.kind })
            .map(|focus| focus.index as usize)
            .or(rail.selected.filter(|_| !known));
        if let Some(target) = target {
            let first = window_start(
                detail.window(rail.kind),
                target.saturating_sub(rail.pinned()),
                rail.len() - rail.pinned(),
                metrics.visible(rail),
            );
            detail.windows.retain(|(kind, _)| *kind != rail.kind);
            detail.windows.push((rail.kind, first));
        }
    }
    detail.couch = couch;
}

fn none() -> DomainUpdateResult {
    DomainUpdateResult::task(Task::none())
}

fn send(message: DomainMessage) -> DomainUpdateResult {
    DomainUpdateResult::task(Task::done(message))
}

/// Step the controller over `page` as it is now and carry out its effects.
fn step(
    state: &mut State,
    page: &Page,
    event: CouchEvent,
) -> DomainUpdateResult {
    let mut couch = couch(state, page);
    let effects = couch.step(event, NOW).effects;
    settle(state, page, couch);
    let mut result = none();
    for effect in effects {
        result = match effect {
            CouchEffect::SelectSeason { index } => {
                let season = page.seasons.as_ref().and_then(|seasons| {
                    let tab = seasons.tabs.get(index as usize)?;
                    Some((seasons.series, tab.id))
                });
                // Another season's episodes start at the one to watch next.
                state
                    .domains
                    .ui
                    .state
                    .tenfoot_detail
                    .windows
                    .retain(|(kind, _)| *kind != SectionKind::Episodes);
                season.map_or_else(none, |(series, season)| {
                    send(DomainMessage::Ui(
                        UiShellMessage::ViewSeason(series, season).into(),
                    ))
                })
            }
            CouchEffect::LeaveToSidebar => {
                crate::domains::ui::shell_ui::tenfoot::update(
                    state,
                    crate::domains::ui::shell_ui::tenfoot::Message::FocusHeader,
                )
            }
        };
    }
    result
}

/// Press `control` as it was `drawn`: a stale or disabled one does nothing.
fn perform(
    state: &mut State,
    page: &Page,
    control: &Control,
    drawn: Drawn,
) -> DomainUpdateResult {
    if !control.list.is_empty() {
        return open_options(state, page, Panel::Trailers);
    }
    let Some(message) = control.press.clone() else {
        return none();
    };
    let (gate, source) = match control.source {
        Some((DetailSite::TenFootSeason, kind)) => (drawn.season, Some(kind)),
        Some((_, kind)) => (drawn.page, Some(kind)),
        None => (None, None),
    };
    if !page::pressed(state, gate, source) {
        return none();
    }
    send(message)
}

/// Use the same controller for the film we reveal and the person we
/// return to when the drawer closes.
pub(crate) fn focus_credit(
    state: &mut State,
    kind: SectionKind,
    index: usize,
) -> Task<DomainMessage> {
    if !presentation_active(state)
        || state.domains.ui.state.tenfoot_shell.header_focus.is_some()
        || state.domains.ui.state.tenfoot_detail.options.is_some()
    {
        return Task::none();
    }
    let page = Page::read(state);
    let focus = CouchFocus {
        row: CouchRow::Section { kind },
        index: index as u32,
    };
    step(state, &page, CouchEvent::Focus { focus }).task
}

/// What OK does on the current row.
fn activate(
    state: &mut State,
    page: &Page,
    focus: CouchFocus,
    drawn: Drawn,
) -> DomainUpdateResult {
    let index = focus.index as usize;
    match focus.row {
        CouchRow::Bar => match page.bar.row().get(index) {
            Some(BarPlace::More) => open_options(state, page, Panel::More),
            Some(place) => {
                page.bar.at(*place).map_or_else(none, |(_, control)| {
                    perform(state, page, control, drawn)
                })
            }
            None => none(),
        },
        CouchRow::Notices => page
            .retries()
            .nth(index)
            .map_or_else(none, |control| perform(state, page, control, drawn)),
        CouchRow::Section {
            kind: SectionKind::Seasons,
        } => open_options(state, page, Panel::Season),
        CouchRow::Section { kind } => {
            let Some(rail) = page.rail(kind) else {
                return none();
            };
            if let Some(episode) = rail.episode(index) {
                return send(DomainMessage::Ui(
                    UiShellMessage::ViewEpisode(episode.id).into(),
                ));
            }
            let Some(row) = credits::row(state) else {
                return none();
            };
            if drawn.credit
                != Some((
                    row.ticket,
                    row.films.len(),
                    row.retry(),
                    row.offset(),
                ))
            {
                return none();
            }
            let command = match &rail.cards {
                Cards::People(people) => people
                    .get(index)
                    .and_then(|person| row.pick_at(person.tmdb, kind, index)),
                Cards::Films(_) => row.tv_press(index),
                Cards::Episodes(_) => None,
            };
            command.map_or_else(none, |command| {
                connections::update(state, command)
            })
        }
        CouchRow::About => none(),
    }
}

fn open_options(
    state: &mut State,
    page: &Page,
    panel: Panel,
) -> DomainUpdateResult {
    let controls = Options { panel, index: 0 }.slots(page);
    let more = panel == Panel::More;
    if !more && controls.is_empty() {
        return none();
    }
    let first = controls
        .iter()
        .position(|(_, control)| control.enabled())
        .or_else(|| more.then_some(controls.len()));
    focus_option(
        state,
        Options {
            panel,
            index: first.unwrap_or(0),
        },
    )
}

/// Moves the open panel's focus, and scrolls to it where the text is so large
/// that the panel is longer than the screen.
fn focus_option(state: &mut State, options: Options) -> DomainUpdateResult {
    state.domains.ui.state.tenfoot_detail.options = Some(options);
    DomainUpdateResult::task(
        crate::common::input_focus::measure_reveal(
            state,
            view::option_id(options.index),
            view::options_id(),
        )
        .map(|measurement| {
            DomainMessage::Ui(
                TenFootDetailMessage::OptionRevealed(measurement).into(),
            )
        }),
    )
}

/// The open panel takes every direction and press until it closes.
fn update_options(
    state: &mut State,
    options: Options,
    message: TenFootDetailMessage,
) -> DomainUpdateResult {
    use TenFootDetailMessage as M;
    let drawn = Drawn::current(state);
    let page = Page::read(state);
    let controls = options.slots(&page);
    let more = options.panel == Panel::More;
    let count = controls.len() + usize::from(more);
    let explore = match &message {
        M::Connections(caller) => {
            if !more || *caller != state.domains.ui.state.navigation.caller() {
                return none();
            }
            true
        }
        M::Activate => more && options.index == controls.len(),
        _ => false,
    };
    if explore {
        use crate::domains::ui::connections;
        if let Some(
            ferrex_core::api::types::connections::ConnectionNode::Work(media),
        ) = connections::source(state)
        {
            let command = connections::poster(state, media);
            state.domains.ui.state.tenfoot_detail.options = None;
            return connections::update(state, command);
        }
    }
    let (chosen, drawn) = match message {
        M::Activate => (options.index, drawn),
        M::PressOption { index, drawn } => (index, drawn),
        M::Move(direction) if count > 0 => {
            let last = count - 1;
            let index = match direction {
                SpatialDirection::Up => options.index.saturating_sub(1),
                SpatialDirection::Down => options.index + 1,
                _ => options.index,
            };
            return focus_option(
                state,
                Options {
                    index: index.min(last),
                    ..options
                },
            );
        }
        _ => {
            state.domains.ui.state.tenfoot_detail.options = None;
            return none();
        }
    };
    let chosen = controls.get(chosen).filter(|(_, c)| c.enabled());
    let Some((_, control)) = chosen else {
        return none();
    };
    let result = perform(state, &page, control, drawn);
    state.domains.ui.state.tenfoot_detail.options = None;
    result
}

pub fn update_tenfoot_detail(
    state: &mut State,
    message: TenFootDetailMessage,
) -> DomainUpdateResult {
    use TenFootDetailMessage as M;
    if matches!(
        message,
        M::Move(_) | M::Press { .. } | M::Menu | M::Back | M::Activate
    ) {
        credits::moved(state);
    }
    if let Some(options) = state.domains.ui.state.tenfoot_detail.options
        && matches!(
            message,
            M::Move(_)
                | M::Activate
                | M::Menu
                | M::Back
                | M::Connections(_)
                | M::PressOption { .. }
                | M::CloseOptions
        )
    {
        return update_options(state, options, message);
    }
    // A turned artwork owns Up, Down and Back until its menu closes.
    let menu = match &message {
        M::Move(direction) => {
            credits::row(state).and_then(|r| r.menu_input(Some(*direction)))
        }
        M::Menu | M::Back => {
            credits::row(state).and_then(|r| r.menu_input(None))
        }
        _ => None,
    };
    let closing = if let Some(action) = menu {
        let dismissed = connections::update(state, action);
        // Moving sideways closes the menu and reaches the neighbour in
        // one press. The controller still owns both ends of the row.
        if !matches!(
            message,
            M::Move(SpatialDirection::Left | SpatialDirection::Right)
        ) {
            return dismissed;
        }
        dismissed.task
    } else {
        Task::none()
    };
    match message {
        M::Move(direction) => {
            let direction = match direction {
                SpatialDirection::Up => CouchDirection::Up,
                SpatialDirection::Down => CouchDirection::Down,
                SpatialDirection::Left => CouchDirection::Left,
                SpatialDirection::Right => CouchDirection::Right,
            };
            let page = Page::read(state);
            let mut moved = step(state, &page, CouchEvent::Move { direction });
            moved.task = Task::batch([closing, moved.task]);
            moved
        }
        M::Activate => {
            let drawn = Drawn::current(state);
            let page = Page::read(state);
            let couch = couch(state, &page);
            let focus = couch.view().focus;
            settle(state, &page, couch);
            focus
                .map_or_else(none, |focus| activate(state, &page, focus, drawn))
        }
        M::Retry { index, drawn } => {
            if !presentation_active(state)
                || state.domains.ui.state.tenfoot_detail.options.is_some()
            {
                return none();
            }
            let page = Page::read(state);
            page.retries().nth(index).map_or_else(none, |control| {
                perform(state, &page, control, drawn)
            })
        }
        M::Press { focus, drawn } => {
            let page = Page::read(state);
            let moved = step(state, &page, CouchEvent::Focus { focus });
            // A press on another season's tab shows it; its options wait for
            // a second one, as with the remote.
            if state.domains.ui.state.tenfoot_detail.focus() != Some(focus)
                || (focus.row
                    == CouchRow::Section {
                        kind: SectionKind::Seasons,
                    }
                    && page.seasons.as_ref().and_then(|s| s.shown)
                        != Some(focus.index as usize))
            {
                return moved;
            }
            activate(state, &page, focus, drawn)
        }
        M::Menu => {
            let drawn = Drawn::current(state);
            let page = Page::read(state);
            match couch(state, &page).view().focus.map(|f| (f.row, f.index)) {
                Some((CouchRow::Bar, _)) => {
                    open_options(state, &page, Panel::More)
                }
                Some((
                    CouchRow::Section {
                        kind: SectionKind::Seasons,
                    },
                    _,
                )) => open_options(state, &page, Panel::Season),
                Some((
                    CouchRow::Section {
                        kind: SectionKind::Recommendations,
                    },
                    index,
                )) => {
                    let action = credits::row(state).and_then(|r| {
                        let i = (index as usize).checked_sub(r.offset())?;
                        (i < r.films.len()).then(|| r.turn(i))
                    });
                    action.map_or_else(none, |command| {
                        connections::update(state, command)
                    })
                }
                Some((CouchRow::Section { kind }, index)) => page
                    .rail(kind)
                    .and_then(|rail| rail.episode(index as usize))
                    .map_or_else(none, |episode| {
                        send(DomainMessage::Ui(
                            PlaybackMessage::PlayMediaWithId(MediaID::Episode(
                                episode.id,
                            ))
                            .into(),
                        ))
                    }),
                Some((CouchRow::Notices, index)) => page
                    .retries()
                    .nth(index as usize)
                    .map_or_else(none, |retry| {
                        perform(state, &page, retry, drawn)
                    }),
                _ => none(),
            }
        }
        M::Back => send(DomainMessage::Ui(leaving(state).into())),
        M::Connections(_) | M::PressOption { .. } | M::CloseOptions => none(),
        M::LayoutReady { focus, witness } => reveal(state, focus, witness),
        M::Revealed {
            focus,
            witness,
            measurement,
        } => {
            if !measurement.is_current(state)
                || revealable(state, focus, &witness).is_none()
            {
                return none();
            }
            let detail = &mut state.domains.ui.state.tenfoot_detail;
            detail.scroll_y = measurement.y;
            detail.viewport_height = measurement.viewport_height;
            let id = detail.scrollable_id.clone();
            DomainUpdateResult::task(measurement.apply(state, id))
        }
        M::TabRevealed {
            witness,
            measurement,
        } => {
            if !witness.is_current(state) {
                return none();
            }
            DomainUpdateResult::task(
                measurement.apply_horizontal(state, view::tabs_id()),
            )
        }
        M::OptionRevealed(measurement) => DomainUpdateResult::task(
            measurement.apply(state, view::options_id()),
        ),
        M::AboutMeasured {
            media,
            width,
            height,
        } => {
            if height.is_finite() && height >= 0.0 {
                state.domains.ui.state.tenfoot_detail.about =
                    Some((media, width, height));
            }
            none()
        }
        M::Scrolled(viewport) => {
            let offset = viewport.absolute_offset();
            let ui = &mut state.domains.ui.state;
            ui.tenfoot_detail.scroll_y = offset.y;
            ui.tenfoot_detail.viewport_height = viewport.bounds().height;
            ui.background_shader_state.set_vertical_scroll_px(offset.y);
            none()
        }
    }
}

/// The page's view, when it still shows `focus` and takes input.
fn revealable(
    state: &State,
    focus: CouchFocus,
    witness: &LayoutWitness,
) -> Option<CouchView> {
    (presentation_active(state)
        && state.domains.ui.state.tenfoot_shell.header_focus.is_none()
        && witness.is_current(state))
    .then(|| couch(state, &Page::read(state)).view())
    .filter(|view| view.focus == Some(focus))
}

/// Measure the rows the controller keeps on screen and scroll by its rule.
fn reveal(
    state: &mut State,
    focus: CouchFocus,
    witness: LayoutWitness,
) -> DomainUpdateResult {
    let Some(shown) = revealable(state, focus, &witness) else {
        return none();
    };
    let rows = match shown.reveal {
        CouchReveal::Top => None,
        CouchReveal::Rows { first, last } => {
            Some((view::row_id(first), view::row_id(last)))
        }
    };
    let scroll = state.domains.ui.state.tenfoot_detail.scrollable_id.clone();
    let margin = view::Metrics::new(state).margin();
    let mut tasks = vec![
        crate::common::input_focus::measure_rows(
            state,
            rows,
            view::focus_id(focus),
            scroll,
            margin,
        )
        .map({
            let witness = witness.clone();
            move |measurement| {
                DomainMessage::Ui(
                    TenFootDetailMessage::Revealed {
                        focus,
                        witness: witness.clone(),
                        measurement,
                    }
                    .into(),
                )
            }
        }),
    ];
    if focus.row
        == (CouchRow::Section {
            kind: SectionKind::Seasons,
        })
    {
        tasks.push(
            crate::common::input_focus::measure_reveal(
                state,
                view::focus_id(focus),
                view::tabs_id(),
            )
            .map(move |measurement| {
                DomainMessage::Ui(
                    TenFootDetailMessage::TabRevealed {
                        witness: witness.clone(),
                        measurement,
                    }
                    .into(),
                )
            }),
        );
    }
    DomainUpdateResult::task(Task::batch(tasks))
}
