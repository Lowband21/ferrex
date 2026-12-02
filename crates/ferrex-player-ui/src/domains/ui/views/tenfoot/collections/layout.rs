//! Available-space composition over the existing semantic focus and native
//! measured-reveal path. This retains no focus or scroll decisions.
use super::super::components::measure::{self, LayoutWitness};
use super::*;
use crate::common::{
    focus::SemanticFocusKey, input_focus, messages::DomainMessage,
};
use crate::domains::ui::shell_ui::tenfoot::Message as ShellMessage;
use iced::{Rectangle, Task, widget::Id};

#[cfg(test)]
#[path = "layout_tests.rs"]
mod tests;

pub(super) const DIRECTORY_TOOLBAR: &str = "tenfoot-collections-toolbar";
pub(super) const DETAIL_TOOLBAR: &str = "tenfoot-collection-toolbar";
pub(super) const ACTIONS: &str = "tenfoot-collection-controls";
pub(super) const ACTION_PADDING: f32 = 4.0;

pub(super) fn action_width(title: &str, scale: f32) -> f32 {
    ((title.chars().count() as f32 * 12.0 + 36.0).max(96.0)
        + 2.0 * ACTION_PADDING)
        * scale
}

pub(super) fn constrained(state: &State) -> bool {
    let scale = state.domains.ui.state.size_provider.scale;
    components::content_height(state) < (72.0 + 84.0 + 128.0) * scale
        || super::super::content_width(state) < 680.0 * scale
}

fn content_focus(state: &State) -> Option<&SemanticFocusKey> {
    state
        .domains
        .ui
        .state
        .tenfoot_shell
        .header_focus
        .is_none()
        .then(|| state.domains.ui.state.tenfoot_library.focus.focused())
        .flatten()
}

pub(super) fn directory_toolbar_height(state: &State) -> f32 {
    if content_focus(state).is_some_and(|key| key.region == "collections") {
        0.0
    } else {
        (64.0 * state.domains.ui.state.size_provider.scale)
            .min(components::content_height(state))
    }
}

pub(super) fn toolbar_height(state: &State, id: CollectionId) -> f32 {
    if state.domains.ui.state.poster_menu_open.is_some()
        || content_focus(state)
            .is_some_and(|key| key.region == format!("collection:{id}"))
    {
        0.0
    } else {
        components::content_height(state)
    }
}

fn definition_title(state: &State, id: CollectionId) -> Option<&str> {
    let CollectionDetailLoadState::Loaded(detail) =
        collections::collections_tab(state)?
            .detail_states
            .get(&id)?
    else {
        return None;
    };
    Some(&detail.summary.title)
}

fn title_key(state: &State, id: CollectionId) -> Option<String> {
    Some(format!(
        "{id}:{}:{}:{}",
        definition_title(state, id)?,
        state.window_size.width.to_bits(),
        state
            .domains
            .ui
            .state
            .size_provider
            .scale_font(34.0)
            .to_bits()
    ))
}

pub(super) fn text_height(state: &State, id: CollectionId) -> f32 {
    let key = title_key(state, id);
    state
        .domains
        .ui
        .state
        .tenfoot_library
        .collection_title_measure
        .as_ref()
        .filter(|(stored, _)| Some(stored) == key.as_ref())
        .map_or_else(|| super::title_height(state), |(_, height)| *height)
}

fn page_height(state: &State) -> f32 {
    let sizes = &state.domains.ui.state.size_provider;
    let available =
        (components::content_height(state) - 8.0 * sizes.scale).max(1.0);
    let line = sizes.scale_font(34.0) * 1.2;
    ((available / line).floor().max(1.0) * line).min(available)
}

pub(super) fn pages(state: &State, id: CollectionId) -> usize {
    (text_height(state, id) / page_height(state))
        .ceil()
        .max(1.0) as usize
}

fn read_key(id: CollectionId, page: usize, opener: &str) -> SemanticFocusKey {
    nav::key(
        "collection-title",
        id.to_string(),
        &format!("read:{page}:{opener}"),
    )
}

pub(super) fn reading(
    state: &State,
    id: CollectionId,
) -> Option<(usize, String)> {
    let key = content_focus(state)?;
    if key.region != "collection-title" || key.entity != id.to_string() {
        return None;
    }
    let mut parts = key.action.splitn(3, ':');
    if parts.next()? != "read" {
        return None;
    }
    Some((parts.next()?.parse().ok()?, parts.next()?.to_owned()))
}

pub(super) fn parent(
    state: &State,
    id: CollectionId,
    opener: &str,
) -> SemanticFocusKey {
    read_key(id, pages(state, id) - 1, opener)
}

pub(super) fn title_targets(state: &State, id: CollectionId) -> Vec<Target> {
    if !constrained(state) {
        return Vec::new();
    }
    let opener = reading(state, id)
        .map(|(_, opener)| opener)
        .or_else(|| {
            content_focus(state)
                .filter(|key| key.region == "collection-controls")
                .map(|key| key.action.clone())
        })
        .unwrap_or_else(|| "back".into());
    let scale = state.domains.ui.state.size_provider.scale;
    let mut x = 0.0;
    let mut width = 96.0 * scale;
    for (key, title, _, _) in super::toolbar_actions(state, id) {
        width = action_width(&title, scale);
        if key.action == opener {
            break;
        }
        x += width + 8.0 * scale;
    }
    (0..pages(state, id))
        .map(|page| {
            let top = page as f32 * page_height(state);
            let mut target = Target::new(
                read_key(id, page, &opener),
                // Logical alignment returns Down to the same existing action;
                // actual reveal/frame bounds come from the native title widget.
                FocusRect::new(
                    x,
                    top - text_height(state, id) - 10.0 * scale,
                    width,
                    page_height(state)
                        .min((text_height(state, id) - top).max(1.0)),
                ),
                UiMessage::NoOp,
            );
            target.horizontal_ends = Some((true, true));
            if page > 0 {
                target.parent = Some(read_key(id, page - 1, &opener));
            }
            target
        })
        .collect()
}

pub(super) fn title<'a>(
    state: &'a State,
    id: CollectionId,
    title: String,
) -> Element<'a, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let mut content: Element<'a, UiMessage> =
        label(title, state.domains.ui.state.size_provider.scale_font(34.0))
            .line_height(1.2)
            .width(Length::Fill)
            .into();
    if let Some((page, opener)) = reading(state, id) {
        let height = text_height(state, id).max(1.0);
        let top = page as f32 * page_height(state);
        content = measure::focus_fraction(
            content,
            Some((
                input_focus::reveal_id(&read_key(id, page, &opener)),
                Rectangle {
                    x: 0.0,
                    y: (top / height).min(1.0),
                    width: 1.0,
                    height: (page_height(state).min((height - top).max(1.0))
                        / height)
                        .min(1.0),
                },
            )),
            scale,
        );
    }
    let key = title_key(state, id).unwrap_or_default();
    let receipt = LayoutWitness::capture(state).filter(|_| live(state));
    let observed = format!("{key}:{}", receipt.is_some());
    content = measure::observe_height(content, observed, 0.0, move |height| {
        receipt.as_ref().map(|witness| {
            ShellMessage::CollectionsTitleMeasured {
                key: key.clone(),
                height,
                witness: witness.clone(),
            }
            .into()
        })
    });
    container(content)
        .padding([
            10.0 * scale,
            browse::inset(state, super::super::content_width(state)),
        ])
        .width(Length::Fill)
        .into()
}

fn live(state: &State) -> bool {
    matches!(
        super::super::route(state),
        Some(
            super::super::Route::Collections
                | super::super::Route::Collection(_)
        )
    ) && state.domains.ui.state.tenfoot_shell.header_focus.is_none()
        && state.domains.ui.state.poster_menu_open.is_none()
        && !state.domains.ui.state.collection_save.visible
        && !state.domains.search.state.presentation.is_open()
        && !collections::authoring::browse_save_visible(state)
}

pub(super) fn observe<'a>(
    state: &State,
    content: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    let receipt = content_focus(state)
        .cloned()
        .zip(LayoutWitness::capture(state))
        .filter(|_| live(state));
    let observed = receipt.as_ref().map_or_else(
        || "collections-layout:inactive".into(),
        |(key, witness)| {
            format!(
                "collections-layout:{:?}:{key:?}:{}:{:?}:{}",
                super::super::route(state),
                witness.key(),
                state
                    .domains
                    .ui
                    .state
                    .tenfoot_library
                    .collection_title_measure,
                super::scene_target_count(state)
            )
        },
    );
    measure::observe_height(content, observed, 0.0, move |_| {
        receipt.as_ref().map(|(key, witness)| {
            ShellMessage::CollectionsLayoutReady {
                key: key.clone(),
                witness: witness.clone(),
            }
            .into()
        })
    })
}

fn reveal_scrollers(state: &State, key: &SemanticFocusKey) -> Vec<(Id, bool)> {
    match super::super::route(state) {
        Some(super::super::Route::Collections)
            if key.region == "collections" =>
        {
            library_surface::retained(state)
                .surfaces
                .get(&SurfaceId::Collections)
                .map(|surface| vec![(surface.scroll_id.clone(), false)])
                .unwrap_or_default()
        }
        Some(super::super::Route::Collections) if constrained(state) => {
            vec![(Id::new(DIRECTORY_TOOLBAR), false)]
        }
        Some(super::super::Route::Collection(id))
            if key.region == format!("collection:{id}") =>
        {
            library_surface::retained(state)
                .surfaces
                .get(&SurfaceId::Collection(id))
                .map(|surface| vec![(surface.scroll_id.clone(), false)])
                .unwrap_or_default()
        }
        Some(super::super::Route::Collection(_)) => {
            let mut result = Vec::new();
            if constrained(state) {
                result.push((Id::new(DETAIL_TOOLBAR), false));
            }
            if key.region == "collection-controls" {
                result.push((Id::new(ACTIONS), true));
            }
            result
        }
        _ => Vec::new(),
    }
}

pub(crate) fn layout_ready(
    state: &mut State,
    key: SemanticFocusKey,
    witness: LayoutWitness,
) -> DomainUpdateResult {
    if !live(state)
        || !witness.is_current(state)
        || state.domains.ui.state.tenfoot_library.focus.focused() != Some(&key)
    {
        return DomainUpdateResult::task(Task::none());
    }
    let prepare = nav::prepare(state);
    if state.domains.ui.state.tenfoot_library.focus.focused() != Some(&key) {
        return DomainUpdateResult::task(prepare);
    }
    let padded_control = key.region == "collection-controls"
        && matches!(
            super::super::route(state),
            Some(super::super::Route::Collection(id))
                if definition_title(state, id).is_some()
        );
    let target = if key.region == "collection-title" || padded_control {
        input_focus::reveal_id(&key)
    } else {
        Id::from(nav::widget_id(&key))
    };
    let mut tasks = vec![prepare];
    if let Some(super::super::Route::Collection(id)) =
        super::super::route(state)
        && let Some((_, opener)) = reading(state, id)
    {
        tasks.push(input_focus::release(
            crate::domains::ui::windows::WindowKind::Main,
            nav::widget_id(&nav::key(
                "collection-controls",
                id.to_string(),
                &opener,
            )),
        ));
    }
    for (scroll, horizontal) in reveal_scrollers(state, &key) {
        let key = key.clone();
        let witness = witness.clone();
        tasks.push(
            input_focus::measure_reveal(state, target.clone(), scroll.clone())
                .map(move |measurement| {
                    DomainMessage::Ui(
                        ShellMessage::CollectionsRevealed {
                            key: key.clone(),
                            witness: witness.clone(),
                            scroll: scroll.clone(),
                            horizontal,
                            measurement,
                        }
                        .into(),
                    )
                }),
        );
    }
    DomainUpdateResult::task(Task::batch(tasks))
}

pub(crate) fn title_measured(
    state: &mut State,
    key: String,
    height: f32,
    witness: LayoutWitness,
) -> DomainUpdateResult {
    let ViewState::CollectionDetail { collection_id: id } =
        state.domains.ui.state.view
    else {
        return DomainUpdateResult::task(Task::none());
    };
    if live(state)
        && witness.is_current(state)
        && title_key(state, id).as_ref() == Some(&key)
        && height.is_finite()
        && height > 0.0
    {
        state
            .domains
            .ui
            .state
            .tenfoot_library
            .collection_title_measure = Some((key, height));
    }
    DomainUpdateResult::task(Task::none())
}

pub(crate) fn revealed(
    state: &mut State,
    key: SemanticFocusKey,
    witness: LayoutWitness,
    scroll: Id,
    horizontal: bool,
    measurement: input_focus::RevealMeasurement,
) -> DomainUpdateResult {
    if !live(state)
        || !witness.is_current(state)
        || !measurement.is_current(state)
        || state.domains.ui.state.tenfoot_library.focus.focused() != Some(&key)
        || !reveal_scrollers(state, &key)
            .contains(&(scroll.clone(), horizontal))
    {
        return DomainUpdateResult::task(Task::none());
    }
    if !horizontal
        && let Some(surface) = match super::super::route(state) {
            Some(super::super::Route::Collections)
                if key.region == "collections" =>
            {
                Some(SurfaceId::Collections)
            }
            Some(super::super::Route::Collection(id))
                if key.region == format!("collection:{id}") =>
            {
                Some(SurfaceId::Collection(id))
            }
            _ => None,
        }
    {
        let retained =
            library_surface::retained_mut(state).surface_mut(surface);
        retained.scroll_y = measurement.y;
        retained.viewport_height = measurement.viewport_height;
    }
    DomainUpdateResult::task(if horizontal {
        measurement.apply_horizontal(state, scroll)
    } else {
        measurement.apply(state, scroll)
    })
}
