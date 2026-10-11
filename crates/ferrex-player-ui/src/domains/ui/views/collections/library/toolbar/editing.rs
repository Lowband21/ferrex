//! Approved035 draft action panels, using the existing026 controls and layout.
use super::{
    action, busy,
    controls::{menu_item, text},
    intent,
};
use crate::domains::ui::{
    collections::{
        self, CollectionsMessage,
        commands::CollectionWorkspaceCommand as C,
        draft_actions::Overlay,
        state::{
            CollectionToolbarAction as A, CollectionToolbarPanel as P,
            CollectionWorkspace,
        },
    },
    messages::UiMessage,
    views::components::primitives::SourceControlPaint,
};
use ferrex_core::api::types::collections::CollectionId;
use iced::widget::Column;
fn movable(
    w: &CollectionWorkspace,
    earlier: bool,
) -> Option<(C, bool, String)> {
    let member = w.selected_member()?;
    let target = w.move_target(&member.item_key, earlier).ok()??;
    let draft = w.draft.as_ref()?;
    let neighbor = draft.members.iter().find(|m| m.item_key == target)?;
    let a = draft
        .ordered_keys
        .iter()
        .position(|k| k == &draft.key_for_member(member))?;
    let b = draft
        .ordered_keys
        .iter()
        .position(|k| k == &draft.key_for_member(neighbor))?;
    Some((
        C::Move {
            key: member.item_key.clone(),
            earlier,
        },
        a.abs_diff(b) > 1,
        neighbor.title.clone(),
    ))
}
pub(super) fn actions<'a>(
    mut body: Column<'a, UiMessage>,
    id: CollectionId,
    w: &CollectionWorkspace,
    paint: SourceControlPaint,
) -> Column<'a, UiMessage> {
    let enabled = !busy(Some(w)) && !w.draft_is_stale();
    let live = w.draft.as_ref().is_some_and(|d| d.is_live());
    if let Some(c) = &w.candidates {
        let duplicate = w.draft.as_ref().is_some_and(|d| {
            c.rows.iter().filter(|m| c.selected.contains(&m.item_key)).any(|m| {
                if live { d.overlay(m.media_id) == Some(Overlay::Pin) }
                else { d.definition.summary.duplicate_policy != ferrex_core::api::types::collections::CollectionDuplicatePolicy::KeepAll && d.members.iter().any(|a| a.media_id == m.media_id) }
            })
        });
        body=body.push(menu_item(if live{"Pin selected title"}else{"Add selected title"},false,(enabled && !c.searching && !duplicate && w.selected_visible_count()>0).then(||CollectionsMessage::Candidates {collection_id:id,action:collections::candidates::CandidateAction::StageSelected}.into()),paint))
            .push(menu_item("Back to collection",false,Some(CollectionsMessage::Candidates {collection_id:id,action:collections::candidates::CandidateAction::Back}.into()),paint));
        if c.searching {
            body = body.push(
                text("Searching library titles…").size(13.0 * paint.scale),
            );
        }
    } else {
        body = body
            .push(menu_item(
                "Add titles",
                false,
                enabled.then(|| {
                    CollectionsMessage::Candidates {
                        collection_id: id,
                        action: collections::candidates::CandidateAction::Open,
                    }
                    .into()
                }),
                paint,
            ))
            .push(menu_item(
                "Staged changes",
                false,
                Some(action(id, A::Open(P::Changes))),
                paint,
            ))
            .push(menu_item(
                "Undo last change",
                false,
                (enabled
                    && w.draft.as_ref().is_some_and(|d| !d.actions.is_empty()))
                .then(|| intent(id, C::Undo)),
                paint,
            ));
        for (earlier, label) in [(true, "Move earlier"), (false, "Move later")]
        {
            let message = movable(w, earlier).filter(|_| enabled).map(
                |(command, hidden, _)| {
                    if hidden {
                        action(id, A::Open(P::Move { earlier }))
                    } else {
                        intent(id, command)
                    }
                },
            );
            body = body.push(menu_item(label, false, message, paint));
        }
        if !w.view.permits_reorder() {
            body = body.push(
                text("Use Saved order without a title filter.")
                    .size(13.0 * paint.scale),
            );
        } else if let Some(member) = w.selected_member() {
            if let Err(reason) = w.move_target(&member.item_key, true) {
                body = body.push(text(reason).size(13.0 * paint.scale));
            }
        }
        body = body
            .push(menu_item(
                "Pins and exclusions",
                false,
                (enabled && live && w.selected_member().is_some())
                    .then(|| action(id, A::Open(P::Overlays))),
                paint,
            ))
            .push(menu_item(
                "Select visible",
                false,
                enabled.then(|| intent(id, C::SelectVisible)),
                paint,
            ))
            .push(menu_item(
                "Clear selection",
                false,
                (!w.selected.is_empty()).then(|| intent(id, C::ClearSelection)),
                paint,
            ))
            .push(menu_item(
                if live {
                    "Exclude selected"
                } else {
                    "Remove selected"
                },
                false,
                (enabled && w.selected_visible_count() > 0)
                    .then(|| intent(id, C::RemoveSelected)),
                paint,
            ))
            .push(menu_item(
                "Rename",
                false,
                enabled.then(|| action(id, A::Open(P::Rename))),
                paint,
            ));
    }
    if w.write.is_some() {
        body = body.push(menu_item(
            "Original Save",
            false,
            Some(action(id, A::Open(P::OriginalSave))),
            paint,
        ));
    }
    body
}
pub(super) fn panel_name(panel: P, w: &CollectionWorkspace) -> Option<String> {
    match panel {
        P::Changes => Some("Staged changes".into()),
        P::Overlays => Some(
            w.selected_member()
                .map_or("Pins and exclusions", |m| m.title.as_str())
                .into(),
        ),
        P::Move { .. } => Some(format!(
            "Move {}",
            w.selected_member().map_or("title", |m| m.title.as_str())
        )),
        _ => None,
    }
}
pub(super) fn panel<'a>(
    mut body: Column<'a, UiMessage>,
    id: CollectionId,
    w: &CollectionWorkspace,
    panel: P,
    paint: SourceControlPaint,
) -> Column<'a, UiMessage> {
    let enabled = !busy(Some(w)) && !w.draft_is_stale();
    let s = paint.scale;
    match panel {
        P::Changes => {
            if let Some(draft) = &w.draft {
                if draft.actions.is_empty() {
                    body = body.push(text("No local changes.").size(16.0 * s));
                }
                for a in &draft.actions {
                    body = body
                        .push(text(draft.action_label(a)).size(16.0 * s))
                        .push(text("Not saved").size(13.0 * s));
                }
                body = body.push(menu_item(
                    "Undo last change",
                    false,
                    (enabled && !draft.actions.is_empty())
                        .then(|| intent(id, C::Undo)),
                    paint,
                ));
            }
        }
        P::Overlays => {
            if let (Some(draft), Some(member)) = (&w.draft, w.selected_member())
            {
                let overlay = draft.overlay(member.media_id);
                body = match overlay {
                    Some(Overlay::Pin | Overlay::Exclude) => {
                        body.push(menu_item(
                            if overlay == Some(Overlay::Pin) {
                                "Clear pin"
                            } else {
                                "Clear exclusion"
                            },
                            false,
                            enabled.then(|| {
                                intent(id, C::ClearOverlay(member.media_id))
                            }),
                            paint,
                        ))
                    }
                    Some(Overlay::Clear) => body.push(
                        text("Clear staged. Titles update after Save.")
                            .size(16.0 * s),
                    ),
                    None => {
                        body.push(text("No pin or exclusion.").size(16.0 * s))
                    }
                };
                body = body.push(menu_item(
                    "Exclude selected",
                    false,
                    (enabled
                        && overlay != Some(Overlay::Exclude)
                        && draft
                            .base
                            .members
                            .iter()
                            .any(|m| m.item_key == member.item_key))
                    .then(|| intent(id, C::Remove(member.item_key.clone()))),
                    paint,
                ));
            }
        }
        P::Move { earlier } => {
            body = body.push(
                text("Hidden titles keep their positions.").size(16.0 * s),
            );
            if let Some((command, _, title)) = movable(w, earlier) {
                body = body.push(menu_item(
                    &format!(
                        "Move {} {title}",
                        if earlier { "before" } else { "after" }
                    ),
                    false,
                    enabled.then(|| intent(id, command)),
                    paint,
                ));
            }
        }
        _ => {}
    }
    body
}
