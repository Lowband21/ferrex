//! Booking form shared by one-off recordings and rules.
use super::*;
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

pub(super) fn editor<'a>(c: Context<'a>, d: &'a Draft) -> Face<'a> {
    use Adjust::*;
    let mut body = column![
        c.muted(kind(&d.schedule), size(c, 16.)),
        c.label(d.title.as_str(), size(c, 24.))
    ]
    .spacing(gap(c) * 1.5);
    if let Schedule::Timer {
        start,
        end,
        weekdays,
        zone,
        ..
    } = &d.schedule
    {
        body = body.push(c.label(
            format!(
                "{} – {}   ·   {}",
                when(*start),
                when(*end),
                zone.as_deref().unwrap_or("UTC")
            ),
            size(c, 18.),
        ));
        if d.rule.is_none() {
            if c.root.interface_mode.is_tenfoot() {
                body = body.push(action(
                    c,
                    "timer-title",
                    "Edit title",
                    Message::Find,
                    false,
                ));
                let start_time = row![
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
                        format!("Start hour   {}", stamp(*start, "%H")),
                        Start(-3600),
                        Start(3600)
                    ),
                    step(
                        c,
                        "start",
                        format!("Minute   {}", stamp(*start, "%M")),
                        Start(-60),
                        Start(60)
                    )
                ]
                .spacing(gap(c) * 1.6);
                let end_time = row![
                    step(
                        c,
                        "length",
                        format!("Length {} min", (end - start) / 60),
                        Duration(-900),
                        Duration(900)
                    ),
                    step(
                        c,
                        "end",
                        format!("Ends   {}", time(*end)),
                        Duration(-60),
                        Duration(60)
                    )
                ]
                .spacing(gap(c) * 1.6);
                body = body
                    .push(start_time.wrap())
                    .push(end_time.wrap())
                    .push(c.muted(
                        "Length changes by 15 minutes. Adjust the end time one minute at a time.",
                        size(c, 15.),
                    ));
            } else {
                let clock = d
                    .clock
                    .clone()
                    .unwrap_or_else(|| timer::Fields::at(*start, *end));
                body = body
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
            body = body.push(c.muted(
                "Select days to group repeats as episodes. Leave every day clear for one recording.",
                size(c,16.),
            ));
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
            .push(action(c, "new", "New episodes only", Message::Adjust(New), *new_only))
            .push(c.muted(
                "When selected, only episodes marked new in the guide will be recorded.",
                size(c, 16.),
            ));
    }
    if matches!(d.schedule, Schedule::Now { .. }) {
        body = body.push(c.muted(
            "Records to the end of the current programme, or one hour if the guide is empty.",
            size(c, 16.),
        ));
    }
    let o = d.options;
    let padding = row![
        step(
            c,
            "lead",
            format!("Start {} min early", o.before / 60),
            Lead(-60),
            Lead(60)
        ),
        step(
            c,
            "tail",
            format!("End {} min late", o.after / 60),
            Tail(-60),
            Tail(60)
        ),
        step(
            c,
            "priority",
            format!("Priority {}", o.priority),
            Priority(-1),
            Priority(1)
        ),
    ]
    .spacing(gap(c) * 1.8);
    let policy =
        |n: Option<u16>| n.map_or_else(|| "default".into(), |n| n.to_string());
    let retention = row![
        step(
            c,
            "count",
            format!("Keep latest  ·  {}", policy(o.keep_latest)),
            Count(-1),
            Count(1)
        ),
        step(
            c,
            "days",
            format!("Keep days  ·  {}", policy(o.keep_days)),
            Days(-1),
            Days(1)
        ),
        action(
            c,
            "duplicates",
            "Allow repeats",
            Message::Adjust(Repeat),
            o.allow_repeats
        ),
    ]
    .spacing(gap(c) * 1.8);
    body = body
        .push(c.label("Timing and priority", size(c, 19.)))
        .push(padding.wrap())
        .push(c.muted(
            "Higher numbers take priority when two recordings need the last tuner.",
            size(c, 15.),
        ))
        .push(c.label("Retention", size(c, 19.)))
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
    let audience = if o.destination.is_some() {
        "People with access to the chosen library can watch this permanent edition. If it can’t be added, it stays protected in Recordings."
    } else {
        "People with access to the recording library can watch the finished programme. Server storage and retention limits apply."
    };
    body = body
        .push(choices.wrap())
        .push(c.muted(audience, size(c, 15.)));
    let mut save = row![action(
        c,
        "save",
        if d.rule.is_some() {
            "Save changes"
        } else {
            "Schedule recording"
        },
        Message::Save,
        true
    )]
    .spacing(gap(c));
    if let Some(rule) = d.rule {
        save = save.push(action(
            c,
            "cancel-rule",
            "Cancel rule",
            Message::Confirm(
                "Cancel future recordings from this rule? Existing recordings will stay available.".into(),
                Command::CancelRule { rule },
            ),
            false,
        ));
    }
    body.push(save.wrap()).into()
}
