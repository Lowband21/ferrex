//! Rows share a channel rail. Short windows keep the same controls, with
//! the programme cards under the station. The station opens the full list.
use super::*;
use ferrex_player_kit::label;
use iced::widget::{Row, Space, column};

#[derive(Clone, Copy)]
struct Columns {
    tv: bool,
    stacked: bool,
    count: usize,
    rail: f32,
}

impl Columns {
    fn new(c: Context<'_>) -> Self {
        let tv = c.root.interface_mode.is_tenfoot();
        let width = c.bounds.width - 2. * c.inset();
        let rail = c.scale(if tv { 348. } else { 260. });
        let minimum = c.scale(if tv { 274. } else { 206. });
        let stacked = width < rail + 2. * (minimum + gap(c));
        let room = if stacked {
            width
        } else {
            width - rail - gap(c)
        };
        let count = (((room + gap(c)) / (minimum + gap(c))).floor() as usize)
            .clamp(1, 4);
        Self {
            tv,
            stacked,
            count,
            rail,
        }
    }
}

fn filters<'a>(c: Context<'a>, s: &'a Live, layout: Columns) -> Face<'a> {
    let mut controls = row![].spacing(gap(c) * 0.7).align_y(Alignment::Center);
    if !layout.tv {
        controls = controls.push(
            text_input("Channel, programme or category", &s.query)
                .on_input(|q| ui(Message::Query(q)))
                .on_submit(ui(Message::Search))
                .style(theme::TextInput::style())
                .size(c.scale(16.))
                .padding(gap(c))
                .width(
                    c.scale(304.).min(
                        (c.bounds.width - c.inset() * 2. - c.scale(94.))
                            .max(c.scale(100.)),
                    ),
                ),
        );
    }
    let find = if layout.tv {
        Message::Find
    } else {
        Message::Search
    };
    controls =
        controls.push(tool(c, "find", Icon::Search, "Search", find, false));
    if !s.term.is_empty() {
        controls = controls.push(tool(
            c,
            "clear-query",
            Icon::X,
            "Clear search",
            Message::ClearSearch,
            false,
        ));
    }
    controls
        .push(tool(
            c,
            "favourite",
            Icon::Star,
            "Favourites",
            Message::Favourites,
            s.favourites,
        ))
        .push(tool(
            c,
            "hidden",
            Icon::EyeOff,
            "Show hidden",
            Message::Hidden,
            s.hidden,
        ))
        .wrap()
        .into()
}

fn dates<'a>(c: Context<'a>, s: &Live, g: &Guide) -> Face<'a> {
    let week = g.end - g.start >= DAY;
    let across = stamp(g.start, "%F") != stamp(g.end, "%F");
    let range = if s.start.is_none() && !week {
        stamp(g.now, "%a %-d %b   %H:%M")
    } else if week {
        format!(
            "{} – {}",
            stamp(g.start, "%a %-d %b"),
            stamp(g.end, "%a %-d %b")
        )
    } else {
        format!(
            "{} – {}",
            when(g.start),
            if across { when(g.end) } else { time(g.end) }
        )
    };
    let mut dates = row![
        c.label(range, size(c, 20.)),
        tool(
            c,
            "now",
            Icon::Clock,
            "Now",
            Message::Start(None),
            s.start.is_none()
        )
    ]
    .spacing(gap(c) * 0.8)
    .align_y(Alignment::Center);
    for (key, label, icon, step) in [
        ("yesterday", "−1 day", Icon::Calendar, -DAY),
        ("earlier", "Earlier", Icon::ChevronLeft, -SPAN),
        ("later", "Later", Icon::ChevronRight, SPAN),
        ("tomorrow", "+1 day", Icon::Calendar, DAY),
    ] {
        let at = if step == SPAN {
            g.end
        } else {
            move_start(g.start, step)
        };
        if at >= g.now - DAY + 60 && at + SPAN <= g.now + 21 * DAY {
            dates = dates.push(tool(
                c,
                key,
                icon,
                label,
                Message::Start(Some(at)),
                false,
            ));
        }
    }
    dates.wrap().into()
}

fn stations<'a>(c: Context<'a>, g: &'a Guide) -> Face<'a> {
    let mut controls = row![].spacing(gap(c) * 2.).align_y(Alignment::Center);
    for b in &g.sources {
        let capacity = match b.streams {
            Some(0) if b.problem.is_none() && g.initializing => {
                "Loading channels…".to_owned()
            }
            Some(0) => "Unavailable".to_owned(),
            Some(n) => format!("{} of {n} in use", b.in_use),
            None => format!("{} in use", b.in_use),
        };
        let color = if b.problem.is_some() {
            word::attention()
        } else {
            c.palette.muted
        };
        controls = controls.push(
            row![
                icon_text_with_size(Icon::Tv, c.scale(size(c, 15.)))
                    .color(color),
                c.muted(format!("{}   ·   {capacity}", b.name), size(c, 14.))
                    .color(color),
            ]
            .spacing(gap(c) * 0.75)
            .align_y(Alignment::Center),
        );
    }
    controls.wrap().into()
}

pub(super) fn guide<'a>(c: Context<'a>, s: &'a Live) -> Face<'a> {
    let layout = Columns::new(c);
    let filters = filters(c, s, layout);
    let mut list = column![].spacing(gap(c));
    let Some(g) = s.guide.as_ref() else {
        list = list.push(filters);
        if s.loading.is_some() {
            list = list.push(c.muted("Loading guide…", size(c, 17.)));
        }
        return list.into();
    };
    if g.sources.is_empty() {
        let message = if g.recordings_available {
            "Open Recordings to see saved programmes."
        } else {
            "Ask the server administrator to set up Live TV and grant this account access."
        };
        return list
            .push(c.label("No live sources available", size(c, 24.)))
            .push(c.muted(message, size(c, 17.)))
            .into();
    }
    let status = stations(c, g);
    if !layout.stacked
        && g.sources.len() == 1
        && s.term.is_empty()
        && c.bounds.width >= c.scale(if layout.tv { 1260. } else { 1130. })
    {
        list = list.push(
            row![filters, Space::new().width(Length::Fill), status]
                .spacing(gap(c))
                .align_y(Alignment::Center),
        );
    } else {
        list = list.push(filters).push(status);
    }
    for source in &g.sources {
        if let Some(error) = &source.problem {
            list = list.push(
                c.label(format!("{}  ·  {error}", source.name), size(c, 16.))
                    .color(word::attention()),
            );
        }
    }
    list = list.push(dates(c, s, g));
    if !s.term.is_empty() {
        list = list
            .push(c.muted(format!("Matches for “{}”", s.term), size(c, 16.)));
    }
    if g.channels.is_empty() {
        let hint = if g.initializing {
            "Loading channels and programmes…"
        } else if s.favourites && s.term.is_empty() {
            "No favourite channels here. Turn off Favourites and choose a station to add one."
        } else {
            "No channels match this search or time window."
        };
        list = list.push(c.muted(hint, size(c, 17.)));
    }
    for channel in &g.channels {
        list = list.push(guide_row(c, s, g, channel, layout));
    }
    list.push(pages(c, s.offset, g.total, PAGE, false)).into()
}

fn rail<'a>(
    c: Context<'a>,
    g: &'a Guide,
    ch: &'a Station,
    layout: Columns,
    more: usize,
) -> Face<'a> {
    let kit = c.root.domains.ui.state.size_provider.kit();
    let source = g
        .sources
        .iter()
        .find(|b| b.id == ch.source)
        .map_or("", |b| b.name.as_str());
    let detail = if ch.hidden {
        "Hidden".into()
    } else if g.sources.len() > 1 {
        source.to_owned()
    } else if more > 0 {
        format!("Schedule  ·  +{more} more")
    } else {
        ch.group.clone().unwrap_or_else(|| "Schedule".into())
    };
    let name = station(ch);
    let width = if layout.stacked {
        Length::Fill
    } else {
        Length::Fixed(layout.rail)
    };
    let station_card = card(
        c,
        format!("station-{}", ch.id),
        column![
            c.label(
                shorten(&name, if layout.stacked { 34 } else { 17 }),
                size(c, 16.)
            ),
            row![
                label(&kit, detail)
                    .size(if layout.tv {
                        Type::Heading
                    } else {
                        Type::Small
                    })
                    .ink(Ink::Soft)
                    .fill(),
                icon_text_with_size(Icon::ChevronRight, c.scale(size(c, 14.)))
                    .color(c.palette.muted),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(c.scale(4.)),
        Message::Go(Page::Station(ch.id)),
        false,
        Length::Fill,
    );
    let play = card(
        c,
        format!("watch-{}", ch.id),
        column![
            icon_text_with_size(Icon::Play, c.scale(size(c, 17.)))
                .color(c.palette.accent),
            c.label("Watch", size(c, 13.)),
        ]
        .align_x(Alignment::Center)
        .spacing(c.scale(4.)),
        playback::message(Action::Watch(Tune::Channel { channel: ch.id })),
        false,
        Length::Shrink,
    );
    row![station_card, play]
        .spacing(gap(c) * 0.7)
        .align_y(Alignment::Center)
        .width(width)
        .into()
}

fn tile<'a>(
    c: Context<'a>,
    s: &Live,
    g: &Guide,
    ch: &Station,
    p: &'a Programme,
    tv: bool,
) -> Face<'a> {
    let kit = c.root.domains.ui.state.size_provider.kit();
    let on = p.start <= g.now && g.now < p.end;
    let scheduled = s.planned(p.id);
    let day =
        g.end - g.start >= DAY || stamp(p.start, "%F") != stamp(g.now, "%F");
    let start = if day {
        stamp(p.start, "%a %H:%M")
    } else {
        time(p.start)
    };
    let mut info = row![].align_y(Alignment::Center).spacing(gap(c) * 0.7);
    let secondary = if tv { Type::Heading } else { Type::Small };
    let (badge, ink) = match scheduled.map(|j| j.status) {
        Some(Status::Upcoming) => ("Scheduled", Ink::Good),
        Some(Status::Conflict) => ("Conflict", Ink::Attention),
        Some(Status::Recording) => ("Recording", Ink::Danger),
        Some(Status::Finalizing) => ("Finishing", Ink::Good),
        _ if on => ("NOW", Ink::Live),
        _ if p.new == Some(true) => ("NEW", Ink::Live),
        _ => ("", Ink::Soft),
    };
    if !badge.is_empty() {
        info = info.push(label(&kit, badge).size(secondary).medium().ink(ink));
    }
    let times = if scheduled.is_some() {
        start
    } else {
        format!("{start} – {}", time(p.end))
    };
    info = info.push(label(&kit, times).size(secondary).ink(Ink::Soft).fill());
    let line = c.scale(3.);
    let progress: Face<'a> = if on {
        let ratio = (g.now - p.start) as f32 / (p.end - p.start).max(1) as f32;
        progress_bar(0.0..=1.0, ratio.clamp(0., 1.))
            .style(theme::Progress::style())
            .girth(line)
            .length(Length::Fill)
            .into()
    } else {
        Space::new().height(line).into()
    };
    let title = label(&kit, programme(p))
        .size(if tv { Type::Statement } else { Type::Heading })
        .medium()
        .fill();
    let body = column![info, title, progress].spacing(c.scale(3.));
    let id = key(p.id.to_string());
    let dispatch = ui(Message::Go(Page::Programme(ch.id, p.id)));
    let palette = c.palette;
    let listing = button(body)
        .padding([gap(c) * 0.78, gap(c) * 1.25])
        .width(Length::Fill)
        .on_press(dispatch.clone())
        .style(move |_, state| {
            let hover = matches!(
                state,
                button::Status::Hovered | button::Status::Pressed
            );
            let bg = if hover {
                palette.raised
            } else if on {
                // Keep the small recording and clock labels legible over the live tint.
                palette.accent.scale_alpha(0.05)
            } else {
                palette.panel
            };
            button::Style {
                background: Some(bg.into()),
                border: Border {
                    radius: c.scale(7.).into(),
                    width: 1.,
                    color: if hover {
                        palette.ink
                    } else if on {
                        palette.accent.scale_alpha(0.56)
                    } else {
                        palette.line.scale_alpha(0.55)
                    },
                },
                text_color: palette.ink,
                ..Default::default()
            }
        });
    couch_action_with_ring(
        container(listing).width(Length::Fill).id(id.clone()),
        dispatch,
        c.scale(1.),
        id,
        palette.ink,
    )
}

fn guide_row<'a>(
    c: Context<'a>,
    s: &Live,
    g: &'a Guide,
    ch: &'a Station,
    layout: Columns,
) -> Face<'a> {
    let after = if s.start.is_none() && s.term.is_empty() {
        g.now
    } else {
        g.start
    };
    let available = ch.programmes.iter().filter(|p| p.end > after);
    let more = available.clone().count().saturating_sub(layout.count);
    let station = rail(c, g, ch, layout, more);
    let mut shows = Vec::with_capacity(layout.count);
    for p in available.take(layout.count) {
        shows.push(tile(c, s, g, ch, p, layout.tv));
    }
    if shows.is_empty() {
        shows.push(card(
            c,
            format!("empty-{}", ch.id),
            column![
                c.muted("No guide information", size(c, 13.)),
                c.label("Watch or set a timer", size(c, 17.))
            ]
            .spacing(c.scale(5.)),
            Message::Go(Page::Station(ch.id)),
            false,
            Length::Fill,
        ));
    }
    let shows = Row::with_children(shows)
        .spacing(gap(c))
        .width(Length::Fill);
    if layout.stacked {
        column![station, shows].spacing(c.scale(4.)).into()
    } else {
        row![station, shows]
            .spacing(gap(c))
            .align_y(Alignment::Center)
            .into()
    }
}

pub(super) fn station_page<'a>(
    c: Context<'a>,
    s: &'a Live,
    id: Uuid,
    airing: Option<Uuid>,
) -> Face<'a> {
    let Some(ch) = s.station(id) else {
        return gone(c);
    };
    let source = s
        .guide
        .as_ref()
        .and_then(|g| g.sources.iter().find(|b| b.id == ch.source));
    let now = s.guide.as_ref().map_or(0, |g| g.now);
    let p = airing.and_then(|p| ch.programmes.iter().find(|r| r.id == p));
    if airing.is_some() && p.is_none() {
        return gone(c);
    }
    let mut list = column![
        c.muted(source.map_or("Live TV", |b| b.name.as_str()), size(c, 15.)),
        c.label(station(ch), size(c, 26.))
    ]
    .spacing(gap(c) * 1.4);
    if let Some(p) = p {
        list = list.push(details(c, p));
    }
    let mut actions = row![play(
        c,
        "watch",
        "Watch live",
        Action::Watch(Tune::Channel { channel: id })
    )]
    .align_y(Alignment::Center)
    .spacing(gap(c));
    if source.is_some_and(|b| b.can_record) {
        if let Some(p) = p {
            if let Some(job) = s.planned(p.id) {
                actions = actions.push(action(
                    c,
                    "recording-options",
                    format!("{} · Options", status(job.status)),
                    Message::Go(Page::Recording(job.id)),
                    false,
                ));
                if job.status == Status::Recording {
                    actions = actions.push(play(
                        c,
                        "from-beginning",
                        "Watch from beginning",
                        Action::Watch(Tune::Recording { recording: job.id }),
                    ));
                }
                if let Some(problem) = job.problem.as_deref() {
                    list = list.push(c.muted(problem, size(c, 16.)));
                }
            } else if p.end > now {
                actions = actions.push(action(
                    c,
                    "once",
                    "Record programme",
                    Message::New(id, airing, Plan::Once),
                    false,
                ));
            }
            if p.genre != Genre::Film {
                actions = actions.push(action(
                    c,
                    "series",
                    "Record series",
                    Message::New(id, airing, Plan::Series),
                    false,
                ));
            }
        }
        actions = actions
            .push(action(
                c,
                "instant",
                "Record now",
                Message::New(id, None, Plan::Now),
                false,
            ))
            .push(action(
                c,
                "timer",
                "Set timer",
                Message::New(id, None, Plan::Timer),
                false,
            ));
    }
    list = list.push(actions.wrap());
    let current = Preference {
        favourite: ch.favourite,
        hidden: ch.hidden,
        order: ch.order,
    };
    let set = |preference| {
        Message::Send(Command::Preference {
            channel: id,
            preference,
        })
    };
    let mut choices = row![
        action(
            c,
            "star",
            if ch.favourite {
                "Remove favourite"
            } else {
                "Favourite"
            },
            set(Preference {
                favourite: !current.favourite,
                ..current
            }),
            ch.favourite
        ),
        action(
            c,
            "hide",
            if ch.hidden {
                "Show channel"
            } else {
                "Hide channel"
            },
            set(Preference {
                hidden: !current.hidden,
                ..current
            }),
            false
        ),
    ]
    .spacing(gap(c));
    let position = |order| set(Preference { order, ..current });
    if current.order != Some(1) {
        choices = choices.push(action(
            c,
            "first",
            "Move to top",
            position(Some(1)),
            false,
        ));
    }
    if let Some(pin) = current.order {
        if pin > 2 {
            choices = choices.push(action(
                c,
                "earlier-pin",
                "Move up",
                position(Some(pin - 1)),
                false,
            ));
        }
        choices = choices.push(action(
            c,
            "unpin",
            format!("Pinned {pin} · Reset order"),
            position(None),
            false,
        ));
    }
    list = list.push(choices.wrap());
    if p.is_none() {
        list = list.push(c.label("On this channel", size(c, 21.)));
        if ch.programmes.is_empty() {
            list = list.push(c.muted(
                "No guide information in this time window.",
                size(c, 17.),
            ));
        }
        for p in &ch.programmes {
            list = list.push(card(
                c,
                p.id.to_string(),
                column![
                    c.muted(times(p), size(c, 14.)),
                    c.label(programme(p), size(c, 18.))
                ]
                .spacing(c.scale(4.)),
                Message::Go(Page::Programme(id, p.id)),
                p.start <= now && p.end > now,
                Length::Fill,
            ));
        }
    }
    list.into()
}
