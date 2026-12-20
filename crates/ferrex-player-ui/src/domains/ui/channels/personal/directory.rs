//! The directory is shared by saved finite and personal channels. A row
//! opens the board only, leaving all playback transitions explicit.
use super::{
    Message, PersonalState,
    guide::{Action, Facts, Filter, send},
    model::{ChannelRow, ReadTarget},
    visual::{self, Context},
};
use crate::domains::ui::{
    artwork::{self, Entity, Variant},
    channels::mark,
    widgets::keyboard_action::keyboard_action_with_id,
};
use ferrex_player_api::channels::ChannelPresetV1;
use iced::{
    Alignment, Border, Element, Font, Length, Theme,
    widget::{
        button, column, container, progress_bar, row, scrollable, text_input,
    },
};
use uuid::Uuid;

pub(super) fn cover<'a>(
    c: Context<'a>,
    id: Uuid,
    title: &str,
    width: f32,
    height: f32,
) -> Element<'a, Message> {
    let entity = Entity::Channel(id);
    let variant = c
        .root
        .domains
        .ui
        .state
        .artwork
        .presentations
        .get(&entity)
        .and_then(|p| {
            if p.thumbnail.is_some() {
                Some(Variant::Thumbnail)
            } else if p.backdrop.is_some() {
                Some(Variant::Backdrop)
            } else if p.poster.is_some() {
                Some(Variant::Poster)
            } else {
                None
            }
        });
    match variant {
        Some(v) => {
            let w = if v == Variant::Poster {
                height * 2. / 3.
            } else {
                width
            };
            container(
                artwork::entity_image(c.root, entity, v, None, w, height)
                    .map(|_| Message::Noop),
            )
            .center_x(width)
            .center_y(height)
            .into()
        }
        None => mark::mark(title, width, height),
    }
}

pub(super) fn clock(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn details(row: &ChannelRow, facts: Option<&Facts>) -> String {
    let mut title = if row.personal {
        "Personal".to_owned()
    } else {
        "Lineup".to_owned()
    };
    if let Some(f) = facts {
        let label = match (row.personal, f.count == 1) {
            (true, true) => "source",
            (true, false) => "sources",
            (false, true) => "title",
            (false, false) => "titles",
        };
        title.push_str(&format!("  ·  {} {label}", f.count));
        if !row.archived
            && let Some(note) = f.note
        {
            title.push_str(&format!("  ·  {note}"));
        }
    }
    if row.archived {
        title.push_str("  ·  Archived");
    }
    title
}

fn entry<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
    channel: &'a ChannelRow,
) -> Element<'a, Message> {
    let p = c.palette;
    let guide = &state.guide;
    let info = guide.facts.get(&channel.id);
    let current = info.is_some_and(|f| f.selected);
    let compact = c.bounds.width < c.scale(540.);
    let mut labels = column![
        c.label(details(channel, info), 13.).color(if current {
            p.accent
        } else {
            p.muted
        }),
        c.label(&channel.title, 20.).font(Font {
            weight: iced::font::Weight::Semibold,
            ..Font::DEFAULT
        })
    ]
    .spacing(c.scale(4.))
    .width(Length::Fill);
    if !channel.archived
        && let Some(f) = info
    {
        if let Some(title) = &f.title {
            labels = labels.push(c.muted(title, 15.));
        }
        if f.position >= 1000 {
            let mut line = row![
                c.label(format!("Resume at {}", clock(f.position)), 13.)
                    .color(p.accent)
            ]
            .spacing(c.scale(12.))
            .align_y(Alignment::Center);
            if let Some(duration) = f.duration.filter(|d| *d > 0)
                && !compact
            {
                line = line.push(
                    progress_bar(
                        0.0..=1.0,
                        (f.position as f32 / duration as f32).min(1.),
                    )
                    .girth(c.scale(4.))
                    .length(c.scale(94.)),
                );
            }
            labels = labels.push(line);
        }
    }
    let mut content = row![]
        .spacing(c.scale(18.))
        .align_y(Alignment::Center)
        .width(Length::Fill);
    if !compact {
        content = content.push(cover(
            c,
            channel.id,
            &channel.title,
            c.scale(112.),
            c.scale(76.),
        ));
    }
    content = content.push(labels);
    let offer = guide.offer(channel);
    let waiting = state.reads.in_flight(&ReadTarget::Directory);
    let sending = guide.sending.is_some_and(|(_, a)| a.id == channel.id);
    let editing = if channel.personal {
        state
            .draft
            .as_ref()
            .and_then(|d| d.editing)
            .is_some_and(|(id, _)| id == channel.id)
    } else {
        let s = &c.root.domains.ui.state.channels;
        s.draft
            .as_ref()
            .and_then(|d| d.editing)
            .is_some_and(|(id, _)| id == channel.id)
            || (s.selected == Some(channel.id) && s.upcoming.is_some())
    };
    let busy = waiting
        || guide.sending.is_some()
        || state.playback_pending.is_some()
        || editing;
    let confirm = guide.confirm.filter(|change| change.id == channel.id);
    let mut panel = column![].spacing(c.scale(12.)).width(Length::Fill);
    let option = offer.filter(|_| confirm.is_none()).map(|change| {
        c.action(
            if channel.archived {
                "Restore"
            } else {
                "Archive"
            },
            send(Action::Ask(change)),
            !busy,
            false,
        )
    });
    let event = Message::Open(channel.id);
    let body: Element<'a, Message> = if channel.archived || sending {
        content.into()
    } else {
        let button = button(content)
            .padding(c.scale(4.))
            .width(Length::Fill)
            .on_press(event.clone())
            .style(move |_: &Theme, status| button::Style {
                text_color: p.ink,
                background: (status == button::Status::Hovered)
                    .then_some(p.raised.into()),
                border: iced::border::rounded(6.0),
                ..Default::default()
            });
        keyboard_action_with_id(
            button,
            event.clone(),
            c.scale(1.),
            super::action_id(&event),
        )
    };
    if let Some(option) = option {
        if compact {
            panel = panel.push(body).push(option);
        } else {
            panel = panel.push(
                row![body, option]
                    .align_y(Alignment::Center)
                    .spacing(c.scale(12.)),
            );
        }
    } else {
        panel = panel.push(body);
    }
    if let Some(change) = confirm {
        panel = panel
            .push(c.label(
                if change.archived {
                    "Move this channel to Archived? You can restore it later."
                } else {
                    "Return this channel to your guide?"
                },
                15.,
            ))
            .push(
                row![
                    c.action("Cancel", send(Action::Cancel), true, false),
                    c.action(
                        if change.archived {
                            "Archive channel"
                        } else {
                            "Restore channel"
                        },
                        send(Action::Apply(change)),
                        !busy,
                        true
                    )
                ]
                .spacing(c.scale(10.))
                .wrap(),
            );
    } else if sending {
        panel = panel.push(c.muted("Updating channel…", 14.));
    }
    container(panel)
        .padding(c.scale(12.))
        .style(move |_| container::Style {
            border: Border {
                color: if current { p.accent } else { p.line },
                width: if current { 1.5 } else { 0.7 },
                radius: 12.0.into(),
            },
            ..p.panel(p.panel)
        })
        .width(Length::Fill)
        .into()
}

fn starter<'a>(
    c: Context<'a>,
    title: &'static str,
    explanation: &'static str,
    message: Message,
    enabled: bool,
) -> Element<'a, Message> {
    use crate::common::ui_utils::{Icon, icon_text_with_size};
    use iced::Color;
    let p = c.palette;
    let (glyph, ink) = match message {
        Message::New => (Icon::Repeat, Color::from_rgb8(114, 221, 204)),
        Message::NewPreset(ChannelPresetV1::FavoriteReruns) => {
            (Icon::Star, Color::from_rgb8(243, 181, 137))
        }
        Message::NewPreset(ChannelPresetV1::Following) => {
            (Icon::Tv, Color::from_rgb8(195, 220, 145))
        }
        _ => (Icon::ListVideo, Color::from_rgb8(168, 186, 255)),
    };
    let ink = if enabled { ink } else { p.muted };
    let header = row![
        icon_text_with_size(glyph, c.scale(21.)).color(ink),
        c.label(title, 17.)
            .font(Font {
                weight: iced::font::Weight::Semibold,
                ..Font::DEFAULT
            })
            .width(Length::Fill),
        icon_text_with_size(Icon::ChevronRight, c.scale(17.)).color(ink)
    ]
    .align_y(Alignment::Center)
    .spacing(c.scale(10.));
    let body = column![header, c.muted(explanation, 14.)]
        .width(Length::Fill)
        .spacing(c.scale(7.));
    let action = button(body)
        .padding(c.scale(14.))
        .width(Length::Fill)
        .on_press_maybe(enabled.then(|| message.clone()))
        .style(move |_, status| {
            let hovered = matches!(
                status,
                button::Status::Hovered | button::Status::Pressed
            );
            button::Style {
                background: Some(
                    if hovered { p.raised } else { p.panel }.into(),
                ),
                text_color: p.ink,
                border: Border {
                    color: if hovered { ink } else { p.line },
                    width: 1.,
                    radius: 10.0.into(),
                },
                ..Default::default()
            }
        });
    if enabled {
        let id = super::action_id(&message);
        keyboard_action_with_id(action, message, c.scale(1.), id)
    } else {
        action.into()
    }
}

fn creation<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
) -> Element<'a, Message> {
    let s = &c.root.domains.ui.state.channels;
    let has_library = c
        .root
        .domains
        .library
        .state
        .libraries
        .iter()
        .any(|l| l.enabled);
    let mut choices =
        column![c.label("Make a channel", 21.)].spacing(c.scale(12.));
    if let Some(draft) = &state.draft {
        choices = choices
            .push(c.muted(
                if draft.title.trim().is_empty() {
                    "Untitled personal channel"
                } else {
                    &draft.title
                },
                15.,
            ))
            .push(c.action(
                "Continue draft",
                send(Action::ContinueDraft),
                true,
                true,
            ));
    } else if state.limits.is_some() {
        choices=choices.push(starter(c,"Personal channel",
            "Take turns across series and collections. New episodes can join as you watch.",Message::New,true));
    } else if state.capability_checked {
        choices = choices
            .push(c.muted("This server supports fixed lineups only.", 15.));
    }
    if s.draft.is_some() || s.upcoming.is_some() {
        choices = choices.push(c.action(
            "Continue lineup changes",
            send(Action::ContinueLineup),
            true,
            true,
        ));
    } else {
        choices=choices.push(starter(c,"Build a lineup",if has_library{
            "Pick titles or use filters. Review the play order. Playback stops at the end."
        }else{"Enable a library to make a lineup."},send(Action::NewLineup),has_library&&!s.busy));
    }
    if state.draft.is_none() {
        let mut title = true;
        for (preset, label, hint) in [
            (
                ChannelPresetV1::Following,
                if state.following_channel.is_some() {
                    "Open Following"
                } else {
                    "Follow a series"
                },
                "Keep up with new episodes using your regular watch progress.",
            ),
            (
                ChannelPresetV1::FavoriteReruns,
                "Favorite reruns",
                "Revisit favorites with separate progress.",
            ),
        ] {
            if super::standard::descriptor(state, preset).is_some() {
                if title {
                    choices = choices.push(c.label("Quick starts", 18.));
                    title = false;
                }
                choices = choices.push(starter(
                    c,
                    label,
                    hint,
                    Message::NewPreset(preset),
                    super::standard::available(state, preset),
                ));
            }
        }
    }
    choices.width(Length::Fill).into()
}

pub(super) fn view<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
) -> Element<'a, Message> {
    let p = c.palette;
    let guide = &state.guide;
    let loading = state.reads.in_flight(&ReadTarget::Directory);
    let wide = c.bounds.width >= c.scale(910.);
    let rows = guide.rows(&state.channels);
    let mut header = row![c.action(
        if loading { "Refreshing…" } else { "Refresh" },
        Message::Load,
        !loading,
        false
    )]
    .spacing(c.scale(12.))
    .align_y(Alignment::Center);
    let unfinished = state.draft.is_some()
        || c.root.domains.ui.state.channels.draft.is_some()
        || c.root.domains.ui.state.channels.upcoming.is_some();
    let make_now = state.channels.is_empty() && !loading;
    if !wide && !make_now {
        header = header.push(c.action(
            if guide.creating {
                "Show guide"
            } else if unfinished {
                "Drafts"
            } else {
                "New channel"
            },
            send(Action::Create),
            true,
            !guide.creating,
        ));
    }
    let title = c.label("Channels", 28.);
    let mut content = column![].width(Length::Fill).spacing(c.scale(15.));
    if c.bounds.width < c.scale(500.) {
        content = content.push(title).push(header.wrap());
    } else {
        content = content.push(
            row![title.width(Length::Fill), header].align_y(Alignment::Center),
        );
    }
    if (!wide && guide.creating) || make_now {
        content = content.push(creation(state, c));
    }
    if let Some(message) = &guide.feedback {
        content = content.push(c.label(message, 15.).color(p.accent));
    }
    content = content.push(visual::errors(state, c));
    if loading && state.channels.is_empty() {
        content = content.push(c.muted("Checking your channels…", 16.));
    }
    if !state.channels.is_empty() {
        if state.channels.len() >= 4 || !guide.query.is_empty() {
            let mut search = row![
                text_input("Find a channel or programme", &guide.query)
                    .id(iced::widget::Id::from("channel-guide-search"))
                    .on_input(|q| send(Action::Search(q)))
                    .padding(c.scale(11.))
                    .size(c.scale(16.))
                    .style(move |theme, status| {
                        let mut input = text_input::default(theme, status);
                        input.placeholder = p.muted;
                        input.value = p.ink;
                        input.background = p.panel.into();
                        input.border.radius = 8.0.into();
                        input
                    })
            ]
            .spacing(c.scale(8.))
            .align_y(Alignment::Center);
            if !guide.query.is_empty() {
                search = search.push(c.action(
                    "Clear",
                    send(Action::Search(String::new())),
                    true,
                    false,
                ));
            }
            content = content.push(search);
        }
        let mut tabs = row![].spacing(c.scale(8.));
        for filter in Filter::ALL {
            let count = state
                .channels
                .iter()
                .filter(|row| filter.includes(row))
                .count();
            if count != 0 || filter == guide.filter || filter == Filter::All {
                tabs = tabs.push(c.action(
                    format!("{}  {count}", filter.label()),
                    send(Action::Show(filter)),
                    true,
                    filter == guide.filter,
                ));
            }
        }
        content = content.push(tabs.wrap());
        if rows.is_empty() {
            content=content.push(c.muted(if guide.query.is_empty() && guide.filter==Filter::All{
                "All your channels are archived. Choose Archived to restore one."
            }else{"No matching channels. Try another name or filter."},16.));
        }
        for channel in rows {
            content = content.push(entry(state, c, channel));
        }
    }
    // Keep actions and focus outlines clear of the overlaid scrollbar.
    let gutter = iced::Padding::ZERO.right(c.scale(16.));
    let content = container(content).width(Length::Fill).padding(gutter);
    let body: Element<'a, Message> = if wide && !make_now {
        row![
            scrollable(content).height(Length::Fill).width(Length::Fill),
            scrollable(
                container(creation(state, c))
                    .width(Length::Fill)
                    .padding(gutter)
            )
            .height(Length::Fill)
            .width(c.scale(340.))
        ]
        .spacing(c.scale(18.))
        .height(Length::Fill)
        .into()
    } else {
        scrollable(content).height(Length::Fill).into()
    };
    container(body)
        .padding(c.inset())
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| p.panel(p.background))
        .into()
}
