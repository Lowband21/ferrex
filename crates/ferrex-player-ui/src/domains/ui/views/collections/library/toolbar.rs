//! Approved 026 single-row priorities; overlays are local presentation only.
use super::*;
use crate::domains::ui::collections::{
    authoring::CollectionWritePhase,
    commands::CollectionWorkspaceCommand as C,
    model::CollectionViewOrder as O,
    state::{
        CollectionToolbarAction as A, CollectionToolbarPanel as P,
        CollectionWorkspace,
    },
};
use crate::domains::ui::{
    views::components::primitives::PinnedPanel,
    views::library_surface::{self, SurfaceId, ViewMode},
    widgets::{
        keyboard_action::{keyboard_action_with_id, keyed_action_row},
        modal_scope::modal_scope,
    },
};
use ferrex_core::api::types::collections::CollectionId;
use iced::widget::{column, row, stack};
use iced::{
    Alignment, Size,
    widget::{text::Wrapping, tooltip},
};

fn text<'a>(
    value: impl iced::widget::text::IntoFragment<'a>,
) -> iced::widget::Text<'a> {
    iced::widget::text(value).font(iced::Font::with_name("Inter"))
}

fn action(id: CollectionId, action: A) -> UiMessage {
    CollectionsMessage::Toolbar {
        collection_id: id,
        action,
    }
    .into()
}
fn intent(id: CollectionId, command: C) -> UiMessage {
    CollectionsMessage::Workspace {
        collection_id: id,
        command,
    }
    .into()
}
fn busy(workspace: Option<&CollectionWorkspace>) -> bool {
    workspace.and_then(|w| w.write.as_ref()).is_some_and(|w| {
        matches!(
            w.phase,
            CollectionWritePhase::Submitting | CollectionWritePhase::Unknown
        )
    })
}
fn unknown(workspace: Option<&CollectionWorkspace>) -> bool {
    workspace
        .and_then(|w| w.write.as_ref())
        .is_some_and(|w| matches!(w.phase, CollectionWritePhase::Unknown))
}

/// Measure with the renderer's native font system and shaping, at user scale.
/// This is called by responsive layout, never from a window-width breakpoint.
fn text_width(label: &str, size: f32) -> f32 {
    use iced::advanced::text::{Paragraph as _, Shaping, Text, Wrapping};
    iced::advanced::graphics::text::Paragraph::with_text(Text {
        content: label,
        bounds: Size::new(f32::INFINITY, f32::INFINITY),
        size: size.into(),
        line_height: Default::default(),
        font: iced::Font::with_name("Inter"),
        align_x: Default::default(),
        align_y: iced::alignment::Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::None,
    })
    .min_bounds()
    .width
    .ceil()
}
fn elide(label: &str, width: f32, size: f32) -> String {
    if text_width(label, size) <= width {
        return label.into();
    }
    let chars: Vec<_> = label.chars().collect();
    let (mut low, mut high) = (0, chars.len());
    while low < high {
        let mid = (low + high).div_ceil(2);
        let candidate = format!("{}…", chars[..mid].iter().collect::<String>());
        if text_width(&candidate, size) <= width {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    format!("{}…", chars[..low].iter().collect::<String>())
}

#[derive(Clone, Copy)]
struct Fit {
    query_inline: bool,
    query: bool,
    pair: bool,
    details: bool,
    mode: bool,
    sort: bool,
    filters: bool,
    compact: bool,
}
impl Fit {
    fn more(self, editing: bool) -> bool {
        editing || !self.details || !self.mode || !self.sort || !self.filters
    }
    fn controls_width(
        self,
        scale: f32,
        editing: bool,
        primary: &str,
        sort: &str,
        mode: &str,
    ) -> f32 {
        let label = |s: &str, icon: bool| {
            text_width(s, 16.0 * scale)
                + (24.0 + if icon { 24.0 } else { 0.0 }) * scale
        };
        let mut widths = vec![];
        if self.query {
            widths.push(if self.query_inline {
                260.0 * scale
            } else {
                44.0 * scale
            });
        }
        if self.filters {
            widths.push(label("Filters", true));
        }
        if self.sort {
            widths.push(label(sort, true));
        }
        if self.mode {
            widths.push(if self.pair {
                label("Wide", false) + label("Posters", false) + 4.0 * scale
            } else {
                label(mode, true)
            });
        }
        if self.more(editing) {
            widths.push(if self.compact {
                44.0 * scale
            } else {
                label(if editing { "Actions" } else { "More" }, false)
            });
        }
        if editing {
            widths.push(if self.compact {
                44.0 * scale
            } else {
                label("Cancel", false)
            });
            widths.push(label(
                if self.compact {
                    if primary == "Check result" {
                        "Check"
                    } else if primary == "Save changes" {
                        "Save"
                    } else {
                        primary
                    }
                } else {
                    primary
                },
                false,
            ));
        } else {
            widths.push(if self.compact {
                44.0 * scale
            } else {
                label(primary, true)
            });
        }
        if self.details {
            widths.push(label("Details ▾", true));
        }
        widths.iter().sum::<f32>() + widths.len() as f32 * 12.0 * scale
    }
}
fn fit(
    width: f32,
    scale: f32,
    editing: bool,
    primary: &str,
    sort: &str,
    mode: &str,
) -> Fit {
    let mut p = Fit {
        query_inline: true,
        query: true,
        pair: true,
        details: true,
        mode: true,
        sort: true,
        filters: true,
        compact: false,
    };
    for step in 0..8 {
        if p.controls_width(scale, editing, primary, sort, mode) + 100.0 * scale
            <= width
        {
            return p;
        }
        match step {
            0 => p.query_inline = false,
            1 => p.pair = false,
            2 => p.details = false,
            3 => p.mode = false,
            4 => p.sort = false,
            5 => p.filters = false,
            6 => {
                p.compact = true;
                if editing {
                    p.query = false;
                }
            }
            _ => {}
        }
    }
    p
}
fn control<'a>(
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
    container(tooltip(
        button,
        text(name).size(13.0 * s),
        tooltip::Position::Bottom,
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
fn query(
    id: CollectionId,
    value: &str,
    width: Length,
    paint: SourceControlPaint,
) -> Element<'static, UiMessage> {
    text_input("Filter titles", value)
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
    let order = workspace.map_or(O::Saved, |w| w.view.order);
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
    let title = workspace
        .and_then(|w| w.draft.as_ref())
        .map_or(detail.summary.title.as_str(), |d| {
            d.definition.summary.title.as_str()
        });
    let title = tooltip(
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
    );
    let mut bar: Vec<(&'static str, Element<'a, UiMessage>)> =
        vec![("collection-toolbar-title", title.into())];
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
                    workspace.map_or("", |w| w.view.title_query.as_str()),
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

fn menu_item<'a>(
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
fn view_options<'a>(
    mut body: iced::widget::Column<'a, UiMessage>,
    id: CollectionId,
    workspace: &CollectionWorkspace,
    mode: ViewMode,
    paint: SourceControlPaint,
) -> iced::widget::Column<'a, UiMessage> {
    body = body
        .push(menu_item(
            "Filter titles",
            false,
            Some(action(id, A::Open(P::Query))),
            paint,
        ))
        .push(menu_item(
            "Clear title filter",
            false,
            (!workspace.view.title_query.is_empty())
                .then(|| intent(id, C::Query(String::new()))),
            paint,
        ))
        .push(menu_item(
            "Reset view",
            false,
            (workspace.view != Default::default())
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
            order == workspace.view.order,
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
        false,
        Some(CollectionsMessage::ToggleDetails(id).into()),
        paint,
    ))
}

pub(super) fn with_panel<'a>(
    background: Element<'a, UiMessage>,
    state: &'a State,
    detail: &'a CollectionDetail,
    workspace: Option<&'a CollectionWorkspace>,
    bounds: Size,
) -> Element<'a, UiMessage> {
    let Some(workspace) = workspace else {
        return background;
    };
    let Some(panel) = workspace.toolbar_panel else {
        return background;
    };
    let id = detail.summary.identity.id;
    let paint = collections::view::source_control_paint(state);
    let s = paint.scale;
    let mode = library_surface::retained(state)
        .preferences
        .mode(SurfaceId::Collection(id));
    let mut body = column![].spacing(4.0 * s).width(Length::Fill);
    match panel {
        P::Query => {
            body = body
                .push(query(
                    id,
                    &workspace.view.title_query,
                    Length::Fill,
                    paint,
                ))
                .push(menu_item(
                    "Clear title filter",
                    false,
                    (!workspace.view.title_query.is_empty())
                        .then(|| intent(id, C::Query(String::new()))),
                    paint,
                ))
                .push(menu_item(
                    "Reset view",
                    false,
                    (workspace.view != Default::default())
                        .then(|| intent(id, C::ResetView)),
                    paint,
                ));
        }
        P::Filters => {
            body = body
                .push(menu_item(
                    "Clear title filter",
                    false,
                    (!workspace.view.title_query.is_empty())
                        .then(|| intent(id, C::Query(String::new()))),
                    paint,
                ))
                .push(menu_item(
                    "Reset view",
                    false,
                    (workspace.view != Default::default())
                        .then(|| intent(id, C::ResetView)),
                    paint,
                ));
        }
        P::Sort => {
            for (order, label) in [
                (O::Saved, "Saved order"),
                (O::TitleAscending, "Title A–Z"),
                (O::TitleDescending, "Title Z–A"),
            ] {
                body = body.push(menu_item(
                    label,
                    order == workspace.view.order,
                    Some(intent(id, C::Order(order))),
                    paint,
                ));
            }
        }
        P::Mode => {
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
        }
        P::More | P::Actions => {
            if panel == P::Actions {
                let enabled =
                    !busy(Some(workspace)) && !workspace.draft_is_stale();
                body=body.push(menu_item("Rename",false,enabled.then(||action(id,A::Open(P::Rename))),paint))
                    .push(menu_item("Add titles",false,None,paint))
                    .push(text("Title candidates are not available here yet").size(13.0*s))
                    .push(menu_item("Select visible",false,(!busy(Some(workspace))).then(||intent(id,C::SelectVisible)),paint))
                    .push(menu_item("Clear selection",false,(!busy(Some(workspace)) && !workspace.selected.is_empty()).then(||intent(id,C::ClearSelection)),paint))
                    .push(menu_item("Remove selected",false,(enabled && workspace.selected_visible_count()>0).then(||intent(id,C::RemoveSelected)),paint))
                    .push(menu_item("Move earlier / later",false,None,paint))
                    .push(menu_item("Undo pin / exclusion",false,None,paint))
                    .push(text("Order and overlay actions are not available here yet").size(13.0*s));
                if workspace.write.is_some() {
                    body = body.push(menu_item(
                        "Original Save",
                        false,
                        Some(action(id, A::Open(P::OriginalSave))),
                        paint,
                    ));
                }
            }
            body = view_options(body, id, workspace, mode, paint);
        }
        P::Rename => {
            body = body.push(text("Collection name").size(16.0 * s));
            if let Some(draft) = &workspace.draft {
                let input = text_input(
                    "Collection name",
                    &draft.definition.summary.title,
                )
                .id("collection-draft-title")
                .size(16.0 * s)
                .padding([10.0 * s, 12.0 * s])
                .style(paint.filter_input());
                body = body.push(if busy(Some(workspace)) {
                    input
                } else {
                    input.on_input(move |v| intent(id, C::Title(v)))
                });
            }
        }
        P::OriginalSave => {
            if let Some(write) = &workspace.write {
                if let Ok(request)=serde_json::from_slice::<ferrex_player_api::collection_authoring::SaveCollectionEditsRequest>(write.intent.request_bytes()) {
                    body=body.push(text(request.title.unwrap_or_else(||"Name unchanged in this Save".into())).size(16.0*s))
                        .push(text(format!("{} staged changes",request.edits.len())).size(16.0*s))
                        .push(text(if request.order.is_some() {"Saved order changed"} else {"Saved order unchanged"}).size(16.0*s));
                }
                body = body
                    .push(
                        text(format!(
                            "Operation {}",
                            write.intent.operation_id()
                        ))
                        .size(13.0 * s)
                        .wrapping(Wrapping::WordOrGlyph),
                    )
                    .push(
                        text(match write.phase {
                            CollectionWritePhase::Unknown => {
                                "Save result unknown. Check before continuing."
                            }
                            CollectionWritePhase::Submitting => "Saving…",
                            CollectionWritePhase::Saved(_) => "Save completed",
                            CollectionWritePhase::Rejected(_) => {
                                "Save was rejected; your draft was kept"
                            }
                        })
                        .size(16.0 * s),
                    )
                    .push(menu_item(
                        "Check result",
                        false,
                        unknown(Some(workspace)).then(|| {
                            CollectionsMessage::CheckEditsResult(id).into()
                        }),
                        paint,
                    ));
            }
        }
    }
    let top = 52.0 * s;
    let height = (bounds.height - top).max(0.0).min(480.0 * s);
    let width = (460.0 * s).min(bounds.width);
    let name = match panel {
        P::Query => "Filter titles",
        P::Filters => "Filters",
        P::Sort => "Sort",
        P::Mode => "View",
        P::Rename => "Rename collection",
        P::OriginalSave => "Original Save",
        P::More | P::Actions => workspace
            .draft
            .as_ref()
            .map_or(detail.summary.title.as_str(), |draft| {
                draft.definition.summary.title.as_str()
            }),
    };
    let back = matches!(panel, P::Rename | P::OriginalSave);
    let title_width =
        (width - (62.0 + if back { 50.0 } else { 0.0 }) * s).max(0.0);
    let title = container(tooltip(
        text(elide(name, title_width, 16.0 * s))
            .size(16.0 * s)
            .wrapping(Wrapping::None),
        text(name.to_owned()).size(13.0 * s),
        tooltip::Position::Bottom,
    ))
    .width(Length::Fill)
    .id("collection-toolbar-panel-title");
    let close = control(
        "Close panel",
        "Close panel",
        Some(lucide_icons::Icon::X),
        true,
        Some(action(id, A::Close)),
        paint,
        "collection-toolbar-panel-close",
        false,
    );
    let mut heading = row![]
        .spacing(6.0 * s)
        .padding([0.0, 6.0 * s])
        .align_y(Alignment::Center)
        .height(44.0 * s);
    if back {
        heading = heading.push(control(
            "Back to actions",
            "Back to actions",
            Some(lucide_icons::Icon::ChevronLeft),
            true,
            Some(action(id, A::Open(P::Actions))),
            paint,
            "collection-toolbar-panel-back",
            false,
        ));
    }
    let header = container(column![
        stack![
            heading.push(title).push(close),
            iced::widget::canvas(PopupMark { back, scale: s })
                .width(Length::Fill)
                .height(44.0 * s)
        ],
        container(Space::new().height(s))
            .width(Length::Fill)
            .style(|_| iced::widget::container::Style {
                background: Some(iced::Color::from_rgb8(41, 60, 68).into()),
                ..Default::default()
            })
    ])
    .id("collection-toolbar-panel-header");
    let panel = container(
        PinnedPanel::new(
            scrollable(
                container(body)
                    .padding(8.0 * s)
                    .width(Length::Fill)
                    .id("collection-toolbar-panel-body"),
            )
            .id("collection-toolbar-panel-scroll")
            .height(Length::Shrink),
            Space::new().height(0),
        )
        .header(header),
    )
    .id("collection-toolbar-panel")
    .width((460.0 * s).min(bounds.width))
    .height(height)
    .style(|_| iced::widget::container::Style {
        background: Some(iced::Color::from_rgb8(17, 27, 35).into()),
        border: iced::Border {
            color: iced::Color::from_rgb8(41, 60, 68),
            width: 1.0,
            radius: 2.0.into(),
        },
        ..Default::default()
    });
    let empty = Space::new().width(Length::Fill).height(Length::Fill);
    let popup = modal_scope(
        empty,
        iced::widget::opaque(panel),
        move |key, modifiers, repeat, composing| {
            if repeat || composing {
                return None;
            }
            match key {
                iced::keyboard::Key::Named(
                    iced::keyboard::key::Named::Escape,
                ) if modifiers.is_empty() => Some(action(id, A::Close)),
                iced::keyboard::Key::Named(iced::keyboard::key::Named::Tab) => {
                    Some(action(id, A::FocusNext(modifiers.shift())))
                }
                _ => None,
            }
        },
    );
    Element::new(ToolbarPopup {
        underlay: background,
        popup,
        offset: 8.0 * s,
    })
}

/// Attachment geometry only. Input/focus/IME isolation stays in the shared
/// modal_scope and native widgets. A real Iced overlay also keeps custom card
/// batches below the popup; drawing a panel as an ordinary sibling does not.
struct ToolbarPopup<'a> {
    underlay: Element<'a, UiMessage>,
    popup: Element<'a, UiMessage>,
    offset: f32,
}
impl iced::advanced::Widget<UiMessage, iced::Theme, iced::Renderer>
    for ToolbarPopup<'_>
{
    fn size(&self) -> Size<Length> {
        self.underlay.as_widget().size()
    }
    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        vec![
            iced::advanced::widget::Tree::new(&self.underlay),
            iced::advanced::widget::Tree::new(&self.popup),
        ]
    }
    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        tree.diff_children(&[&self.underlay, &self.popup]);
    }
    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        self.underlay.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            limits,
        )
    }
    fn operate(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        self.underlay.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            operation,
        );
    }
    fn update(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        event: &iced::Event,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, UiMessage>,
        viewport: &iced::Rectangle,
    ) {
        self.underlay.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }
    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        self.underlay.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }
    fn mouse_interaction(
        &self,
        tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &iced::Renderer,
    ) -> iced::mouse::Interaction {
        self.underlay.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'b>,
        _: &iced::Renderer,
        _: &iced::Rectangle,
        translation: iced::Vector,
    ) -> Option<
        iced::advanced::overlay::Element<
            'b,
            UiMessage,
            iced::Theme,
            iced::Renderer,
        >,
    > {
        Some(iced::advanced::overlay::Element::new(Box::new(
            AttachedPanel {
                content: &mut self.popup,
                tree: &mut tree.children[1],
                anchor: layout.bounds().position()
                    + translation
                    + iced::Vector::new(
                        0.0,
                        layout.bounds().height + self.offset,
                    ),
            },
        )))
    }
}
struct AttachedPanel<'a, 'b> {
    content: &'b mut Element<'a, UiMessage>,
    tree: &'b mut iced::advanced::widget::Tree,
    anchor: iced::Point,
}
impl iced::advanced::overlay::Overlay<UiMessage, iced::Theme, iced::Renderer>
    for AttachedPanel<'_, '_>
{
    fn layout(
        &mut self,
        renderer: &iced::Renderer,
        bounds: Size,
    ) -> iced::advanced::layout::Node {
        let limits = iced::advanced::layout::Limits::new(
            Size::ZERO,
            Size::new(
                (bounds.width - self.anchor.x).max(0.0),
                (bounds.height - self.anchor.y).max(0.0),
            ),
        );
        self.content
            .as_widget_mut()
            .layout(self.tree, renderer, &limits)
            .move_to(self.anchor)
    }
    fn operate(
        &mut self,
        layout: iced::advanced::Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(self.tree, layout, renderer, operation);
    }
    fn draw(
        &self,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
    ) {
        self.content.as_widget().draw(
            self.tree,
            renderer,
            theme,
            style,
            layout,
            cursor,
            &layout.bounds(),
        );
    }
    fn update(
        &mut self,
        event: &iced::Event,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, UiMessage>,
    ) {
        self.content.as_widget_mut().update(
            self.tree,
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            &layout.bounds(),
        );
    }
    fn mouse_interaction(
        &self,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        renderer: &iced::Renderer,
    ) -> iced::mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            self.tree,
            layout,
            cursor,
            &layout.bounds(),
            renderer,
        )
    }
    fn overlay<'b>(
        &'b mut self,
        layout: iced::advanced::Layout<'b>,
        renderer: &iced::Renderer,
    ) -> Option<
        iced::advanced::overlay::Element<
            'b,
            UiMessage,
            iced::Theme,
            iced::Renderer,
        >,
    > {
        self.content.as_widget_mut().overlay(
            self.tree,
            layout,
            renderer,
            &layout.bounds(),
            iced::Vector::ZERO,
        )
    }
}

/// Caller-owned mapping for a removed control; foundation retains surviving IDs.
fn toolbar_focus_fallback(
    old: &iced::widget::Id,
    plan: Fit,
    editing: bool,
    mode: ViewMode,
) -> Option<iced::widget::Id> {
    let matches = |ids: &[&'static str]| {
        ids.iter().any(|id| old == &iced::widget::Id::new(*id))
    };
    let overflow = if editing {
        "collection-toolbar-actions"
    } else if plan.more(false) {
        "collection-toolbar-more"
    } else {
        "collection-toolbar-details"
    };
    let target =
        if matches(&["collection-title-filter", "collection-toolbar-query"]) {
            if plan.query_inline {
                "collection-title-filter"
            } else if plan.query {
                "collection-toolbar-query"
            } else {
                "collection-toolbar-actions"
            }
        } else if matches(&[
            "collection-toolbar-wide",
            "collection-toolbar-posters",
            "collection-toolbar-mode",
        ]) {
            if plan.mode && !plan.pair {
                "collection-toolbar-mode"
            } else if plan.mode && plan.pair {
                if mode == ViewMode::Wide {
                    "collection-toolbar-wide"
                } else {
                    "collection-toolbar-posters"
                }
            } else {
                overflow
            }
        } else {
            overflow
        };
    Some(iced::widget::Id::new(target))
}

/// The approved popup ×/‹ marks share the bounded pinned header plane.
struct PopupMark {
    back: bool,
    scale: f32,
}
impl iced::widget::canvas::Program<UiMessage> for PopupMark {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        _: &iced::Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        use iced::widget::canvas::{Frame, Path, Stroke};
        let mut frame = Frame::new(renderer, bounds.size());
        let path = Path::new(|p| {
            let cy = 22.0 * self.scale;
            let right = bounds.width - 28.0 * self.scale;
            let point = |cx: f32, x: f32, y: f32| {
                iced::Point::new(cx + x * self.scale, cy + y * self.scale)
            };
            p.move_to(point(right, -7.0, -7.0));
            p.line_to(point(right, 7.0, 7.0));
            p.move_to(point(right, 7.0, -7.0));
            p.line_to(point(right, -7.0, 7.0));
            if self.back {
                let left = 28.0 * self.scale;
                p.move_to(point(left, 3.0, -7.0));
                p.line_to(point(left, -5.0, 0.0));
                p.line_to(point(left, 3.0, 7.0));
            }
        });
        frame.stroke(
            &path,
            Stroke::default()
                .with_color(iced::Color::from_rgb8(242, 242, 235))
                .with_width(2.0 * self.scale),
        );
        vec![frame.into_geometry()]
    }
}
