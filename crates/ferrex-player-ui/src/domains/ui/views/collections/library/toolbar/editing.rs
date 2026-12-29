//! What can be done to a draft, in the panels of the toolbar.
use super::{busy, controls::line, intent, toolbar};
use crate::domains::ui::{
    collections::{
        CollectionsMessage,
        candidates::CandidateAction,
        commands::CollectionWorkspaceCommand as C,
        draft_actions::Overlay,
        state::{
            CollectionToolbarAction as A, CollectionToolbarPanel as P,
            CollectionWorkspace,
        },
    },
    messages::UiMessage,
};
use ferrex_core::api::types::collections::CollectionId;
use ferrex_player_kit::{Ink, Kit, Type, label, menu::Menu, prose, space};
use iced::{
    Length,
    widget::{Column, Text},
};

/// Whether something can be changed now. A save may still be on its way, or
/// the draft may be older than the collection.
fn enabled(w: &CollectionWorkspace) -> bool {
    !busy(Some(w)) && !w.draft_is_stale()
}

/// A remark between the lines of a panel.
fn note<'a>(kit: &Kit, words: &'a str) -> Text<'a> {
    prose(kit, words, Type::Small, Ink::Dim).width(Length::Fill)
}

/// How the selected title moves, whether it passes hidden ones, and the title
/// it passes last.
fn movable(
    w: &CollectionWorkspace,
    earlier: bool,
) -> Option<(C, bool, String)> {
    let member = w.selected_member()?;
    let (hidden, title) = w.move_description(&member.item_key, earlier)?;
    Some((
        C::Move {
            key: member.item_key.clone(),
            earlier,
        },
        hidden,
        title,
    ))
}

pub(super) fn actions<'a>(
    menu: Menu<'a, UiMessage>,
    kit: &Kit,
    id: CollectionId,
    w: &'a CollectionWorkspace,
) -> Menu<'a, UiMessage> {
    let enabled = enabled(w);
    let live = w.draft.as_ref().is_some_and(|d| d.is_live());
    let opens = |panel| toolbar(id, A::Open(panel));
    let candidate = |action| -> UiMessage {
        CollectionsMessage::Candidates {
            collection_id: id,
            action,
        }
        .into()
    };
    let original = w
        .write
        .is_some()
        .then(|| line(kit, "Original Save", Some(opens(P::OriginalSave))));
    if let Some(candidates) = &w.candidates {
        let (words, twice) = if live {
            ("Pin selected titles", "One of them is already pinned")
        } else {
            (
                "Add selected titles",
                "One of them is already in the collection",
            )
        };
        let why = if candidates.searching {
            Some("Searching library titles…")
        } else {
            w.candidate_selection_has_duplicate().then_some(twice)
        };
        let ready = enabled && why.is_none() && w.selected_visible_count() > 0;
        let add = ready.then(|| candidate(CandidateAction::StageSelected));
        let add = line(kit, words, add);
        let add = match why {
            Some(why) => add.remark(why),
            None => add,
        };
        let back = candidate(CandidateAction::Back);
        return menu
            .then([add, line(kit, "Back to collection", Some(back))])
            .then(original);
    }
    let changed = w.draft.as_ref().is_some_and(|d| !d.actions.is_empty());
    let selected = w.selected_member();
    let moves = [(true, "Move earlier"), (false, "Move later")];
    let moves = moves.map(|(earlier, words)| {
        let message = movable(w, earlier).filter(|_| enabled).map(
            |(command, hidden, _)| {
                if hidden {
                    opens(P::Move { earlier })
                } else {
                    intent(id, command)
                }
            },
        );
        line(kit, words, message)
    });
    let unmoved = if w.view.permits_reorder() {
        selected.and_then(|title| w.move_target(&title.item_key, true).err())
    } else {
        Some("Choose Saved order and clear all filters.")
    };
    let menu = menu
        .then([
            line(
                kit,
                "Add titles",
                enabled.then(|| candidate(CandidateAction::Open)),
            ),
            line(kit, "Staged changes", Some(opens(P::Changes))),
            line(
                kit,
                "Undo last change",
                (enabled && changed).then(|| intent(id, C::Undo)),
            ),
        ])
        .then(moves);
    let menu = match unmoved {
        Some(why) => menu.push(note(kit, why)),
        None => menu,
    };
    let remove = if live {
        "Exclude selected"
    } else {
        "Remove selected"
    };
    let rename = enabled.then(|| opens(P::Rename));
    menu.then([
        line(
            kit,
            "Pins and exclusions",
            (enabled && live && selected.is_some()).then(|| opens(P::Overlays)),
        ),
        line(
            kit,
            "Select visible",
            enabled.then(|| intent(id, C::SelectVisible)),
        ),
        line(
            kit,
            "Clear selection",
            (!w.selected.is_empty()).then(|| intent(id, C::ClearSelection)),
        ),
        line(
            kit,
            remove,
            (enabled && w.selected_visible_count() > 0)
                .then(|| intent(id, C::RemoveSelected)),
        ),
    ])
    .then([line(kit, "Rename", rename)].into_iter().chain(original))
}

/// Everything the draft changes, newest last.
pub(super) fn changes<'a>(
    menu: Menu<'a, UiMessage>,
    kit: &Kit,
    id: CollectionId,
    w: &'a CollectionWorkspace,
) -> Menu<'a, UiMessage> {
    let Some(draft) = &w.draft else {
        return menu;
    };
    let none = draft.actions.is_empty();
    let menu = if none {
        menu.push(note(kit, "Nothing has changed yet."))
    } else {
        let changes = draft.actions.iter().map(|change| {
            label(kit, draft.action_label(change))
                .lines(3)
                .fill()
                .into()
        });
        let changes = Column::with_children(changes);
        menu.push(changes.spacing(kit.px(space::SMALL)))
    };
    let undo = (enabled(w) && !none).then(|| intent(id, C::Undo));
    menu.then([line(kit, "Undo last change", undo)])
}

/// Whether the selected title is always in the collection, or never.
pub(super) fn overlays<'a>(
    menu: Menu<'a, UiMessage>,
    kit: &Kit,
    id: CollectionId,
    w: &'a CollectionWorkspace,
) -> Menu<'a, UiMessage> {
    let (Some(draft), Some(title)) = (&w.draft, w.selected_member()) else {
        return menu;
    };
    let enabled = enabled(w);
    let overlay = draft.overlay(title.media_id);
    let clear = |words| {
        let clear = C::ClearOverlay(title.media_id);
        [line(kit, words, enabled.then(|| intent(id, clear)))]
    };
    let menu = match overlay {
        Some(Overlay::Pin) => menu.then(clear("Clear pin")),
        Some(Overlay::Exclude) => menu.then(clear("Clear exclusion")),
        Some(Overlay::Clear) => {
            menu.push(note(kit, "Cleared. The titles change when you save."))
        }
        None => menu.push(note(kit, "It is neither pinned nor excluded.")),
    };
    let exclude = enabled
        && overlay != Some(Overlay::Exclude)
        && w.base_contains(&title.item_key);
    let exclude =
        exclude.then(|| intent(id, C::Remove(title.item_key.clone())));
    menu.then([line(kit, "Exclude selected", exclude)])
}

/// Asks before a title moves past others that are hidden now.
pub(super) fn moves<'a>(
    menu: Menu<'a, UiMessage>,
    kit: &Kit,
    id: CollectionId,
    w: &'a CollectionWorkspace,
    earlier: bool,
) -> Menu<'a, UiMessage> {
    let menu = menu.push(note(kit, "Hidden titles keep their positions."));
    let Some((command, _, title)) = movable(w, earlier) else {
        return menu;
    };
    let side = if earlier { "before" } else { "after" };
    let message = enabled(w).then(|| intent(id, command));
    // It names the next one afterwards and keeps the keyboard, so that a title
    // can pass several of them.
    let past = line(kit, &format!("Move {side} {title}"), message);
    menu.then([past.id("collection-toolbar-move-past")])
}
