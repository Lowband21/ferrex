use super::{
    Message, PersonalState,
    model::*,
    turn_board,
    visual::{self, Context},
    watch,
};
use crate::domains::ui::views::components::metadata::fact;
use ferrex_player_kit::{Icon, action, dialog, ends, label, over};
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
    if let Some(editor) = &state.episodes {
        return super::episodes::view(state, c, editor);
    }
    let asks = state.discard == Some((draft.id, draft.generation))
        && !state.unresolved_save(draft.id);
    let couch = c.root.interface_mode.is_tenfoot();
    let title = "Discard this draft?";
    let copy = "You’ll lose your unsaved changes. Your saved channels and progress will stay as they are.";
    let name = match draft.title.trim() {
        "" => "Untitled channel",
        name => name,
    };
    let keep = Message::AskDiscard(false);
    let discard = Message::DiscardConfirmed {
        scene: state.scene,
        draft: draft.id,
        generation: draft.generation,
    };
    if asks && couch {
        let p = c.palette;
        let card = column![
            c.label(title, 24.),
            c.label(name, 19.),
            c.muted(copy, 16.),
            row![
                c.action("Keep editing", keep, true, true),
                c.action("Discard draft", discard, true, false),
            ]
            .spacing(c.scale(10.))
            .wrap()
        ]
        .spacing(c.scale(16.))
        .max_width(c.scale(540.));
        return container(scrollable(card).id("personal-discard"))
            .padding(c.inset())
            .center(Length::Fill)
            .style(move |_| p.panel(p.background))
            .into();
    }
    let page = match state.presentation.route {
        Route::SourceSettings(_, id) => source_settings(state, c, draft, id),
        Route::TurnSettings(_) => turn_settings(state, c, draft),
        _ => sources(state, c, draft),
    };
    if couch {
        return page;
    }
    let kit = &c.root.domains.ui.state.size_provider.kit();
    let question = asks.then(|| {
        let first = super::action_id(&keep);
        let stay = action(kit, "Keep editing").id(first.clone());
        let go = action(kit, "Discard draft").id(super::action_id(&discard));
        dialog(kit, title, keep.clone())
            .push(label(kit, name).strong().fill())
            .say(copy)
            .action(stay.on_press(keep))
            .action(go.danger().on_press(discard))
            .starts_on(first)
    });
    over(page, question)
}
fn sources<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
    draft: &'a Draft,
) -> Element<'a, Message> {
    let p = c.palette;
    let schedule = state
        .limits
        .as_ref()
        .and_then(|l| draft.turn_size(l).ok())
        .map(visual::turn_fact)
        .unwrap_or_else(|| fact(Icon::CircleAlert, "Check turn length"));
    let max = state.limits.as_ref().map_or(0, |l| l.max_sources);
    let mut list = column![
        if c.root.interface_mode.is_tenfoot() {
            Element::from(iced::widget::Space::new())
        } else {
            Element::from(c.label("Channel name", 16.))
        },
        super::entry::field(
            state,
            c,
            super::entry::Field::Name,
            text_input("e.g. Sunday mysteries", &draft.title)
                .style(crate::domains::ui::theme::TextInput::style())
                .id(iced::widget::Id::from(format!(
                    "personal-name:{:?}",
                    draft.id
                )))
                .on_input(Message::NameChanged)
                .padding(c.scale(12.0))
                .size(c.scale(22.0))
        ),
        container(
            ends(
                column![
                    c.label("Schedule", 18.),
                    c.facts(
                        [
                            visual::order_fact(draft.source_order).primary(),
                            schedule
                        ],
                        15.
                    ),
                ]
                .spacing(c.scale(6.)),
                c.tool(
                    "Edit schedule",
                    Icon::Pencil,
                    Message::OpenTurnSettings,
                    true
                ),
            )
            .gap(c.scale(12.))
            .keep(c.scale(180.))
            .wraps()
        )
        .padding(c.scale(14.))
        .width(Length::Fill)
        .style(move |_| p.panel(p.panel)),
        ends(
            c.label(format!("Sources   ·   {}", draft.sources.len()), 19.),
            if draft.sources.is_empty() || c.tv_editor() {
                c.action(
                    "Add source",
                    Message::AddSource,
                    draft.sources.len() < max,
                    draft.sources.is_empty(),
                )
            } else {
                c.tool(
                    "Add source",
                    Icon::Plus,
                    Message::AddSource,
                    draft.sources.len() < max,
                )
            }
        )
        .gap(c.scale(12.))
        .wraps(),
    ]
    .spacing(c.scale(12.0));
    if draft.sources.len() >= max && max > 0 {
        list = list.push(
            c.muted(format!("This server allows up to {max} sources."), 14.),
        );
    }
    for (index, source) in draft.sources.iter().enumerate() {
        let mut details = column![
            c.label(format!("{:02}    {}", index + 1, source.title), 18.0),
            c.facts(
                [
                    visual::progress_fact(source.progress),
                    visual::caught_up_fact(source.caught_up),
                ],
                14.
            )
        ]
        .spacing(c.scale(6.0))
        .width(Length::Fill);
        if matches!(source.target, SourceTarget::Collection(_)) {
            details = details.push(c.facts(
                [fact(
                    Icon::RefreshCw,
                    match source.processing {
                        Processing::AfterEpisode => {
                            "Switch shows after each episode"
                        }
                        Processing::AfterTurn => "Switch shows after each turn",
                        Processing::AfterSeries => {
                            "Finish each series before switching"
                        }
                    },
                )],
                14.0,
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
        let mut controls = row![c.tool(
            "Source settings",
            Icon::SlidersHorizontal,
            Message::OpenSource(source.id),
            true
        ),]
        .spacing(c.scale(4.));
        if draft.sources.len() > 1 || c.tv_editor() {
            controls = controls
                .push(c.tool(
                    "Move earlier",
                    Icon::ArrowUp,
                    Message::MoveSource(source.id, false),
                    index > 0,
                ))
                .push(c.tool(
                    "Move later",
                    Icon::ArrowDown,
                    Message::MoveSource(source.id, true),
                    index + 1 < draft.sources.len(),
                ));
        }
        let controls = controls.push(c.tool(
            "Remove",
            Icon::X,
            Message::RemoveSource(source.id),
            true,
        ));
        let content: Element<'_, Message> = if c.tv_editor() {
            column![source_content, controls.wrap()]
                .spacing(c.scale(10.))
                .into()
        } else {
            ends(source_content, controls)
                .keep(c.scale(235.))
                .gap(c.scale(10.))
                .wraps()
                .into()
        };
        list = list.push(
            container(content)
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
    if let Some(choices) = super::episodes::choices(state, c, draft) {
        list = list.push(choices);
    }
    let preview = preview(state, c);
    let save_blocked_reason = state.save_blocked_reason();
    let mut footer = column![].spacing(c.scale(8.0));
    if let Some(reason) = save_blocked_reason {
        footer = footer.push(c.muted(reason, 15.0));
    }
    let save = state.preview.as_ref().map_or(Message::Noop, |preview| {
        Message::SaveReviewed {
            scene: state.scene,
            draft: draft.id,
            generation: draft.generation,
            preview: preview.id,
        }
    });
    let can_discard = !state.unresolved_save(draft.id);
    let controls: Element<'_, Message> = if c.tv_editor() {
        row![
            c.action(
                if draft.editing.is_some() {
                    "Save changes"
                } else {
                    "Create channel"
                },
                save,
                save_blocked_reason.is_none(),
                true
            ),
            c.action("Keep draft", Message::Back, true, false),
            c.action("Discard…", Message::AskDiscard(true), can_discard, false),
            c.action(
                "Desktop editor",
                Message::OpenDesktopEditor,
                state.limits.is_some(),
                false
            ),
        ]
        .spacing(c.scale(10.))
        .wrap()
        .into()
    } else {
        let kit = c.root.domains.ui.state.size_provider.kit();
        let keep = action(&kit, "Keep draft")
            .bare()
            .id(super::action_id(&Message::Back))
            .on_press(Message::Back);
        let save = action(
            &kit,
            if draft.editing.is_some() {
                "Save"
            } else {
                "Create"
            },
        )
        .icon(Icon::Check)
        .lead()
        .id(super::action_id(&save))
        .on_press_maybe(save_blocked_reason.is_none().then_some(save));
        ends(
            c.tool(
                "Discard draft",
                Icon::Trash2,
                Message::AskDiscard(true),
                can_discard,
            ),
            row![keep, save].spacing(c.scale(8.)),
        )
        .keep(c.scale(40.))
        .gap(c.scale(8.))
        .wraps()
        .into()
    };
    let footer = footer.push(controls);
    container(
        column![
            visual::header(
                c,
                if draft.editing.is_some() {
                    "Edit personal channel"
                } else {
                    "New personal channel"
                },
                false
            ),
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
        .spacing(c.scale(if c.short() { 10. } else { 18. })),
    )
    .padding(c.inset())
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| c.page())
    .into()
}
fn preview<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
) -> Element<'a, Message> {
    let Some(draft) = &state.draft else {
        return column![].into();
    };
    let refresh = !state.reads.in_flight(&ReadTarget::Preview(draft.id))
        && state.forecast_error.is_none()
        && state
            .definition_review
            .as_ref()
            .is_none_or(|r| r.draft_id != draft.id)
        && state
            .limits
            .as_ref()
            .is_some_and(|l| draft.validate(l).is_ok());
    let mut heading =
        row![c.label("Schedule preview", 20.).width(Length::Fill)]
            .align_y(iced::Alignment::Center)
            .spacing(c.scale(10.));
    if refresh && !c.tv_editor() {
        heading = heading.push(c.tool(
            "Refresh preview",
            Icon::RefreshCw,
            Message::Refresh,
            true,
        ));
    }
    let mut content = column![heading].spacing(c.scale(14.0));
    if let Some(review) = state
        .definition_review
        .as_ref()
        .filter(|review| review.draft_id == draft.id)
    {
        content = content.push(c.label("Review saved settings", 18.0))
            .push(c.explanation("Your changes are kept. Review the current saved settings before replacing them.", 15.0));
        if let Some(saved) = &review.latest {
            content = content.push(c.label(&saved.title, 18.0)).push(c.facts(
                [
                    visual::order_fact(saved.source_order),
                    visual::turn_fact(saved.turn_size),
                ],
                15.,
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
        content = content.push(c.helper(
            Icon::RefreshCw,
            "Reload saved settings",
            Message::Refresh,
            true,
        ));
        return content.into();
    }
    if state.reads.in_flight(&ReadTarget::Preview(draft.id)) {
        content = content.push(c.muted(
            if state.preview.is_some() {
                "Updating… The last preview is shown below."
            } else {
                "Updating preview…"
            },
            15.0,
        ));
    } else if let Some(error) = &state.forecast_error {
        content = content
            .push(c.label("Couldn’t update upcoming turns.", 15.0))
            .push(c.muted(error, 12.0))
            .push(c.helper(
                Icon::RefreshCw,
                "Retry preview",
                Message::Refresh,
                true,
            ));
        return content.into();
    } else if refresh && c.tv_editor() {
        content = content.push(c.helper(
            Icon::RefreshCw,
            "Refresh preview",
            Message::Refresh,
            true,
        ));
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
                    .spacing(c.scale(10.0))
                    .wrap(),
                );
            }
        }
        content =
            content.push(turn_board::forecast(state, c, &preview.forecast));
    } else if draft.sources.is_empty() && draft.editing.is_some() {
        content = content.push(c.muted("No future turns until sources are added. The current committed turn stays unchanged.", 15.0));
    } else if draft.title.trim().is_empty() || draft.sources.is_empty() {
        content = content.push(c.explanation(
            "Name your channel and add sources to preview its turns.",
            15.0,
        ));
    }
    content.into()
}
fn settings_actions(c: Context<'_>) -> Element<'_, Message> {
    let done = c.action("Done", Message::SettingsDone, true, true);
    let cancel = c.action("Cancel", Message::SettingsCancel, true, false);
    let ways = if c.tv_editor() {
        row![done, cancel]
    } else {
        row![iced::widget::Space::new().width(Length::Fill), cancel, done]
    };
    ways.spacing(c.scale(12.)).into()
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
    let mut settings = column![
        c.label(&source.title, 22.0),
        c.label("Watch history", 18.0),
        c.choice(
            visual::progress_label(Progress::Ordinary),
            source.progress == Progress::Ordinary,
            Message::SetProgress(id, Progress::Ordinary),
            true
        ),
        c.choice(
            visual::progress_label(Progress::Independent),
            source.progress == Progress::Independent,
            Message::SetProgress(id, Progress::Independent),
            true
        ),
        c.muted(
            match source.progress {
                Progress::Ordinary => "Library history updates for everyone who watches. With shared progress, the group keeps one saved place.",
                Progress::Independent => "Only the channel remembers where you stop. Everyone’s library history stays unchanged.",
            },
            15.0
        ),
    ]
    .spacing(c.scale(12.0));
    if source.progress == Progress::Independent {
        if source.start.is_none() && state.preset_seed.as_ref().is_some_and(|seed| seed.preset == ferrex_player_api::channels::ChannelPresetV1::FavoriteReruns) {
            settings = settings.push(c.muted("Choose the beginning for reruns. Existing saved places are kept.", 15.0));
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
            .push(c.label("Individual starting point", 18.0))
            .push(c.choice(
                "Use my place in the library",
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
            settings_actions(c),
        ]
        .spacing(c.scale(20.0)),
    )
    .padding(c.inset())
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| c.page())
    .into()
}
fn turn_settings<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
    draft: &'a Draft,
) -> Element<'a, Message> {
    let mut settings =
        column![c.label("Source order", 18.0),c.explanation("Each source gets a turn. Play them in the listed order or shuffle once per round.",15.)].spacing(c.scale(12.0));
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
            .push(super::entry::field(
                state,
                c,
                super::entry::Field::Episodes,
                text_input("Episodes per turn", &draft.episode_input)
                    .style(crate::domains::ui::theme::TextInput::style())
                    .id(iced::widget::Id::from(format!(
                        "personal-episodes:{:?}",
                        draft.id
                    )))
                    .on_input(Message::EpisodeInput)
                    .padding(c.scale(12.0))
                    .size(c.scale(16.0)),
            ))
            .push(c.muted(
                format!(
                    "Choose 1–{} episodes. A movie takes a whole turn.",
                    state.limits.as_ref().map_or(1, |l| l.max_turn_items)
                ),
                14.0,
            ));
    }
    if draft.turn_kind == TurnKind::ApproximateTime {
        settings = settings.push(super::entry::field(state,c,super::entry::Field::Minutes,text_input("Minutes per turn", &draft.minute_input).style(crate::domains::ui::theme::TextInput::style())
            .id(iced::widget::Id::from(format!("personal-minutes:{:?}", draft.id))).on_input(Message::MinuteInput)
            .padding(c.scale(12.0)).size(c.scale(16.0)))).push(c.explanation("Turns end at a whole episode or movie. An item with unknown duration gets its own turn.", 12.0));
    }
    container(
        column![
            visual::header(c, "Schedule", false),
            c.split(settings.into(), preview(state, c), None,),
            settings_actions(c),
        ]
        .spacing(c.scale(20.0)),
    )
    .padding(c.inset())
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| c.page())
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
            .filter(|item| item.media_id == id && item.occurrence_id.is_some())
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
        record = record.push(watch::controls(state, c, id));
    } else {
        record = record.push(c.muted("Title unavailable", 18.0));
    }
    let content = column![
        visual::header(c, "Watch record", false),
        container(record)
            .padding(c.scale(16.0))
            .width(Length::Fill)
            .style(move |_| p.panel(p.panel)),
        c.helper(Icon::ArrowLeft, "Back to watching", Message::Back, true)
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
    .style(move |_| c.page())
    .into()
}
