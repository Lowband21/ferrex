//! A saved occurrence is always presented separately from predicted turns.
use super::{
    Message, PersonalState, activity,
    model::*,
    programme::{Action, Section},
    selection::PageStatus,
    visual::{self, Context},
};
use crate::domains::ui::channels::{
    personal_playback, playback_bridge::personal as bridge, programme_art,
};
use crate::domains::ui::views::components::metadata::{fact, media_icon};
use ferrex_player_kit::{Icon, Kit};
use iced::{
    Alignment, Border, Element, Length, Size,
    font::Weight,
    widget::{Space, Stack, column, container, progress_bar, row, scrollable},
};
use uuid::Uuid;

fn selected_section(state: &PersonalState) -> Section {
    if state.section == Section::Activity && !activity::advertised(state) {
        Section::Programme
    } else {
        state.section
    }
}

/// The desktop shell places this beside the visibility and artwork tools
/// so the channel stays navigable while the programme scrolls.
pub(crate) fn board_navigation<'a>(
    state: &PersonalState,
    c: Context<'a>,
) -> Element<'a, Message> {
    let mut nav =
        row![c.tool("All channels", Icon::ArrowLeft, Message::Back, true)]
            .align_y(Alignment::Center)
            .spacing(c.scale(10.));
    let activity = activity::advertised(state);
    let section = selected_section(state);
    for (value, label) in [
        (Section::Programme, "Programme"),
        (Section::Schedule, "Schedule"),
        (Section::Activity, "Activity"),
    ] {
        if value != Section::Activity || activity {
            nav = nav.push(c.tab(
                label,
                value == section,
                Message::Programme(Action::Switch {
                    scene: state.scene,
                    section: value,
                }),
            ));
        }
    }
    nav.wrap().into()
}

pub(super) fn view<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
) -> Element<'a, Message> {
    let id = match state.presentation.route {
        Route::Directory => return super::directory::view(state, c),
        Route::Board(id) => id,
        _ => unreachable!(),
    };
    let Some(board) = state.boards.get(&id) else {
        let checking = state.reads.in_flight(&ReadTarget::Session(id));
        return container(
            column![
                c.tool("All channels", Icon::ArrowLeft, Message::Back, true),
                c.label(
                    if checking {
                        "Opening channel…"
                    } else {
                        "Couldn’t open this channel."
                    },
                    22.
                ),
                c.action("Refresh channel", Message::Refresh, !checking, true),
            ]
            .spacing(c.scale(16.)),
        )
        .padding(c.inset())
        .into();
    };
    let narrow = c.bounds.width < c.scale(610.);
    let mut heading = row![]
        .spacing(c.scale(16.))
        .align_y(Alignment::Center)
        .width(Length::Fill);
    if !narrow {
        heading = heading.push(super::directory::cover(
            c,
            id,
            &board.title,
            c.scale(116.),
            c.scale(65.),
        ));
    }
    heading = heading.push(
        column![
            c.label(&board.title, 26.).font(Kit::font(Weight::Semibold)),
            c.facts(
                [
                    fact(Icon::Repeat, "Personal channel").primary(),
                    visual::order_fact(board.source_order),
                    visual::turn_fact(board.turn_size),
                ],
                15.
            )
        ]
        .width(Length::Fill)
        .spacing(c.scale(5.)),
    );
    let continuing = state
        .draft
        .as_ref()
        .and_then(|draft| draft.editing)
        .is_some_and(|(channel, _)| channel == id);
    let edit_label = "Edit sources & schedule";
    let edit = if continuing {
        c.action("Continue draft", Message::Edit(id), true, false)
    } else if c.bounds.width >= c.scale(920.) {
        c.helper(Icon::Pencil, edit_label, Message::Edit(id), true)
    } else {
        c.tool(edit_label, Icon::Pencil, Message::Edit(id), true)
    };
    let section = selected_section(state);
    let mut content = column![]
        .push(
            c.root
                .interface_mode
                .is_tenfoot()
                .then(|| board_navigation(state, c)),
        )
        .spacing(c.scale(18.))
        .width(Length::Fill);
    if !state.guide.can_edit(id) {
        content = content.push(heading);
    } else if narrow && (continuing || c.root.interface_mode.is_tenfoot()) {
        content = content.push(heading).push(edit);
    } else {
        content = content.push(heading.push(edit));
    }
    match section {
        Section::Programme => {
            content = content.push(spotlight(state, c, board));
            let shared = state.guide.shared(id);
            if let Some(turn) = board.current.as_ref().filter(|_| !shared) {
                if turn.items.len() > board.item_index + 1 {
                    content = content.push(c.label(
                        if board.replaying {
                            "Next title"
                        } else {
                            "Next in this turn"
                        },
                        19.,
                    ));
                    for (index, item) in
                        turn.items.iter().enumerate().skip(board.item_index + 1)
                    {
                        content = content
                            .push(committed_row(state, c, item, index, turn));
                    }
                }
                if board.item_index > 0 {
                    content =
                        content.push(c.muted("Earlier in this turn", 16.));
                    for (index, item) in
                        turn.items.iter().take(board.item_index).enumerate()
                    {
                        content = content
                            .push(committed_row(state, c, item, index, turn));
                    }
                }
            }
            if !shared {
                content = content.push(forecast(state, c, &board.future));
            }
        }
        Section::Activity => content = content.push(history(state, c, id)),
        Section::Schedule => content = content.push(schedule(state, c, board)),
    }
    let id = iced::widget::Id::from(format!("personal-board:{id}"));
    container(
        scrollable(
            container(content)
                .padding(iced::Padding::ZERO.right(c.scale(16.)))
                .width(Length::Fill),
        )
        .id(id)
        .on_scroll(|v| Message::BoardScrolled(v.absolute_offset().y))
        .height(Length::Fill),
    )
    .padding(c.inset())
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| c.page())
    .into()
}

fn schedule<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
    board: &'a Board,
) -> Element<'a, Message> {
    let mut content = column![
        c.label("Sources", 20.),
        c.explanation(
            if state.guide.can_edit(board.channel_id) {
                "Each source gets a turn. Open one to change how it plays."
            } else {
                "Each source gets a turn."
            },
            15.
        )
    ]
    .spacing(c.scale(10.));
    if state.guide.can_edit(board.channel_id) && board.sources.is_empty() {
        content = content.push(c.muted(
            "Use Edit sources & schedule to add a series or collection.",
            15.,
        ));
    }
    for (index, source) in board.sources.iter().enumerate() {
        let active = board
            .current
            .as_ref()
            .is_some_and(|turn| turn.source_id == source.id);
        let open = Message::EditSource {
            channel_id: board.channel_id,
            source_id: source.id,
        };
        let editable = state.guide.can_edit(board.channel_id);
        if !c.root.interface_mode.is_tenfoot() {
            let mut rules = vec![
                visual::progress_fact(source.progress),
                visual::caught_up_fact(source.caught_up),
            ];
            if active {
                rules.push(fact(Icon::CircleDot, "Current turn").active());
            }
            let words = column![
                c.label(format!("{:02}   {}", index + 1, source.title), 17.),
                c.facts(rules, 14.),
            ]
            .width(Length::Fill)
            .spacing(c.scale(5.));
            let mut line =
                row![words].align_y(Alignment::Center).spacing(c.scale(8.));
            if editable {
                let kit = c.root.domains.ui.state.size_provider.kit();
                line = line.push(
                    ferrex_player_kit::icon(&kit, Icon::ChevronRight)
                        .ink(ferrex_player_kit::Ink::Dim),
                );
            }
            content = content.push(c.choice_content(
                line.into(),
                active,
                open,
                editable,
            ));
            continue;
        }
        let label = format!(
            "{:02}   {}   ·   {}{}{}",
            index + 1,
            source.title,
            visual::progress_label(source.progress),
            if source.caught_up == CaughtUp::Repeat {
                "   ·   Repeat when caught up"
            } else {
                ""
            },
            if active { "   ·   Current turn" } else { "" }
        );
        content = content.push(c.choice(label, active, open, editable));
    }
    if let Some(saved) = super::episodes::saved(state, c, board) {
        content = content.push(saved);
    }
    content.into()
}

fn history<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
    id: Uuid,
) -> Element<'a, Message> {
    let view = &state.activity;
    let matching = view.channel_id == Some(id);
    let loading = matching
        && view
            .pending
            .as_ref()
            .is_some_and(|p| p.scene == state.scene);
    let rows = if matching { activity::rows(state) } else { &[] };
    let mut content = column![
        row![
            c.label("Recent activity", 20.).width(Length::Fill),
            c.tool(
                if loading {
                    "Checking…"
                } else {
                    "Refresh activity"
                },
                Icon::RefreshCw,
                Message::Activity(activity::Message::Load(id)),
                !loading,
            )
        ]
        .spacing(c.scale(12.))
        .align_y(Alignment::Center),
        c.muted("What played and what you skipped on this channel.", 15.)
    ]
    .spacing(c.scale(12.));
    if !loading && matching && rows.is_empty() {
        let note = match view.status {
            PageStatus::Failed => {
                "Couldn’t load activity. Refresh to try again."
            }
            PageStatus::Unsupported => {
                "Recent activity isn’t available on this server."
            }
            PageStatus::Loaded
                if view
                    .scope
                    .as_ref()
                    .is_some_and(|(_, scene)| *scene == state.scene) =>
            {
                "Nothing has played on this channel yet."
            }
            _ => "Refresh to see the latest activity.",
        };
        content = content.push(c.muted(note, 16.));
    }
    for event in rows {
        let name = event
            .item
            .as_ref()
            .map(|item| item.title.as_str())
            .unwrap_or("Unavailable programme");
        let mut lines = column![c.label(name, 17.)]
            .width(Length::Fill)
            .spacing(c.scale(4.));
        if let Some(subtitle) = visual::activity_subtitle(c.root, event) {
            lines = lines.push(c.muted(subtitle, 14.));
        }
        if let Some(at) =
            chrono::DateTime::from_timestamp_millis(event.recorded_at_ms)
        {
            lines = lines.push(
                c.muted(
                    at.with_timezone(&chrono::Local)
                        .format("%e %b %Y  ·  %H:%M")
                        .to_string(),
                    13.,
                ),
            );
        }
        let p = c.palette;
        content = content.push(
            container(
                row![
                    c.label(visual::activity_label(event), 15.)
                        .width(c.scale(82.))
                        .color(p.accent),
                    lines
                ]
                .spacing(c.scale(14.))
                .align_y(Alignment::Center),
            )
            .padding(c.scale(14.))
            .style(move |_| p.panel(p.panel)),
        );
    }
    if matching && view.next_cursor.is_some() && !rows.is_empty() {
        content = content.push(c.helper(
            Icon::ArrowDown,
            "Earlier activity",
            Message::Activity(activity::Message::More),
            !loading,
        ));
    }
    content.into()
}

fn detail<'a>(
    state: &PersonalState,
    c: Context<'a>,
    turn: &TurnView,
    index: usize,
    item: &ItemView,
) -> Element<'a, Message> {
    c.tool(
        "Details",
        Icon::Info,
        Message::Programme(Action::Details {
            scene: state.scene,
            turn: turn.key.clone(),
            position: index,
            media: item.media_id,
            occurrence: item.occurrence_id,
        }),
        true,
    )
}

fn labels<'a>(
    c: Context<'a>,
    item: &ItemView,
    size: f32,
) -> Element<'a, Message> {
    let mut parts = Vec::new();
    if let Some(subtitle) = c.item_subtitle(item) {
        parts.push(fact(media_icon(item.media_id), subtitle));
    }
    parts.push(fact(Icon::Clock, visual::duration(item.duration_ms)));
    c.facts(parts, size)
}

fn thumbnail<'a>(c: Context<'a>, item: &ItemView) -> Element<'a, Message> {
    let width = c.scale(if c.bounds.width >= c.scale(720.) {
        144.
    } else {
        86.
    });
    programme_art::tile(
        c.root,
        None,
        Some(item.media_id),
        &item.title,
        Size::new(width, width * 9. / 16.),
    )
    .map(|_| Message::Noop)
}

fn committed_row<'a>(
    state: &PersonalState,
    c: Context<'a>,
    item: &'a ItemView,
    index: usize,
    turn: &TurnView,
) -> Element<'a, Message> {
    let p = c.palette;
    let mut line = row![
        // Digits differ in width, and what stands beside them has to line up.
        c.muted(format!("{:02}", index + 1), 15.)
            .width(c.scale(21.))
    ]
    .spacing(c.scale(16.))
    .align_y(Alignment::Center);
    if c.bounds.width >= c.scale(370.) && item.occurrence_id.is_some() {
        line = line.push(thumbnail(c, item));
    }
    let mut name = column![c.label(&item.title, 17.)]
        .spacing(c.scale(4.))
        .width(Length::Fill);
    if item.occurrence_id.is_some() {
        name = name.push(labels(c, item, 14.));
    } else if let Some(message) = &item.subtitle {
        name = name.push(c.muted(message, 14.));
    }
    line = line.push(name);
    if item.occurrence_id.is_some() {
        line = line.push(detail(state, c, turn, index, item));
    }
    container(line)
        .width(Length::Fill)
        .padding(c.scale(14.))
        .style(move |_| p.panel(p.panel))
        .into()
}
fn spotlight<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
    board: &'a Board,
) -> Element<'a, Message> {
    let id = board.channel_id;
    let p = c.palette;
    let local = personal_playback::has_local_playback(c.root, id);
    let retained = bridge::retained_ticket(c.root)
        .is_some_and(|ticket| ticket.ticket.channel_id == id);
    let channel_state = &c.root.domains.ui.state.channels;
    let selected = personal_playback::authoritative_mode(channel_state)
        .active_channel_id
        == Some(id)
        || state
            .guide
            .facts
            .get(&id)
            .is_some_and(|entry| entry.selected);
    let busy = state.playback_pending.is_some();
    let idle = !busy && state.limits.is_some();
    let mut body = column![].width(Length::Fill).spacing(c.scale(10.));
    let mut controls = row![].spacing(c.scale(9.)).align_y(Alignment::Center);
    let mut programme = None;
    use super::playback;
    use crate::domains::ui::channels::tuning;
    let mode = state.guide.progress(id);
    let shared = state.guide.shared(id);
    let takeover = state.takeover_offered(id);
    let can_start =
        !local && (board.current.is_some() || !board.sources.is_empty());
    if shared
        || takeover
        || can_start
        || board.status == PlaybackStatus::NeedsAttention
    {
        let play = playback::primary(state, board, retained);
        if c.root.interface_mode.is_tenfoot() {
            controls = controls.push(c.action(
                play.label,
                play.message,
                play.enabled,
                true,
            ));
        } else {
            let kit = c.root.domains.ui.state.size_provider.kit();
            let name = if play.label == "Play channel" {
                "Play"
            } else {
                play.label
            };
            controls = controls.push(
                ferrex_player_kit::action(&kit, name)
                    .lead()
                    .icon(Icon::Play)
                    .named(play.label)
                    .id(super::action_id(&play.message))
                    .on_press_maybe(play.enabled.then_some(play.message)),
            );
        }
    }
    if let Some(next) = playback::next_turn(state, board, retained) {
        controls = controls.push(c.tool(
            if board.replaying {
                "Next title"
            } else {
                "Next turn"
            },
            Icon::SkipForward,
            next,
            true,
        ));
    }
    if shared {
        body = body.push(c.label("Shared progress", 15.).color(p.accent));
        if let Some(title) = state.guide.shared_bookmark(id) {
            body = body.push(c.label(title, 23.));
        }
    } else if let Some(turn) = &board.current {
        let top = if local {
            "Playing here"
        } else if board.status == PlaybackStatus::NeedsAttention {
            "Needs attention"
        } else {
            "Current programme"
        };
        body = body.push(
            c.label(
                if board.replaying {
                    format!("{top}  ·  Replay")
                } else {
                    format!(
                        "{top}  ·  {} of {} in this turn",
                        board.item_index + 1,
                        turn.items.len()
                    )
                },
                15.,
            )
            .color(p.accent),
        );
        if let Some(item) = turn.items.get(board.item_index) {
            body = body.push(
                c.label(&item.title, 23.).font(Kit::font(Weight::Semibold)),
            );
            if item.occurrence_id.is_some() {
                programme = Some((item.media_id, item.title.as_str()));
                let source = c.turn_caption(turn, item);
                body = body
                    .push(labels(c, item, 15.))
                    .push(c.facts([fact(Icon::History, source)], 14.));
                if item.position_ms >= 1000 {
                    let text = super::directory::clock(item.position_ms);
                    let mut resume = row![
                        c.label(format!("Resume at {text}"), 14.)
                            .color(p.accent)
                    ]
                    .align_y(Alignment::Center)
                    .spacing(c.scale(16.));
                    if let Some(duration) = item.duration_ms.filter(|d| *d != 0)
                    {
                        resume = resume.push(
                            progress_bar(
                                0.0..=1.,
                                (item.position_ms as f32 / duration as f32)
                                    .min(1.),
                            )
                            .style(crate::domains::ui::theme::Progress::style())
                            .girth(c.scale(4.))
                            .length(Length::Fill),
                        );
                    }
                    body = body.push(resume);
                }
            } else if let Some(note) = &item.subtitle {
                body = body.push(c.muted(note, 15.));
            }
        }
        if let Some(item) = turn
            .items
            .get(board.item_index)
            .filter(|i| i.occurrence_id.is_some())
        {
            controls = controls
                .push(detail(state, c, turn, board.item_index, item))
                .push(c.tool(
                    "Watch record",
                    Icon::History,
                    Message::Watch(item.media_id),
                    true,
                ));
        }
    } else if board.sources.is_empty() && !state.guide.can_edit(id) {
        body = body.push(c.label("No sources yet", 21.));
    } else if board.sources.is_empty() {
        body = body
            .push(c.label("Add a source to start watching", 21.))
            .push(
                c.muted("Your settings and channel progress are saved.", 15.),
            );
        controls = controls.push(c.action(
            "Choose sources",
            Message::Edit(id),
            true,
            true,
        ));
    } else if board.status == PlaybackStatus::Waiting {
        body = body.push(c.label("All caught up", 22.)).push(
            c.muted("Checking starts playback if a new episode is ready.", 15.),
        );
    } else {
        if let Some(first) = board
            .future
            .turns
            .first()
            .filter(|_| {
                !board.future.is_stale() && state.forecast_error.is_none()
            })
            .and_then(|turn| turn.items.first())
        {
            programme = Some((first.media_id, first.title.as_str()));
            body = body
                .push(c.label("First up  ·  Preview", 15.).color(p.accent))
                .push(c.label(&first.title, 22.))
                .push(labels(c, first, 15.));
        } else {
            body = body.push(c.label("Ready to play", 21.));
        }
        body = body.push(
            c.muted("The first turn is chosen when you press Play.", 15.),
        );
    }
    if let Some(mode) = mode {
        body = body.push(c.muted(tuning::description(mode), 15.));
        if !local && let Some(separate) = playback::separate(state, board) {
            controls = controls.push(c.action(
                separate.label,
                separate.message,
                separate.enabled,
                false,
            ));
        }
    }
    if takeover && !shared {
        body = body.push(c.muted(
            "Moving playback here will stop it on the other device.",
            15.,
        ));
    } else if !shared && (selected || retained || local) {
        controls = controls.push(c.action(
            "Exit channel",
            Message::Exit(id),
            idle,
            false,
        ));
    }
    body = body.push(controls.wrap());
    if state.limits.is_none() {
        let checking = state.reads.in_flight(&ReadTarget::Directory);
        body = body.push(c.muted(
            if checking {
                "Checking playback…"
            } else if state.capability_checked {
                "Channel playback isn’t available on this server."
            } else {
                "Refresh the channel to check playback availability."
            },
            15.,
        ));
    }
    let pad = c.scale(if c.short() { 14. } else { 20. });
    let width = (c.bounds.width - 2. * c.inset() - c.scale(16.)).max(1.);
    let media = programme.map(|(id, _)| id);
    let art = programme_art::backdrop(
        c.root,
        Some(id),
        media,
        (width * 0.55).min(c.scale(780.)),
    );
    let corner = c.scale(9.);
    if let Some(art) = art {
        if width >= c.scale(620.) {
            let lead =
                container(body).width(Length::FillPortion(6)).padding(pad);
            let height = c.scale(if c.short() { 148. } else { 216. });
            let content = row![
                lead,
                Space::new().width(Length::FillPortion(5)).height(height)
            ]
            .align_y(Alignment::Center)
            .width(Length::Fill);
            let background = art
                .backdrop(("programme", id, media), 0.55, c.scale(1.), corner)
                .map(|_| Message::Noop);
            return Stack::new().push(content).push_under(background).into();
        }
        // In a compact window the image gets a strip of its own.
        let size = Size::new(
            width,
            (width * 0.38).min(c.scale(if c.short() { 100. } else { 164. })),
        );
        return container(column![
            art.image(size).map(|_| Message::Noop),
            container(body).padding(pad)
        ])
        .width(Length::Fill)
        .style(move |_| p.panel(p.panel))
        .into();
    }
    let mut lead = row![].align_y(Alignment::Center).spacing(c.scale(22.));
    if width >= c.scale(470.)
        && let Some((media, title)) = programme
    {
        let w = c.scale(if c.short() { 86. } else { 116. });
        let size = Size::new(w, w * 1.5);
        let art = programme_art::programme(c.root, media)
            .portrait(c.root)
            .or_else(|| {
                programme_art::channel(
                    c.root,
                    id,
                    &[crate::domains::ui::artwork::Variant::Poster],
                )
            });
        let poster = art.map_or_else(
            || crate::domains::ui::channels::mark::mark(title, size, corner),
            |art| art.image(size).map(|_| Message::Noop),
        );
        lead = lead.push(poster);
    }
    container(lead.push(body))
        .padding(pad)
        .width(Length::Fill)
        .style(move |_| container::Style {
            border: Border {
                color: p.line,
                width: 1.,
                radius: corner.into(),
            },
            ..p.panel(p.panel)
        })
        .into()
}

/// Restrict schedule warnings to the preview that is actually on screen.
pub(crate) fn visible_forecast(
    state: &PersonalState,
) -> Option<(Uuid, &ForecastView)> {
    if state.forecast_error.is_some() {
        return None;
    }
    match state.presentation.route {
        Route::Board(id)
            if selected_section(state) == Section::Programme
                && !state.guide.shared(id) =>
        {
            let forecast = &state.current_board()?.future;
            (!forecast.stale && !forecast.is_stale()).then_some((id, forecast))
        }
        Route::Sources(_) if state.episodes.is_none() => {
            let draft = state.draft.as_ref()?;
            let preview = state.preview.as_ref()?;
            (state.discard.is_none()
                && state
                    .definition_review
                    .as_ref()
                    .is_none_or(|review| review.draft_id != draft.id)
                && preview.draft_id == draft.id
                && preview.generation == draft.generation
                && !preview.forecast.stale)
                .then_some((preview.id, &preview.forecast))
        }
        _ => None,
    }
}

pub(super) fn forecast<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
    forecast: &'a ForecastView,
) -> Element<'a, Message> {
    let p = c.palette;
    let board = matches!(state.presentation.route, Route::Board(_));
    let mut content = column![].spacing(c.scale(12.));
    if board {
        content = content.push(
            row![
                c.label("Upcoming turns", 20.).width(Length::Fill),
                c.tool(
                    "Refresh preview",
                    Icon::RefreshCw,
                    Message::Refresh,
                    true
                )
            ]
            .spacing(c.scale(12.))
            .align_y(Alignment::Center),
        );
    }
    if board && state.forecast_error.is_some() {
        return content.into();
    }
    // A draft preview has its own save deadline.
    if forecast.stale || (board && forecast.is_stale()) {
        return content
            .push(c.muted("Refresh to see the latest preview.", 15.))
            .into();
    }
    if !forecast.turns.is_empty() {
        content = content.push(c.explanation(
            if board {
                "Preview · What you watch can change this order."
            } else {
                "What you watch can change this order."
            },
            15.,
        ));
    } else {
        content = content.push(c.muted("No upcoming turns to show.", 15.));
    }
    let show = state.forecast_groups.max(3);
    for (n, turn) in forecast.turns.iter().enumerate().take(show) {
        let mut group = column![
            c.label(format!("{:02}   {}", n + 1, turn.source_title), 17.)
                .color(p.accent),
            c.facts([visual::progress_fact(turn.progress)], 13.)
        ]
        .spacing(c.scale(10.))
        .width(Length::Fill);
        for (index, item) in turn.items.iter().enumerate() {
            let mut line =
                row![].align_y(Alignment::Center).spacing(c.scale(14.));
            if board && c.bounds.width >= c.scale(370.) {
                line = line.push(thumbnail(c, item));
            }
            let mut labels =
                column![c.label(&item.title, 16.), labels(c, item, 14.)]
                    .spacing(c.scale(4.))
                    .width(Length::Fill);
            if item.position_ms >= 1000 {
                labels = labels.push(c.muted(
                    format!(
                        "Resume at {}",
                        super::directory::clock(item.position_ms)
                    ),
                    13.,
                ));
            }
            line = line.push(labels);
            if board {
                line = line.push(detail(state, c, turn, index, item));
            }
            if c.tv_editor() {
                // A preview row can be taller than the available pane.
                // Give each title its own focus stop for directional reading.
                group=group.push(crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
                    container(line).padding(c.scale(6.)).width(Length::Fill),
                    Message::Noop,c.scale(1.),iced::widget::Id::from(format!("channel-preview:{}:{index}",turn.key))));
            } else {
                group = group.push(line);
            }
        }
        if let Some(note) = forecast.turn_note(turn) {
            group = group.push(c.muted(note, 14.));
        }
        content = content.push(
            container(group)
                .padding(c.scale(16.))
                .width(Length::Fill)
                .style(move |_| p.panel(p.panel)),
        );
    }
    if forecast.turns.len() > show {
        content = content.push(c.helper(
            Icon::ArrowDown,
            "Show more turns",
            Message::ShowMoreForecast,
            true,
        ));
    }
    if forecast.has_more {
        content = content.push(c.muted("More turns follow as you watch.", 14.));
    }
    if forecast.evaluated_at > 0
        && let Some(at) =
            chrono::DateTime::from_timestamp_millis(forecast.evaluated_at)
    {
        content = content.push(c.muted(
            format!(
                "Updated {}",
                at.with_timezone(&chrono::Local).format("%H:%M")
            ),
            13.,
        ));
    }
    content.into()
}
