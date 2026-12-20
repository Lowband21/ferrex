//! Follow membership stays in the canonical cache and owner-bound detail context.
use super::controls;
use crate::{
    common::messages::DomainMessage,
    domains::ui::channels::authoring::personal::{
        Message, PersonalState, PresentationContext, model::WritePhase,
    },
    state::State,
};
use ferrex_model::SeriesID;
use iced::{Element, widget::column};

pub(super) fn available_action(
    state: &PersonalState,
    series: SeriesID,
) -> Option<Message> {
    if !state.capability_checked
        || !state.limits.as_ref().is_some_and(|l| l.follow)
        || state.pending_follow(series).is_some()
        || state
            .follow_context
            .as_ref()
            .is_none_or(|context| context.series_id != series)
        || state.following.error.is_some()
    {
        return None;
    }
    if state.following.get(series).is_some() {
        Some(Message::OpenFollowing(series))
    } else if state.following.loaded {
        Some(Message::Follow(series))
    } else {
        None
    }
}

pub fn follow_control(
    root: &State,
    series: SeriesID,
) -> Element<'_, DomainMessage> {
    let state = &root.domains.ui.state.channels.personal;
    let c = PresentationContext::new(root);
    if let Some(attempt) = state.pending_follow(series) {
        return if attempt.phase == WritePhase::Pending {
            c.muted("Following…", 24.0).into()
        } else {
            column![
                c.muted("Follow isn’t confirmed.", 24.0),
                controls::action(
                    c,
                    "Retry Follow",
                    Message::RetryWrite(attempt.command_id),
                    true,
                    false
                )
            ]
            .spacing(c.scale(12.0))
            .into()
        };
    }
    if state.capability_checked
        && !state.limits.as_ref().is_some_and(|l| l.follow)
    {
        return c
            .muted("Follow isn’t available on this server.", 24.0)
            .into();
    }
    if let Some(error) = &state.following.error {
        return column![
            c.muted(error, 24.0),
            controls::action(
                c,
                "Check Follow status",
                Message::RefreshFollowing,
                true,
                false
            )
        ]
        .spacing(c.scale(12.0))
        .into();
    }
    let Some(action) = available_action(state, series) else {
        return c.muted("Checking Follow status…", 24.0).into();
    };
    let following = matches!(action, Message::OpenFollowing(_));
    let mut content = column![controls::action(
        c,
        if following {
            "Following · Open channel"
        } else {
            "Follow"
        },
        action,
        true,
        following
    )]
    .spacing(c.scale(12.0));
    if let Some(failure) = state
        .writes
        .values()
        .find(|attempt| {
            attempt.phase == WritePhase::Rejected
                && state.follow_attempt_matches(attempt, series)
        })
        .and_then(|attempt| attempt.failure.as_ref())
    {
        content = content.push(c.muted(failure.to_string(), 22.0));
    }
    content.into()
}

/// Search series from the guide, preserving the same scoped pages and
/// membership operations as the desktop picker. Results never play on OK.
pub(super) fn picker<'a>(
    state: &'a PersonalState,
    c: PresentationContext<'a>,
) -> Element<'a, DomainMessage> {
    use crate::domains::ui::channels::authoring::personal::{
        guide::Action,
        model::{PickerTab, ReadTarget, SourceTarget},
        standard::{self, SeriesChoice},
    };
    use iced::{
        Alignment, Length,
        widget::{container, row, scrollable},
    };
    let gap = c.scale(16.);
    let mut content = column![].spacing(gap);
    if let Some((visit, query)) = &state.guide.finding {
        return super::directory::keyboard(
            c,
            *visit,
            query,
            "Find a series",
            "Search your series by title".into(),
        );
    }
    if let Some((id, choice)) = &state.guide.follow_choice {
        let item = choice.row(state);
        let back = controls::action(
            c,
            "Back to series",
            Message::Guide(Action::Cancel),
            true,
            false,
        );
        content = content.push(c.muted("Following", 22.));
        if let Some(item) = item {
            let mut info =
                column![c.label(format!("Follow {}?", item.title), 34.)]
                    .spacing(c.scale(6.))
                    .width(Length::Fill);
            if let Some(subtitle) = &item.subtitle {
                info = info.push(c.muted(subtitle, 22.));
            }
            let cover = c
                .artwork(
                    ferrex_model::MediaID::Series(choice.series),
                    format!("personal-picker:{:?}", choice.series),
                    98.,
                )
                .map(controls::message);
            let confirm = controls::action(
                c,
                "Follow series",
                Message::Guide(Action::ConfirmFollow(*id)),
                true,
                false,
            );
            let preview =
                row![cover, info].spacing(gap).align_y(Alignment::Center);
            content = content
                .push(preview)
                .push(c.muted("New episodes will join Following and use your regular watch progress.",23.))
                .push(row![back,confirm].spacing(gap).wrap());
        } else {
            content = content
                .push(
                    c.label("Following changed. Check this series again.", 26.),
                )
                .push(back);
        }
        return container(scrollable(content).id("tenfoot-confirm-follow"))
            .padding(c.scale(32.))
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
    }
    let page = state.picker_page();
    let busy = state.draft.as_ref().is_some_and(|draft| {
        state
            .reads
            .in_flight(&ReadTarget::Picker(draft.id, PickerTab::Series))
    });
    let query = &state.presentation.series_query;
    let pending = standard::pending_follow(state);
    let mut actions = row![
        controls::action(
            c,
            "Back to guide",
            if pending {
                Message::Back
            } else {
                Message::CancelEditing
            },
            true,
            false
        ),
        controls::action(
            c,
            "Find a series",
            Message::Guide(Action::Find),
            !pending,
            true
        )
    ]
    .spacing(gap);
    if !query.is_empty() {
        actions = actions.push(controls::action(
            c,
            "Clear search",
            Message::PickerQuery(String::new()),
            !pending,
            false,
        ));
    }
    content = content.push(actions.wrap()).push(c.label(
        if query.is_empty() {
            "Follow a series".to_owned()
        } else {
            format!("Results for “{query}”")
        },
        32.,
    ));
    if let Some((_, command, _)) = state.preset_follow
        && let Some(attempt) = state.writes.get(&command)
    {
        if attempt.unresolved() {
            if attempt.phase == WritePhase::Pending {
                content = content.push(c.muted("Following series…", 23.));
            } else {
                content = content
                    .push(c.muted("We couldn’t confirm this follow.", 23.))
                    .push(controls::action(
                        c,
                        "Retry original Follow",
                        Message::RetryWrite(command),
                        true,
                        true,
                    ));
            }
        } else if let Some(error) = &attempt.failure {
            content = content.push(c.muted(error.to_string(), 22.));
        }
    }
    if let Some(error) = &state.error {
        content = content.push(c.muted(error, 22.));
    }
    if let Some(error) = &state.following.error {
        content = content.push(c.muted(error, 22.)).push(controls::action(
            c,
            "Check Following",
            Message::RefreshFollowing,
            !state.reads.in_flight(&ReadTarget::Following),
            false,
        ));
    } else if !state.following.loaded
        || state.reads.in_flight(&ReadTarget::Following)
    {
        if !busy {
            content =
                content.push(c.muted("Checking which series you follow…", 22.));
        }
    } else if !pending && !busy && !page.items.is_empty() {
        content = content.push(c.muted(
            "Choose a show to keep up with new episodes in Following.",
            22.,
        ));
    }
    if let Some(error) = &page.error {
        content = content.push(c.muted(error, 22.)).push(controls::action(
            c,
            "Retry search",
            Message::PickerSearch,
            !busy,
            false,
        ));
    } else if busy {
        content = content.push(c.muted("Loading series…", 22.));
    } else if page.loaded && page.items.is_empty() {
        content =
            content.push(c.muted("No series found. Try another title.", 24.));
    }
    for item in &page.items {
        let SourceTarget::Series(series) = item.target else {
            continue;
        };
        let mut label = column![c.label(&item.title, 25.)]
            .spacing(c.scale(5.))
            .width(Length::Fill);
        if let Some(text) = &item.subtitle {
            label = label.push(c.muted(text, 20.));
        }
        let mut result = row![
            c.artwork(
                ferrex_model::MediaID::Series(series),
                format!("personal-picker:{series:?}"),
                62.
            )
            .map(controls::message),
            label,
        ]
        .spacing(gap)
        .align_y(Alignment::Center);
        if let Some(choice) = SeriesChoice::for_row(state, item) {
            let member = choice.channel.is_some();
            result = result.push(controls::action(
                c,
                if member {
                    "Open Following"
                } else {
                    "Follow…"
                },
                if member {
                    Message::ChooseFollowing(choice)
                } else {
                    Message::Guide(Action::ReviewFollow(choice))
                },
                true,
                false,
            ));
        }
        content = content.push(
            container(result)
                .padding(c.scale(12.))
                .style(move |_| c.palette.panel(c.palette.panel)),
        );
    }
    if page.cursor.is_some() {
        content = content.push(controls::action(
            c,
            "Show more",
            Message::PickerMore,
            !busy && !pending,
            false,
        ));
    }
    container(scrollable(content).id("tenfoot-follow-series"))
        .padding(c.scale(24.))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}
