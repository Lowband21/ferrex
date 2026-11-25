//! Couch projection of the existing finite controller. Editor actions are
//! supplied by Foundation's typed FiniteChannel editor/return admission.
use super::{Palette, entry_row_with_mode, label, status};
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        channels::{
            ChannelEntry, ChannelSessionStatus, ChannelsMessage, ChannelsState,
            authoring, selected_session,
        },
        messages::UiMessage,
        widgets::keyboard_action::keyboard_action_with_id,
    },
    state::State,
};
use iced::{
    Border, Element, Length,
    widget::{Id, button, column, container, row, scrollable},
};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct FiniteAction {
    pub id: Id,
    pub title: String,
    pub message: Option<DomainMessage>,
    pub primary: bool,
    pub retain_focus: bool,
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
    let mut actions = vec![action(
        s,
        "back",
        "Back to channels",
        ChannelsMessage::PersonalDirectory,
        true,
        false,
    )];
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
        let resumable = session.is_some_and(|session| {
            session.has_started
                && session.status != ChannelSessionStatus::Exhausted
                && !session.lineup.entries.is_empty()
        });
        if s.available
            && !definition.archived
            && (resumable || !definition.preview.entries.is_empty())
        {
            let (name, title, message) =
                if s.mode.mode.active_channel_id.is_some()
                    && s.mode.mode.active_channel_id != s.selected
                {
                    ("switch", "Switch channel", ChannelsMessage::Switch)
                } else if resumable {
                    ("resume", "Resume channel", ChannelsMessage::Resume)
                } else {
                    ("start", "Start channel", ChannelsMessage::Start)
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
        if session.is_some_and(|session| {
            session.lineup.definition_revision != definition.revision
        }) && authoring::can_install_definition(s, definition)
        {
            actions.push(action(
                s,
                "start-updated",
                "Start updated lineup",
                ChannelsMessage::Start,
                idle && !s.device_id.is_nil(),
                false,
            ));
        }
    }
    if s.selected.is_some() && s.mode.mode.active_channel_id == s.selected {
        actions.push(action(
            s,
            "next",
            "Next item",
            ChannelsMessage::Next,
            idle && session.is_some_and(|session| {
                session.ticket.is_some()
                    && session.status != ChannelSessionStatus::Exhausted
            }),
            false,
        ));
        actions.push(action(
            s,
            "exit",
            "Exit channels",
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
        actions.push(action(
            s,
            "recover",
            "Reload channels",
            ChannelsMessage::Recover,
            !s.busy,
            false,
        ));
    } else {
        actions.push(action(
            s,
            "refresh",
            "Refresh",
            ChannelsMessage::Refresh,
            !s.busy
                && s.archive_request.is_none()
                && s.preview_request.is_none()
                && s.save_attempt.is_none(),
            false,
        ));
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
            "Retry retained save",
            ChannelsMessage::RetryRetainedSave(attempt.id),
            idle,
            false,
        ));
    }
    actions.push(FiniteAction {
        id: id(s.selected, "editor"),
        title: if s.draft.is_some() || s.upcoming.is_some() {
            "Continue edit in Desktop mode".into()
        } else {
            "Edit program / upcoming in Desktop mode".into()
        },
        message: if idle { editor } else { None },
        primary: false,
        retain_focus: false,
    });
    actions
}

fn program(s: &ChannelsState) -> &[ChannelEntry] {
    selected_session(s)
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
    let control = button(label(root, action.title.clone(), 24.0))
        .on_press_maybe(message.clone())
        .padding([sizes.scale(12.0), sizes.scale(18.0)])
        .style(move |_, status| button::Style {
            background: Some(p.surface.into()),
            text_color: if status == button::Status::Disabled {
                p.muted.scale_alpha(0.5)
            } else {
                p.text
            },
            border: Border {
                color: if status == button::Status::Hovered {
                    p.accent
                } else {
                    p.line
                },
                width: 1.0,
                radius: 6.0.into(),
            },
            ..Default::default()
        });
    let element = container(control)
        .id(action.id.clone())
        .width(Length::Shrink);
    match message {
        Some(message) => keyboard_action_with_id(
            element,
            message,
            sizes.scale(1.0),
            action.id.clone(),
        ),
        None if action.retain_focus => keyboard_action_with_id(
            element,
            DomainMessage::NoOp,
            sizes.scale(1.0),
            action.id.clone(),
        ),
        None => element.into(),
    }
}

/// Always renders native recovery/Back. No legacy desktop fallback or inline
/// editor can be selected for a finite couch child.
pub fn finite_tenfoot_view<'a>(
    root: &'a State,
    editor: Option<DomainMessage>,
    editor_reason: Option<&'a str>,
) -> Element<'a, DomainMessage> {
    let s = &root.domains.ui.state.channels;
    let p = Palette::new(root);
    let sizes = &root.domains.ui.state.size_provider;
    let definition = s
        .definitions
        .iter()
        .find(|definition| Some(definition.id) == s.selected);
    let session = selected_session(s);
    let mut content = column![label(
        root,
        definition
            .map(|definition| definition.preview.request.title.as_str())
            .unwrap_or("Finite channel"),
        40.0
    )]
    .spacing(sizes.scale(22.0));
    let mut controls = row![].spacing(sizes.scale(16.0));
    for action in finite_tenfoot_actions(s, editor) {
        controls = controls.push(control(root, p, &action));
    }
    content = content.push(controls.wrap());
    if let Some(reason) = editor_reason {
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
        content = content.push(label(root,
        if s.busy { "Waiting for the original playback acknowledgement…" } else { "This action is not confirmed. Retry keeps its original request." }, 24.0));
    }
    if let Some(attempt) = &s.save_attempt {
        content = content.push(label(
            root,
            format!(
                "Retained program: {} · {} items",
                attempt.preview.request.title,
                attempt.preview.entries.len()
            ),
            26.0,
        ));
        content = content.push(label(root, match attempt.phase {
            authoring::Phase::Pending => "Saving the retained program…",
            authoring::Phase::Unknown => "Save is not confirmed. Retry uses the original save request.",
            authoring::Phase::Verifying => "Checking the saved program…",
            authoring::Phase::ReadbackRequired => "The saved result needs verification.",
        }, 24.0));
    }
    for attempt in &s.unresolved_saves {
        content = content.push(label(
            root,
            format!("Retained save: {}", attempt.preview.request.title),
            24.0,
        ));
    }
    if s.draft.is_some() || s.upcoming.is_some() {
        content = content.push(
            label(root, "Your edits are kept but haven’t been applied.", 24.0)
                .color(p.muted),
        );
    }
    if s.busy || s.refresh_request.is_some() {
        content = content.push(label(root, "Loading channel state…", 26.0));
    } else if !s.available {
        content = content.push(label(
            root,
            "Finite channels aren’t available on this server.",
            26.0,
        ));
    } else if definition.is_none() {
        content =
            content.push(label(root, "This channel is unavailable.", 26.0));
    }
    if let Some(definition) = definition {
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
        content = content.push(
            label(
                root,
                format!("{viewing_status} · Resumable · Stops at end"),
                26.0,
            )
            .color(p.muted),
        );
        if let Some(session) = session.filter(|session| {
            session.lineup.definition_revision != definition.revision
        }) {
            content = content.push(label(root, format!("Viewing revision {} · Saved revision {}. Resume keeps the viewing lineup.", session.lineup.definition_revision, definition.revision), 24.0));
        }
    }
    let current = session
        .filter(|session| {
            session.has_started
                && session.status != ChannelSessionStatus::Exhausted
        })
        .map(|session| session.cursor);
    for (index, entry) in program(s).iter().enumerate() {
        let position = session
            .filter(|session| session.cursor == index)
            .map(|session| session.position_ms);
        let row = entry_row_with_mode(
            root,
            p,
            entry,
            index,
            current == Some(index),
            position,
            true,
        )
        .map(DomainMessage::Ui);
        content = content.push(keyboard_action_with_id(
            row,
            DomainMessage::NoOp,
            sizes.scale(1.0),
            id(s.selected, format!("item:{}", entry.occurrence_id)),
        ));
    }
    if program(s).is_empty() {
        content = content.push(label(
            root,
            "No playable items in this finite lineup.",
            26.0,
        ));
    }
    container(scrollable(content).id(id(s.selected, "scroll")))
        .padding(sizes.scale(32.0))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| p.panel(p.background))
        .into()
}

#[cfg(test)]
#[path = "finite_tenfoot_tests.rs"]
mod tests;
