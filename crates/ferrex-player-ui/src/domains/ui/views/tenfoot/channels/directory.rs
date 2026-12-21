//! Remote-first browsing shares the same rows, selection and archive guard
//! as the desktop guide. Only the explicit editor handoff changes modes.
use super::{EditorTarget, controls};
use crate::{
    common::messages::DomainMessage,
    domains::ui::channels::authoring::personal::{
        self, Message, PersonalState, PresentationContext,
        guide::{Action, Filter},
        model::{ChannelRow, FocusKey, ReadTarget},
    },
};
use iced::{
    Alignment, Border, Element, Length,
    widget::{column, container, responsive, row, scrollable},
};

pub(super) fn view<'a>(
    state: &'a PersonalState,
    c: PresentationContext<'a>,
    editor: impl Fn(EditorTarget) -> Option<DomainMessage> + Copy + 'a,
) -> Element<'a, DomainMessage> {
    responsive(move |bounds| contents(state, c.measured(bounds), editor)).into()
}

pub(super) fn keyboard<'a>(
    c: PresentationContext<'a>,
    visit: uuid::Uuid,
    query: &str,
    placeholder: &str,
    context: String,
) -> Element<'a, DomainMessage> {
    use crate::domains::search::keyboard::TenFootKeyboardKey as K;
    let keyboard = crate::domains::ui::views::tenfoot::search::keyboard::render(
        c.root,
        |row, col| {
            iced::widget::Id::from(format!("channel-guide-key:{row}:{col}"))
        },
        move |key| {
            let label = if key == K::Done {
                "Cancel".into()
            } else {
                key.label()
            };
            (
                label,
                controls::message(Message::Guide(Action::Key(visit, key))),
                false,
            )
        },
    );
    let text = if query.is_empty() { placeholder } else { query }.to_owned();
    let view = column![c.muted(context, 21.), c.label(text, 32.), keyboard]
        .spacing(c.scale(18.));
    container(scrollable(view).id("tenfoot-channels-find"))
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(c.scale(24.))
        .style(move |_| c.palette.panel(c.palette.background))
        .into()
}

fn contents<'a>(
    state: &'a PersonalState,
    c: PresentationContext<'a>,
    editor: impl Fn(EditorTarget) -> Option<DomainMessage> + Copy + 'a,
) -> Element<'a, DomainMessage> {
    let narrow = c.bounds.width < c.scale(720.0);
    let loading = state.reads.in_flight(&ReadTarget::Directory);
    let guide = &state.guide;
    if let Some((visit, query)) = &guide.finding {
        let count = guide.matching(&state.channels, query).len();
        return keyboard(
            c,
            *visit,
            query,
            "Find a channel or programme",
            format!(
                "{}   ·   {count} {}",
                guide.filter.label(),
                if count == 1 { "match" } else { "matches" }
            ),
        );
    }
    let mut top = row![
        c.label("Your channels", 38.0),
        controls::action(c, "Refresh", Message::Load, !loading, false),
    ]
    .spacing(c.scale(22.0))
    .align_y(Alignment::Center);
    let finite = &c.root.domains.ui.state.channels;
    let resume = finite.has_lineup_changes();
    let has_draft = state.draft.is_some() || resume;
    let choosing = guide.creating || state.channels.is_empty() && !loading;
    if !state.channels.is_empty() {
        top = top.push(controls::domain_action(
            c,
            personal::focus_id(&FocusKey::NewChannel),
            if choosing {
                "Show guide"
            } else if has_draft {
                "Continue or create"
            } else {
                "New channel"
            },
            Some(controls::message(Message::Guide(Action::Create))),
            false,
        ));
    }
    let mut content = column![top.wrap()].spacing(c.scale(18.));
    if finite.guide_save_checks().next().is_some() {
        content = content.push(c.muted("A lineup save needs checking. Open it to review the order before retrying.", 22.));
    }
    for save in finite.guide_save_checks() {
        content = content.push(controls::action(
            c,
            format!("Check save · {}", save.preview.request.title),
            Message::Guide(Action::CheckLineupSave(save.id)),
            !finite.busy && finite.commands.pending.is_none(),
            false,
        ));
    }
    if !choosing && (finite.upcoming.is_some() || finite.save_attempt.is_some())
    {
        content = content.push(controls::action(
            c,
            if finite.upcoming.is_some() {
                "Continue upcoming changes"
            } else {
                "Check lineup save"
            },
            Message::Guide(Action::ContinueLineup),
            true,
            true,
        ));
    }
    if choosing {
        content = content.push(creation(state, c, editor, resume));
    }
    if loading || !state.capability_checked && state.error.is_none() {
        content = content.push(c.muted("Checking channels…", 24.0));
    } else if state.capability_checked && state.limits.is_none() {
        content = content.push(
            c.muted("Only fixed lineups are available on this server.", 22.0),
        );
    }
    if let Some(feedback) = &guide.feedback {
        content = content.push(c.muted(feedback, 22.));
    }
    if !choosing && !state.channels.is_empty() {
        let mut filters = row![].spacing(c.scale(12.));
        for filter in Filter::ALL {
            filters = filters.push(controls::action(
                c,
                filter.label(),
                Message::Guide(Action::Show(filter)),
                true,
                guide.filter == filter,
            ));
        }
        if state.channels.len() >= 4 || !guide.query.trim().is_empty() {
            filters = filters.push(controls::action(
                c,
                "Find",
                Message::Guide(Action::Find),
                true,
                false,
            ));
        }
        if !guide.query.trim().is_empty() {
            filters = filters.push(controls::action(
                c,
                format!("Clear search “{}”", guide.query.trim()),
                Message::Guide(Action::Search(String::new())),
                true,
                false,
            ));
        }
        content = content.push(filters.wrap());
    }
    let channels = guide.rows(&state.channels);
    if !choosing
        && channels.is_empty()
        && state.capability_checked
        && !loading
        && state.error.is_none()
    {
        let copy = if guide.filter == Filter::All
            && guide.query.is_empty()
            && state.channels.iter().all(|row| row.archived)
        {
            "All your channels are archived. Choose Archived to restore one."
        } else if guide.filter == Filter::Archived && guide.query.is_empty() {
            "No archived channels. Archive one from the guide to keep it here."
        } else {
            "No matching channels. Try All or clear your search."
        };
        content = content.push(c.muted(copy, 24.));
    }
    if !choosing {
        for channel in channels {
            content = content.push(channel_card(state, c, channel, narrow));
        }
    }
    content = content.push(controls::errors(state, c));
    let content = container(content)
        .padding([c.scale(24.0), c.scale(if narrow { 16.0 } else { 32.0 })]);
    container(scrollable(content).id("tenfoot-channels-directory"))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| c.palette.panel(c.palette.background))
        .into()
}

fn creation<'a>(
    state: &'a PersonalState,
    c: PresentationContext<'a>,
    editor: impl Fn(EditorTarget) -> Option<DomainMessage>,
    resume: bool,
) -> Element<'a, DomainMessage> {
    use crate::domains::ui::channels::mark::Starter;
    use ferrex_player_api::channels::ChannelPresetV1;
    let gap = c.scale(20.);
    let width = if c.bounds.width >= c.scale(860.) {
        (c.bounds.width - c.scale(66.) - gap) / 2.
    } else {
        c.bounds.width - c.scale(66.)
    };
    let mut choices = row![].spacing(gap);
    let choice = |style: Starter,
                  label: &'static str,
                  description: &'static str,
                  id: &'static str,
                  action: Option<DomainMessage>| {
        container(style.view(
            c,
            label,
            description,
            action,
            iced::widget::Id::from(id),
        ))
        .width(width.max(1.))
    };
    if personal::standard::following_entry(state) {
        choices = choices.push(choice(
            Starter::Following,
            "Continue following",
            "Return to your series search.",
            "tenfoot-channels-retained-draft",
            Some(controls::message(Message::Guide(Action::ContinueDraft))),
        ));
    } else if state.draft.is_some() {
        choices = choices.push(choice(
            Starter::Personal,
            "Continue draft",
            "Keep editing your personal channel.",
            "tenfoot-channels-retained-draft",
            editor(EditorTarget::RetainedChannelDraft).map(|_| {
                controls::message(Message::Guide(Action::ContinueDraft))
            }),
        ));
    } else if state.limits.is_some() {
        choices = choices.push(choice(
            Starter::Personal,
            "Personal channel",
            "Alternate shows as new episodes arrive.",
            "tenfoot-personal-editor",
            editor(EditorTarget::NewPersonalChannel)
                .map(|_| controls::message(Message::New)),
        ));
    }
    let reruns = ChannelPresetV1::FavoriteReruns;
    if state.draft.is_none()
        && editor(EditorTarget::ChannelPreset(reruns)).is_some()
    {
        choices = choices.push(choice(
            Starter::Reruns,
            "Favorite reruns",
            "Shuffle favorites with separate progress.",
            "tenfoot-reruns",
            Some(controls::message(Message::NewPreset(reruns))),
        ));
    }
    let lineup = EditorTarget::Lineup { resume };
    let order = c.root.domains.ui.state.channels.upcoming.is_some();
    choices = choices.push(choice(
        Starter::Lineup,
        if order {
            "Continue upcoming changes"
        } else if c.root.domains.ui.state.channels.save_attempt.is_some() {
            "Check lineup save"
        } else if resume {
            "Continue lineup"
        } else {
            "Build a lineup"
        },
        if resume {
            "Return to your changes."
        } else if editor(lineup).is_none() {
            "Enable a library to make a lineup."
        } else {
            "Choose a fixed play order that stops at the end."
        },
        "tenfoot-lineup-editor",
        if order {
            Some(controls::message(Message::Guide(Action::ContinueLineup)))
        } else {
            editor(lineup).map(|_| {
                controls::message(Message::Guide(if resume {
                    Action::ContinueLineup
                } else {
                    Action::NewLineup
                }))
            })
        },
    ));
    if !resume && state.collection_lineups && editor(lineup).is_some() {
        choices = choices.push(choice(
            Starter::Collection,
            "Lineup from a collection",
            "Review the order of a private collection.",
            "tenfoot-channel-collection",
            Some(controls::message(Message::Guide(Action::CollectionLineup))),
        ));
    }
    let follow = ChannelPresetV1::Following;
    if state.draft.is_none() && personal::standard::available(state, follow) {
        choices = choices.push(choice(
            Starter::Following,
            "Follow a series",
            "Keep up with shows using library progress.",
            "tenfoot-follow",
            Some(controls::message(Message::Guide(Action::FindSeries))),
        ));
        if state.following_channel.is_some() {
            choices = choices.push(controls::action(
                c,
                "Open Following",
                Message::NewPreset(follow),
                true,
                false,
            ));
        }
    }
    if !order && let Some(open) = editor(lineup) {
        choices = choices.push(controls::domain_action(
            c,
            iced::widget::Id::from("tenfoot-lineup-desktop"),
            if resume {
                "Continue lineup in Desktop mode"
            } else {
                "Build in Desktop mode"
            },
            Some(open),
            false,
        ));
    }
    column![
        c.muted(
            "Choose a starting point. Review what plays before you save.",
            23.
        ),
        choices.wrap()
    ]
    .spacing(c.scale(18.))
    .width(Length::Fill)
    .into()
}

fn channel_card<'a>(
    state: &'a PersonalState,
    c: PresentationContext<'a>,
    channel: &'a ChannelRow,
    narrow: bool,
) -> Element<'a, DomainMessage> {
    let guide = &state.guide;
    let facts = guide.facts.get(&channel.id);
    let active = facts.is_some_and(|f| f.selected);
    let sending = guide
        .sending
        .is_some_and(|(_, change)| change.id == channel.id);
    let card = personal::programme_link(state, c, channel, controls::message);
    let mut panel = column![].spacing(c.scale(14.));
    let choice = guide.offer(channel);
    let confirm = guide.confirm.filter(|a| a.id == channel.id);
    if let Some(change) = choice.filter(|_| confirm.is_none()) {
        let enabled = personal::can_archive(state, c.root, change);
        let action = controls::action(
            c,
            if channel.archived {
                "Restore"
            } else {
                "Archive"
            },
            Message::Guide(Action::Ask(change)),
            enabled,
            false,
        );
        if narrow {
            panel = panel.push(card).push(action);
        } else {
            panel = panel.push(
                row![card, action]
                    .align_y(Alignment::Center)
                    .spacing(c.scale(14.)),
            );
        }
    } else {
        panel = panel.push(card);
    }
    if let Some(change) = confirm {
        panel = panel
            .push(c.label(
                if change.archived {
                    format!(
                        "Archive “{}”? You can restore it later.",
                        channel.title
                    )
                } else {
                    format!("Return “{}” to your guide?", channel.title)
                },
                23.,
            ))
            .push(
                row![
                    controls::action(
                        c,
                        "Cancel",
                        Message::Guide(Action::Cancel),
                        true,
                        true
                    ),
                    controls::action(
                        c,
                        if change.archived {
                            "Archive channel"
                        } else {
                            "Restore channel"
                        },
                        Message::Guide(Action::Apply(change)),
                        personal::can_archive(state, c.root, change),
                        false
                    )
                ]
                .spacing(c.scale(16.))
                .wrap(),
            );
    } else if sending {
        panel = panel.push(c.muted("Updating channel…", 22.));
    }
    container(panel)
        .padding(c.scale(10.0))
        .width(Length::Fill)
        .style(move |_| container::Style {
            border: Border {
                color: c.palette.line,
                width: 1.,
                radius: 12.0.into(),
            },
            ..c.palette.panel(if active {
                c.palette.raised
            } else {
                c.palette.panel
            })
        })
        .into()
}
