//! The controls in the row, and the lines that stand for them in a menu.
use super::{
    busy, intent,
    layout::{Words, fit, toolbar_focus_fallback},
    toolbar, unknown,
};
use crate::{
    domains::ui::{
        collections::{
            self, CollectionsMessage,
            candidates::{CandidateAction, CandidateMediaType},
            commands::CollectionWorkspaceCommand as C,
            model::CollectionViewOrder as O,
            state::{
                CollectionToolbarAction as A, CollectionToolbarPanel as P,
                CollectionWorkspace,
            },
        },
        feedback_ui::{FeedbackMessage, alerts},
        messages::UiMessage,
        views::library_surface::{self, SurfaceId, ViewMode},
        widgets::keyboard_action::keyed_action_row,
    },
    state::State,
};
use ferrex_core::api::types::collections::{CollectionDetail, CollectionId};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, cell, field, height, item, joined, label,
    menu::Item, space, tone,
};
use iced::{Alignment, Element, Length, widget::row};

/// The width in units of the input that filters by title.
pub(super) const QUERY: f32 = 260.0;

/// The ways to show the titles, with their controls in the row.
pub(super) const MODES: [(ViewMode, Icon, &str, &str); 2] = [
    (
        ViewMode::Wide,
        Icon::Rows2,
        "Wide",
        "collection-toolbar-wide",
    ),
    (
        ViewMode::Posters,
        Icon::Columns2,
        "Posters",
        "collection-toolbar-posters",
    ),
];
const ORDERS: [(O, &str); 3] = [
    (O::Saved, "Saved order"),
    (O::TitleAscending, "Title A–Z"),
    (O::TitleDescending, "Title Z–A"),
];

fn show(id: CollectionId, mode: ViewMode) -> UiMessage {
    CollectionsMessage::ChangeViewMode {
        collection_id: id,
        mode,
    }
    .into()
}

/// The input that filters the titles, or searches the library for more.
pub(super) fn query<'a>(
    kit: &Kit,
    id: CollectionId,
    workspace: Option<&'a CollectionWorkspace>,
) -> field::Field<'a, UiMessage> {
    field::text(kit, workspace.map_or("", |w| w.active_query()))
        .icon(Icon::Search)
        .placeholder(query_name(workspace))
        .id("collection-title-filter")
        .on_input(move |value| intent(id, C::Query(value)))
}
pub(super) fn query_name(
    workspace: Option<&CollectionWorkspace>,
) -> &'static str {
    if workspace.is_some_and(|w| w.candidates.is_some()) {
        "Search library titles"
    } else {
        "Filter titles"
    }
}

/// The name of the collection, or the way back to it while titles are added.
fn title<'a>(
    kit: &Kit,
    detail: &'a CollectionDetail,
    workspace: Option<&'a CollectionWorkspace>,
) -> Element<'a, UiMessage> {
    let big = |words: &'a str| {
        label(kit, words)
            .size(Type::Title)
            .ink(Ink::Text)
            .strong()
            .fill()
    };
    if workspace.is_none_or(|w| w.candidates.is_none()) {
        return big(collection_title(detail, workspace)).into();
    }
    let back = CollectionsMessage::Candidates {
        collection_id: detail.summary.identity.id,
        action: CandidateAction::Back,
    };
    let back = action(kit, "Back to the collection")
        .bare()
        .only_icon(Icon::ChevronLeft)
        .id("collection-candidate-back")
        .on_press(back.into());
    row![back, big("Add titles")]
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center)
        .into()
}
/// The name it gets when the draft is saved, or the one it has.
pub(super) fn collection_title<'a>(
    detail: &'a CollectionDetail,
    workspace: Option<&'a CollectionWorkspace>,
) -> &'a str {
    workspace
        .and_then(|w| w.draft.as_ref())
        .map_or(detail.summary.title.as_str(), |draft| {
            draft.definition.summary.title.as_str()
        })
}

pub(super) fn bar<'a>(
    state: &'a State,
    detail: &'a CollectionDetail,
    workspace: Option<&'a CollectionWorkspace>,
    width: f32,
    separate_title: bool,
) -> Element<'a, UiMessage> {
    let kit = &state.domains.ui.state.size_provider.kit();
    let id = detail.summary.identity.id;
    let editing = workspace.is_some_and(|w| w.is_editing());
    let mode = library_surface::retained(state)
        .preferences
        .mode(SurfaceId::Collection(id));
    let order = workspace.map_or(O::Saved, |w| w.active_order());
    let working = if editing {
        busy(workspace) && !unknown(workspace)
    } else {
        workspace.is_some_and(|w| w.edit_loading)
    };
    let review = alerts::collection_review(state);
    let words = Words {
        editing,
        review: review.is_some(),
        lead: match (editing, unknown(workspace), working) {
            (true, true, _) => ["Check result", "Check"],
            (true, false, true) => ["Saving…"; 2],
            (true, false, false) => ["Save changes", "Save"],
            (false, _, true) => ["Loading…"; 2],
            (false, _, false) => ["Edit"; 2],
        },
        order: ORDERS
            .iter()
            .find(|(one, _)| *one == order)
            .map_or("", |o| o.1),
        mode: MODES
            .iter()
            .find(|(one, ..)| *one == mode)
            .map_or("", |m| m.2),
    };
    let plan = fit(kit, width, &words);
    // A panel opened from another one belongs to what opened the first.
    let open = workspace
        .and_then(|w| w.toolbar_panel.map(|p| w.toolbar_origin.unwrap_or(p)));
    let opens = |panel: P, word: &'static str| {
        action(kit, word)
            .bare()
            .on(open == Some(panel))
            .id(panel.trigger())
            .on_press(toolbar(id, A::Open(panel)))
    };
    let mut bar: Vec<(&'static str, Element<'a, UiMessage>)> = Vec::new();
    if !separate_title {
        bar.push(("collection-toolbar-title", title(kit, detail, workspace)));
    }
    if plan.query_inline {
        let query = query(kit, id, workspace).width(kit.px(QUERY));
        bar.push(("collection-title-filter", query.into()));
    } else if plan.query {
        let query =
            opens(P::Query, query_name(workspace)).only_icon(Icon::Search);
        bar.push(("collection-toolbar-query", query.into()));
    }
    if plan.filters {
        let filtered = workspace.is_some_and(|w| {
            w.candidates.as_ref().map_or_else(
                || w.view.media_kind.is_some(),
                |c| c.media_type != CandidateMediaType::AllAllowed,
            )
        });
        let filters = opens(P::Filters, "Filters")
            .icon(Icon::ListFilter)
            .on(filtered || open == Some(P::Filters));
        bar.push(("collection-toolbar-filters", filters.into()));
    }
    if plan.sort {
        let sort = opens(P::Sort, words.order).icon(Icon::ArrowUpDown);
        bar.push(("collection-toolbar-sort", sort.into()));
    }
    if separate_title {
        bar.push((
            "collection-toolbar-gap",
            iced::widget::Space::new().width(Length::Fill).into(),
        ));
    }
    if plan.mode && plan.pair {
        let pair = MODES.map(|(value, sign, word, control)| {
            cell(kit, word)
                .icon(sign)
                .bare()
                .selected(mode == value)
                .id(control)
                .on_press(show(id, value))
                .into()
        });
        let pair = joined(pair)
            .line(tone::seam_strong())
            .height(kit.px(height::CONTROL));
        bar.push(("collection-toolbar-mode-pair", pair.into()));
    } else if plan.mode {
        let modes = opens(P::Mode, words.mode).icon(Icon::ChevronDown);
        bar.push(("collection-toolbar-mode", modes.into()));
    }
    if plan.more(editing) {
        let (panel, word) = if editing {
            (P::Actions, "Actions")
        } else {
            (P::More, "More")
        };
        let more = opens(panel, word);
        let more = if plan.compact {
            more.only_icon(Icon::Ellipsis)
        } else {
            more
        };
        bar.push((panel.trigger(), more.into()));
    }
    if editing {
        let cancel = action(kit, "Cancel")
            .bare()
            .id("collection-toolbar-cancel")
            .on_press_maybe(
                (!busy(workspace)).then(|| intent(id, C::CancelEdit)),
            );
        let cancel = if plan.compact {
            cancel.only_icon(Icon::X)
        } else {
            cancel
        };
        bar.push(("collection-toolbar-cancel", cancel.into()));
        let (control, message) = if unknown(workspace) {
            let check = toolbar(id, A::CheckOriginal);
            ("collection-toolbar-check", Some(check))
        } else {
            let save = CollectionsMessage::SubmitEdits(id);
            let ready = workspace.is_some_and(|w| {
                !busy(Some(w))
                    && !w.draft_is_stale()
                    && w.authoring_session
                        .as_ref()
                        .is_some_and(|s| s.capabilities().atomic_edit_v1)
            });
            ("collection-toolbar-save", ready.then(|| save.into()))
        };
        let lead = action(kit, words.lead[usize::from(plan.compact)])
            .lead()
            .busy(working)
            .id(control)
            .on_press_maybe(message);
        bar.push((control, lead.into()));
    } else {
        let edit = CollectionsMessage::LoadEditSnapshot(id);
        let edit = action(kit, words.lead[0])
            .bare()
            .busy(working)
            .id("collection-toolbar-edit")
            .on_press_maybe(
                collections::can_edit_collection(state, &detail.summary)
                    .then(|| edit.into()),
            );
        let edit = if plan.compact {
            edit.only_icon(Icon::Pencil)
        } else {
            edit.icon(Icon::Pencil)
        };
        bar.push(("collection-toolbar-edit", edit.into()));
    }
    if plan.details {
        let shown = collections::collections_tab(state)
            .is_some_and(|tab| tab.details_are_open(id));
        let details = action(kit, "Details")
            .bare()
            .icon(Icon::Info)
            .on(shown)
            .id("collection-toolbar-details")
            .on_press(CollectionsMessage::ToggleDetails(id).into());
        bar.push(("collection-toolbar-details", details.into()));
    }
    if let Some(key) = review {
        let warnings =
            action(kit, format!("Review warnings ({})", alerts::count(state)))
                .bare()
                .only_icon(Icon::TriangleAlert)
                .id("alert-reopen")
                .on_press(FeedbackMessage::ReviewAlert(key).into());
        bar.push(("alert-reopen", warnings.into()));
    }
    keyed_action_row(bar)
        .spacing(kit.px(space::SMALL))
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .height(kit.px(height::CONTROL))
        .focus_fallback(move |old| {
            toolbar_focus_fallback(old, plan, editing, mode)
        })
        .into()
}

/// A line of a menu. The keyboard and the tests find it by its words.
pub(super) fn line<'a>(
    kit: &Kit,
    words: &str,
    message: Option<UiMessage>,
) -> Item<'a, UiMessage> {
    item(kit, words.to_owned())
        .id(format!("collection-toolbar-menu-{words}"))
        .on_press_maybe(message)
}

/// The orders the titles can be shown in.
pub(super) fn orders<'a>(
    kit: &Kit,
    id: CollectionId,
    workspace: &CollectionWorkspace,
) -> [Item<'a, UiMessage>; 3] {
    ORDERS.map(|(order, words)| {
        line(kit, words, Some(intent(id, C::Order(order))))
            .selected(order == workspace.active_order())
    })
}

/// The ways to show the titles.
pub(super) fn modes<'a>(
    kit: &Kit,
    id: CollectionId,
    mode: ViewMode,
) -> [Item<'a, UiMessage>; 2] {
    MODES.map(|(value, _, words, _)| {
        line(kit, words, Some(show(id, value))).selected(value == mode)
    })
}

/// What brings back the titles that are not shown.
pub(super) fn resets<'a>(
    kit: &Kit,
    id: CollectionId,
    workspace: &CollectionWorkspace,
) -> [Item<'a, UiMessage>; 2] {
    let filtered = !workspace.active_query().is_empty();
    let changed = filtered
        || (workspace.candidates.is_none()
            && workspace.view.media_kind.is_some())
        || workspace.active_order() != Default::default()
        || workspace
            .candidates
            .as_ref()
            .is_some_and(|c| c.media_type != CandidateMediaType::AllAllowed);
    let clear = filtered.then(|| intent(id, C::Query(String::new())));
    [
        line(kit, "Clear title filter", clear),
        line(kit, "Reset view", changed.then(|| intent(id, C::ResetView))),
    ]
}
