//! Accepted pinned popup composition and source-specific header marks.
use super::{
    action, busy,
    controls::{control, menu_item, query, text, view_options},
    editing, intent,
    layout::elide,
    overlay::ToolbarPopup,
    unknown,
};
use crate::domains::ui::views::components::primitives::hint_tooltip;
use crate::{
    domains::ui::{
        collections::{
            self, CollectionsMessage,
            authoring::CollectionWritePhase,
            commands::CollectionWorkspaceCommand as C,
            model::CollectionViewOrder as O,
            state::{
                CollectionToolbarAction as A, CollectionToolbarPanel as P,
                CollectionWorkspace,
            },
        },
        messages::UiMessage,
        views::{
            components::primitives::PinnedPanel,
            library_surface::{self, SurfaceId, ViewMode},
        },
        widgets::modal_scope::content_modal_scope,
    },
    state::State,
};
use ferrex_core::api::types::collections::CollectionDetail;
use iced::{
    Alignment, Element, Length, Size,
    widget::{
        Space, column, container, row, scrollable, stack, text::Wrapping,
        text_input, tooltip,
    },
};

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
    let origin = workspace.toolbar_origin.unwrap_or(panel);
    let id = detail.summary.identity.id;
    let paint = collections::view::source_control_paint(state);
    let s = paint.scale;
    let mode = library_surface::retained(state)
        .preferences
        .mode(SurfaceId::Collection(id));
    let can_reset = !workspace.active_query().is_empty()
        || workspace.active_order() != Default::default()
        || workspace.candidates.as_ref().is_some_and(|c| {
            c.media_type
                != collections::candidates::CandidateMediaType::AllAllowed
        });
    let mut body = column![].spacing(4.0 * s).width(Length::Fill);
    match panel {
        P::Query => {
            body = body
                .push(query(
                    id,
                    workspace.active_query(),
                    if workspace.candidates.is_some() {
                        "Search library titles"
                    } else {
                        "Filter titles"
                    },
                    Length::Fill,
                    paint,
                ))
                .push(menu_item(
                    "Clear title filter",
                    false,
                    (!workspace.active_query().is_empty())
                        .then(|| intent(id, C::Query(String::new()))),
                    paint,
                ))
                .push(menu_item(
                    "Reset view",
                    false,
                    can_reset.then(|| intent(id, C::ResetView)),
                    paint,
                ));
        }
        P::Filters => {
            if let Some(c) = &workspace.candidates {
                use collections::candidates::CandidateMediaType as T;
                let scope = &workspace
                    .draft
                    .as_ref()
                    .unwrap()
                    .definition
                    .summary
                    .media_scope;
                let enabled = workspace.require_mutable().is_ok()
                    && c.authority.is_current(state);
                body = body.push(text("Media type").size(16.0 * s));
                for (value, label) in [
                    (T::AllAllowed, "All allowed"),
                    (T::Movies, "Movies"),
                    (T::Series, "Series"),
                ] {
                    if value.allowed_in(scope) {
                        body = body.push(menu_item(
                            label,
                            c.media_type == value,
                            enabled.then(|| {
                                intent(id, C::CandidateMediaType(value))
                            }),
                            paint,
                        ));
                    }
                }
                body = body.push(
                    container(Space::new().height(s))
                        .width(Length::Fill)
                        .style(|_| iced::widget::container::Style {
                            background: Some(
                                iced::Color::from_rgb8(41, 60, 68).into(),
                            ),
                            ..Default::default()
                        }),
                );
            }
            body = body
                .push(menu_item(
                    "Clear title filter",
                    false,
                    (!workspace.active_query().is_empty())
                        .then(|| intent(id, C::Query(String::new()))),
                    paint,
                ))
                .push(menu_item(
                    "Reset view",
                    false,
                    can_reset.then(|| intent(id, C::ResetView)),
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
                    order == workspace.active_order(),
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
                body = editing::actions(body, id, workspace, paint);
            }
            body = view_options(
                body,
                id,
                workspace,
                mode,
                collections::collections_tab(state)
                    .is_some_and(|tab| tab.details_are_open(id)),
                paint,
            );
        }
        P::Changes | P::Overlays | P::Move { .. } => {
            body = editing::panel(body, id, workspace, panel, paint);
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
                    body=body.push(text(write.original_title.clone().or(request.title).unwrap_or_else(||"Name unchanged in this Save".into())).size(16.0*s))
                        .push(text(format!("{} staged changes",request.edits.len())).size(16.0*s))
                        .push(text(if request.order.is_some() {"Saved order changed"} else if request.live_order_intent.is_some(){"Known title order retained in this Save"}else {"Saved order unchanged"}).size(16.0*s));
                }
                for label in &write.original_actions {
                    body = body.push(text(label.clone()).size(16.0 * s));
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
    // The overlay owns the viewport bound. Short panes retain their intrinsic
    // height; long panes keep the pinned header and scroll the remaining body.
    let height = 480.0 * s;
    let width = (460.0 * s).min(bounds.width);
    let special_name = editing::panel_name(panel, workspace);
    let name = match panel {
        P::Query => {
            if workspace.candidates.is_some() {
                "Search library titles"
            } else {
                "Filter titles"
            }
        }
        P::Filters => "Filters",
        P::Sort => "Sort",
        P::Mode => "View",
        P::Rename => "Rename collection",
        P::OriginalSave => "Original Save",
        P::Changes | P::Overlays | P::Move { .. } => {
            special_name.as_deref().unwrap()
        }
        P::More | P::Actions => workspace
            .draft
            .as_ref()
            .map_or(detail.summary.title.as_str(), |draft| {
                draft.definition.summary.title.as_str()
            }),
    };
    let back = matches!(
        panel,
        P::Rename | P::OriginalSave | P::Changes | P::Overlays | P::Move { .. }
    );
    let title_width =
        (width - (62.0 + if back { 50.0 } else { 0.0 }) * s).max(0.0);
    let title = container(hint_tooltip(
        text(elide(name, title_width, 16.0 * s))
            .size(16.0 * s)
            .wrapping(Wrapping::None),
        text(name.to_owned()).size(13.0 * s),
        tooltip::Position::Bottom,
        s,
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
    .height(Length::Shrink)
    .style(|_| iced::widget::container::Style {
        background: Some(iced::Color::from_rgb8(17, 27, 35).into()),
        border: iced::Border {
            color: iced::Color::from_rgb8(41, 60, 68),
            width: 1.0,
            radius: 2.0.into(),
        },
        ..Default::default()
    });
    let popup = content_modal_scope(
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
    // Keep nested panels attached to the control that opened this panel chain.
    // Responsive fallback follows visible native controls, never pointer history.
    let mut triggers = vec![iced::widget::Id::new(origin.trigger())];
    if origin == P::Mode {
        triggers.push(iced::widget::Id::new(if mode == ViewMode::Wide {
            "collection-toolbar-wide"
        } else {
            "collection-toolbar-posters"
        }));
    }
    if origin == P::Query {
        triggers.push(iced::widget::Id::new("collection-title-filter"));
    }
    triggers.extend(
        [
            "collection-toolbar-actions",
            "collection-toolbar-more",
            "collection-toolbar-details",
        ]
        .map(iced::widget::Id::new),
    );
    Element::new(ToolbarPopup {
        underlay: background,
        popup,
        offset: 8.0 * s,
        triggers,
        panel_size: Size::new(width, height),
    })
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

#[cfg(test)]
#[path = "popup_tests.rs"]
mod tests;
