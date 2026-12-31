//! The panels that open below the row.
use super::{
    busy,
    controls::{
        collection_title, line, modes, orders, query, query_name, resets,
    },
    editing, intent, toolbar, unknown,
};
use crate::{
    domains::ui::{
        collections::{
            CollectionsMessage,
            authoring::CollectionWritePhase,
            candidates::CandidateMediaType,
            commands::CollectionWorkspaceCommand as C,
            state::{
                CollectionToolbarAction as A, CollectionToolbarPanel as P,
                CollectionWorkspace,
            },
        },
        messages::UiMessage,
        views::library_surface::{self, SurfaceId, ViewMode},
        widgets::modal_scope::content_modal_scope,
    },
    state::State,
};
use ferrex_core::api::types::collections::{CollectionDetail, CollectionId};
use ferrex_player_api::collection_authoring::SaveCollectionEditsRequest;
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, bar, facts, field, label, menu, menu::Menu,
    popup, prose, space,
};
use iced::{
    Element,
    keyboard::{Key, key::Named},
    widget::{Column, container},
};
use std::borrow::Cow;

/// Shows the row, and the open panel below the control it was opened from.
pub(super) fn with_panel<'a>(
    row: Element<'a, UiMessage>,
    state: &'a State,
    detail: &'a CollectionDetail,
    workspace: Option<&'a CollectionWorkspace>,
) -> Element<'a, UiMessage> {
    let kit = &state.domains.ui.state.size_provider.kit();
    let id = detail.summary.identity.id;
    let mode = library_surface::retained(state)
        .preferences
        .mode(SurfaceId::Collection(id));
    let open = workspace.and_then(|w| w.toolbar_panel.map(|panel| (w, panel)));
    let content = open.map(|(workspace, panel)| {
        let content = view(kit, state, detail, workspace, panel, mode);
        content_modal_scope(
            content,
            move |key, modifiers, repeat, composing| {
                let tab = matches!(key, Key::Named(Named::Tab));
                (tab && !repeat && !composing)
                    .then(|| toolbar(id, A::FocusNext(modifiers.shift())))
            },
        )
    });
    let popup = popup(kit, row, content, toolbar(id, A::Close));
    let Some((workspace, panel)) = open else {
        return popup.into();
    };
    // A panel opened from another one stays below the first control. The row
    // may have lost that one since.
    let origin = workspace.toolbar_origin.unwrap_or(panel);
    origin
        .triggers(mode)
        .into_iter()
        .chain(["collection-toolbar-details"])
        .fold(popup, |popup, control| popup.below(control))
        .into()
}

fn view<'a>(
    kit: &Kit,
    state: &'a State,
    detail: &'a CollectionDetail,
    workspace: &'a CollectionWorkspace,
    panel: P,
    mode: ViewMode,
) -> Element<'a, UiMessage> {
    let id = detail.summary.identity.id;
    let lines = menu(kit, []).id("collection-toolbar-panel-scroll");
    let lines = content(lines, kit, state, id, workspace, panel, mode);
    let lines = match name(detail, workspace, panel) {
        Some(name) => {
            let header = header(kit, id, workspace, panel, name);
            let header = container(header);
            lines
                .header(header.id("collection-toolbar-panel-header"))
                .width(if panel == P::OriginalSave {
                    420.0
                } else {
                    320.0
                })
        }
        None => lines,
    };
    container(lines).id("collection-toolbar-panel").into()
}

/// What stands on top of a panel. A plain choice needs no name.
fn name<'a>(
    detail: &'a CollectionDetail,
    workspace: &'a CollectionWorkspace,
    panel: P,
) -> Option<Cow<'a, str>> {
    let selected = || workspace.selected_member().map(|m| m.title.as_str());
    Some(match panel {
        P::Sort | P::Mode => return None,
        P::Query => query_name(Some(workspace)).into(),
        P::Filters => "Filters".into(),
        P::Rename => "Rename collection".into(),
        P::OriginalSave => "Original Save".into(),
        P::Changes => "Staged changes".into(),
        P::Overlays => selected().unwrap_or("Pins and exclusions").into(),
        P::Move { .. } => {
            format!("Move {}", selected().unwrap_or("title")).into()
        }
        P::More | P::Actions => {
            collection_title(detail, Some(workspace)).into()
        }
    })
}

/// The name of a panel, the way back and the way out.
fn header<'a>(
    kit: &Kit,
    id: CollectionId,
    workspace: &CollectionWorkspace,
    panel: P,
    name: Cow<'a, str>,
) -> Element<'a, UiMessage> {
    let from_actions = matches!(
        panel,
        P::Rename | P::OriginalSave | P::Changes | P::Overlays | P::Move { .. }
    );
    let back = from_actions.then(|| {
        action(kit, "Back to actions")
            .only_icon(Icon::ChevronLeft)
            .id("collection-toolbar-panel-back")
            .on_press(toolbar(id, A::Open(P::Actions)))
    });
    let close = action(kit, "Close panel")
        .only_icon(Icon::X)
        .id("collection-toolbar-panel-close")
        .on_press(toolbar(id, A::Close));
    let staged = workspace
        .draft
        .as_ref()
        .is_some_and(|d| !d.actions.is_empty());
    let bar = bar(kit, name).back(back).action(close);
    if panel == P::Changes && staged {
        bar.note("Not saved").into()
    } else {
        bar.into()
    }
}

fn content<'a>(
    lines: Menu<'a, UiMessage>,
    kit: &Kit,
    state: &'a State,
    id: CollectionId,
    workspace: &'a CollectionWorkspace,
    panel: P,
    mode: ViewMode,
) -> Menu<'a, UiMessage> {
    match panel {
        P::Query => lines
            .push(query(kit, id, Some(workspace)))
            .then(resets(kit, id, workspace)),
        P::Filters => lines
            .then(kinds(kit, state, id, workspace))
            .then(resets(kit, id, workspace)),
        P::Sort => lines.then(orders(kit, id, workspace)),
        P::Mode => lines.then(modes(kit, id, mode)),
        P::More => view_options(lines, kit, state, id, workspace, mode),
        P::Actions => {
            let lines = editing::actions(lines, kit, id, workspace);
            view_options(lines, kit, state, id, workspace, mode)
        }
        P::Changes => editing::changes(lines, kit, id, workspace),
        P::Overlays => editing::overlays(lines, kit, id, workspace),
        P::Move { earlier } => {
            editing::moves(lines, kit, id, workspace, earlier)
        }
        P::Rename => match &workspace.draft {
            Some(draft) => {
                let title = &draft.definition.summary.title;
                let title =
                    field::text(kit, title).id("collection-draft-title");
                let title = if busy(Some(workspace)) {
                    title
                } else {
                    title.on_input(move |title| intent(id, C::Title(title)))
                };
                lines.push(field::named(kit, "Collection name", title))
            }
            None => lines,
        },
        P::OriginalSave => original_save(lines, kit, id, workspace),
    }
}

/// Filter the collection locally, or ask the library for eligible additions.
fn kinds<'a>(
    kit: &Kit,
    state: &State,
    id: CollectionId,
    workspace: &CollectionWorkspace,
) -> Vec<ferrex_player_kit::menu::Item<'a, UiMessage>> {
    use CandidateMediaType as T;
    let Some(candidates) = &workspace.candidates else {
        use ferrex_core::api::types::collections::CollectionMediaKind as Kind;
        return [
            (None, "All titles"),
            (Some(Kind::Movie), "Movies"),
            (Some(Kind::Series), "Series"),
            (Some(Kind::Season), "Seasons"),
            (Some(Kind::Episode), "Episodes"),
        ]
        .into_iter()
        .map(|(kind, words)| {
            line(kit, words, Some(intent(id, C::MediaKind(kind))))
                .selected(workspace.view.media_kind == kind)
        })
        .collect();
    };
    let Some(draft) = &workspace.draft else {
        return Vec::new();
    };
    let scope = &draft.definition.summary.media_scope;
    let enabled = workspace.require_mutable().is_ok()
        && candidates.authority.is_current(state);
    [
        (T::AllAllowed, "All allowed"),
        (T::Movies, "Movies"),
        (T::Series, "Series"),
    ]
    .into_iter()
    .filter(|(kind, _)| kind.allowed_in(scope))
    .map(|(kind, words)| {
        let choose = enabled.then(|| intent(id, C::CandidateMediaType(kind)));
        line(kit, words, choose).selected(candidates.media_type == kind)
    })
    .collect()
}

/// How the titles are shown, for a row that has no room for it.
fn view_options<'a>(
    lines: Menu<'a, UiMessage>,
    kit: &Kit,
    state: &State,
    id: CollectionId,
    workspace: &CollectionWorkspace,
    mode: ViewMode,
) -> Menu<'a, UiMessage> {
    let opens =
        |words, panel| line(kit, words, Some(toolbar(id, A::Open(panel))));
    let kinds = [opens("Filters", P::Filters)];
    let details = crate::domains::ui::collections::collections_tab(state)
        .is_some_and(|tab| tab.details_are_open(id));
    let toggle = CollectionsMessage::ToggleDetails(id);
    let order = CollectionsMessage::Ordered(
        crate::domains::ui::collections::ordered::Action::Open(id),
    );
    lines
        .then(
            [opens("Filter titles", P::Query)]
                .into_iter()
                .chain(kinds)
                .chain(resets(kit, id, workspace)),
        )
        .then(orders(kit, id, workspace))
        .then(modes(kit, id, mode))
        .then([line(
            kit,
            "Order and repeats",
            (!workspace.is_editing()).then(|| order.into()),
        )])
        .then([line(kit, "Collection Details", Some(toggle.into()))
            .selected(details)])
}

/// What was sent to the server, as long as its answer has not come.
fn original_save<'a>(
    lines: Menu<'a, UiMessage>,
    kit: &Kit,
    id: CollectionId,
    workspace: &'a CollectionWorkspace,
) -> Menu<'a, UiMessage> {
    let Some(write) = &workspace.write else {
        return lines;
    };
    let (words, ink) = match write.phase {
        CollectionWritePhase::Unknown => (
            "Save result unknown. Check before continuing.",
            Ink::Attention,
        ),
        CollectionWritePhase::Submitting => ("Saving…", Ink::Soft),
        CollectionWritePhase::Saved(_) => ("Save completed.", Ink::Good),
        CollectionWritePhase::Rejected(_) => {
            ("Save was rejected. Your draft was kept.", Ink::Attention)
        }
    };
    let mut known: Vec<(&'a str, Cow<'a, str>)> = Vec::new();
    if let Ok(request) = serde_json::from_slice::<SaveCollectionEditsRequest>(
        write.intent.request_bytes(),
    ) {
        let name = write.original_title.clone().or(request.title);
        let order = if request.order.is_some() {
            "Changed"
        } else if request.live_order_intent.is_some() {
            "The known title order is kept"
        } else {
            "Unchanged"
        };
        known.extend([
            ("Name", name.map_or("Unchanged".into(), Cow::Owned)),
            ("Changes", request.edits.len().to_string().into()),
            ("Order", order.into()),
        ]);
    }
    known.push(("Operation", write.intent.operation_id().to_string().into()));
    let changes = write.original_actions.iter().map(|change| {
        let change = label(kit, change.as_str()).size(Type::Small);
        change.ink(Ink::Soft).fill().into()
    });
    let words = Column::new()
        .push(prose(kit, words, Type::Body, ink))
        .push(facts(kit, known))
        .push(Column::with_children(changes).spacing(kit.px(space::TINY)))
        .spacing(kit.px(space::GAP));
    let check = unknown(Some(workspace))
        .then(|| CollectionsMessage::CheckEditsResult(id).into());
    lines.push(words).then([line(kit, "Check result", check)])
}

#[cfg(test)]
#[path = "popup_tests.rs"]
mod tests;
