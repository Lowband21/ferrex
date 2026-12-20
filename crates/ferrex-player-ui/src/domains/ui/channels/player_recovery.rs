//! Block transport input while a channel request needs attention.
//! Recovery acts only on the delivery that opened the question.
use super::*;
use crate::domains::ui::{
    theme::Button,
    widgets::keyboard_action::{
        keyboard_action_with_id, keyboard_action_with_id_and_focus_ring,
    },
};
use iced::widget::column;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Advance {
    Title,
    Replay,
    End,
    Turn { can_skip_title: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    epoch: Uuid,
    attempt: u64,
    directive: Uuid,
    session: Uuid,
    revision: u64,
    mode: u64,
    active_ticket: Option<Uuid>,
    request: Option<Uuid>,
    personal: bool,
    unresolved: bool,
    advance: Option<Advance>,
}

#[derive(Debug, Clone, Copy)]
pub enum Choice {
    Retry(Target),
    Skip(Target),
    SkipTitle(Target),
    Exit(Target),
    Cancel(Uuid),
    Finish(Uuid),
}

impl Target {
    fn capture(
        state: &State,
        session: &ChannelSessionDocument,
    ) -> Option<Self> {
        let channels = &state.domains.ui.state.channels;
        let player = &state.domains.player.state;
        let engine::PlaybackContext::Channel(ticket) = &player.playback_context
        else {
            return None;
        };
        let mode = personal_playback::authoritative_mode(channels);
        let (id, revision, active_ticket, request, unresolved, advance) =
            match session {
                ChannelSessionDocument::Finite(run) => {
                    let advance = run.ticket.as_ref().and_then(|ticket| {
                        let entry = run.lineup.entries.get(run.cursor)?;
                        if ticket.occurrence_id != entry.occurrence_id
                            || run.status == ChannelSessionStatus::Exhausted
                        {
                            return None;
                        }
                        Some(if run.cursor + 1 == run.lineup.entries.len() {
                            Advance::End
                        } else {
                            Advance::Title
                        })
                    });
                    (
                        run.id,
                        run.revision,
                        run.ticket.as_ref().map(|t| t.directive_id),
                        channels
                            .commands
                            .pending
                            .as_ref()
                            .map(|r| r.command_id),
                        channels.recovery_needs_retry(),
                        advance,
                    )
                }
                ChannelSessionDocument::Personal(run) => {
                    let advance = run.ticket.as_ref().and_then(|_| {
                        if run.replaying_item() {
                            channels
                                .personal
                                .item_navigation
                                .then_some(Advance::Replay)
                        } else {
                            Some(Advance::Turn {
                                can_skip_title:
                                    personal_playback::can_skip_failed_title(
                                        state, run,
                                    ),
                            })
                        }
                    });
                    (
                        run.id,
                        run.revision,
                        run.ticket.as_ref().map(|t| t.ticket.directive_id),
                        channels
                            .personal_runtime
                            .as_ref()
                            .and_then(|rt| rt.commands.pending.as_ref())
                            .map(|r| r.command_id),
                        channels.personal_playback.recovery_needs_retry(),
                        advance,
                    )
                }
            };
        Some(Self {
            epoch: channels.epoch,
            attempt: player.playback_attempt,
            directive: ticket.directive_id,
            session: id,
            revision,
            mode: mode.revision,
            active_ticket,
            request,
            unresolved,
            personal: matches!(session, ChannelSessionDocument::Personal(_)),
            advance: advance.filter(|_| {
                !unresolved
                    && id == ticket.session_id
                    && active_ticket == Some(ticket.directive_id)
                    && mode.active_channel_id == Some(ticket.channel_id)
                    && (channels.device_id.is_nil()
                        || mode.device_id == Some(channels.device_id))
            }),
        })
    }
    fn busy(self, channels: &ChannelsState) -> bool {
        if self.personal {
            channels.personal_playback.is_sending()
        } else {
            channels.busy
        }
    }
    fn question(self, channels: &ChannelsState) -> Option<Uuid> {
        channels
            .recovery_end
            .filter(|(_, target)| *target == self)
            .map(|(token, _)| token)
    }
}

pub(super) fn choose(state: &mut State, choice: Choice) -> DomainUpdateResult {
    let none = || DomainUpdateResult::task(Task::none());
    if !player_recovery_visible(state) {
        return none();
    }
    let Some(current) = remote_playback::queue_session(state)
        .and_then(|session| Target::capture(state, &session))
    else {
        return none();
    };
    let channels = &mut state.domains.ui.state.channels;
    if current.busy(channels) {
        return none();
    }
    let question = current.question(channels);
    let skip = match choice {
        Choice::Cancel(id) if question == Some(id) => {
            channels.recovery_end = None;
            return none();
        }
        Choice::Finish(id) if question == Some(id) => true,
        Choice::SkipTitle(target)
            if target == current
                && question.is_none()
                && matches!(
                    current.advance,
                    Some(Advance::Turn {
                        can_skip_title: true
                    })
                ) =>
        {
            channels.recovery_end = None;
            return DomainUpdateResult::task(
                personal_playback::skip_failed_title(state),
            );
        }
        Choice::Skip(target) if target == current && question.is_none() => {
            match current.advance {
                None => return none(),
                Some(Advance::End) => {
                    channels.recovery_end = Some((Uuid::new_v4(), current));
                    return none();
                }
                Some(_) => true,
            }
        }
        Choice::Retry(target) if target == current && question.is_none() => {
            channels.recovery_end = None;
            return update(
                state,
                if current.personal {
                    ChannelsMessage::PersonalPlayback(
                        personal_playback::Message::Retry,
                    )
                } else {
                    ChannelsMessage::RetryCommand
                },
            );
        }
        Choice::Exit(target) if target == current && question.is_none() => {
            false
        }
        _ => return none(),
    };
    channels.recovery_end = None;
    update(
        state,
        if current.personal {
            ChannelsMessage::PersonalPlayback(
                personal_playback::Message::RecoverControl { skip },
            )
        } else {
            ChannelsMessage::RecoverControl { skip }
        },
    )
}

pub(crate) fn with_player_recovery<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let channels = &state.domains.ui.state.channels;
    let controller = &channels.personal_playback;
    let Some(problem) = controller
        .error
        .as_ref()
        .map(ToString::to_string)
        .or_else(|| channels.error.clone())
    else {
        // Healthy channel information belongs to the requested lineup panel.
        // This wrapper owns blocking recovery only, on every player root.
        return content;
    };
    let Some((_, _, title)) = remote_playback::descriptor(state) else {
        return content;
    };
    let Some(session) = remote_playback::queue_session(state) else {
        return content;
    };
    let Some(target) = Target::capture(state, &session) else {
        return content;
    };
    let sizes = &state.domains.ui.state.size_provider;
    let scale = sizes.scale;
    let token = target.question(channels);
    let tv = state.interface_mode.is_tenfoot();
    let body = sizes.scale_font(if tv { 22.0 } else { 16.0 });
    let heading = sizes.scale_font(if tv { 27.0 } else { 20.0 });
    let palette = authoring::personal::PresentationContext::new(state).palette;
    let mut status = column![text(title).size(heading)].spacing(8.0 * scale);
    status = status.push(text(if token.is_some() {
        "Skip the last title? This ends the lineup without marking the title as watched.".into()
    } else { problem }).size(body));
    if target.unresolved {
        status = status.push(text("Retry checks the original request. Exit checks it before leaving the channel.").size(body));
    } else if token.is_none() && target.active_ticket == Some(target.directive)
    {
        let current = match &session {
            ChannelSessionDocument::Finite(run) => run
                .lineup
                .entries
                .get(run.cursor)
                .filter(|entry| {
                    run.ticket.as_ref().is_some_and(|ticket| {
                        ticket.occurrence_id == entry.occurrence_id
                    })
                })
                .map(|entry| (&entry.title, run.position_ms)),
            ChannelSessionDocument::Personal(run) => run
                .current_turn
                .as_ref()
                .and_then(|turn| turn.items.get(usize::from(run.item_index)))
                .filter(|entry| {
                    run.ticket.as_ref().is_some_and(|ticket| {
                        ticket.ticket.occurrence_id == entry.occurrence_id
                    }) && !run.item_withdrawn(entry.occurrence_id)
                })
                .map(|entry| (&entry.title, run.position_ms)),
        };
        if let Some((title, position)) =
            current.filter(|(title, _)| !title.trim().is_empty())
        {
            let label = if position >= 1_000 {
                format!(
                    "{title} · Saved at {}",
                    authoring::personal::guide_clock(position)
                )
            } else {
                title.clone()
            };
            status = status.push(text(label).size(body).color(palette.accent));
        }
        let (position, next) = match session {
            ChannelSessionDocument::Finite(session) => {
                let next = session
                    .lineup
                    .entries
                    .get(session.cursor.saturating_add(1));
                (
                    Some(format!(
                        "Title {} of {}",
                        session.cursor.saturating_add(1),
                        session.lineup.entries.len()
                    )),
                    next.map(|item| format!("Up next · {}", item.title)),
                )
            }
            ChannelSessionDocument::Personal(session) => {
                let replay = session.replaying_item();
                let position = session.current_turn.as_ref().map(|turn| {
                    if replay {
                        "Replaying an earlier title".to_owned()
                    } else {
                        format!(
                            "Title {} of {} in this turn",
                            usize::from(session.item_index) + 1,
                            turn.items.len()
                        )
                    }
                });
                let next = session
                    .next_item
                    .as_ref()
                    .or_else(|| {
                        session
                            .current_turn
                            .as_ref()?
                            .items
                            .get(usize::from(session.item_index) + 1)
                    })
                    .map(|item| {
                        let title =
                            if session.item_withdrawn(item.occurrence_id) {
                                "Unavailable programme"
                            } else {
                                item.title.as_str()
                            };
                        format!("Up next · {title}")
                    })
                    .or_else(|| {
                        if session.future.stale {
                            return None;
                        }
                        let item =
                            session.future.turns.first()?.items.first()?;
                        Some(format!("Next turn preview · {}", item.title))
                    });
                (position, next)
            }
        };
        for line in [position, next].into_iter().flatten() {
            status = status.push(text(line).size(body));
        }
        if matches!(target.advance, Some(Advance::Turn { .. })) {
            status = status.push(
                text("Next turn saves the rest of this turn for later.")
                    .size(body),
            );
        }
    }
    let message = |choice| -> DomainMessage {
        UiMessage::from(ChannelsMessage::PlayerRecovery(choice)).into()
    };
    let back = message(token.map_or(Choice::Exit(target), Choice::Cancel));
    let busy = target.busy(channels);
    let actions = {
        let action = |label,
                      event: DomainMessage,
                      id|
         -> Element<'a, DomainMessage> {
            let primary =
                matches!(id, "channel-player-retry" | "channel-player-cancel");
            let style = if busy {
                Button::Disabled
            } else if primary {
                Button::Primary
            } else {
                Button::Secondary
            };
            let button = button(text(label).size(body))
                .style(style.style())
                .padding(12.0 * scale)
                .on_press_maybe((!busy).then_some(event.clone()));
            if busy {
                button.into()
            } else if primary {
                keyboard_action_with_id_and_focus_ring(
                    button,
                    event,
                    scale,
                    id,
                    palette.background,
                )
            } else {
                keyboard_action_with_id(button, event, scale, id)
            }
        };
        let mut choices = row![].spacing(10.0 * scale);
        if let Some(token) = token {
            choices = choices
                .push(action(
                    "Cancel",
                    message(Choice::Cancel(token)),
                    "channel-player-cancel",
                ))
                .push(action(
                    "Skip last title",
                    message(Choice::Finish(token)),
                    "channel-player-confirm",
                ));
        } else {
            choices = choices.push(action(
                if busy { "Checking…" } else { "Retry" },
                message(Choice::Retry(target)),
                "channel-player-retry",
            ));
            if let Some(advance) = target.advance {
                let label = match advance {
                    Advance::Title => "Skip title",
                    Advance::End => "Skip last title",
                    Advance::Replay => "Next title",
                    Advance::Turn { can_skip_title } => {
                        if can_skip_title {
                            choices = choices.push(action(
                                "Skip title",
                                message(Choice::SkipTitle(target)),
                                "channel-player-skip-title",
                            ));
                        }
                        "Next turn"
                    }
                };
                choices = choices.push(action(
                    label,
                    message(Choice::Skip(target)),
                    "channel-player-skip",
                ));
            }
            choices = choices.push(action(
                "Exit channel",
                message(Choice::Exit(target)),
                "channel-player-exit",
            ));
        }
        choices.wrap()
    };
    let details = container(scrollable(status).height(Length::Shrink))
        .max_height((state.window_size.height * 0.5).max(72.0 * scale));
    let surface: Element<'a, DomainMessage> =
        container(column![details, actions].spacing(16.0 * scale))
            .padding(16.0 * scale)
            .max_width((if tv { 780.0 } else { 680.0 }) * scale)
            .style(super::super::theme::resolved_modal_style(
                crate::infra::design_tokens::SurfaceTokens::from_sizes(sizes),
            ))
            .into();
    let surface = super::super::shell_ui::remote_scope::player_recovery(
        state,
        surface,
        iced::widget::Id::from(if token.is_some() {
            "channel-player-cancel"
        } else {
            "channel-player-retry"
        }),
        back,
    );
    crate::domains::ui::widgets::modal_scope::optional_modal_scope(
        content,
        Some(
            container(surface)
                .center(Length::Fill)
                .padding(12.0 * scale)
                .into(),
        ),
        |_, _, _, _| None,
    )
}
