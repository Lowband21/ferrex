//! Reorder only the active session. The saved channel and its input rules
//! have a separate editor. All rows use occurrence IDs, even on repeats.
use super::*;
use iced::widget::column;

pub(in crate::domains::ui::channels) fn view<'a>(
    c: Context<'a>,
    draft: &'a UpcomingDraft,
    compact: bool,
) -> Element<'a, UiMessage> {
    let s = &c.root.domains.ui.state.channels;
    let current = selected_session(s);
    let selected = s.definitions.iter().find(|d| {
        Some(d.id) == s.selected && d.id == draft.base.channel_id && !d.archived
    });
    let stale = selected.is_none() || draft.is_stale(current);
    let review = !stale && draft.is_reviewed();
    let editable = !stale && upcoming_editable(s);
    let pending = s.commands.pending.is_some();
    if draft.discarding() && !pending && !stale {
        let choices = row![
            control(
                c,
                "Keep editing",
                ChannelsMessage::TailDiscardPrompt(false),
                true,
                true
            ),
            control(
                c,
                "Discard changes",
                ChannelsMessage::DiscardTail,
                editable,
                false
            ),
        ]
        .spacing(c.scale(12.))
        .wrap();
        return dialog(
            c,
            "Discard upcoming changes?".into(),
            "You’ll lose the moves and removals in this draft. Your current run will stay as it is.",
            choices.into(),
        );
    }
    let gap = c.scale(12.);
    let mut body = column![].width(Length::Fill).spacing(gap);
    let mut controls = row![].spacing(c.scale(8.)).align_y(Alignment::Center);
    let heading = if review {
        "Review changes"
    } else {
        "Edit upcoming"
    };
    let mut top = row![c.label(heading, 26.).width(Length::Fill)]
        .spacing(gap)
        .align_y(Alignment::Center);
    if s.personal_finite && !c.root.interface_mode.is_tenfoot() {
        top = top.push(control(
            c,
            "Keep draft",
            ChannelsMessage::PersonalDirectory,
            !s.busy,
            false,
        ));
    }
    body = body.push(top.wrap());
    if let Some(error) = &s.error {
        body = body.push(c.label(error.as_str(), 16.));
    }
    if let Some(notice) = &s.runtime_notice {
        body = body.push(c.muted(notice.as_str(), 15.));
    }
    if s.busy {
        body = body.push(c.muted("Checking your session…", 15.));
    }
    let unconfirmed = s
        .upcoming_apply
        .as_ref()
        .is_some_and(|sent| sent.matches(draft));
    if pending || stale || unconfirmed {
        if pending {
            body=body.push(c.muted(if unconfirmed {"Retry sends the same request. Reload checks the saved order before discarding your local changes."}else{"Finish the previous channel action before changing the order."},15.));
            controls = controls.push(control(
                c,
                "Retry",
                ChannelsMessage::RetryCommand,
                !s.busy,
                true,
            ));
        } else {
            body = body.push(c.muted(
                "This session changed. Reload it before making more changes.",
                15.,
            ));
        }
        controls = controls.push(control(
            c,
            "Discard changes and reload",
            ChannelsMessage::ReloadUpcoming(draft.id),
            s.upcoming_reload_allowed(draft.id),
            !pending,
        ));
    } else {
        let next = if review {
            control(
                c,
                "Apply upcoming changes",
                ChannelsMessage::ApplyTail,
                editable && draft.validate_apply(current).is_ok(),
                true,
            )
        } else {
            control(
                c,
                "Review changes",
                ChannelsMessage::ReviewTail,
                editable && draft.validate(current).is_ok(),
                true,
            )
        };
        controls = controls.push(next);
        if review {
            controls = controls.push(control(
                c,
                "Back to editing",
                ChannelsMessage::EditTail,
                editable,
                false,
            ));
        }
        controls = controls
            .push(control(
                c,
                "Undo last change",
                ChannelsMessage::UndoTail,
                editable && draft.can_undo(),
                false,
            ))
            .push(control(
                c,
                if draft.is_dirty() {
                    "Discard changes…"
                } else {
                    "Cancel"
                },
                if draft.is_dirty() {
                    ChannelsMessage::TailDiscardPrompt(true)
                } else {
                    ChannelsMessage::DiscardTail
                },
                editable,
                false,
            ))
            .push(control(
                c,
                "Refresh",
                ChannelsMessage::Refresh,
                !s.busy,
                false,
            ));
    }
    if let Some(channel) = selected {
        let session = &draft.base;
        let mut summary =
            column![c.label(channel.preview.request.title.as_str(), 21.)]
                .spacing(c.scale(6.));
        if session.has_started
            && let Some(entry) = session.lineup.entries.get(session.cursor)
        {
            summary=summary.push(c.muted(format!("Current programme · {} · {}:{:02}",entry.title,session.position_ms/60_000,session.position_ms/1000%60),16.))
                .push(c.muted("Your current title and position stay in place. These changes affect only what plays next in this session.",15.));
        } else {
            summary=summary.push(c.muted("You can change the first title until playback starts. The saved channel keeps its original order.",15.));
        }
        body = body.push(panel(c, summary));
        let removed = draft.removed();
        let count = draft.order.len();
        let noun = if count == 1 { "title" } else { "titles" };
        body = body.push(
            c.label(format!("{count} {noun} · {} removed", removed.len()), 18.),
        );
        if review {
            body = body.push(comparison(c, draft, compact));
        } else {
            if count == 0 {
                body = body.push(c.muted(
                    if session.has_started {
                        "Playback will stop after the current title."
                    } else {
                        "Undo a removal to keep at least one title."
                    },
                    16.,
                ));
            }
            for (index, id) in draft.order.iter().enumerate() {
                if let Some(entry) = draft.entry(*id) {
                    body = body.push(edit_row(
                        c, entry, index, count, editable, compact,
                    ));
                }
            }
        }
        if !removed.is_empty() {
            let mut entries =
                column![c.label("Removed from this session", 17.)]
                    .spacing(c.scale(6.));
            for entry in removed {
                entries = entries.push(c.muted(entry.title.as_str(), 15.));
            }
            body = body.push(panel(c, entries));
        }
    }
    let body =
        scrollable(container(body).width(Length::Fill).padding(c.scale(4.)))
            .id(if review {
                "upcoming-session-review"
            } else {
                "upcoming-session-edit"
            })
            .height(Length::Fill);
    let footer =
        container(scrollable(controls.wrap()).id("upcoming-session-actions"))
            .max_height((c.bounds.height * 0.4).max(c.scale(48.)))
            .padding(c.scale(8.))
            .width(Length::Fill)
            .style(move |_| c.palette.panel(c.palette.panel));
    let column = column![body, footer]
        .spacing(gap)
        .max_width(c.scale(1060.))
        .height(Length::Fill);
    container(column)
        .center_x(Length::Fill)
        .height(Length::Fill)
        .padding(c.scale(if compact { 10. } else { 22. }))
        .into()
}

fn edit_row<'a>(
    c: Context<'a>,
    entry: &'a ChannelEntry,
    index: usize,
    count: usize,
    editable: bool,
    compact: bool,
) -> Element<'a, UiMessage> {
    let info = column![
        c.label(format!("{:02}   {}", index + 1, entry.title), 18.),
        c.muted(
            if entry.locked {
                format!(
                    "{} · Required title · Can be moved",
                    duration(entry.duration_ms)
                )
            } else {
                duration(entry.duration_ms)
            },
            14.
        )
    ]
    .spacing(c.scale(4.))
    .width(Length::Fill);
    let mut actions = row![
        control(
            c,
            "Up",
            ChannelsMessage::TailMove(index, index.saturating_sub(1)),
            editable && index > 0,
            false
        ),
        control(
            c,
            "Down",
            ChannelsMessage::TailMove(index, index + 1),
            editable && index + 1 < count,
            false
        ),
    ]
    .spacing(c.scale(6.));
    if count >= 4 {
        actions = actions
            .push(control(
                c,
                "To start",
                ChannelsMessage::TailMove(index, 0),
                editable && index > 0,
                false,
            ))
            .push(control(
                c,
                "To end",
                ChannelsMessage::TailMove(index, count - 1),
                editable && index + 1 < count,
                false,
            ));
    }
    if !entry.locked {
        actions = actions.push(control(
            c,
            "Remove",
            ChannelsMessage::TailRemove(index),
            editable,
            false,
        ));
    }
    let row: Element<'a, UiMessage> =
        if compact || (count >= 4 && c.bounds.width < c.scale(840.)) {
            column![info, actions.wrap()].spacing(c.scale(8.)).into()
        } else {
            row![info, actions]
                .spacing(c.scale(12.))
                .align_y(Alignment::Center)
                .into()
        };
    panel(c, row)
}

fn comparison<'a>(
    c: Context<'a>,
    draft: &'a UpcomingDraft,
    compact: bool,
) -> Element<'a, UiMessage> {
    let mut before = column![c.muted("Before", 16.)]
        .spacing(c.scale(10.))
        .width(Length::Fill);
    let mut after = column![c.label("After", 16.).color(c.palette.accent)]
        .spacing(c.scale(10.))
        .width(Length::Fill);
    for (index, entry) in draft.before().iter().enumerate() {
        before = before
            .push(c.muted(format!("{:02}   {}", index + 1, entry.title), 16.));
    }
    for (index, id) in draft.order.iter().enumerate() {
        if let Some(entry) = draft.entry(*id) {
            let mut title =
                c.label(format!("{:02}   {}", index + 1, entry.title), 16.);
            if draft
                .before()
                .get(index)
                .is_none_or(|item| item.occurrence_id != *id)
            {
                title = title.color(c.palette.accent);
            }
            after = after.push(title);
        }
    }
    if draft.order.is_empty() {
        after = after.push(c.label(
            if draft.base.has_started {
                "Stop after the current title"
            } else {
                "No titles left"
            },
            16.,
        ));
    }
    if compact {
        panel(c, column![after, before].spacing(c.scale(18.)))
    } else {
        panel(c, row![before, after].spacing(c.scale(20.)))
    }
}
