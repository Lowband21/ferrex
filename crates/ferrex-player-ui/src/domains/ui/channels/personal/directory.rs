//! The directory is shared by saved finite and personal channels. A row
//! opens the board only, leaving all playback transitions explicit.
use super::{
    Message, PersonalState,
    guide::{Action, Facts, Filter, send},
    model::{ChannelRow, ReadTarget},
    visual::{self, Context},
};
use crate::domains::ui::views::components::metadata::{self, Fact, fact};
use crate::domains::ui::{
    artwork::{self, Entity, Variant},
    channels::mark,
    theme,
    widgets::keyboard_action::keyboard_action_with_id,
};
use ferrex_player_api::{
    channels::ChannelPresetV1, sharing::SharingVisibility,
};
use ferrex_player_kit::{Icon, Kit, picture};
use iced::{
    Alignment, Element, Length, Size, Theme,
    font::Weight,
    widget::{
        button, column, container, progress_bar, row, scrollable, text_input,
    },
};
use uuid::Uuid;

pub(crate) fn cover<'a>(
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
        None => {
            let size = Size::new(width, height);
            mark::mark(title, size, picture::corner(size))
        }
    }
}

pub(crate) fn clock(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn details(row: &ChannelRow, info: Option<&Facts>) -> Vec<Fact> {
    let kind = if row.personal {
        fact(Icon::Repeat, "Personal")
    } else {
        fact(Icon::ListVideo, "Lineup")
    };
    let mut items = vec![kind.primary()];
    if let Some(f) = info {
        let label = match (row.personal, f.count == 1) {
            (true, true) => "source",
            (true, false) => "sources",
            (false, true) => "title",
            (false, false) => "titles",
        };
        let sign = if row.personal {
            Icon::Layers
        } else {
            Icon::Film
        };
        items.push(fact(sign, format!("{} {label}", f.count)));
        if let Some(access) = &f.access {
            let icon = match access.visibility {
                SharingVisibility::Private => Icon::Lock,
                SharingVisibility::Shared => Icon::Users,
                SharingVisibility::Public => Icon::Globe,
            };
            items.push(fact(
                icon,
                crate::domains::ui::sharing::label(access.visibility),
            ));
            if let Some(progress) = access.channel_progress
                && access.visibility != SharingVisibility::Private
            {
                use ferrex_core::api::types::sharing::ChannelProgress;
                let label = match progress {
                    ChannelProgress::Shared => "Shared progress",
                    ChannelProgress::Individual => "Individual progress",
                };
                items.push(fact(Icon::History, label));
            } else if !access.is_owner {
                items.push(fact(Icon::Eye, "View only"));
            }
        }
        if !row.archived
            && let Some(note) = f.note
        {
            items.push(if f.selected {
                fact(Icon::CircleDot, note).active()
            } else {
                fact(Icon::Info, note)
            });
        }
    }
    if row.archived {
        items.push(fact(Icon::Archive, "Archived"));
    }
    items
}

/// Install the action outside any message mapping. The controller reads
/// the concrete DomainMessage from the same focus target as the pointer.
pub(crate) fn programme_link<'a, M: Clone + 'static>(
    state: &'a PersonalState,
    c: Context<'a>,
    channel: &'a ChannelRow,
    route: fn(Message) -> M,
) -> Element<'a, M> {
    let p = c.palette;
    let info = state.guide.facts.get(&channel.id);
    let current = info.is_some_and(|f| f.selected);
    let remote = c.root.interface_mode.is_tenfoot();
    let text_scale = if remote { 1.5 } else { 1. };
    let density = if remote { 1.4 } else { 1. };
    let compact = c.bounds.width < c.scale(if remote { 720. } else { 540. });
    let mut labels = column![
        if remote {
            Element::from(
                c.label(
                    metadata::plain(details(channel, info)),
                    13. * text_scale,
                )
                .color(if current {
                    p.accent
                } else {
                    p.muted
                }),
            )
        } else {
            c.facts(details(channel, info), 13.)
        },
        c.label(&channel.title, 20. * text_scale)
            .font(Kit::font(Weight::Semibold))
    ]
    .spacing(c.scale(4. * density))
    .width(Length::Fill);
    if !channel.archived
        && let Some(f) = info
    {
        if let Some(title) = &f.title {
            labels = labels.push(c.muted(title, 15. * text_scale));
        }
        if f.position >= 1000 {
            let mut line = row![
                c.label(
                    format!("Resume at {}", clock(f.position)),
                    13. * text_scale
                )
                .color(p.accent)
            ]
            .spacing(c.scale(12. * density))
            .align_y(Alignment::Center);
            if let Some(duration) = f.duration.filter(|d| *d > 0)
                && !compact
            {
                line = line.push(
                    progress_bar(
                        0.0..=1.0,
                        (f.position as f32 / duration as f32).min(1.),
                    )
                    .style(theme::Progress::style())
                    .girth(c.scale(4. * density))
                    .length(c.scale(94. * density)),
                );
            }
            labels = labels.push(line);
        }
    }
    let mut content = row![]
        .spacing(c.scale(18. * density))
        .align_y(Alignment::Center)
        .width(Length::Fill);
    if !compact {
        content = content.push(cover(
            c,
            channel.id,
            &channel.title,
            c.scale(112. * density),
            c.scale(76. * density),
        ));
    }
    content = content.push(labels);

    let content: Element<'a, Message> = content.into();
    let content = content.map(route);
    if channel.archived
        || state.guide.sending.is_some_and(|(_, a)| a.id == channel.id)
        || remote && channel.personal && state.limits.is_none()
    {
        return content;
    }
    let event = Message::Open(channel.id);
    let id = super::action_id(&event);
    let event = route(event);
    let button = button(content)
        .padding(c.scale(if remote { 10. } else { 4. }))
        .width(Length::Fill)
        .on_press(event.clone())
        .style(move |_: &Theme, status| button::Style {
            text_color: p.ink,
            background: match status {
                button::Status::Hovered => Some(p.raised.into()),
                button::Status::Pressed if !remote => {
                    Some(p.accent.scale_alpha(0.18).into())
                }
                _ => None,
            },
            border: iced::border::rounded(if remote { 6.0 } else { 0.0 }),
            ..Default::default()
        });
    keyboard_action_with_id(
        container(button).width(Length::Fill).id(id.clone()),
        event,
        c.scale(if remote { 1.5 } else { 1. }),
        id,
    )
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
    let compact = c.bounds.width < c.scale(390.);
    let offer = guide.offer(channel);
    let sending = guide.sending.is_some_and(|(_, a)| a.id == channel.id);
    let busy =
        offer.is_none_or(|change| !super::can_archive(state, c.root, change));
    let confirm = guide.confirm.filter(|change| change.id == channel.id);
    let mut panel = column![].spacing(c.scale(12.)).width(Length::Fill);
    let option = offer.filter(|_| confirm.is_none()).map(|change| {
        c.tool(
            if channel.archived {
                "Restore"
            } else {
                "Archive"
            },
            if channel.archived {
                Icon::ArchiveRestore
            } else {
                Icon::Archive
            },
            send(Action::Ask(change)),
            !busy,
        )
    });
    let body = programme_link(state, c, channel, std::convert::identity);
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
                    format!(
                        "Archive “{}”? You can restore it later.",
                        channel.title
                    )
                } else {
                    format!("Return “{}” to your guide?", channel.title)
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
    let marker = container(
        iced::widget::Space::new()
            .width(c.scale(3.))
            .height(c.scale(56.)),
    )
    .style(move |_| container::Style {
        background: current.then_some(p.accent.into()),
        ..Default::default()
    });
    container(
        row![marker, panel]
            .spacing(c.scale(8.))
            .align_y(Alignment::Center),
    )
    .padding(c.scale(12.))
    .style(move |_| p.panel(p.panel))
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
    let style = match message {
        Message::Builder(_) => mark::Starter::Builder,
        Message::New => mark::Starter::Personal,
        Message::Guide(Action::CollectionLineup) => mark::Starter::Collection,
        Message::NewPreset(ChannelPresetV1::FavoriteReruns) => {
            mark::Starter::Reruns
        }
        Message::Guide(Action::FindSeries)
        | Message::NewPreset(ChannelPresetV1::Following) => {
            mark::Starter::Following
        }
        _ => mark::Starter::Lineup,
    };
    let id = super::action_id(&message);
    style.view(c, title, explanation, enabled.then_some(message), id)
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
    if state.builder_available
        && state.limits.is_some()
        && state.draft.is_none()
        && !c.root.interface_mode.is_tenfoot()
    {
        let resume = state.builder.in_progress();
        choices = choices.push(starter(
            c,
            if resume {
                "Continue building"
            } else {
                "Build a channel"
            },
            if resume {
                "Resume your idea."
            } else {
                "Describe what you want to watch."
            },
            Message::Builder(super::builder::Action::Open),
            has_library,
        ));
    }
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
        choices = choices.push(starter(
            c,
            "Personal channel",
            "Rotate shows and collections.",
            Message::New,
            true,
        ));
    } else if state.capability_checked {
        choices = choices
            .push(c.muted("This server supports fixed lineups only.", 15.));
    }
    let reruns = ChannelPresetV1::FavoriteReruns;
    if state.draft.is_none()
        && super::standard::descriptor(state, reruns).is_some()
    {
        choices = choices.push(starter(
            c,
            "Favorite reruns",
            "Shuffle without changing library history.",
            Message::NewPreset(reruns),
            super::standard::available(state, reruns),
        ));
    }
    if s.has_lineup_changes() {
        choices = choices.push(c.action(
            if s.save_attempt.is_some() && s.draft.is_none() {
                "Check lineup save"
            } else {
                "Continue lineup changes"
            },
            send(Action::ContinueLineup),
            true,
            true,
        ));
    } else {
        choices = choices.push(starter(
            c,
            "Build a lineup",
            if has_library {
                "Play a fixed selection once."
            } else {
                "Enable a library to make a lineup."
            },
            send(Action::NewLineup),
            has_library && !s.busy,
        ));
        if state.collection_lineups && has_library {
            choices = choices.push(starter(
                c,
                "Lineup from a collection",
                "Play a saved collection once.",
                send(Action::CollectionLineup),
                !s.busy,
            ));
        }
    }
    let follow = ChannelPresetV1::Following;
    if state.draft.is_none()
        && super::standard::descriptor(state, follow).is_some()
    {
        let available = super::standard::available(state, follow);
        choices = choices.push(starter(
            c,
            "Follow a series",
            "Keep up with new episodes.",
            send(Action::FindSeries),
            available,
        ));
        if state.following_channel.is_some() {
            choices = choices.push(c.helper(
                Icon::ArrowRight,
                "Open Following",
                Message::NewPreset(follow),
                available,
            ));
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
    let mut header = row![c.tool(
        if loading { "Refreshing…" } else { "Refresh" },
        Icon::RefreshCw,
        Message::Load,
        !loading,
    )]
    .spacing(c.scale(12.))
    .align_y(Alignment::Center);
    let finite = &c.root.domains.ui.state.channels;
    let unfinished = state.draft.is_some() || finite.has_lineup_changes();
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
    let title = c.label("Channels", 28.).font(Kit::font(Weight::Semibold));
    let mut content = column![].width(Length::Fill).spacing(c.scale(15.));
    if c.bounds.width < c.scale(500.) {
        content = content.push(title).push(header.wrap());
    } else {
        content = content.push(
            row![title.width(Length::Fill), header].align_y(Alignment::Center),
        );
    }
    if finite.guide_save_checks().next().is_some() {
        content = content.push(c.muted("A lineup save needs checking. Open it to review the order before retrying.", 16.));
    }
    for save in finite.guide_save_checks() {
        content = content.push(c.action(
            format!("Check save · {}", save.preview.request.title),
            send(Action::CheckLineupSave(save.id)),
            !finite.busy && finite.commands.pending.is_none(),
            false,
        ));
    }
    if (!wide && guide.creating) || make_now {
        content = content.push(creation(state, c));
    }
    if let Some(message) = &guide.feedback {
        content = content.push(c.label(message, 15.).color(p.accent));
    }
    content = content.push(visual::errors(state, c));
    if loading && state.channels.is_empty() {
        use crate::domains::ui::views::placeholders::{Page, page_view};
        content = content.push(if c.root.interface_mode.is_tenfoot() {
            c.muted("Checking your channels…", 16.).into()
        } else {
            page_view::<Message>(c.root, Page::Channels)
        });
    }
    if !state.channels.is_empty() {
        if state.channels.len() >= 4 || !guide.query.is_empty() {
            let mut search = row![
                text_input("Find a channel or programme", &guide.query)
                    .id(iced::widget::Id::from("channel-guide-search"))
                    .on_input(|q| send(Action::Search(q)))
                    .padding(c.scale(11.))
                    .size(c.scale(16.))
                    .style(theme::TextInput::style())
            ]
            .spacing(c.scale(8.))
            .align_y(Alignment::Center);
            if !guide.query.is_empty() {
                search = search.push(c.tool(
                    "Clear",
                    Icon::X,
                    send(Action::Search(String::new())),
                    true,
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
                tabs = tabs.push(c.tab(
                    format!("{}  {count}", filter.label()),
                    filter == guide.filter,
                    send(Action::Show(filter)),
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
        .style(move |_| c.page())
        .into()
}
