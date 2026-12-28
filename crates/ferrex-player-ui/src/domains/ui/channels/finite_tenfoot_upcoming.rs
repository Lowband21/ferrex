//! The remote uses the same occurrence order, undo stack, validation and
//! command receipts as the desktop editor. Only the focus and layout differ.
use super::*;
use crate::domains::ui::channels::{
    duration, upcoming::UpcomingDraft, upcoming_editable,
};
use iced::{
    Alignment,
    widget::{column, responsive, scrollable},
};

fn available(s: &ChannelsState, draft: &UpcomingDraft) -> bool {
    s.available
        && !s.selected_shares_progress()
        && s.selected == Some(draft.base.channel_id)
        && s.definitions
            .iter()
            .any(|row| row.id == draft.base.channel_id && !row.archived)
}

fn unsettled(s: &ChannelsState, draft: &UpcomingDraft) -> bool {
    !available(s, draft)
        || draft.is_stale(selected_session(s))
        || s.commands.pending.is_some()
        || s.upcoming_apply
            .as_ref()
            .is_some_and(|sent| sent.matches(draft))
}

pub(super) fn actions(
    s: &ChannelsState,
    draft: &UpcomingDraft,
) -> Vec<FiniteAction> {
    let mut out = Vec::new();
    let mut add = |key: &str,
                   title: &str,
                   intent: ChannelsMessage,
                   enabled,
                   primary,
                   sign| {
        let new = action(s, key, title, draft.bind(intent), enabled, primary);
        out.push(FiniteAction { sign, ..new });
    };
    if unsettled(s, draft) {
        if s.commands.pending.is_some() {
            add(
                "retry-order",
                "Retry original action",
                ChannelsMessage::RetryCommand,
                !s.busy,
                true,
                None,
            );
        }
        add(
            "keep-order",
            "Back to channels",
            ChannelsMessage::PersonalDirectory,
            true,
            false,
            Some(Icon::ArrowLeft),
        );
        add(
            "reload-order",
            "Discard changes and reload",
            ChannelsMessage::ReloadUpcoming(draft.id),
            s.upcoming_reload_allowed(draft.id),
            false,
            None,
        );
        return out;
    }
    let editable = upcoming_editable(s) && s.refresh_request.is_none();
    if draft.discarding() {
        add(
            "keep-editing",
            "Keep editing",
            ChannelsMessage::TailDiscardPrompt(false),
            true,
            true,
            None,
        );
        add(
            "confirm-discard",
            "Discard changes",
            ChannelsMessage::DiscardTail,
            editable,
            false,
            None,
        );
    } else if draft.is_reviewed() {
        add(
            "edit-order",
            "Back to editing",
            ChannelsMessage::EditTail,
            editable,
            false,
            Some(Icon::ArrowLeft),
        );
        add(
            "apply-order",
            "Apply upcoming changes",
            ChannelsMessage::ApplyTail,
            editable && draft.validate_apply(selected_session(s)).is_ok(),
            true,
            None,
        );
    } else {
        if draft.is_dirty() {
            add(
                "keep-order",
                "Keep draft",
                ChannelsMessage::PersonalDirectory,
                true,
                false,
                None,
            );
            add(
                "discard-order",
                "Discard changes…",
                ChannelsMessage::TailDiscardPrompt(true),
                editable,
                false,
                None,
            );
        } else {
            add(
                "close-order",
                "Back",
                ChannelsMessage::DiscardTail,
                editable,
                false,
                Some(Icon::ArrowLeft),
            );
        }
        add(
            "undo-order",
            "Undo",
            ChannelsMessage::UndoTail,
            editable && draft.can_undo(),
            false,
            Some(Icon::Undo2),
        );
        add(
            "review-order",
            "Review changes",
            ChannelsMessage::ReviewTail,
            editable && draft.validate(selected_session(s)).is_ok(),
            true,
            None,
        );
    }
    out
}

pub(super) fn preferred(s: &ChannelsState, draft: &UpcomingDraft) -> Id {
    // Never focus Apply on opening a review. Two quick presses of OK
    // must not confirm a change that hasn't been read yet.
    let list = actions(s, draft);
    list.iter()
        .find(|a| a.message.is_some())
        .map(|a| a.id.clone())
        .unwrap_or_else(|| id(s.selected, "keep-order"))
}

pub(super) fn view<'a>(
    root: &'a State,
    draft: &'a UpcomingDraft,
) -> Element<'a, DomainMessage> {
    responsive(move |bounds| surface(root, draft, bounds)).into()
}

fn surface<'a>(
    root: &'a State,
    draft: &'a UpcomingDraft,
    bounds: iced::Size,
) -> Element<'a, DomainMessage> {
    let s = &root.domains.ui.state.channels;
    let p = Palette::new(root);
    let c =
        authoring::personal::PresentationContext::new(root).measured(bounds);
    let frozen = unsettled(s, draft);
    let review = !frozen && draft.is_reviewed();
    let editable = !review
        && !frozen
        && upcoming_editable(s)
        && s.refresh_request.is_none();
    if !frozen && draft.discarding() {
        let mut choices = row![].spacing(c.scale(14.));
        for action in actions(s, draft) {
            choices = choices.push(control(root, p, &action));
        }
        let panel = column![
            c.label("Discard upcoming changes?",34.),
            c.muted("You’ll lose the moves and removals in this draft. Your current run will stay as it is.",23.),
            choices.wrap()
        ].spacing(c.scale(18.)).max_width(c.scale(740.));
        return scrollable(
            container(panel)
                .padding(c.scale(32.))
                .center_x(Length::Fill),
        )
        .height(Length::Fill)
        .into();
    }
    let count = draft.order.len();
    let removed = draft.removed();
    let heading = if review {
        "Review changes"
    } else {
        "Edit upcoming"
    };
    let gap = c.scale(14.);
    let mut body = column![].spacing(gap).width(Length::Fill);
    let title = row![
        c.label(heading, 34.).width(Length::Fill),
        c.muted(
            format!(
                "{} {}   ·   {} removed",
                count,
                if count == 1 { "title" } else { "titles" },
                removed.len()
            ),
            22.
        ),
    ]
    .align_y(Alignment::Center)
    .spacing(gap)
    .wrap();
    body = body.push(title);
    if let Some(error) = &s.error {
        body = body.push(c.label(error.as_str(), 22.));
    }
    if let Some(note) = &s.runtime_notice {
        body = body.push(c.muted(note.as_str(), 21.));
    }
    if frozen {
        body=body.push(c.label(if s.busy {"Checking the saved order…"}
            else if s.commands.pending.is_some() {"The last action is unconfirmed. Retry uses the original request."}
            else {"This session changed. Reload it before making more changes."},23.));
    } else if let Some(now) = draft
        .base
        .lineup
        .entries
        .get(draft.base.cursor)
        .filter(|_| draft.base.has_started)
    {
        body = body.push(c.muted(
            format!(
                "{} stays at {}:{:02}. Only the rest of this run changes.",
                now.title,
                draft.base.position_ms / 60_000,
                draft.base.position_ms / 1000 % 60
            ),
            22.,
        ));
    } else {
        body=body.push(c.muted("You can change the first title until playback starts. The saved lineup stays the same.",22.));
    }
    if available(s, draft) {
        if count == 0 {
            body = body.push(c.label(
                if draft.base.has_started {
                    "Stop after the current title"
                } else {
                    "Undo a removal to keep at least one title."
                },
                25.,
            ));
        }
        for (index, key) in draft.order.iter().enumerate() {
            if let Some(entry) = draft.entry(*key) {
                body = body.push(item(
                    c,
                    draft,
                    entry,
                    Some(index),
                    editable,
                    review,
                ));
            }
        }
        if !removed.is_empty() {
            body = body.push(c.label("Removed from this run", 24.));
            for entry in removed {
                body = body.push(item(c, draft, entry, None, false, review));
            }
        }
    }
    let mut buttons = row![].spacing(gap);
    for action in actions(s, draft) {
        buttons = buttons.push(control(root, p, &action));
    }
    let controls = container(
        scrollable(buttons.wrap()).id(id(s.selected, "order-actions")),
    )
    .max_height((bounds.height * 0.42).max(c.scale(60.)))
    .width(Length::Fill)
    .padding(c.scale(12.))
    .style(move |_| p.panel(p.surface));
    let body =
        scrollable(container(body).width(Length::Fill).padding(c.scale(8.)))
            .id(id(
                s.selected,
                if review {
                    "order-review"
                } else {
                    "order-entries"
                },
            ))
            .height(Length::Fill);
    container(column![body, controls].spacing(gap))
        .padding(c.scale(if c.short() { 12. } else { 24. }))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| p.panel(p.background))
        .into()
}

fn item<'a>(
    c: authoring::personal::PresentationContext<'a>,
    draft: &'a UpcomingDraft,
    entry: &'a ChannelEntry,
    index: Option<usize>,
    editable: bool,
    review: bool,
) -> Element<'a, DomainMessage> {
    let s = &c.root.domains.ui.state.channels;
    let p = Palette::new(c.root);
    let key = entry.occurrence_id;
    let (art, identity) =
        c.programme_poster(entry.media_id, format!("upcoming:{key}"), 64.);
    let original = draft
        .before()
        .iter()
        .position(|row| row.occurrence_id == key);
    let moved = index.is_some() && original != index;
    let number = index
        .or(original)
        .map(|i| format!("{:02}", i + 1))
        .unwrap_or_default();
    let mut note = format!("{identity}   ·   {}", duration(entry.duration_ms));
    if entry.locked {
        note.push_str("   ·   Required");
    }
    if moved && let Some(previous) = original {
        note.push_str(&format!("   ·   Was #{}", previous + 1));
    }
    let gap = c.scale(15.);
    let details = row![
        c.label(number, 23.)
            .color(if moved { p.accent } else { p.muted }),
        art.map(DomainMessage::Ui),
        column![c.label(&entry.title, 24.), c.muted(note, 20.)]
            .spacing(c.scale(6.))
            .width(Length::Fill),
    ]
    .align_y(Alignment::Center)
    .spacing(gap)
    .width(Length::Fill);
    let interactive =
        editable && index.is_some() && (draft.order.len() > 1 || !entry.locked);
    let line: Element<'a, DomainMessage> =
        if let Some(i) = index.filter(|_| interactive) {
            let button = |name: &str, sign, title: &str, intent, enabled| {
                let mut a = action(
                    s,
                    &format!("order:{key}:{name}"),
                    title,
                    draft.bind(intent),
                    enabled,
                    false,
                )
                .helps(sign);
                // Keep focus on a title when it reaches the end of the list.
                // A second press must not move a different title back into its place.
                a.retain_focus = !enabled && draft.just_moved(i);
                control(c.root, p, &a)
            };
            let mut tools = row![
                button(
                    "up",
                    Icon::ArrowUp,
                    "Up",
                    ChannelsMessage::TailMove(i, i.saturating_sub(1)),
                    i > 0
                ),
                button(
                    "down",
                    Icon::ArrowDown,
                    "Down",
                    ChannelsMessage::TailMove(i, i + 1),
                    i + 1 < draft.order.len()
                ),
            ]
            .spacing(c.scale(8.));
            if draft.order.len() >= 4 {
                tools = tools
                    .push(button(
                        "first",
                        Icon::ArrowUpToLine,
                        "To start",
                        ChannelsMessage::TailMove(i, 0),
                        i > 0,
                    ))
                    .push(button(
                        "last",
                        Icon::ArrowDownToLine,
                        "To end",
                        ChannelsMessage::TailMove(i, draft.order.len() - 1),
                        i + 1 < draft.order.len(),
                    ));
            }
            if !entry.locked {
                tools = tools.push(button(
                    "remove",
                    Icon::X,
                    "Remove",
                    ChannelsMessage::TailRemove(i),
                    true,
                ));
            }
            if c.bounds.width
                < c.scale(if draft.order.len() >= 4 { 1250. } else { 920. })
            {
                column![details, tools.wrap()].spacing(gap).into()
            } else {
                row![details, tools]
                    .spacing(gap)
                    .align_y(Alignment::Center)
                    .into()
            }
        } else {
            details.into()
        };
    let panel = container(line)
        .padding(c.scale(12.))
        .width(Length::Fill)
        .style(move |_| {
            p.panel(if moved && review { p.rail } else { p.surface })
        });
    if interactive {
        panel.into()
    } else {
        // Read-only rows must still scroll into view with the remote.
        couch_action(
            panel,
            DomainMessage::NoOp,
            c.scale(1.),
            id(
                s.selected,
                format!(
                    "order:{key}:{}",
                    if index.is_none() { "remove" } else { "read" }
                ),
            ),
        )
    }
}
