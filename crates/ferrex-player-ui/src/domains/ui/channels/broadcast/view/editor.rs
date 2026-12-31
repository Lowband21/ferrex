//! Booking form shared by one-off recordings and rules.
use super::*;
use ferrex_player_kit::label;
use iced::widget::column;

fn time_input<'a>(
    c: Context<'a>,
    field: TimerField,
    label: &'static str,
    hint: &'static str,
    value: &str,
    width: f32,
) -> Face<'a> {
    column![
        c.muted(label, size(c, 15.)),
        text_input(hint, value)
            .style(theme::TextInput::style())
            .on_input(move |v| ui(Message::TimerValue(field, v)))
            .size(c.scale(16.))
            .padding(gap(c))
            .width(c.scale(width)),
    ]
    .spacing(gap(c) * 0.5)
    .into()
}

fn step<'a>(
    c: Context<'a>,
    id: &str,
    label: String,
    less: Adjust,
    more: Adjust,
) -> Face<'a> {
    row![
        action(c, format!("{id}-less"), "−", Message::Adjust(less), false),
        c.label(label, size(c, 16.)),
        action(c, format!("{id}-more"), "+", Message::Adjust(more), false)
    ]
    .align_y(Alignment::Center)
    .spacing(gap(c))
    .into()
}

fn minute_steps<'a>(
    c: Context<'a>,
    id: &str,
    label: String,
    steps: &[i64],
    adjust: fn(i64) -> Adjust,
) -> Face<'a> {
    let control = |n: i64| {
        let sign = if n < 0 { "−" } else { "+" };
        action(
            c,
            format!("{id}-{n:+}"),
            format!("{sign}{}", n.abs()),
            Message::Adjust(adjust(n * 60)),
            false,
        )
    };
    let mut line = row![].align_y(Alignment::Center).spacing(gap(c));
    for &n in steps.iter().rev() {
        line = line.push(control(-n));
    }
    line = line.push(c.label(label, size(c, 16.)));
    for &n in steps {
        line = line.push(control(n));
    }
    line.into()
}

fn policy(d: &Draft, s: &Live) -> String {
    let o = d.options;
    let mut terms = Vec::<String>::new();
    if let Some(id) = o.destination {
        let label = s
            .recorder
            .as_ref()
            .and_then(|r| r.destinations.iter().find(|t| t.id == id))
            .map_or("library", |l| l.name.as_str());
        terms.push(format!("Keep permanently in {label}"));
    } else {
        terms.push("Recordings".into());
        if let Some(n) = o.keep_latest {
            terms.push(format!("Keep latest {n}"));
        }
        if let Some(n) = o.keep_days {
            terms.push(format!("Keep {n} days"));
        }
        if o.keep_latest.is_none() && o.keep_days.is_none() {
            terms.push("Server retention".into());
        }
    }
    if o.before > 0 {
        terms.push(format!("{} min early", o.before / 60));
    }
    if o.after > 0 {
        terms.push(format!("{} min late", o.after / 60));
    }
    if o.priority != 0 {
        terms.push(format!("Priority {}", o.priority));
    }
    if o.allow_repeats {
        terms.push("Repeats allowed".into());
    }
    terms.join("   ·   ")
}

fn line(d: &Draft, s: &Live) -> String {
    let station = s.station(d.channel);
    let mut info = vec![kind(&d.schedule).to_string()];
    if let Some(station) = station
        && station.name != d.title
    {
        info.push(station.name.clone());
    }
    match &d.schedule {
        Schedule::Timer {
            start,
            end,
            zone,
            weekdays,
            ..
        } => {
            if d.clock.as_ref().and_then(timer::Fields::problem).is_some() {
                info.push("Check the timer below".into());
            } else {
                let day = if weekdays.is_empty() {
                    stamp(*start, "%a %-d %b")
                } else if weekdays.as_slice() == [1, 2, 3, 4, 5] {
                    "Weekdays".into()
                } else if weekdays.len() == 7 {
                    "Every day".into()
                } else {
                    weekdays
                        .iter()
                        .filter_map(|day| {
                            ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
                                .get(day.saturating_sub(1) as usize)
                                .copied()
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let zone = zone.as_deref().unwrap_or("UTC");
                info.push(format!(
                    "{day}   {} – {}   {zone}",
                    time(*start),
                    time(*end)
                ));
            }
        }
        Schedule::Programme { programme }
        | Schedule::Series { programme, .. } => {
            if let Some(p) = station.and_then(|ch| {
                ch.programmes.iter().find(|p| p.id == *programme)
            }) {
                if let Schedule::Series { new_only, .. } = d.schedule {
                    info.push(
                        if new_only {
                            "New episodes only"
                        } else {
                            "All episodes"
                        }
                        .into(),
                    );
                } else {
                    info.push(times(p));
                }
            }
        }
        Schedule::Now { .. } => {
            let shown = d.expected_airing.clone().or_else(|| {
                station?.at(s.guide.as_ref()?.now).map(AirTime::from)
            });
            if let Some(p) = shown {
                info.push(format!(
                    "Until {}",
                    ending_label(p.start, p.end, p.end_inferred)
                ));
            } else {
                info.push("For one hour".into());
            }
        }
    }
    info.join("   ·   ")
}

pub(super) fn heading<'a>(c: Context<'a>, d: &'a Draft) -> Face<'a> {
    let s = live(c.root);
    let primary = match d.schedule {
        _ if d.rule.is_some() => "Save changes",
        Schedule::Series { .. } => "Record series",
        Schedule::Now { .. } => "Start recording",
        _ => "Schedule recording",
    };
    let save = if s.writing.is_some() {
        c.muted("Saving…", size(c, 17.)).into()
    } else {
        action(c, "save", primary, Message::Save, true)
    };
    let kit = controls(c.root);
    let info = column![
        label(
            &kit,
            if d.title.trim().is_empty() {
                "Untitled recording"
            } else {
                d.title.as_str()
            }
        )
        .size(Type::Title)
        .strong()
        .lines(2)
        .fill(),
        c.label(line(d, s), size(c, 16.)).color(c.palette.accent),
        c.muted(policy(d, s), size(c, 15.))
    ]
    .width(Length::Fill)
    .spacing(gap(c) * 0.72);
    if c.bounds.width < c.scale(size(c, 690.)) {
        panel(c, column![info, save].spacing(gap(c)))
    } else {
        let programme = match d.schedule {
            Schedule::Programme { programme }
            | Schedule::Series { programme, .. } => {
                s.station(d.channel).and_then(|station| {
                    station.programmes.iter().find(|p| p.id == programme)
                })
            }
            Schedule::Now { .. } => s.station(d.channel).and_then(|station| {
                let now = s.guide.as_ref()?.now;
                station
                    .programmes
                    .iter()
                    .find(|p| p.start <= now && p.end > now)
            }),
            Schedule::Timer { .. } => None,
        };
        let mut summary =
            row![].spacing(gap(c) * 1.6).align_y(Alignment::Center);
        if let Some(p) = programme
            && c.bounds.width >= c.scale(size(c, 855.))
        {
            summary = summary.push(cover::image(p, c.scale(size(c, 76.))));
        }
        panel(c, summary.push(info).push(save))
    }
}

pub(super) fn editor<'a>(c: Context<'a>, d: &'a Draft) -> Face<'a> {
    use Adjust::*;
    let s = live(c.root);
    let mut body = column![].spacing(gap(c) * 1.06);
    if let Schedule::Timer {
        start,
        end,
        weekdays,
        ..
    } = &d.schedule
    {
        if d.rule.is_none() {
            if c.root.interface_mode.is_tenfoot() {
                let start_time = row![
                    action(
                        c,
                        "timer-title",
                        "Edit title",
                        Message::Find,
                        false
                    ),
                    step(
                        c,
                        "day",
                        format!("Day   {}", stamp(*start, "%a %-d %b")),
                        Start(-DAY),
                        Start(DAY)
                    ),
                    step(
                        c,
                        "hour",
                        format!("Hour   {}", stamp(*start, "%H")),
                        Start(-3600),
                        Start(3600)
                    ),
                    minute_steps(
                        c,
                        "start",
                        format!("Minute   {}", stamp(*start, "%M")),
                        &[1, 5],
                        Start
                    )
                ]
                .spacing(gap(c) * 1.6);
                let end_time = row![
                    minute_steps(
                        c,
                        "length",
                        format!("Length {} min", (end - start) / 60),
                        &[15],
                        Duration
                    ),
                    minute_steps(
                        c,
                        "end",
                        format!("Ends   {}", time(*end)),
                        &[1],
                        Duration
                    )
                ]
                .spacing(gap(c) * 1.6);
                body = body.push(start_time.wrap()).push(end_time.wrap());
            } else {
                let clock = d
                    .clock
                    .clone()
                    .unwrap_or_else(|| timer::Fields::at(*start, *end));
                body = body
                    .push(c.muted("Recording title", size(c, 15.)))
                    .push(
                        text_input("Recording title", &d.title)
                            .style(theme::TextInput::style())
                            .on_input(|value| ui(Message::TimerName(value)))
                            .size(c.scale(16.))
                            .padding(gap(c)),
                    )
                    .push(
                        row![
                            time_input(
                                c,
                                TimerField::Date,
                                "Start date",
                                "YYYY-MM-DD",
                                &clock.date,
                                172.
                            ),
                            time_input(
                                c,
                                TimerField::Start,
                                "Start time",
                                "HH:MM",
                                &clock.time,
                                125.
                            ),
                            time_input(
                                c,
                                TimerField::Minutes,
                                "Duration (min)",
                                "60",
                                &clock.minutes,
                                149.
                            ),
                        ]
                        .spacing(gap(c) * 1.5)
                        .wrap(),
                    );
                if let Some(problem) = clock.problem() {
                    body = body.push(c.muted(problem, size(c, 16.)));
                }
            }
            if d.problem().is_none()
                && let Some(other) = timer::alternate(*start)
            {
                body = body
                    .push(c.muted(
                        format!(
                            "The clock repeats. Starting at {}.",
                            time(*start)
                        ),
                        size(c, 16.),
                    ))
                    .push(action(
                        c,
                        "other-time",
                        format!("Use {} instead", time(other)),
                        Message::Adjust(Start(other - *start)),
                        false,
                    ));
            }
            let presets = row![
                c.label("Repeat", size(c, 16.)),
                action(
                    c,
                    "once-only",
                    "Once",
                    Message::Adjust(RepeatDays(&[])),
                    weekdays.is_empty()
                ),
                action(
                    c,
                    "workdays",
                    "Weekdays",
                    Message::Adjust(RepeatDays(&[1, 2, 3, 4, 5])),
                    weekdays.as_slice() == [1, 2, 3, 4, 5]
                ),
                action(
                    c,
                    "daily",
                    "Every day",
                    Message::Adjust(RepeatDays(&[1, 2, 3, 4, 5, 6, 7])),
                    weekdays.len() == 7
                ),
            ]
            .spacing(gap(c))
            .align_y(Alignment::Center);
            body = body.push(presets.wrap());
        }
        let mut days = row![].spacing(gap(c));
        let mut weekend = row![].spacing(gap(c));
        for (i, name) in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
            .into_iter()
            .enumerate()
        {
            let day = i as u8 + 1;
            let active = weekdays.contains(&day);
            if d.rule.is_none() {
                let button =
                    action(c, name, name, Message::Adjust(Day(day)), active);
                if day < 6 {
                    days = days.push(button);
                } else {
                    weekend = weekend.push(button);
                }
            } else if active {
                days = days.push(c.label(name, size(c, 16.)));
            }
        }
        if d.rule.is_none() {
            days = days.push(weekend);
        }
        body = body.push(days.wrap());
    }
    if let Schedule::Series { new_only, .. } = &d.schedule {
        body = body
            .push(row![
                action(c,"all-episodes","All episodes",Message::Adjust(New(false)), !*new_only),
                action(c, "new", "New episodes only", Message::Adjust(New(true)), *new_only)
            ].spacing(gap(c)).wrap())
            .push(c.muted(if *new_only {
                "Only episodes marked new in the guide will be recorded. Episodes without a premiere marker are skipped."
            } else if d.options.allow_repeats {
                "Record every matching airing, including repeat broadcasts."
            } else {
                "Record matching episodes on this channel, skipping duplicates."
            },size(c,16.)));
    }
    if d.rule.is_none() && matches!(d.schedule, Schedule::Now { .. }) {
        body = body.push(c.muted(
            "Recording starts live. Earlier buffered video won’t be saved.",
            size(c, 16.),
        ));
    }
    let audience = if d.options.destination.is_some() {
        "The selected library gets a permanent edition. If filing fails, the recording stays protected."
    } else {
        "Anyone with access to this recording library can watch the finished programme."
    };
    body = body.push(c.muted(audience, size(c, 15.)));
    let options = action(
        c,
        "options",
        if s.expanded {
            "Fewer options"
        } else {
            "More options"
        },
        Message::Options,
        false,
    );
    if !s.expanded {
        return body
            .push(
                row![
                    options,
                    c.muted(
                        "Padding, priority, repeats, retention and library",
                        size(c, 15.)
                    )
                ]
                .align_y(Alignment::Center)
                .spacing(gap(c))
                .wrap(),
            )
            .into();
    }
    body = body.push(options);
    let o = d.options;
    let mut padding = row![];
    if !matches!(d.schedule, Schedule::Now { .. }) || o.before > 0 {
        padding = padding.push(step(
            c,
            "lead",
            format!("Start {} min early", o.before / 60),
            Lead(-60),
            Lead(60),
        ));
    }
    let padding = padding
        .push(step(
            c,
            "tail",
            format!("End {} min late", o.after / 60),
            Tail(-60),
            Tail(60),
        ))
        .push(step(
            c,
            "priority",
            format!("Priority {}", o.priority),
            Priority(-1),
            Priority(1),
        ))
        .spacing(gap(c) * 1.8);
    let policy =
        |n: Option<u16>| n.map_or_else(|| "default".into(), |n| n.to_string());
    let show_limits = o.destination.is_none() || d.rule.is_some();
    let mut retention = row![];
    if show_limits {
        retention = retention
            .push(step(
                c,
                "count",
                format!("Keep latest  ·  {}", policy(o.keep_latest)),
                Count(-1),
                Count(1),
            ))
            .push(step(
                c,
                "days",
                format!("Keep days  ·  {}", policy(o.keep_days)),
                Days(-1),
                Days(1),
            ));
    }
    let retention = retention
        .push(action(
            c,
            "duplicates",
            "Allow repeats",
            Message::Adjust(Repeat),
            o.allow_repeats,
        ))
        .spacing(gap(c) * 1.8);
    body = body
        .push(c.label("Timing and priority", size(c, 19.)))
        .push(padding.wrap())
        .push(c.muted(
            "Extra time can overlap another booking. Higher priority wins if both need the last tuner.",
            size(c, 15.),
        ))
        .push(c.label(if show_limits {"Retention"}else{"Repeat recordings"}, size(c, 19.)))
        .push(retention.wrap());
    if d.rule.is_some() {
        body = body.push(c.muted(
            "Changes to age and count also apply to earlier unprotected recordings from this rule.",
            size(c, 15.),
        ));
    }
    let mut choices = row![action(
        c,
        "managed",
        "Recordings",
        Message::Adjust(Destination(None)),
        o.destination.is_none()
    )]
    .spacing(gap(c));
    if let Some(r) = &live(c.root).recorder {
        for dest in r
            .destinations
            .iter()
            .filter(|l| l.series == d.episodic && l.sources.contains(&d.source))
        {
            choices = choices.push(action(
                c,
                dest.id.to_string(),
                format!("Keep in {}", dest.name),
                Message::Adjust(Destination(Some(dest.id))),
                o.destination == Some(dest.id),
            ));
        }
    }
    body = body
        .push(c.label("Save to", size(c, 19.)))
        .push(choices.wrap());
    if let Some(rule) = d.rule {
        body=body.push(action(c,"cancel-rule","Cancel rule",Message::Confirm(
            "Cancel future recordings from this rule? Existing recordings will stay available.".into(),
            Command::CancelRule{rule}),false));
    }
    body.into()
}
