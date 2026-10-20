//! Native controls, menu rows and the accepted single-row toolbar assembly.
use super::super::SourceControlPaint;
use super::{
    action, busy, intent,
    layout::{elide, fit, toolbar_focus_fallback},
    unknown,
};
use crate::domains::ui::views::components::primitives::hint_tooltip;
use crate::{
    domains::ui::{
        collections::{
            self, CollectionsMessage,
            commands::CollectionWorkspaceCommand as C,
            model::CollectionViewOrder as O,
            state::{
                CollectionToolbarAction as A, CollectionToolbarPanel as P,
                CollectionWorkspace,
            },
        },
        messages::UiMessage,
        views::library_surface::{self, SurfaceId, ViewMode},
        widgets::keyboard_action::{keyboard_action_with_id, keyed_action_row},
    },
    state::State,
};
use ferrex_core::api::types::collections::{CollectionDetail, CollectionId};
use iced::{
    Alignment, Element, Length, Size,
    widget::{
        Space, button, column, container, row, text::Wrapping, text_input,
        tooltip,
    },
};

pub(super) fn text<'a>(
    value: impl iced::widget::text::IntoFragment<'a>,
) -> iced::widget::Text<'a> {
    iced::widget::text(value).font(iced::Font::with_name("Inter"))
}

pub(super) fn control<'a>(
    name: &'static str,
    label: &str,
    icon: Option<lucide_icons::Icon>,
    compact: bool,
    message: Option<UiMessage>,
    paint: SourceControlPaint,
    focus_id: &'static str,
    primary: bool,
) -> Element<'a, UiMessage> {
    let s = paint.scale;
    let copy: Element<'a, _> = if compact {
        // Popup marks are painted in the pinned header plane; buttons own input.
        let glyph: Element<'a, UiMessage> = match focus_id {
            "collection-toolbar-panel-close"
            | "collection-toolbar-panel-back" => {
                Space::new().width(24.0 * s).height(24.0 * s).into()
            }
            _ => text(icon.unwrap_or(lucide_icons::Icon::Ellipsis).unicode())
                .font(iced::Font::with_name("lucide"))
                .size(20.0 * s)
                .into(),
        };
        container(glyph)
            .center_x(44.0 * s)
            .center_y(44.0 * s)
            .into()
    } else {
        let mut content = row![].spacing(8.0 * s).align_y(Alignment::Center);
        if let Some(icon) = icon {
            content = content.push(
                text(icon.unicode())
                    .font(iced::Font::with_name("lucide"))
                    .size(16.0 * s),
            );
        }
        content
            .push(
                text(label.to_owned())
                    .size(16.0 * s)
                    .shaping(iced::widget::text::Shaping::Advanced),
            )
            .into()
    };
    let button = button(copy)
        .height(44.0 * s)
        .padding(if compact {
            iced::Padding::ZERO
        } else {
            iced::Padding::from([8.0 * s, 12.0 * s])
        })
        .style(move |theme, status| {
            if primary {
                return paint.dialog_action(true)(theme, status);
            }
            let mut style = paint.menu_heading()(theme, status);
            if status == iced::widget::button::Status::Disabled {
                style.text_color = style.text_color.scale_alpha(0.4);
            }
            style
        })
        .on_press_maybe(message.clone());
    let button: Element<'a, _> = if let Some(message) = message {
        keyboard_action_with_id(button, message, s, focus_id)
    } else {
        button.into()
    };
    container(hint_tooltip(
        button,
        text(name).size(13.0 * s),
        tooltip::Position::Bottom,
        s,
    ))
    .id(focus_id)
    .into()
}
fn heading(
    id: CollectionId,
    panel: P,
    label: &'static str,
    icon: lucide_icons::Icon,
    compact: bool,
    paint: SourceControlPaint,
) -> Element<'static, UiMessage> {
    control(
        label,
        label,
        if matches!(panel, P::Actions | P::More) && !compact {
            None
        } else {
            Some(icon)
        },
        compact,
        Some(action(id, A::Open(panel))),
        paint,
        panel.trigger(),
        false,
    )
}
pub(super) fn query(
    id: CollectionId,
    value: &str,
    placeholder: &'static str,
    width: Length,
    paint: SourceControlPaint,
) -> Element<'static, UiMessage> {
    text_input(placeholder, value)
        .font(iced::Font::with_name("Inter"))
        .id("collection-title-filter")
        .size(16.0 * paint.scale)
        .padding([10.0 * paint.scale, 12.0 * paint.scale])
        .style(paint.filter_input())
        .width(width)
        .on_input(move |value| intent(id, C::Query(value)))
        .into()
}
fn order_label(order: O) -> &'static str {
    match order {
        O::Saved => "Saved order",
        O::TitleAscending => "Title A–Z",
        O::TitleDescending => "Title Z–A",
    }
}
fn mode_label(mode: ViewMode) -> &'static str {
    match mode {
        ViewMode::Wide => "Wide",
        ViewMode::Posters => "Posters",
    }
}

pub(super) fn bar<'a>(
    state: &'a State,
    detail: &'a CollectionDetail,
    workspace: Option<&'a CollectionWorkspace>,
    bounds: Size,
) -> Element<'a, UiMessage> {
    let paint = collections::view::source_control_paint(state);
    let s = paint.scale;
    let id = detail.summary.identity.id;
    let editing = workspace.is_some_and(|w| w.is_editing());
    let mode = library_surface::retained(state)
        .preferences
        .mode(SurfaceId::Collection(id));
    let order = workspace.map_or(O::Saved, |w| w.active_order());
    let primary = if editing {
        if unknown(workspace) {
            "Check result"
        } else if busy(workspace) {
            "Saving…"
        } else {
            "Save changes"
        }
    } else if workspace.is_some_and(|w| w.edit_loading) {
        "Loading…"
    } else {
        "Edit"
    };
    let plan = fit(
        bounds.width,
        s,
        editing,
        primary,
        order_label(order),
        mode_label(mode),
    );
    let title_width = (bounds.width
        - plan.controls_width(
            s,
            editing,
            primary,
            order_label(order),
            mode_label(mode),
        ))
    .max(0.0);
    let candidate = workspace.is_some_and(|w| w.candidates.is_some());
    let title = workspace
        .and_then(|w| w.draft.as_ref())
        .map_or(detail.summary.title.as_str(), |d| {
            d.definition.summary.title.as_str()
        });
    let title = if candidate { "‹ Add titles" } else { title };
    let title = hint_tooltip(
        container(
            text(elide(
                title,
                title_width,
                state.domains.ui.state.size_provider.font.title,
            ))
            .size(state.domains.ui.state.size_provider.font.title)
            .shaping(iced::widget::text::Shaping::Advanced)
            .wrapping(Wrapping::None),
        )
        .width(Length::Fill)
        .clip(true),
        text(title.to_owned()).size(16.0 * s),
        tooltip::Position::Bottom,
        s,
    );
    let title: Element<'a, UiMessage> = if candidate {
        let message: UiMessage = CollectionsMessage::Candidates {
            collection_id: id,
            action: collections::candidates::CandidateAction::Back,
        }
        .into();
        container(keyboard_action_with_id(
            button(title)
                .height(44.0 * s)
                .padding(0)
                .style(paint.menu_heading())
                .on_press(message.clone()),
            message,
            s,
            "collection-candidate-back",
        ))
        .width(Length::Fill)
        .id("collection-candidate-back")
        .into()
    } else {
        title.into()
    };
    let mut bar: Vec<(&'static str, Element<'a, UiMessage>)> =
        vec![("collection-toolbar-title", title)];
    if plan.query {
        bar.push((
            if plan.query_inline {
                "collection-title-filter"
            } else {
                "collection-toolbar-query"
            },
            (if plan.query_inline {
                query(
                    id,
                    workspace.map_or("", |w| w.active_query()),
                    if candidate {
                        "Search library titles"
                    } else {
                        "Filter titles"
                    },
                    Length::Fixed(260.0 * s),
                    paint,
                )
            } else {
                heading(
                    id,
                    P::Query,
                    "Filter titles",
                    lucide_icons::Icon::Search,
                    true,
                    paint,
                )
            })
            .into(),
        ));
    }
    if plan.filters {
        bar.push((
            "collection-toolbar-filters",
            (heading(
                id,
                P::Filters,
                "Filters",
                lucide_icons::Icon::ListFilter,
                false,
                paint,
            ))
            .into(),
        ));
    }
    if plan.sort {
        bar.push((
            "collection-toolbar-sort",
            (heading(
                id,
                P::Sort,
                order_label(order),
                lucide_icons::Icon::ArrowUpDown,
                false,
                paint,
            ))
            .into(),
        ));
    }
    if plan.mode {
        if plan.pair {
            let mut modes = row![].spacing(4.0 * s).width(Length::Shrink);
            for (value, label) in
                [(ViewMode::Wide, "Wide"), (ViewMode::Posters, "Posters")]
            {
                let message: UiMessage = CollectionsMessage::ChangeViewMode {
                    collection_id: id,
                    mode: value,
                }
                .into();
                let copy = column![
                    text(label).size(16.0 * s),
                    container(Space::new().height(2.0 * s))
                        .width(Length::Fill)
                        .style(move |_| iced::widget::container::Style {
                            background: Some(
                                if mode == value {
                                    paint.focus_accent
                                } else {
                                    iced::Color::TRANSPARENT
                                }
                                .into()
                            ),
                            ..Default::default()
                        })
                ]
                .width(Length::Shrink);
                modes = modes.push(keyboard_action_with_id(
                    button(copy)
                        .width(Length::Shrink)
                        .height(44.0 * s)
                        .padding([8.0 * s, 12.0 * s])
                        .style(paint.menu_heading())
                        .on_press(message.clone()),
                    message,
                    s,
                    if value == ViewMode::Wide {
                        "collection-toolbar-wide"
                    } else {
                        "collection-toolbar-posters"
                    },
                ));
            }
            bar.push(("collection-toolbar-mode-pair", (modes).into()));
        } else {
            bar.push((
                "collection-toolbar-mode",
                (heading(
                    id,
                    P::Mode,
                    mode_label(mode),
                    lucide_icons::Icon::ChevronDown,
                    false,
                    paint,
                ))
                .into(),
            ));
        }
    }
    if plan.more(editing) {
        bar.push((
            if editing {
                "collection-toolbar-actions"
            } else {
                "collection-toolbar-more"
            },
            (heading(
                id,
                if editing { P::Actions } else { P::More },
                if editing { "Actions" } else { "More" },
                lucide_icons::Icon::Ellipsis,
                plan.compact,
                paint,
            ))
            .into(),
        ));
    }
    if editing {
        bar.push((
            "collection-toolbar-cancel",
            (control(
                "Cancel",
                "Cancel",
                plan.compact.then_some(lucide_icons::Icon::X),
                plan.compact,
                (!busy(workspace)).then(|| intent(id, C::CancelEdit)),
                paint,
                "collection-toolbar-cancel",
                false,
            ))
            .into(),
        ));
        let message = if unknown(workspace) {
            Some(action(id, A::CheckOriginal))
        } else {
            workspace
                .filter(|w| {
                    !busy(Some(w))
                        && !w.draft_is_stale()
                        && w.authoring_session
                            .as_ref()
                            .is_some_and(|s| s.capabilities().atomic_edit_v1)
                })
                .map(|_| CollectionsMessage::SubmitEdits(id).into())
        };
        let visible = if plan.compact {
            if primary == "Check result" {
                "Check"
            } else if primary == "Save changes" {
                "Save"
            } else {
                primary
            }
        } else {
            primary
        };
        bar.push((
            if unknown(workspace) {
                "collection-toolbar-check"
            } else {
                "collection-toolbar-save"
            },
            (control(
                primary,
                visible,
                None,
                false,
                message,
                paint,
                if unknown(workspace) {
                    "collection-toolbar-check"
                } else {
                    "collection-toolbar-save"
                },
                true,
            ))
            .into(),
        ));
    } else {
        let enabled = collections::can_edit_collection(state, &detail.summary)
            && !workspace.is_some_and(|w| w.edit_loading);
        bar.push((
            "collection-toolbar-edit",
            (control(
                "Edit",
                primary,
                Some(lucide_icons::Icon::Pencil),
                plan.compact,
                enabled
                    .then(|| CollectionsMessage::LoadEditSnapshot(id).into()),
                paint,
                "collection-toolbar-edit",
                false,
            ))
            .into(),
        ));
    }
    if plan.details {
        bar.push((
            "collection-toolbar-details",
            (control(
                "Collection Details",
                "Details ▾",
                Some(lucide_icons::Icon::Info),
                false,
                Some(CollectionsMessage::ToggleDetails(id).into()),
                paint,
                "collection-toolbar-details",
                false,
            ))
            .into(),
        ));
    }
    keyed_action_row(bar)
        .spacing(12.0 * s)
        .align_y(Alignment::Center)
        .height(44.0 * s)
        .focus_fallback(move |old| {
            toolbar_focus_fallback(old, plan, editing, mode)
        })
        .into()
}

pub(super) fn menu_item<'a>(
    label: &str,
    selected: bool,
    message: Option<UiMessage>,
    paint: SourceControlPaint,
) -> Element<'a, UiMessage> {
    let s = paint.scale;
    let focus_id =
        iced::widget::Id::from(format!("collection-toolbar-menu-{label}"));
    let label = row![
        text(if selected { "✓" } else { " " }).size(16.0 * s),
        text(label.to_owned()).size(16.0 * s)
    ]
    .spacing(8.0 * s)
    .align_y(Alignment::Center);
    let button = button(label)
        .width(Length::Fill)
        .height(44.0 * s)
        .padding([8.0 * s, 12.0 * s])
        .style(move |theme, status| {
            let mut style = paint.menu_heading()(theme, status);
            if status == iced::widget::button::Status::Disabled {
                style.text_color = style.text_color.scale_alpha(0.4);
            }
            style
        })
        .on_press_maybe(message.clone());
    if let Some(message) = message {
        keyboard_action_with_id(button, message, s, focus_id)
    } else {
        button.into()
    }
}
pub(super) fn view_options<'a>(
    mut body: iced::widget::Column<'a, UiMessage>,
    id: CollectionId,
    workspace: &CollectionWorkspace,
    mode: ViewMode,
    details_open: bool,
    paint: SourceControlPaint,
) -> iced::widget::Column<'a, UiMessage> {
    body = body.push(menu_item(
        "Filter titles",
        false,
        Some(action(id, A::Open(P::Query))),
        paint,
    ));
    if workspace.candidates.is_some() {
        body = body.push(menu_item(
            "Filters",
            false,
            Some(action(id, A::Open(P::Filters))),
            paint,
        ));
    }
    body = body.push(menu_item(
            "Clear title filter",
            false,
            (!workspace.active_query().is_empty())
                .then(|| intent(id, C::Query(String::new()))),
            paint,
        ))
        .push(menu_item(
            "Reset view",
            false,
            (!workspace.active_query().is_empty()
                || workspace.active_order() != Default::default()
                || workspace.candidates.as_ref().is_some_and(|c| {
                    c.media_type
                        != collections::candidates::CandidateMediaType::AllAllowed
                }))
            .then(|| intent(id, C::ResetView)),
            paint,
        ));
    for (order, label) in [
        (O::Saved, "Saved order"),
        (O::TitleAscending, "Title A–Z"),
        (O::TitleDescending, "Title Z–A"),
    ] {
        body = body.push(menu_item(
            label,
            order == workspace.active_order(),
            Some(intent(id, C::Order(order))),
            paint,
        ));
    }
    for (value, label) in
        [(ViewMode::Wide, "Wide"), (ViewMode::Posters, "Posters")]
    {
        body = body.push(menu_item(
            label,
            value == mode,
            Some(
                CollectionsMessage::ChangeViewMode {
                    collection_id: id,
                    mode: value,
                }
                .into(),
            ),
            paint,
        ));
    }
    body.push(menu_item(
        "Collection Details",
        details_open,
        Some(CollectionsMessage::ToggleDetails(id).into()),
        paint,
    ))
}
