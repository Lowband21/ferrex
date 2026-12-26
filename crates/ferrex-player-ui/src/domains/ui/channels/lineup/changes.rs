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
    let keep = draft.bind(ChannelsMessage::TailDiscardPrompt(false));
    let discard = draft.bind(ChannelsMessage::DiscardTail);
    let asks = draft.discarding() && !pending && !stale;
    let question = asks.then(|| Question {
        title: "Discard upcoming changes?".into(),
        copy: "You’ll lose the moves and removals in this draft. Your current run will stay as it is.",
        keep: ("Keep editing", keep),
        go: Some(("Discard changes", discard, editable)),
        danger: true,
    });
    let gap = c.scale(12.);
    let mut body = column![].width(Length::Fill).spacing(gap);
    let heading = if review {
        "Review changes"
    } else {
        "Edit upcoming"
    };
    let unconfirmed = s
        .upcoming_apply
        .as_ref()
        .is_some_and(|sent| sent.matches(draft));
    let recovering = pending || stale || unconfirmed;
    let mut top = row![].spacing(gap).align_y(Alignment::Center);
    if s.personal_finite && !c.root.interface_mode.is_tenfoot() {
        top = top.push(control(
            c,
            "Keep draft",
            ChannelsMessage::PersonalDirectory,
            !s.busy,
            false,
        ));
    }
    top = top.push(c.label(heading, 26.).width(Length::Fill));
    if !recovering {
        top = top.push(control(
            c,
            "Refresh",
            ChannelsMessage::Refresh,
            !s.busy,
            false,
        ));
    }
    body = body.push(top);
    if let Some(error) = &s.error {
        body = body.push(c.label(error.as_str(), 16.));
    }
    if let Some(notice) = &s.runtime_notice {
        body = body.push(c.muted(notice.as_str(), 15.));
    }
    if s.busy {
        body = body.push(c.muted("Checking your session…", 15.));
    }
    let mut tools = row![].spacing(c.scale(8.)).align_y(Alignment::Center);
    let controls: Element<'a, UiMessage> = if recovering {
        if pending {
            let note = if unconfirmed {
                "Retry sends the same request. Reload checks the saved order before discarding your local changes."
            } else {
                "Finish the previous channel action before changing the order."
            };
            body = body.push(c.muted(note, 15.));
        } else {
            body = body.push(c.muted(
                "This session changed. Reload it before making more changes.",
                15.,
            ));
        }
        if pending {
            tools = tools.push(control(
                c,
                "Retry",
                ChannelsMessage::RetryCommand,
                !s.busy,
                true,
            ));
        }
        tools = tools.push(control(
            c,
            "Discard changes and reload",
            ChannelsMessage::ReloadUpcoming(draft.id),
            s.upcoming_reload_allowed(draft.id),
            !pending,
        ));
        tools.wrap().into()
    } else {
        let (word, leave) = if draft.is_dirty() {
            ("Discard changes…", ChannelsMessage::TailDiscardPrompt(true))
        } else {
            ("Cancel", ChannelsMessage::DiscardTail)
        };
        let leave = control(c, word, leave, editable, false);
        tools = tools.push(control(
            c,
            "Undo last change",
            ChannelsMessage::UndoTail,
            editable && draft.can_undo(),
            false,
        ));
        if review {
            tools = tools.push(control(
                c,
                "Back to editing",
                ChannelsMessage::EditTail,
                editable,
                false,
            ));
        }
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
        ends(leave, tools.push(next).wrap())
            .gap(gap)
            .keep(c.scale(90.))
            .wraps()
            .into()
    };
    if let Some(channel) = selected {
        let session = &draft.base;
        let mut summary =
            column![c.label(channel.preview.request.title.as_str(), 21.)]
                .spacing(c.scale(6.));
        if session.has_started
            && let Some(entry) = session.lineup.entries.get(session.cursor)
        {
            summary = summary
                .push(
                    c.facts(
                        [
                            fact(
                                Icon::Play,
                                format!("Current programme · {}", entry.title),
                            )
                            .primary(),
                            fact(
                                Icon::Clock,
                                format!(
                                    "{}:{:02}",
                                    session.position_ms / 60_000,
                                    session.position_ms / 1000 % 60
                                ),
                            ),
                        ],
                        16.,
                    ),
                )
                .push(c.explanation(
                    "Only the upcoming titles in this run will change.",
                    15.,
                ));
        } else {
            summary=summary.push(c.explanation("You can change the first title until playback starts. The saved channel keeps its original order.",15.));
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
                    body =
                        body.push(edit_row(c, entry, index, count, editable));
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
    let footer = container(scrollable(controls).id("upcoming-session-actions"))
        .max_height((c.bounds.height * 0.4).max(c.scale(48.)))
        .padding(c.scale(8.))
        .width(Length::Fill)
        .style(move |_| c.palette.panel(c.palette.panel));
    let column = column![body, footer]
        .spacing(gap)
        .max_width(c.scale(1060.))
        .height(Length::Fill);
    let page = container(column)
        .center_x(Length::Fill)
        .height(Length::Fill)
        .padding(c.scale(if compact { 10. } else { 22. }));
    over(page, question.map(|question| ask(c.root, question)))
}

fn edit_row<'a>(
    c: Context<'a>,
    entry: &'a ChannelEntry,
    index: usize,
    count: usize,
    editable: bool,
) -> Element<'a, UiMessage> {
    let mut details = vec![fact(Icon::Clock, duration(entry.duration_ms))];
    if entry.locked {
        details
            .push(fact(Icon::Lock, "Required title · Can be moved").primary());
    }
    let info = column![
        c.label(format!("{:02}   {}", index + 1, entry.title), 18.),
        c.facts(details, 14.),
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
    } else if !c.root.interface_mode.is_tenfoot() {
        // Keep each move in the same column across required and optional rows.
        let kit = c.root.domains.ui.state.size_provider.kit();
        actions = actions.push(
            action(&kit, "Required title")
                .only_icon(Icon::Lock)
                .quiet()
                .disabled(true),
        );
    }
    let row = ends(info, actions.wrap())
        .gap(c.scale(12.))
        .keep(c.scale(186.))
        .wraps();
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
