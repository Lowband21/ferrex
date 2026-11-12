use super::{
    Message, PersonalState,
    model::*,
    visual::{self, Context},
};
use iced::{
    Element, Length,
    widget::{column, container, row, scrollable},
};

pub(super) fn view<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
) -> Element<'a, Message> {
    if matches!(state.presentation.route, Route::Directory) {
        return directory(state, c);
    }
    let Route::Board(id) = state.presentation.route else {
        unreachable!()
    };
    let p = c.palette;
    let Some(board) = state.boards.get(&id) else {
        return container(
            column![
                visual::header(c, "Turn board", true),
                c.muted(
                    if state.reads.in_flight(&ReadTarget::Session(id)) {
                        "Loading your channel…"
                    } else {
                        "Couldn’t load this channel."
                    },
                    18.0
                ),
                visual::errors(state, c),
                c.action("Reload channel", Message::Open(id), true, false)
            ]
            .spacing(18),
        )
        .padding(c.scale(28.0))
        .into();
    };
    let idle = state.playback_pending.is_none() && state.limits.is_some();
    let mut strip = row![].spacing(c.scale(8.0));
    for source in &board.sources {
        let active = board
            .current
            .as_ref()
            .is_some_and(|turn| turn.source_id == source.id);
        strip = strip.push(c.choice(
            &source.title,
            active,
            Message::EditSource {
                channel_id: id,
                source_id: source.id,
            },
            true,
        ));
    }
    let mut contents = column![
        row![
            crate::domains::ui::artwork::entity_image(
                c.root,
                crate::domains::ui::artwork::Entity::Channel(id),
                crate::domains::ui::artwork::Variant::Poster,
                None,
                c.scale(84.0),
                c.scale(126.0)
            )
            .map(|_| Message::Noop),
            visual::header(c, &board.title, true)
        ]
        .spacing(c.scale(20.0))
        .align_y(iced::Alignment::Center),
        row![
            c.muted(visual::order_label(board.source_order), 15.0),
            c.muted(visual::turn_label(board.turn_size), 15.0),
            c.action("Sources and settings", Message::Edit(id), true, false)
        ]
        .spacing(c.scale(20.0))
        .align_y(iced::Alignment::Center),
        strip.wrap(),
    ]
    .spacing(c.scale(20.0));
    if state.limits.is_none() {
        contents = contents.push(c.muted(
            if state.reads.in_flight(&ReadTarget::Directory) {
                "Checking channel playback availability…"
            } else if state.capability_checked {
                "Channel playback isn’t available on this server."
            } else {
                "Couldn’t check channel playback. Reload to try again."
            },
            15.0,
        ));
        contents = contents.push(c.action(
            "Reload channel",
            Message::Refresh,
            true,
            false,
        ));
    }
    if state.playback_pending.is_some() {
        contents = contents.push(c.muted(if state.playback_error.is_some() { "Playback action isn’t confirmed. Resolve its original request before continuing." }
            else { "Waiting for playback acknowledgement…" }, 15.0));
    }
    if let Some(error) = &state.playback_error {
        contents = contents.push(c.label(error.to_string(), 15.0));
        contents = contents.push(if state.playback_pending.is_some() {
            c.action(
                "Retry playback action",
                Message::RetryPlayback,
                true,
                true,
            )
        } else {
            c.action("Reload channel", Message::Refresh, true, false)
        });
    }
    if state.playback_error.as_ref().is_some_and(|e| matches!(&e.code, ferrex_player_api::channels::PersonalChannelCode::OtherServer(code) if code == "channel_playback_owned_by_another_device")) {
        contents = contents.push(c.action("Play this channel here", Message::TakeOver(id), idle, true));
    }
    if let Some(current) = &board.current {
        let mut current_content = column![
            row![
                c.label("Current turn", 18.0),
                c.muted(&current.source_title, 15.0),
                c.muted(visual::progress_label(current.progress), 12.0)
            ]
            .spacing(c.scale(18.0))
        ]
        .spacing(c.scale(14.0));
        for (index, item) in current.items.iter().enumerate() {
            current_content = current_content.push(item_row(
                c,
                item,
                index == board.item_index,
                &current.key,
            ));
        }
        let mut controls = row![].spacing(c.scale(10.0));
        if board.status == PlaybackStatus::NeedsAttention {
            controls = controls
                .push(c.label("Couldn’t play this item.", 15.0))
                .push(c.action("Retry", Message::RetryCurrent(id), idle, true));
        } else if board.status != PlaybackStatus::Playing
            || !crate::domains::ui::channels::personal_playback::has_local_playback(c.root, id)
        {
            controls = controls.push(c.action(
                if board.has_started { "Resume" } else { "Play" },
                if board.has_started {
                    Message::Resume(id)
                } else {
                    Message::Play(id)
                },
                idle,
                true,
            ));
        }
        controls = controls
            .push(c.action("Next turn", Message::NextTurn(id), idle, false))
            .push(c.action("Exit channel", Message::Exit(id), idle, false));
        current_content = current_content.push(controls.wrap());
        contents = contents.push(
            container(current_content)
                .padding(c.scale(20.0))
                .width(Length::Fill)
                .style(move |_| container::Style {
                    border: iced::Border {
                        color: p.accent,
                        width: 2.0,
                        radius: 4.0.into(),
                    },
                    ..p.panel(p.panel)
                }),
        );
    } else {
        let empty = board.sources.is_empty();
        let explanation = if empty {
            "This channel has no sources. Its settings and saved progress are kept."
        } else if board.status == PlaybackStatus::Waiting {
            "All caught up. Your sources are waiting for new episodes."
        } else {
            "Your first turn starts when you press Play."
        };
        contents = contents.push(
            container(
                column![
                    c.label("Current turn", 18.0),
                    c.muted(explanation, 15.0),
                    if empty {
                        c.action("Add source", Message::Edit(id), true, true)
                    } else {
                        c.action("Play", Message::Play(id), idle, true)
                    }
                ]
                .spacing(c.scale(16.0)),
            )
            .padding(c.scale(24.0))
            .width(Length::Fill)
            .style(move |_| p.panel(p.panel)),
        );
    }
    if board.status == PlaybackStatus::Waiting {
        contents = contents.push(
            row![
                c.action("Refresh", Message::Refresh, true, false),
                c.action("Next turn", Message::NextTurn(id), idle, true),
                c.action("Exit channel", Message::Exit(id), idle, false),
            ]
            .spacing(c.scale(10.0)),
        );
    }
    contents = contents.push(forecast(state, c, &board.future));
    contents = contents.push(visual::errors(state, c));
    container(
        scrollable(contents)
            .id(iced::widget::Id::from(format!("personal-board:{id}")))
            .on_scroll(|v| Message::BoardScrolled(v.absolute_offset().y)),
    )
    .padding(c.scale(28.0))
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| p.panel(p.background))
    .into()
}
fn directory<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
) -> Element<'a, Message> {
    let p = c.palette;
    let mut content = column![
        row![
            c.label("Channels", 28.0),
            c.action("New channel", Message::New, state.limits.is_some(), true)
        ]
        .spacing(c.scale(24.0))
        .align_y(iced::Alignment::Center)
    ]
    .spacing(c.scale(18.0));
    let mut presets = row![].spacing(c.scale(12.0));
    let mut has_presets = false;
    for (preset, title) in [
        (
            ferrex_player_api::channels::ChannelPresetV1::Following,
            "Following",
        ),
        (
            ferrex_player_api::channels::ChannelPresetV1::FavoriteReruns,
            "Favorite reruns",
        ),
    ] {
        if super::standard::descriptor(state, preset).is_some() {
            has_presets = true;
            presets = presets.push(c.action(
                title,
                Message::NewPreset(preset),
                super::standard::available(state, preset),
                false,
            ));
        }
    }
    if has_presets {
        content = content.push(presets.wrap());
    }
    if state.capability_checked && state.limits.is_none() {
        content = content.push(
            c.muted("Personal channels aren’t available on this server.", 15.0),
        );
    }
    if state.channels.is_empty()
        && state.reads.in_flight(&ReadTarget::Directory)
    {
        content = content.push(c.muted("Loading channels…", 18.0));
    }
    for channel in state.channels.iter().filter(|c| !c.archived) {
        let art = crate::domains::ui::artwork::entity_image(
            c.root,
            crate::domains::ui::artwork::Entity::Channel(channel.id),
            crate::domains::ui::artwork::Variant::Poster,
            None,
            c.scale(84.0),
            c.scale(126.0),
        )
        .map(|_| Message::Noop);
        let event = Message::Open(channel.id);
        let card = iced::widget::button(
            row![
                art,
                column![
                    c.label(&channel.title, 22.0),
                    c.muted(
                        if channel.personal {
                            "Personal channel"
                        } else {
                            "Saved program"
                        },
                        14.0
                    )
                ]
                .spacing(c.scale(8.0))
            ]
            .spacing(c.scale(20.0))
            .align_y(iced::Alignment::Center),
        )
        .on_press(Message::Open(channel.id))
        .padding(c.scale(14.0))
        .width(Length::Fill)
        .style(crate::domains::ui::theme::Button::MediaCard.style());
        content = content.push(crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
            card,event.clone(),c.scale(1.0),super::action_id(&event)));
    }
    content = content.push(visual::errors(state, c));
    container(scrollable(content).height(Length::Fill))
        .padding(c.scale(28.0))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| p.panel(p.background))
        .into()
}
pub(super) fn item_row<'a>(
    c: Context<'a>,
    item: &'a ItemView,
    current: bool,
    turn_key: &str,
) -> Element<'a, Message> {
    let p = c.palette;
    let mut labels =
        column![c.label(&item.title, if current { 22.0 } else { 18.0 })]
            .spacing(c.scale(6.0))
            .width(Length::Fill);
    if let Some(subtitle) = c.item_subtitle(item) {
        labels = labels.push(c.muted(subtitle, 12.0));
    }
    labels = labels.push(c.muted(visual::duration(item.duration_ms), 12.0));
    if current && item.position_ms > 0 {
        labels = labels.push(c.muted(
            format!(
                "Resume at {}:{:02}",
                item.position_ms / 60_000,
                item.position_ms / 1000 % 60
            ),
            15.0,
        ));
    }
    if current {
        labels = labels.push(c.action(
            "Watch record",
            Message::Watch(item.media_id),
            true,
            false,
        ));
    }
    container(
        row![
            c.artwork(
                item.media_id,
                format!("personal-turn:{turn_key}:{:?}", item.media_id),
                if current { 120.0 } else { 64.0 }
            ),
            labels
        ]
        .spacing(c.scale(20.0))
        .align_y(iced::Alignment::Center),
    )
    .padding(c.scale(10.0))
    .width(Length::Fill)
    .style(move |_| p.panel(if current { p.raised } else { p.panel }))
    .into()
}
pub(super) fn forecast<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
    forecast: &'a ForecastView,
) -> Element<'a, Message> {
    let mut content = column![
        row![
            c.label("Upcoming turns", 18.0),
            c.action("Refresh", Message::Refresh, true, false)
        ]
        .spacing(c.scale(18.0))
    ]
    .spacing(c.scale(14.0));
    if let Some(error) = &state.forecast_error {
        content = content
            .push(c.label("Couldn’t update upcoming turns.", 15.0))
            .push(c.muted(error, 12.0));
    } else if forecast.stale {
        content = content.push(c.muted("Upcoming turns need a refresh.", 15.0));
    }
    let mut groups = row![].spacing(c.scale(14.0));
    for turn in forecast.turns.iter().take(state.forecast_groups.max(3)) {
        let mut group = column![
            c.label(&turn.source_title, 18.0),
            c.muted(visual::progress_label(turn.progress), 12.0)
        ]
        .spacing(c.scale(8.0));
        for item in &turn.items {
            let mut labels = column![c.label(&item.title, 15.0)].spacing(4);
            if let Some(subtitle) = c.item_subtitle(item) {
                labels = labels.push(c.muted(subtitle, 12.0));
            }
            group = group.push(
                labels.push(c.muted(visual::duration(item.duration_ms), 12.0)),
            );
        }
        if turn.partial {
            group = group.push(c.muted("Preview continues", 12.0));
        }
        let p = c.palette;
        groups = groups.push(
            container(group)
                .padding(c.scale(16.0))
                .width(Length::Fill)
                .style(move |_| p.panel(p.panel)),
        );
    }
    content = content.push(groups);
    if forecast.turns.len() > state.forecast_groups.max(3) {
        content = content.push(c.action(
            "Show more turns",
            Message::ShowMoreForecast,
            true,
            false,
        ));
    }
    let mut notices = std::collections::HashSet::new();
    for notice in &forecast.notices {
        if !notices.insert(&notice.message) {
            continue;
        }
        content = content.push(c.muted(&notice.message, 15.0));
    }
    if forecast.has_more {
        content =
            content.push(c.muted("More turns follow as you watch.", 12.0));
    }
    if forecast.evaluated_at > 0 {
        if let Some(at) =
            chrono::DateTime::from_timestamp_millis(forecast.evaluated_at)
        {
            content = content.push(
                c.muted(format!("Updated {}", at.format("%H:%M UTC")), 12.0),
            );
        }
    }
    content.into()
}
