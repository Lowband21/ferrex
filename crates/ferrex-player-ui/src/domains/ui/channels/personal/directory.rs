//! The directory is shared by saved finite and personal channels. A row
//! opens the board only, leaving all playback transitions explicit.
use super::{
    Message, PersonalState,
    guide::{Action, Facts, Filter, send},
    model::{ChannelRow, ReadTarget, Route},
    visual::Context,
};
use crate::domains::ui::views::components::metadata::{self, Fact, fact};
use crate::domains::ui::{
    channels::{mark, programme_art},
    theme,
    widgets::keyboard_action::keyboard_action_with_id,
};
use ferrex_player_api::{
    channels::ChannelPresetV1, sharing::SharingVisibility,
};
use ferrex_player_kit::{Icon, Kit};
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
    programme_art::tile(c.root, Some(id), None, title, Size::new(width, height))
        .map(|_| Message::Noop)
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
    let current = info.is_some_and(|f| f.selected)
        || crate::domains::ui::playback_ui::orders::guide_playing(
            c.root, channel.id,
        );
    let remote = c.root.interface_mode.is_tenfoot();
    let text_scale = if remote { 1.5 } else { 1. };
    let density = if remote { 1.4 } else { 1. };
    let compact = c.bounds.width < c.scale(if remote { 720. } else { 476. });
    let featured = !remote
        && current
        && !channel.archived
        && c.bounds.width >= c.scale(710.);
    let media = info
        .filter(|_| !channel.archived)
        .and_then(|f| f.current_media);
    let facts: Element<'a, Message> = if remote {
        Element::from(
            c.label(metadata::plain(details(channel, info)), 13. * text_scale)
                .color(if current { p.accent } else { p.muted }),
        )
    } else {
        let mut facts = details(channel, info);
        if let Some(saved) = crate::domains::ui::playback_ui::orders::guide_card(
            c.root, channel.id,
        ) {
            use ferrex_core::api::types::channels::ChannelSessionStatus;
            let count = saved.count;
            let item = saved.position.saturating_add(1).min(count);
            let at = match saved.status {
                ChannelSessionStatus::Exhausted => {
                    fact(Icon::Check, "Finished")
                }
                ChannelSessionStatus::NeedsAttention => {
                    fact(Icon::Info, "Check lineup")
                }
                _ if current => {
                    fact(Icon::AudioLines, format!("{item} / {count}")).active()
                }
                _ if item > 1 => {
                    fact(Icon::History, format!("{item} / {count}"))
                }
                _ if count == 1 => fact(Icon::Layers, "1 item"),
                _ => fact(Icon::Layers, format!("{count} items")),
            };
            facts.push(at);
            if saved.independent {
                facts.push(fact(Icon::Lock, "Independent"));
            }
        }
        c.facts(facts, 13.)
    };
    let name = c
        .label(
            &channel.title,
            if featured { 25. } else { 20. * text_scale },
        )
        .font(Kit::font(Weight::Semibold));
    // On narrow cards the facts can wrap to several lines. Keep the
    // channel name beside its image, even with larger text.
    let mut labels = if compact && !remote {
        column![name, facts]
    } else {
        column![facts, name]
    }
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
    let background = featured
        .then(|| {
            programme_art::backdrop(
                c.root,
                Some(channel.id),
                media,
                c.scale(620.),
            )
        })
        .flatten();
    let content: Element<'a, Message> = if let Some(picture) = background {
        let foreground = container(
            row![labels, iced::widget::Space::new().height(c.scale(130.))]
                .align_y(Alignment::Center),
        )
        .width(Length::FillPortion(5))
        .padding(c.scale(18.));
        let pane = row![
            foreground,
            iced::widget::Space::new().width(Length::FillPortion(4))
        ]
        .width(Length::Fill);
        let scene = picture
            .backdrop(("guide", channel.id), 0.55, c.scale(1.), c.scale(7.))
            .map(|_| Message::Noop);
        iced::widget::Stack::new()
            .push(pane)
            .push_under(scene)
            .into()
    } else if !remote && c.bounds.width < c.scale(330.) {
        let art = iced::widget::responsive(move |size| {
            programme_art::tile(
                c.root,
                Some(channel.id),
                media,
                &channel.title,
                size,
            )
            .map(|_| Message::Noop)
        })
        .height(c.scale(88.));
        column![art, labels].spacing(c.scale(10.)).into()
    } else {
        let width = c.scale(if remote {
            156.
        } else if compact {
            96.
        } else if featured {
            256.
        } else {
            166.
        });
        let size = Size::new(width, width * 9. / 16.);
        let art = programme_art::tile(
            c.root,
            Some(channel.id),
            media,
            &channel.title,
            size,
        )
        .map(|_| Message::Noop);
        row![art, labels]
            .spacing(c.scale(if compact { 10. } else { 18. * density }))
            .align_y(if compact && !remote {
                Alignment::Start
            } else {
                Alignment::Center
            })
            .width(Length::Fill)
            .into()
    };
    let content = content.map(route);
    if channel.archived
        && crate::domains::ui::playback_ui::orders::guide_card(
            c.root, channel.id,
        )
        .is_none()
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
    let current = info.is_some_and(|f| f.selected)
        || crate::domains::ui::playback_ui::orders::guide_playing(
            c.root, channel.id,
        );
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
    let guide = &state.guide;
    let saved_guide = &c.root.domains.ui.state.channels.collection_guide;
    let desktop = !c.root.interface_mode.is_tenfoot();
    let loading = state.reads.in_flight(&ReadTarget::Directory)
        || desktop && saved_guide.loading();
    let retry = desktop && !loading && saved_guide.refresh_failed();
    let wide = c.bounds.width >= c.scale(910.) && guide.creating;
    let saved = crate::domains::ui::playback_ui::orders::guide_rows(c.root);
    let mut rows = guide.rows(&state.channels);
    rows.extend(guide.rows(saved));
    if let Some(i) = rows.iter().position(|row| {
        crate::domains::ui::playback_ui::orders::guide_playing(c.root, row.id)
    }) {
        rows[..=i].rotate_right(1);
    }
    let total = state.channels.len() + saved.len();
    let room = c.bounds.width
        - 2. * c.inset()
        - c.scale(16.)
        - if wide { c.scale(358.) } else { 0. };
    let narrow = !c.root.interface_mode.is_tenfoot() && room < c.scale(410.);
    let finite = &c.root.domains.ui.state.channels;
    let mut header = row![].spacing(c.scale(12.)).align_y(Alignment::Center);
    let mut shortcuts = Vec::new();
    if desktop && state.presentation.route == Route::Directory {
        for (_, title, icon, page) in finite.broadcast.shortcuts() {
            let link =
                c.helper(icon, title, Message::OpenBroadcast(page), true);
            if room >= c.scale(610.) {
                header = header.push(link);
            } else {
                shortcuts.push(link);
            }
        }
    }
    header = header.push(c.tool(
        if loading { "Refreshing…" } else { "Refresh" },
        Icon::RefreshCw,
        Message::Load,
        !loading,
    ));
    let unfinished = state.draft.is_some()
        || state.builder.in_progress()
        || finite.has_lineup_changes();
    let make_now = total == 0 && !loading && !retry;
    if !make_now {
        let (word, icon) = if guide.creating {
            ("Show guide", Icon::ArrowLeft)
        } else if unfinished {
            ("Drafts", Icon::Pencil)
        } else {
            ("New channel", Icon::Plus)
        };
        let open = send(Action::Create);
        header = header.push(if narrow && room < c.scale(320.) {
            c.tool(word, icon, open, true)
        } else {
            c.action(word, open, true, !guide.creating)
        });
    }
    let title = c
        .label("Channels", if narrow { 23. } else { 28. })
        .font(Kit::font(Weight::Semibold));
    let mut content = column![]
        .width(Length::Fill)
        .spacing(c.scale(if narrow { 9. } else { 15. }));
    if room < c.scale(205.)
        || c.root.interface_mode.is_tenfoot() && c.bounds.width < c.scale(500.)
    {
        content = content.push(title).push(header.wrap());
    } else {
        content = content.push(
            row![title.width(Length::Fill), header].align_y(Alignment::Center),
        );
    }
    if !shortcuts.is_empty() {
        content = content.push(row(shortcuts).spacing(c.scale(12.)).wrap());
    }
    if retry {
        content = content.push(c.muted(
            "Some lineups couldn’t load. Choose Refresh to try again.",
            15.,
        ));
    }
    if (!wide && guide.creating) || make_now {
        content = content.push(creation(state, c));
    }
    if loading && total == 0 {
        use crate::domains::ui::views::placeholders::{Page, page_view};
        content = content.push(if c.root.interface_mode.is_tenfoot() {
            c.muted("Checking your channels…", 16.).into()
        } else {
            page_view::<Message>(c.root, Page::Channels)
        });
    }
    if total > 0 {
        if total >= 4 || !guide.query.is_empty() {
            let mut search = row![
                text_input(
                    if room < c.scale(265.) {
                        "Find a channel"
                    } else {
                        "Find a channel or programme"
                    },
                    &guide.query
                )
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
        let mut tabs = row![].spacing(c.scale(if narrow { 3. } else { 8. }));
        for filter in Filter::ALL {
            let count = state
                .channels
                .iter()
                .chain(saved)
                .filter(|row| filter.includes(row))
                .count();
            if count != 0 || filter == guide.filter || filter == Filter::All {
                tabs = tabs.push(c.tab(
                    if narrow {
                        filter.label().to_owned()
                    } else {
                        format!("{}  {count}", filter.label())
                    },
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
        let gap = c.scale(14.);
        let full = c.measured(Size::new(room, c.bounds.height));
        let mut rows = rows.as_slice();
        if let Some((first, rest)) = rows.split_first()
            && (guide.facts.get(&first.id).is_some_and(|f| f.selected)
                || crate::domains::ui::playback_ui::orders::guide_playing(
                    c.root, first.id,
                ))
        {
            content = content.push(entry(state, full, first));
            rows = rest;
        }
        if room >= c.scale(1080.) && rows.len() > 1 {
            let half = ((room - gap) / 2.).floor();
            let half_context = c.measured(Size::new(half, c.bounds.height));
            let pairs =
                iced::widget::Row::with_children(rows.iter().map(|channel| {
                    container(entry(state, half_context, channel))
                        .width(half)
                        .into()
                }))
                .spacing(gap)
                .wrap();
            content = content.push(pairs);
        } else {
            for channel in rows {
                content = content.push(entry(state, full, channel));
            }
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
