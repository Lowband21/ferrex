//! Station and airing details. A future selection must never tune a live stream.
use super::*;
use iced::widget::column;

pub(in super::super) fn primary(
    s: &Live,
    channel: Uuid,
    programme: Uuid,
) -> &'static str {
    let Some(ch) = s.station(channel) else {
        return "back";
    };
    let Some(p) = ch.programmes.iter().find(|p| p.id == programme) else {
        return "back";
    };
    let now = s.guide.as_ref().unwrap().now;
    match s.planned(p.id).map(|j| j.status) {
        Some(Status::Recording) => "from-beginning",
        Some(Status::Conflict) => "recording-options",
        _ if p.start <= now && p.end > now => "watch",
        Some(_) => "recording-options",
        _ if p.end <= now => "more-showings",
        _ if !s.read_only() && source(s, ch).is_some_and(|b| b.can_record) => {
            "once"
        }
        _ => "station-page",
    }
}

fn programme_page<'a>(
    c: Context<'a>,
    s: &'a Live,
    ch: &'a Station,
    p: &'a Programme,
    now: i64,
) -> Face<'a> {
    let scheduled = s.planned(p.id);
    let current = p.start <= now && now < p.end;
    let can_record =
        !s.read_only() && source(s, ch).is_some_and(|b| b.can_record);
    let first = primary(s, ch.id, p.id);
    let kind = match p.genre {
        Genre::Film => "Film",
        Genre::News => "News",
        Genre::Series => "Series",
        Genre::Sport => "Sport",
        Genre::Other => "Programme",
    };
    let moment = if current && p.end_inferred {
        "On now".to_owned()
    } else if current {
        format!("On now   ·   {} min left", (p.end - now + 59) / 60)
    } else if p.end <= now {
        "Ended".to_owned()
    } else if p.start - now < 60 * 60 {
        format!("In {} min", (p.start - now + 59) / 60)
    } else {
        "Upcoming".to_owned()
    };
    let mut info = vec![kind.to_string()];
    if let (Some(season), Some(ep)) = (p.season, p.episode) {
        info.push(format!("S{season} E{ep}"));
    }
    if let Some(title) = &p.subtitle
        && title != &p.title
    {
        info.push(title.clone());
    }
    if let Some(new) = p.new {
        info.push(if new { "New" } else { "Repeat" }.into());
    }
    let summary = column![
        c.label(moment, size(c, 16.)).color(c.palette.accent),
        c.label(p.title.clone(), size(c, 30.))
            .font(ferrex_player_kit::Kit::font(iced::font::Weight::Semibold)),
        c.label(info.join("   ·   "), size(c, 17.)),
        c.muted(format!("{}   ·   {}", station(ch), times(p)), size(c, 16.))
    ]
    .spacing(gap(c) * 0.74)
    .width(Length::Fill);
    let mut list =
        column![cover::heading(c, p, summary.into())].spacing(gap(c) * 1.5);
    if p.end_inferred {
        list=list.push(c.muted("The guide has no end time. Ferrex uses the next listing as an estimate. Use a timer to choose a different end.",size(c,16.)));
    }
    if let Some(job) = scheduled
        && let Some(problem) = job.problem.as_ref()
    {
        list = list.push(
            c.label(problem.as_str(), size(c, 16.))
                .color(word::attention()),
        );
    }
    let mut actions = row![].spacing(gap(c)).align_y(Alignment::Center);
    if let Some(j) = scheduled
        && j.status == Status::Recording
    {
        actions = actions.push(play(
            c,
            "from-beginning",
            "Watch from beginning",
            Action::Watch(Tune::Recording { recording: j.id }),
        ));
    }
    if current {
        actions = actions.push(action(
            c,
            "watch",
            "Watch live",
            playback::message(Action::Watch(Tune::Channel { channel: ch.id })),
            first == "watch",
        ));
    }
    if let Some(j) = scheduled {
        let title = match j.status {
            Status::Conflict => "Resolve conflict",
            Status::Recording => "Recording options",
            Status::Finalizing => "Finishing recording",
            _ => "Scheduled   ·   Options",
        };
        actions = actions.push(action(
            c,
            "recording-options",
            title,
            Message::Go(Page::Recording(j.id)),
            first == "recording-options",
        ));
        if j.status == Status::Recording && !s.read_only() {
            actions = actions.push(action(
                c,
                "stop",
                "Stop recording",
                Message::Confirm(
                    "Stop now and keep what has been recorded?".into(),
                    Command::Cancel { recording: j.id },
                ),
                false,
            ));
        }
    } else if can_record && p.end > now {
        actions = actions.push(action(
            c,
            "once",
            "Record programme",
            Message::New(ch.id, Some(p.id), Plan::Once),
            first == "once",
        ));
    }
    if p.end <= now && scheduled.is_none() {
        actions = actions.push(action(
            c,
            "more-showings",
            "Find another showing",
            Message::Showings(p.title.clone()),
            true,
        ));
    }
    let series_booked = scheduled.is_some_and(|j| {
        s.recorder.as_ref().is_some_and(|r| {
            r.rules.iter().any(|rule| {
                rule.id == j.rule
                    && matches!(rule.schedule, Schedule::Series { .. })
            })
        })
    });
    if can_record && p.genre != Genre::Film && !series_booked {
        actions = actions.push(action(
            c,
            "series",
            "Record series",
            Message::New(ch.id, Some(p.id), Plan::Series),
            false,
        ));
    }
    actions = actions.push(tool(
        c,
        "station-page",
        Icon::Tv,
        "Channel schedule",
        Message::Go(Page::Station(ch.id)),
        first == "station-page",
    ));
    list = list.push(actions.wrap());
    if let Some(desc) = &p.description
        && !desc.trim().is_empty()
    {
        list = list.push(
            container(c.label(desc.as_str(), size(c, 18.)))
                .max_width(c.scale(size(c, 880.))),
        );
    }
    if !p.categories.is_empty() {
        list = list.push(
            c.muted(
                p.categories
                    .iter()
                    .take(4)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("   ·   "),
                size(c, 15.),
            ),
        );
    }
    if !can_record && !s.read_only() && p.end > now {
        list = list.push(
            c.muted("Recording isn’t available on this source.", size(c, 16.)),
        );
    }
    list.into()
}

pub(in super::super) fn station_page<'a>(
    c: Context<'a>,
    s: &'a Live,
    id: Uuid,
    airing: Option<Uuid>,
) -> Face<'a> {
    let Some(ch) = s.station(id) else {
        return gone(c);
    };
    let source = source(s, ch);
    let now = s.guide.as_ref().map_or(0, |g| g.now);
    if let Some(airing) = airing {
        return ch
            .programmes
            .iter()
            .find(|p| p.id == airing)
            .map_or_else(|| gone(c), |p| programme_page(c, s, ch, p, now));
    }
    let brand = mark::mark(
        &ch.name,
        Size::new(c.scale(size(c, 110.)), c.scale(size(c, 72.))),
        c.scale(5.),
    );
    let mut list = column![
        row![
            brand,
            column![
                c.muted(
                    source.map_or("Live TV", |b| b.name.as_str()),
                    size(c, 15.)
                ),
                c.label(station(ch), size(c, 26.))
            ]
            .spacing(gap(c) * 0.58)
        ]
        .align_y(Alignment::Center)
        .spacing(gap(c) * 1.5)
    ]
    .spacing(gap(c) * 1.4);
    let current = ch.at(now).map(|p| p.id);
    let capture = s.recording_on(ch.id, current);
    if let Some(j) = capture {
        list = list.push(
            c.label(
                format!("Recording now   ·   {}", programme(&j.programme)),
                size(c, 17.),
            )
            .color(c.palette.accent),
        );
    }
    let mut actions = row![play(
        c,
        "watch",
        "Watch live",
        Action::Watch(Tune::Channel { channel: id })
    )]
    .align_y(Alignment::Center)
    .spacing(gap(c));
    if let Some(j) = capture {
        actions = actions.push(action(
            c,
            "from-beginning",
            "Watch from beginning",
            playback::message(Action::Watch(Tune::Recording {
                recording: j.id,
            })),
            false,
        ));
        if !s.read_only() {
            actions = actions.push(action(
                c,
                "recording-options",
                "Recording options",
                Message::Go(Page::Recording(j.id)),
                false,
            ));
        }
    }
    if !s.read_only() && source.is_some_and(|b| b.can_record) {
        // Keep a different on-air programme bookable during overlapping padding.
        if capture
            .is_none_or(|j| current.is_some_and(|id| id != j.programme.id))
        {
            actions = actions.push(action(
                c,
                "instant",
                "Record now",
                Message::New(id, None, Plan::Now),
                false,
            ));
        }
        actions = actions.push(action(
            c,
            "timer",
            "Set a timer",
            Message::New(id, None, Plan::Timer),
            false,
        ));
    }
    list = list.push(actions.wrap());
    if source.is_some_and(|b| {
        b.streams
            .is_some_and(|limit| limit > 0 && b.in_use >= limit)
    }) {
        let hint = if capture.is_some() {
            "Watch from the start without using another tuner or provider connection."
        } else {
            "All streams are in use. If this channel won’t open, close a stream or try again later."
        };
        list = list.push(c.muted(hint, size(c, 16.)));
    }
    if !s.read_only() {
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
    }
    list = list.push(c.label(
        if s.term.is_empty() {
            "On this channel"
        } else {
            "Matching listings"
        },
        size(c, 21.),
    ));
    if ch.programmes.is_empty() {
        list = list.push(
            c.muted("No guide information in this time window.", size(c, 17.)),
        );
    }
    let kit = c.root.domains.ui.state.size_provider.kit();
    for p in &ch.programmes {
        let on = p.start <= now && p.end > now;
        let (flag, ink) = badge(s, p, on);
        let line = row![
            label(&kit, flag)
                .size(Columns::new(c).meta())
                .ink(ink)
                .medium(),
            c.muted(times(p), size(c, 14.))
        ]
        .spacing(gap(c))
        .align_y(Alignment::Center);
        list = list.push(card(
            c,
            p.id.to_string(),
            column![line, c.label(programme(p), size(c, 18.))]
                .spacing(c.scale(4.)),
            Message::Go(Page::Programme(id, p.id)),
            on,
            Length::Fill,
        ));
    }
    list.into()
}
