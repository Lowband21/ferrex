//! Reveal the existing shader menu in its existing scroll surface. Selection,
//! actions, hit regions and flip animation stay with the current menu owner.
use super::measure::{self, LayoutWitness};
use crate::{
    common::{
        input_focus,
        messages::{DomainMessage, DomainUpdateResult},
    },
    domains::ui::{
        menu::MenuButton,
        messages::UiMessage,
        shell_ui::{UiShellMessage, tenfoot::Message},
        tabs::{TabId, TabState},
        views::{
            library_surface::{self, SurfaceId},
            tenfoot::{self, Route},
        },
    },
    infra::{constants::menu, shader_widgets::poster::PosterInstanceKey},
    state::State,
};
use iced::{Element, Rectangle, Task, widget::Id};

pub(crate) fn reveal_id(poster: &PosterInstanceKey, button: MenuButton) -> Id {
    Id::from(format!("tenfoot-poster-menu-reveal:{poster:?}:{button:?}"))
}
fn selected(state: &State) -> MenuButton {
    if tenfoot::is_home(state) {
        tenfoot::home::menu_selection(state)
    } else {
        state.domains.ui.state.tenfoot_library.selected_menu
    }
}
fn viewport_height(state: &State) -> f32 {
    match tenfoot::route(state) {
        Some(Route::Browse(_)) => tenfoot::browse::viewport_height(state),
        Some(Route::Collection(id)) => tenfoot::collections::viewport_height(
            state,
            SurfaceId::Collection(id),
        ),
        _ => super::content_height(state),
    }
}

pub(super) fn observe<'a>(
    state: &State,
    image: Element<'a, UiMessage>,
    poster: PosterInstanceKey,
    open: bool,
) -> Element<'a, UiMessage> {
    let button = selected(state);
    let row_id =
        Id::from(format!("tenfoot-poster-menu-row:{poster:?}:{button:?}"));
    let fraction = Rectangle {
        x: menu::BUTTON_X_PADDING,
        y: menu::button_y_start(button.shader_index() as usize),
        width: 1.0 - 2.0 * menu::BUTTON_X_PADDING,
        height: menu::BUTTON_HEIGHT,
    };
    let image = measure::reveal_fraction(
        image,
        open.then(|| (row_id.clone(), fraction)),
    );
    let image = measure::reveal_group(
        image,
        open.then(|| (reveal_id(&poster, button), row_id)),
        viewport_height(state),
    );
    let witness = open.then(|| LayoutWitness::capture(state)).flatten();
    let key = witness.as_ref().map_or_else(
        || "poster-menu:inactive".into(),
        |witness| {
            format!("poster-menu:{poster:?}:{button:?}:{}", witness.key())
        },
    );
    measure::observe_height(image, key, 0.0, move |_| {
        witness.as_ref().map(|witness| {
            UiMessage::Shell(UiShellMessage::TenFoot(
                Message::PosterMenuLayoutReady {
                    poster: poster.clone(),
                    button,
                    witness: witness.clone(),
                },
            ))
        })
    })
}

struct Context {
    scroll: Id,
    surface: Option<SurfaceId>,
}
fn context(
    state: &State,
    poster: &PosterInstanceKey,
    button: MenuButton,
) -> Option<Context> {
    if state.domains.ui.state.poster_menu_open.as_ref() != Some(poster)
        || selected(state) != button
        || state.domains.ui.state.tenfoot_shell.header_focus.is_some()
        || state.domains.search.state.presentation.is_open()
        || state.domains.ui.state.collection_save.visible
    {
        return None;
    }
    let surface = match tenfoot::route(state)? {
        Route::Home => {
            return Some(Context {
                scroll: tenfoot::home::menu_scroll(state, poster)?,
                surface: None,
            });
        }
        Route::Browse(id) => {
            tenfoot::browse::menu_message(state, poster, button)?;
            SurfaceId::Library(id)
        }
        Route::Collection(id) => {
            tenfoot::collections::menu_message(state, poster, button)?;
            SurfaceId::Collection(id)
        }
        _ => return None,
    };
    Some(Context {
        scroll: library_surface::retained(state)
            .surfaces
            .get(&surface)?
            .scroll_id
            .clone(),
        surface: Some(surface),
    })
}

pub(crate) fn layout_ready(
    state: &mut State,
    poster: PosterInstanceKey,
    button: MenuButton,
    witness: LayoutWitness,
) -> DomainUpdateResult {
    if !witness.is_current(state) {
        return DomainUpdateResult::task(Task::none());
    }
    let Some(context) = context(state, &poster, button) else {
        return DomainUpdateResult::task(Task::none());
    };
    let id = reveal_id(&poster, button);
    let scroll = context.scroll;
    DomainUpdateResult::task(Task::batch([
        // Shader rows have no native button. Release the underlying native
        // child so the existing modal controller receives OK.
        input_focus::main(id.clone()),
        input_focus::measure_reveal(state, id, scroll.clone()).map(
            move |measurement| {
                DomainMessage::Ui(UiMessage::Shell(UiShellMessage::TenFoot(
                    Message::PosterMenuRevealed {
                        poster: poster.clone(),
                        button,
                        witness: witness.clone(),
                        scroll: scroll.clone(),
                        measurement,
                    },
                )))
            },
        ),
    ]))
}

pub(crate) fn revealed(
    state: &mut State,
    poster: PosterInstanceKey,
    button: MenuButton,
    witness: LayoutWitness,
    scroll: Id,
    measurement: input_focus::RevealMeasurement,
) -> DomainUpdateResult {
    if !witness.is_current(state) || !measurement.is_current(state) {
        return DomainUpdateResult::task(Task::none());
    }
    let Some(context) = context(state, &poster, button)
        .filter(|context| context.scroll == scroll)
    else {
        return DomainUpdateResult::task(Task::none());
    };
    if let Some(surface) = context.surface {
        let retained =
            library_surface::retained_mut(state).surface_mut(surface);
        retained.scroll_y = measurement.y;
        retained.viewport_height = measurement.viewport_height;
    } else {
        let home = &mut state.domains.ui.state.tenfoot_home;
        home.scroll_y = measurement.y;
        home.viewport_height = measurement.viewport_height;
        if let Some(TabState::Home(tab)) =
            state.tab_manager.get_tab_mut(TabId::Home)
        {
            tab.focus.scroll_y = measurement.y;
            tab.focus.viewport_height = measurement.viewport_height;
        }
    }
    DomainUpdateResult::task(measurement.apply(state, scroll))
}
