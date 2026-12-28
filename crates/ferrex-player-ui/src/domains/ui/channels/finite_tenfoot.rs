//! The TV editor uses the same draft and admission checks as the explicit
//! Desktop handoff. Neither an edit nor a preview starts playback.
#[path = "finite_tenfoot_upcoming.rs"]
mod upcoming;
use super::{Palette, entry_row_with_mode, label, status};
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        channels::{
            ChannelEntry, ChannelSessionStatus, ChannelsMessage, ChannelsState,
            authoring, lineup, selected_session,
        },
        messages::UiMessage,
        views::components::primitives::couch_helper,
        widgets::keyboard_action::couch_action,
    },
    state::State,
};
use ferrex_player_kit::Icon;
use iced::{
    Border, Element, Length,
    widget::{Id, button, column, container, row, scrollable},
};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct FiniteAction {
    pub id: Id,
    pub title: String,
    /// What only helps has a sign in front of its word instead of a ground.
    pub sign: Option<Icon>,
    pub message: Option<DomainMessage>,
    pub primary: bool,
    pub retain_focus: bool,
}
impl FiniteAction {
    fn helps(mut self, sign: Icon) -> Self {
        self.sign = Some(sign);
        self
    }
}
fn id(channel: Option<Uuid>, action: impl std::fmt::Display) -> Id {
    Id::from(format!(
        "tenfoot-finite:{}:{action}",
        channel.unwrap_or(Uuid::nil())
    ))
}
fn action(
    s: &ChannelsState,
    name: &str,
    title: &str,
    message: ChannelsMessage,
    enabled: bool,
    primary: bool,
) -> FiniteAction {
    FiniteAction {
        id: id(s.selected, name),
        title: title.into(),
        sign: None,
        message: enabled.then(|| DomainMessage::Ui(message.into())),
        primary,
        retain_focus: primary,
    }
}

/// Presentation admission only. No request is prepared here, and recovery
/// routes through the controller's original pending/save identifiers.
pub fn finite_tenfoot_actions(
    s: &ChannelsState,
    editor: Option<DomainMessage>,
) -> Vec<FiniteAction> {
    if let Some(draft) = &s.upcoming {
        return upcoming::actions(s, draft);
    }
    if let Some(token) = s.ending_lineup() {
        return vec![
            action(
                s,
                "keep-watching",
                "Cancel",
                ChannelsMessage::GuideNext(lineup::GuideAdvance::Cancel(token)),
                true,
                true,
            ),
            action(
                s,
                "skip-last",
                "Skip last title",
                ChannelsMessage::GuideNext(lineup::GuideAdvance::Finish(token)),
                !s.busy
                    && s.commands.pending.is_none()
                    && s.refresh_request.is_none(),
                false,
            ),
        ];
    }
    if let Some(order) = s.reviewing_saved_order() {
        return vec![
            action(
                s,
                "cancel-update",
                "Cancel",
                ChannelsMessage::SavedOrder(lineup::OrderAction::Cancel(order)),
                true,
                true,
            ),
            action(
                s,
                "start-updated",
                "Start updated lineup",
                ChannelsMessage::SavedOrder(lineup::OrderAction::Start(order)),
                true,
                false,
            ),
        ];
    }
    let mut actions = vec![
        action(
            s,
            "back",
            "Back to channels",
            ChannelsMessage::PersonalDirectory,
            true,
            false,
        )
        .helps(Icon::ArrowLeft),
    ];
    let idle = !s.busy
        && !s.reconcile_pending
        && s.commands.pending.is_none()
        && s.save_attempt.is_none()
        && s.archive_request.is_none()
        && s.preview_request.is_none()
        && s.refresh_request.is_none();
    let session = selected_session(s);
    if let Some(definition) = s
        .definitions
        .iter()
        .find(|definition| Some(definition.id) == s.selected)
    {
        if let Some(command) = lineup::takeover(s) {
            actions.push(action(
                s,
                "takeover",
                "Move playback here",
                command,
                idle,
                true,
            ));
        }
        let resumable = session.is_some_and(|session| {
            session.has_started
                && session.status != ChannelSessionStatus::Exhausted
                && !session.lineup.entries.is_empty()
        });
        let order = s.saved_order();
        if s.available
            && !definition.archived
            && (resumable || order.is_none())
            && (resumable || !definition.preview.entries.is_empty())
        {
            let (name, title, message) = if s
                .mode
                .mode
                .active_channel_id
                .is_some()
                && s.mode.mode.active_channel_id != s.selected
            {
                ("switch", "Switch channel", ChannelsMessage::Switch)
            } else if resumable {
                ("resume", "Resume channel", ChannelsMessage::Resume)
            } else {
                ("start", super::start_label(session), ChannelsMessage::Start)
            };
            actions.push(action(
                s,
                name,
                title,
                message,
                idle && !s.device_id.is_nil(),
                true,
            ));
        }
        if s.available
            && !definition.archived
            && s.draft.is_none()
            && session.is_some_and(
                crate::domains::ui::channels::has_editable_upcoming,
            )
        {
            actions.push(
                action(
                    s,
                    "upcoming",
                    "Edit upcoming",
                    ChannelsMessage::BeginTailEdit,
                    idle && crate::domains::ui::channels::upcoming_editable(s),
                    false,
                )
                .helps(Icon::ListOrdered),
            );
        }
        if let Some(order) = order {
            actions.push(action(
                s,
                "review-updated",
                "Review updated lineup",
                ChannelsMessage::SavedOrder(lineup::OrderAction::Review(order)),
                idle,
                !resumable,
            ));
        }
    }
    if s.selected.is_some() && s.mode.mode.active_channel_id == s.selected {
        if let (Some(label), Some(delivery)) =
            (super::skip_label(session), s.guide_delivery())
        {
            actions.push(action(
                s,
                "next",
                label,
                ChannelsMessage::GuideNext(lineup::GuideAdvance::Request(
                    delivery,
                )),
                idle,
                false,
            ));
        }
        actions.push(action(
            s,
            "exit",
            "Exit channel",
            ChannelsMessage::Exit,
            idle,
            false,
        ));
    }
    if let Some(request) = &s.commands.pending {
        actions.push(action(
            s,
            &format!("retry:{}", request.command_id),
            "Retry original action",
            ChannelsMessage::RetryCommand,
            !s.busy,
            false,
        ));
        actions.push(
            action(
                s,
                "recover",
                "Reload channels",
                ChannelsMessage::Recover,
                !s.busy,
                false,
            )
            .helps(Icon::RefreshCw),
        );
    } else {
        actions.push(
            action(
                s,
                "refresh",
                "Refresh",
                ChannelsMessage::Refresh,
                !s.busy
                    && s.archive_request.is_none()
                    && s.preview_request.is_none()
                    && s.save_attempt.is_none(),
                false,
            )
            .helps(Icon::RefreshCw),
        );
    }
    if let Some(attempt) = &s.save_attempt {
        let title = match attempt.phase {
            authoring::Phase::Unknown => Some("Retry original save"),
            authoring::Phase::ReadbackRequired => Some("Verify saved channel"),
            _ => None,
        };
        if let Some(title) = title {
            actions.push(action(
                s,
                &format!("save:{}", attempt.id),
                title,
                ChannelsMessage::Save,
                !s.busy && s.commands.pending.is_none(),
                false,
            ));
        }
    }
    for attempt in &s.unresolved_saves {
        actions.push(action(
            s,
            &format!("retained-save:{}", attempt.id),
            &format!(
                "{} · {}",
                attempt.retry_label(),
                attempt.preview.request.title
            ),
            ChannelsMessage::RetryRetainedSave(attempt.id),
            idle,
            false,
        ));
    }
    if s.selected.is_some_and(|id| !s.personal.guide.can_edit(id)) {
        return actions;
    }
    if idle
        && s.available
        && editor.is_some()
        && s.draft.is_none()
        && s.definitions
            .iter()
            .any(|d| Some(d.id) == s.selected && !d.archived)
    {
        actions.push(
            action(
                s,
                "edit-here",
                "Edit saved lineup",
                lineup::tv::bind(s, ChannelsMessage::Edit),
                true,
                false,
            )
            .helps(Icon::Pencil),
        );
    }
    actions.push(FiniteAction {
        id: id(s.selected, "editor"),
        title: if s.draft.is_some() {
            "Continue edit in Desktop mode".into()
        } else {
            "Edit lineup in Desktop mode".into()
        },
        sign: Some(Icon::Monitor),
        message: if idle { editor } else { None },
        primary: false,
        retain_focus: false,
    });
    actions
}

fn program(s: &ChannelsState) -> &[ChannelEntry] {
    s.displayed_session()
        .map(|session| session.lineup.entries.as_slice())
        .or_else(|| {
            s.definitions
                .iter()
                .find(|definition| Some(definition.id) == s.selected)
                .map(|definition| definition.preview.entries.as_slice())
        })
        .unwrap_or(&[])
}
/// Register these IDs in Foundation's selected finite-channel native scope.
#[cfg(test)]
pub fn finite_tenfoot_focus_ids(
    s: &ChannelsState,
    editor: Option<DomainMessage>,
) -> Vec<Id> {
    let mut ids = finite_tenfoot_actions(s, editor)
        .into_iter()
        .filter(|action| action.message.is_some() || action.retain_focus)
        .map(|action| action.id)
        .collect::<Vec<_>>();
    ids.extend(
        program(s).iter().map(|entry| {
            id(s.selected, format!("item:{}", entry.occurrence_id))
        }),
    );
    ids
}
pub fn finite_tenfoot_preferred_focus(
    s: &ChannelsState,
    editor: Option<DomainMessage>,
) -> Id {
    if let Some(draft) = &s.upcoming {
        return upcoming::preferred(s, draft);
    }
    let actions = finite_tenfoot_actions(s, editor);
    actions
        .iter()
        .find(|action| {
            action.message.is_some()
                && matches!(
                    action.message,
                    Some(DomainMessage::Ui(UiMessage::Channels(
                        ChannelsMessage::RetryCommand
                    )))
                )
        })
        .or_else(|| actions.iter().find(|action| action.primary))
        .map(|action| action.id.clone())
        .unwrap_or_else(|| id(s.selected, "back"))
}
fn control<'a>(
    root: &'a State,
    p: Palette,
    action: &FiniteAction,
) -> Element<'a, DomainMessage> {
    let sizes = &root.domains.ui.state.size_provider;
    let message = action.message.clone();
    let highlight = action.primary && message.is_some();
    let control = if let Some(sign) = action.sign {
        couch_helper(sizes, sign, action.title.clone(), 24.0)
    } else {
        button(label(root, action.title.clone(), 24.0))
            .padding([sizes.scale(12.0), sizes.scale(18.0)])
            .style(move |_, status| button::Style {
                background: Some(p.surface.into()),
                text_color: if status == button::Status::Disabled {
                    p.muted.scale_alpha(0.5)
                } else {
                    p.text
                },
                border: Border {
                    color: if highlight || status == button::Status::Hovered {
                        p.accent
                    } else {
                        p.line
                    },
                    width: if highlight { 2.0 } else { 1.0 },
                    ..Default::default()
                },
                ..Default::default()
            })
    };
    let element = container(control.on_press_maybe(message.clone()))
        .id(action.id.clone())
        .width(Length::Shrink);
    match message {
        Some(message) => {
            couch_action(element, message, sizes.scale(1.0), action.id.clone())
        }
        None if action.retain_focus => couch_action(
            element,
            DomainMessage::NoOp,
            sizes.scale(1.0),
            action.id.clone(),
        ),
        None => element.into(),
    }
}

/// The saved source and the current session have separate editing actions.
pub fn finite_tenfoot_view<'a>(
    root: &'a State,
    editor: Option<DomainMessage>,
    editor_reason: Option<&'a str>,
) -> Element<'a, DomainMessage> {
    let s = &root.domains.ui.state.channels;
    if let Some(draft) = &s.upcoming {
        return upcoming::view(root, draft);
    }
    let p = Palette::new(root);
    let sizes = &root.domains.ui.state.size_provider;
    let definition = s
        .definitions
        .iter()
        .find(|definition| Some(definition.id) == s.selected);
    let reviewing = s.reviewing_saved_order().is_some();
    let session = s.displayed_session();
    let c = authoring::personal::PresentationContext::new(root);
    let mut heading = row![]
        .align_y(iced::Alignment::Center)
        .spacing(c.scale(22.));
    if let Some(d) = definition
        && c.bounds.width > c.scale(740.)
    {
        heading = heading.push(
            authoring::personal::guide_cover(
                c,
                d.id,
                &d.preview.request.title,
                c.scale(126.),
                c.scale(84.),
            )
            .map(|_| DomainMessage::NoOp),
        );
    }
    heading = heading.push(
        c.label(
            definition
                .map(|d| d.preview.request.title.as_str())
                .unwrap_or("Lineup"),
            36.,
        )
        .width(Length::Fill),
    );
    let mut content = column![heading].spacing(c.scale(18.));
    if lineup::takeover(s).is_some() {
        content=content.push(c.muted("Another device is using Channels. Moving playback here will stop it there.",23.));
    }
    if s.ending_lineup().is_some() {
        content = content.push(c.label(lineup::ENDING, 24.).color(p.accent));
    }
    let mut controls = row![].spacing(sizes.scale(16.0));
    for action in finite_tenfoot_actions(s, editor) {
        controls = controls.push(control(root, p, &action));
    }
    if !reviewing
        && s.ending_lineup().is_none()
        && !s.busy
        && s.commands.pending.is_none()
        && let Some(d) = definition.filter(|d| !d.archived)
    {
        use crate::domains::ui::artwork::{self, Entity};
        controls = controls.push(
            crate::domains::ui::sharing::channel_entry(
                root,
                d.id,
                &d.preview.request.title,
                true,
            )
            .map(DomainMessage::Ui),
        );
        controls = controls.push(
            artwork::entry(
                root,
                Entity::Channel(d.id),
                &d.preview.request.title,
                s.personal.guide.can_edit(d.id),
            )
            .map(DomainMessage::Ui),
        );
    }
    content = content.push(controls.wrap());
    if !reviewing
        && s.ending_lineup().is_none()
        && let Some(reason) = editor_reason
    {
        content = content.push(label(root, reason, 24.0).color(p.muted));
    }
    for notice in [
        s.error.as_ref(),
        s.runtime_notice.as_ref(),
        s.preview_notice.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        content = content.push(label(root, notice, 24.0).color(p.muted));
    }
    if s.commands.pending.is_some() {
        content = content.push(label(
            root,
            if s.busy {
                "Waiting for the server to confirm playback…"
            } else {
                "This action is unconfirmed. Retry checks the same action."
            },
            24.0,
        ));
    }
    if let Some(attempt) = &s.save_attempt {
        content = content.push(label(
            root,
            format!(
                "{}  ·  {} in the lineup",
                attempt.preview.request.title,
                attempt.preview.entries.len()
            ),
            26.0,
        ));
        content = content.push(label(root, match attempt.phase {
            authoring::Phase::Pending => "Saving your lineup…",
            authoring::Phase::Unknown => "Your save is unconfirmed. Retrying won’t make another copy.",
            authoring::Phase::Verifying => "Checking the saved lineup…",
            authoring::Phase::ReadbackRequired => "The saved result needs verification.",
        }, 24.0));
    }
    if s.upcoming_applied {
        content = content.push(
            c.label("Upcoming changes applied to this run.", 23.)
                .color(p.accent),
        );
    }
    if s.draft.is_some() {
        content = content.push(
            label(root, "Your edits are kept but haven’t been applied.", 24.0)
                .color(p.muted),
        );
    }
    if s.busy || s.refresh_request.is_some() {
        content = content.push(label(root, "Checking this channel…", 26.0));
    } else if !s.available {
        content = content.push(label(
            root,
            "Lineups aren’t available on this server.",
            26.0,
        ));
    } else if definition.is_none() {
        content =
            content.push(label(root, "This channel is unavailable.", 26.0));
    }
    if reviewing {
        content = content
            .push(c.label("Updated lineup", 28.).color(p.accent))
            .push(c.label(s.review_explanation(), 24.));
        if let Some(d) = definition {
            for warning in &d.preview.warnings {
                content = content.push(c.muted(warning, 22.));
            }
        }
    } else if let Some(definition) = definition {
        let viewing_status = match session
            .filter(|session| session.has_started && !definition.archived)
        {
            Some(session) => match session.status {
                ChannelSessionStatus::Playing => "Playing",
                ChannelSessionStatus::Paused => "Paused",
                ChannelSessionStatus::Exhausted => "Finished",
                ChannelSessionStatus::NeedsAttention => "Needs attention",
            },
            None => status(definition, session),
        };
        let viewing_status = s.saved_status(definition, viewing_status);
        content = content.push(
            label(root, format!("{viewing_status} · Stops at the end"), 26.0)
                .color(p.muted),
        );
        if let Some(session) = session.filter(|session| {
            session.lineup.definition_revision != definition.revision
        }) {
            let hint = if s.mode.mode.active_channel_id.is_some() {
                "Exit the selected channel to start the updated lineup."
            } else if session.has_started
                && session.status != ChannelSessionStatus::Exhausted
            {
                "The saved lineup has changed. Resume keeps this order and your place."
            } else {
                "Review the updated lineup before you start."
            };
            content = content.push(label(root, hint, 24.));
        }
    }
    let current = session
        .filter(|session| {
            session.has_started
                && session.status != ChannelSessionStatus::Exhausted
        })
        .map(|session| session.cursor);
    let entries = program(s);
    for (index, heading) in lineup::display_order(session, entries.len()) {
        let entry = &entries[index];
        if let Some(heading) = heading {
            content = content.push(c.label(heading, 28.).color(p.accent));
        }
        let position = session
            .filter(|session| session.cursor == index)
            .map(|session| session.position_ms);
        let row = entry_row_with_mode(
            root,
            p,
            entry,
            index,
            current == Some(index),
            if reviewing {
                Some(entry.resume_position_ms)
            } else {
                position
            },
            true,
        )
        .map(DomainMessage::Ui);
        content = content.push(couch_action(
            row,
            lineup::Programme::target(s, entry)
                .map(|t| {
                    DomainMessage::Ui(ChannelsMessage::Programme(t).into())
                })
                .unwrap_or(DomainMessage::NoOp),
            sizes.scale(1.0),
            id(s.selected, format!("item:{}", entry.occurrence_id)),
        ));
    }
    if program(s).is_empty() {
        content = content.push(label(
            root,
            "No playable titles in this lineup.",
            26.0,
        ));
    }
    container(scrollable(content).id(id(
        s.selected,
        if reviewing {
            "updated-scroll"
        } else {
            "scroll"
        },
    )))
    .padding(sizes.scale(32.0))
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| p.panel(p.background))
    .into()
}

#[cfg(test)]
#[path = "finite_tenfoot_tests.rs"]
mod tests;
