use super::{
    Message, PersonalState,
    model::*,
    turn_board,
    visual::{self, Context},
    watch,
};
use iced::{
    Element, Length,
    widget::{column, container, responsive, row, scrollable, text_input},
};

pub(super) fn view<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
) -> Element<'a, Message> {
    let Some(draft) = &state.draft else {
        return c
            .label("Open a channel to manage its sources.", 18.0)
            .into();
    };
    match state.presentation.route {
        Route::SourceSettings(_, id) => source_settings(state, c, draft, id),
        Route::TurnSettings(_) => turn_settings(state, c, draft),
        _ => sources(state, c, draft),
    }
}
fn sources<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
    draft: &'a Draft,
) -> Element<'a, Message> {
    let p = c.palette;
    let mut list = column![
        text_input("Channel name", &draft.title)
            .id(iced::widget::Id::from(format!(
                "personal-name:{:?}",
                draft.id
            )))
            .on_input(Message::NameChanged)
            .padding(c.scale(12.0))
            .size(c.scale(22.0)),
        row![
            c.muted(visual::order_label(draft.source_order), 15.0),
            c.action(
                "Change turn settings",
                Message::OpenTurnSettings,
                true,
                false
            )
        ]
        .spacing(c.scale(12.0)),
    ]
    .spacing(c.scale(18.0));
    for (index, source) in draft.sources.iter().enumerate() {
        let mut details = column![
            c.label(&source.title, 18.0),
            c.muted(visual::progress_label(source.progress), 12.0)
        ]
        .spacing(c.scale(6.0))
        .width(Length::Fill);
        if matches!(source.target, SourceTarget::Collection(_)) {
            details = details.push(c.muted(
                match source.processing {
                    Processing::AfterEpisode => {
                        "Move to the next series after each episode"
                    }
                    Processing::AfterTurn => {
                        "Move to the next series after each turn"
                    }
                    Processing::AfterSeries => {
                        "Move to the next series after finishing the series"
                    }
                },
                12.0,
            ));
        }
        let mut source_content = row![details]
            .spacing(c.scale(16.0))
            .align_y(iced::Alignment::Center);
        if let Some(media) = source.target.media_id() {
            source_content = row![
                c.artwork(
                    media,
                    format!("personal-source:{}", source.id),
                    64.0
                ),
                source_content
            ]
            .spacing(c.scale(16.0));
        }
        let controls = row![
            c.action("Settings", Message::OpenSource(source.id), true, false),
            c.action(
                "Move earlier",
                Message::MoveSource(source.id, false),
                index > 0,
                false
            ),
            c.action(
                "Move later",
                Message::MoveSource(source.id, true),
                index + 1 < draft.sources.len(),
                false
            ),
            c.action("Remove", Message::RemoveSource(source.id), true, false),
        ]
        .spacing(c.scale(6.0))
        .wrap();
        list = list.push(
            container(column![source_content, controls].spacing(c.scale(10.0)))
                .padding(c.scale(14.0))
                .width(Length::Fill)
                .style(move |_| p.panel(p.panel)),
        );
    }
    if draft.sources.is_empty() {
        list = list.push(c.muted(
            if draft.editing.is_some() {
                "Removing all sources keeps this channel, its settings and saved progress after Save. The current turn stays unchanged."
            } else { "Add saved collections and series to make your channel." },
            15.0,
        ));
    }
    list = list.push(c.action(
        "Add source",
        Message::AddSource,
        draft.sources.len()
            < state.limits.as_ref().map_or(0, |l| l.max_sources),
        false,
    ));
    let preview = preview(state, c);
    let save_blocked_reason = state.save_blocked_reason();
    let mut footer = column![].spacing(c.scale(8.0));
    if let Some(reason) = save_blocked_reason {
        footer = footer.push(c.muted(reason, 15.0));
    }
    let footer = footer.push(
        row![
            c.action(
                if draft.editing.is_some() {
                    "Save changes"
                } else {
                    "Create channel"
                },
                Message::Save,
                save_blocked_reason.is_none(),
                true
            ),
            c.action("Cancel", Message::CancelEditing, true, false)
        ]
        .spacing(c.scale(12.0)),
    );
    container(
        column![
            visual::header(c, "Sources and forecast", true),
            visual::errors(state, c),
            c.split(
                list.into(),
                preview,
                Some(iced::widget::Id::from(format!(
                    "personal-sources:{:?}",
                    draft.id
                ))),
            ),
            footer,
        ]
        .spacing(c.scale(18.0)),
    )
    .padding(c.inset())
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| p.panel(p.background))
    .into()
}
fn preview<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
) -> Element<'a, Message> {
    let Some(draft) = &state.draft else {
        return column![].into();
    };
    let mut content = column![c.label("Forecast", 18.0)].spacing(c.scale(14.0));
    if let Some(review) = state
        .definition_review
        .as_ref()
        .filter(|review| review.draft_id == draft.id)
    {
        content = content.push(c.label("Review saved settings", 18.0))
            .push(c.muted("Your changes are kept. Review the current saved settings before replacing them.", 15.0));
        if let Some(saved) = &review.latest {
            content = content.push(c.label(&saved.title, 18.0)).push(c.muted(
                format!(
                    "{} · {}",
                    visual::order_label(saved.source_order),
                    visual::turn_label(saved.turn_size)
                ),
                15.0,
            ));
            for source in &saved.sources {
                content = content.push(c.muted(
                    format!(
                        "{} · {} · {} · {}",
                        source.title,
                        visual::progress_label(source.progress),
                        match source.processing {
                            Processing::AfterEpisode => "After each episode",
                            Processing::AfterTurn => "After each turn",
                            Processing::AfterSeries =>
                                "After finishing the series",
                        },
                        match source.caught_up {
                            CaughtUp::Wait => "Wait for new episodes",
                            CaughtUp::Repeat => "Repeat",
                        }
                    ),
                    12.0,
                ));
            }
            if saved.sources.is_empty() {
                content = content
                    .push(c.muted("The saved channel has no sources.", 15.0));
            }
            if matches!(state.presentation.route, Route::Sources(_)) {
                let enabled = !state.unresolved_save(draft.id);
                content = content
                    .push(c.action(
                        "Preview my changes",
                        Message::PreviewMyChanges,
                        enabled,
                        true,
                    ))
                    .push(c.action(
                        "Use saved settings",
                        Message::UseSavedSettings,
                        enabled,
                        false,
                    ));
                if !enabled {
                    content = content.push(c.muted("Resolve the original save before changing its request.", 15.0));
                }
            } else {
                content = content.push(c.action(
                    "Back to sources to review",
                    Message::SettingsDone,
                    true,
                    false,
                ));
            }
        } else {
            content = content.push(c.muted("Loading saved settings…", 15.0));
        }
        content = content.push(c.action(
            "Reload saved settings",
            Message::Refresh,
            true,
            false,
        ));
        return scrollable(content).height(Length::Fill).into();
    }
    if state.reads.in_flight(&ReadTarget::Preview(draft.id)) {
        content = content.push(c.muted("Updating preview…", 15.0));
    }
    if let Some(error) = &state.forecast_error {
        content = content
            .push(c.label("Couldn’t update upcoming turns.", 15.0))
            .push(c.muted(error, 12.0))
            .push(c.action("Retry preview", Message::Refresh, true, false));
    }
    if let Some(preview) = &state.preview {
        if preview.generation != draft.generation {
            content = content
                .push(c.muted("Preview is for your earlier settings.", 12.0));
        }
        for source in &draft.sources {
            if preview.initialization.get(&source.id)
                == Some(&InitializationHint::RequiresChoice)
            {
                content = content.push(
                    row![
                        c.label(
                            format!(
                                "Choose a starting point for {}",
                                source.title
                            ),
                            15.0
                        ),
                        c.action(
                            "Choose starting point",
                            Message::OpenSource(source.id),
                            true,
                            false
                        )
                    ]
                    .spacing(c.scale(10.0)),
                );
            }
        }
        content =
            content.push(turn_board::forecast(state, c, &preview.forecast));
    } else if draft.sources.is_empty() && draft.editing.is_some() {
        content = content.push(c.muted("No future turns until sources are added. The current committed turn stays unchanged.", 15.0));
    } else if draft.title.trim().is_empty() || draft.sources.is_empty() {
        content = content.push(c.muted(
            "Name your channel and add sources to preview its turns.",
            15.0,
        ));
    }
    content.into()
}
fn source_settings<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
    draft: &'a Draft,
    id: uuid::Uuid,
) -> Element<'a, Message> {
    let Some(source) = draft.sources.iter().find(|s| s.id == id) else {
        return c
            .action("Back to sources", Message::Back, true, false)
            .into();
    };
    let p = c.palette;
    let mut settings = column![
        c.label(&source.title, 22.0),
        c.label("Progress", 18.0),
        c.choice(
            "Follow my usual viewing",
            source.progress == Progress::Ordinary,
            Message::SetProgress(id, Progress::Ordinary),
            true
        ),
        c.choice(
            "Keep progress for this channel",
            source.progress == Progress::Independent,
            Message::SetProgress(id, Progress::Independent),
            true
        ),
    ]
    .spacing(c.scale(12.0));
    if source.progress == Progress::Independent {
        if source.start.is_none() && state.preset_seed.as_ref().is_some_and(|seed| seed.preset == ferrex_player_api::channels::ChannelPresetV1::FavoriteReruns) {
            settings = settings.push(c.muted("Beginning is suggested for reruns. Choose it or your current viewing position explicitly; existing channel progress is kept.", 15.0));
        }
        if state
            .preview
            .as_ref()
            .and_then(|p| p.initialization.get(&id))
            .is_some_and(|v| {
                matches!(
                    v,
                    InitializationHint::RetainExisting
                        | InitializationHint::Mixed
                )
            })
        {
            settings = settings
                .push(c.muted("Uses this channel’s existing place", 15.0));
        }
        settings = settings
            .push(c.label("Starting point", 18.0))
            .push(c.choice(
                "Use my current viewing position",
                source.start == Some(StartAt::FromOrdinary),
                Message::SetStart(id, StartAt::FromOrdinary),
                true,
            ))
            .push(c.choice(
                "Start at the beginning",
                source.start == Some(StartAt::Beginning),
                Message::SetStart(id, StartAt::Beginning),
                true,
            ));
    }
    if matches!(source.target, SourceTarget::Collection(_)) {
        settings = settings.push(c.label("Move to the next series", 18.0));
        for (value, title) in [
            (Processing::AfterEpisode, "After each episode"),
            (Processing::AfterTurn, "After each turn"),
            (Processing::AfterSeries, "After finishing the series"),
        ] {
            if state
                .limits
                .as_ref()
                .is_some_and(|l| l.processing.contains(&value))
            {
                settings = settings.push(c.choice(
                    title,
                    source.processing == value,
                    Message::SetProcessing(id, value),
                    true,
                ));
            }
        }
    }
    settings = settings
        .push(c.label("When caught up", 18.0))
        .push(c.choice(
            "Wait for new episodes",
            source.caught_up == CaughtUp::Wait,
            Message::SetCaughtUp(id, CaughtUp::Wait),
            true,
        ));
    if source.progress == Progress::Independent
        && state
            .limits
            .as_ref()
            .is_some_and(|l| l.caught_up.contains(&CaughtUp::Repeat))
    {
        settings = settings.push(c.choice(
            "Repeat from the beginning",
            source.caught_up == CaughtUp::Repeat,
            Message::SetCaughtUp(id, CaughtUp::Repeat),
            true,
        ));
    }
    container(
        column![
            visual::header(c, "Source settings", false),
            c.split(settings.into(), preview(state, c), None,),
            row![
                c.action("Done", Message::SettingsDone, true, true),
                c.action("Cancel", Message::SettingsCancel, true, false)
            ]
            .spacing(c.scale(12.0)),
        ]
        .spacing(c.scale(20.0)),
    )
    .padding(c.inset())
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| p.panel(p.background))
    .into()
}
fn turn_settings<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
    draft: &'a Draft,
) -> Element<'a, Message> {
    let p = c.palette;
    let mut settings =
        column![c.label("Source order", 18.0)].spacing(c.scale(12.0));
    for value in [SourceOrder::ShuffledRounds, SourceOrder::Ordered] {
        if state
            .limits
            .as_ref()
            .is_some_and(|l| l.source_orders.contains(&value))
        {
            settings = settings.push(c.choice(
                visual::order_label(value),
                draft.source_order == value,
                Message::SetOrder(value),
                true,
            ));
        }
    }
    settings = settings.push(c.label("Turn length", 18.0));
    for (value, title) in [
        (TurnKind::OneItem, "One episode or movie"),
        (TurnKind::EpisodeCount, "Episode count"),
        (TurnKind::ApproximateTime, "Approximate time"),
    ] {
        if state
            .limits
            .as_ref()
            .is_some_and(|l| l.turn_kinds.contains(&value))
        {
            settings = settings.push(c.choice(
                title,
                draft.turn_kind == value,
                Message::SetTurnKind(value),
                true,
            ));
        }
    }
    if draft.turn_kind == TurnKind::EpisodeCount {
        settings = settings
            .push(
                text_input("Episodes per turn", &draft.episode_input)
                    .id(iced::widget::Id::from(format!(
                        "personal-episodes:{:?}",
                        draft.id
                    )))
                    .on_input(Message::EpisodeInput)
                    .padding(c.scale(12.0)),
            )
            .push(c.muted("Movies take a whole turn.", 12.0));
    }
    if draft.turn_kind == TurnKind::ApproximateTime {
        settings = settings.push(text_input("Minutes per turn", &draft.minute_input)
            .id(iced::widget::Id::from(format!("personal-minutes:{:?}", draft.id))).on_input(Message::MinuteInput)
            .padding(c.scale(12.0))).push(c.muted("Turns end at a whole episode or movie. An item with unknown duration gets its own turn.", 12.0));
    }
    container(
        column![
            visual::header(c, "Turn settings", false),
            c.split(settings.into(), preview(state, c), None,),
            row![
                c.action("Done", Message::SettingsDone, true, true),
                c.action("Cancel", Message::SettingsCancel, true, false)
            ]
            .spacing(c.scale(12.0)),
        ]
        .spacing(c.scale(20.0)),
    )
    .padding(c.inset())
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| p.panel(p.background))
    .into()
}
pub(super) fn watch_record<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
) -> Element<'a, Message> {
    responsive(move |bounds| watch_record_contents(state, c.measured(bounds)))
        .into()
}

fn watch_record_contents<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
) -> Element<'a, Message> {
    let Route::WatchRecord(id) = state.presentation.route else {
        unreachable!()
    };
    let p = c.palette;
    // The exact Board caller already retains the server's current item. Do not
    // infer a target from another channel or replace its canonical title.
    let item = state.parents.iter().rev().find_map(|parent| {
        if state.authority.as_ref() != Some(&parent.authority) {
            return None;
        }
        let Route::Board(channel) = parent.token.presentation.route else {
            return None;
        };
        let board = state.boards.get(&channel)?;
        board
            .current
            .as_ref()?
            .items
            .get(board.item_index)
            .filter(|item| item.media_id == id)
    });
    let mut record = column![].spacing(c.scale(16.0));
    if let Some(item) = item {
        let mut identity = column![c.label(&item.title, 22.0)]
            .spacing(c.scale(6.0))
            .width(Length::Fill);
        if let Some(subtitle) = c.item_subtitle(item) {
            identity = identity.push(c.muted(subtitle, 14.0));
        }
        identity =
            identity.push(c.muted(visual::duration(item.duration_ms), 14.0));
        record = record.push(
            row![
                c.artwork(
                    id,
                    format!("personal-watch-record:{id:?}"),
                    if c.short() { 64.0 } else { 84.0 }
                ),
                identity,
            ]
            .spacing(c.scale(16.0))
            .align_y(iced::Alignment::Center),
        );
    } else {
        record = record.push(c.muted("Title unavailable", 18.0));
    }
    record = record.push(watch::controls(state, c, id));
    let content = column![
        visual::header(c, "Watch record", false),
        container(record)
            .padding(c.scale(16.0))
            .width(Length::Fill)
            .style(move |_| p.panel(p.panel)),
        c.action("Back to watching", Message::Back, true, false,)
    ]
    .spacing(c.scale(16.0))
    .max_width(c.scale(800.0));
    container(
        scrollable(content)
            .id(iced::widget::Id::from(format!(
                "personal-watch-record:{id:?}"
            )))
            .height(Length::Fill),
    )
    .padding(c.inset())
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| p.panel(p.background))
    .into()
}
