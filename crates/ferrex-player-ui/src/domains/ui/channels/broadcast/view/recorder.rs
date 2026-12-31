//! Schedule, recording actions and rule overview.
use super::*;
use iced::widget::column;

fn bytes(bytes: u64) -> String {
    if bytes < 1024 * 1024 * 1024 {
        format!("{:.0} MiB", bytes as f64 / 1048576.)
    } else {
        format!("{:.1} GiB", bytes as f64 / 1073741824.)
    }
}

const GENRES: [(Genre, &str); 5] = [
    (Genre::Film, "Films"),
    (Genre::Series, "Series"),
    (Genre::News, "News"),
    (Genre::Sport, "Sports"),
    (Genre::Other, "Other"),
];

pub(super) fn recordings<'a>(
    c: Context<'a>,
    s: &'a Live,
    filter: Filter,
) -> Face<'a> {
    let Some(r) = &s.recorder else {
        return c
            .muted(
                if s.loading.is_some() {
                    "Loading recordings…"
                } else {
                    "Live TV is unavailable."
                },
                size(c, 17.),
            )
            .into();
    };
    let mut filters = row![].spacing(gap(c) * 0.6).align_y(Alignment::Center);
    for (f, icon, name) in [
        (Filter::All, Icon::List, "All"),
        (Filter::Saved, Icon::Play, "Watch"),
        (Filter::Scheduled, Icon::Calendar, "Schedule"),
        (Filter::Problems, Icon::TriangleAlert, "Needs attention"),
        (Filter::Trash, Icon::Trash2, "Trash"),
    ] {
        let count = r.recordings.iter().filter(|row| f.accepts(row)).count();
        let title = if count > 0 {
            format!("{name}  {count}")
        } else {
            name.into()
        };
        filters = filters.push(tool(
            c,
            &format!("filter-{f:?}"),
            icon,
            &title,
            Message::Go(Page::Library(f)),
            filter == f,
        ));
    }
    let storage = &r.storage;
    let used = (storage.used as f32 / storage.quota.max(1) as f32).min(1.);
    let low = used >= 0.9 || storage.problem.is_some();
    let capacity = row![
        icon_text_with_size(Icon::HardDrive, c.scale(size(c, 16.))).color(
            if low {
                word::attention()
            } else {
                c.palette.muted
            }
        ),
        c.label(
            format!("{} of {} used", bytes(storage.used), bytes(storage.quota)),
            size(c, 15.)
        ),
        progress_bar(0.0..=1.0, used)
            .length(c.scale(136.))
            .girth(c.scale(5.))
            .style(theme::Progress::style()),
        c.muted(
            format!("{} available", bytes(storage.available)),
            size(c, 15.)
        ),
        c.muted(
            format!("Trash kept for {} hours", storage.trash_hours),
            size(c, 15.)
        )
    ]
    .spacing(gap(c) * 1.3)
    .align_y(Alignment::Center);
    let mut list = column![
        filters.wrap(),
        container(capacity.wrap()).padding([gap(c) * 0.5, gap(c)])
    ]
    .spacing(gap(c));
    if let Some(e) = &storage.problem {
        list = list
            .push(c.label(e.as_str(), size(c, 17.)).color(word::attention()));
    }
    let mut items = r
        .recordings
        .iter()
        .filter(|j| filter.accepts(j))
        .collect::<Vec<_>>();
    if filter == Filter::Saved {
        let available = GENRES
            .into_iter()
            .filter(|(g, _)| items.iter().any(|j| j.programme.genre == *g))
            .collect::<Vec<_>>();
        if available.len() > 1 {
            let selected = s
                .category
                .filter(|g| available.iter().any(|(kind, _)| g == kind));
            let mut categories = row![action(
                c,
                "category-all",
                "All programmes",
                Message::Category(None),
                selected.is_none()
            )]
            .spacing(gap(c));
            for (g, label) in available {
                categories = categories.push(action(
                    c,
                    format!("category-{g:?}"),
                    label,
                    Message::Category(Some(g)),
                    selected == Some(g),
                ));
            }
            list = list.push(categories.wrap());
            items.retain(|j| {
                selected.is_none_or(|kind| kind == j.programme.genre)
            });
        }
    }
    let offset = s
        .list_offset
        .min(items.len().saturating_sub(1) / PAGE * PAGE);
    if items.is_empty() {
        list=list.push(c.label(match filter{
            Filter::All=>"Choose a programme in Live TV to make your first recording.",
            Filter::Saved=>"Finished recordings will appear here.",
            Filter::Scheduled=>"There are no upcoming recordings.",
            Filter::Problems=>"No recording needs attention.",
            Filter::Trash=>"Trash is empty.",
        },size(c,18.)));
    }
    for j in items.iter().skip(offset).take(PAGE) {
        let (icon, color) = match j.status {
            Status::Conflict | Status::Failed => {
                (Icon::TriangleAlert, word::attention())
            }
            Status::Partial => (Icon::CircleAlert, word::attention()),
            Status::Recording => (Icon::CircleDot, word::danger()),
            Status::Upcoming => (Icon::Clock, c.palette.accent),
            Status::Deleted => (Icon::Trash2, c.palette.muted),
            Status::Finalizing => (Icon::RefreshCw, c.palette.accent),
            Status::Cancelled => (Icon::X, c.palette.muted),
            Status::Completed if j.permanent => {
                (Icon::Folder, c.palette.accent)
            }
            Status::Completed if j.protected => {
                (Icon::Shield, c.palette.accent)
            }
            Status::Completed => (Icon::Play, c.palette.accent),
        };
        let flag = if j.shared {
            "   ·   Shared"
        } else if j.permanent {
            "   ·   In library"
        } else if j.protected {
            "   ·   Protected"
        } else {
            ""
        };
        let subtitle = format!(
            "{}{flag}   ·   {}   ·   {} – {}",
            status(j.status),
            j.station,
            when(j.start),
            time(j.end)
        );
        let mut body = column![
            c.label(programme(&j.programme), size(c, 18.)),
            c.muted(subtitle, size(c, 14.)),
        ]
        .spacing(c.scale(3.))
        .width(Length::Fill);
        if let Some(p) = &j.problem {
            body = body.push(
                c.label(p.as_str(), size(c, 15.)).color(word::attention()),
            );
        }
        let contents = row![
            icon_text_with_size(icon, c.scale(size(c, 20.))).color(color),
            body,
            icon_text_with_size(Icon::ChevronRight, c.scale(size(c, 16.)))
                .color(c.palette.muted),
        ]
        .spacing(gap(c) * 1.6)
        .align_y(Alignment::Center);
        list = list.push(card(
            c,
            j.id.to_string(),
            contents,
            Message::Go(Page::Recording(j.id)),
            false,
            Length::Fill,
        ));
    }
    list.push(pages(c, offset, items.len(), PAGE, true)).into()
}

pub(super) fn recording<'a>(c: Context<'a>, s: &'a Live, id: Uuid) -> Face<'a> {
    let Some(r) = s.recorder.as_ref() else {
        return gone(c);
    };
    let Some(j) = r.recordings.iter().find(|r| r.id == id) else {
        return gone(c);
    };
    let mut list = column![
        c.label(
            format!(
                "{}   ·   {}   ·   {}",
                status(j.status),
                j.station,
                bytes(j.bytes)
            ),
            size(c, 21.)
        ),
        details(c, &j.programme)
    ]
    .spacing(gap(c) * 1.5);
    if let Some(error) = &j.problem {
        list = list.push(
            c.label(error.as_str(), size(c, 17.))
                .color(word::attention()),
        );
    }
    if j.status == Status::Conflict {
        if let Some(rule) = r.rules.iter().find(|rule| rule.id == j.rule) {
            list = list.push(c.muted(
                format!(
                    "Priority {}   ·   Reserved {} – {}",
                    rule.options.priority,
                    when(j.start),
                    time(j.end)
                ),
                size(c, 16.),
            ));
        }
        for other in j
            .overlaps
            .iter()
            .filter_map(|id| r.recordings.iter().find(|o| o.id == *id))
        {
            let note = format!(
                "{}   ·   {}   ·   {} – {}",
                programme(&other.programme),
                other.station,
                when(other.start),
                time(other.end)
            );
            if let Some(rule) =
                r.rules.iter().find(|rule| rule.id == other.rule)
                && other.status == Status::Upcoming
            {
                let decision = format!(
                    "Also scheduled   ·   Priority {}   ·   Edit rule",
                    rule.options.priority,
                );
                list = list.push(card(
                    c,
                    format!("overlap-{}", other.id),
                    column![
                        c.muted(decision, size(c, 14.)),
                        c.label(note, size(c, 17.)),
                    ]
                    .spacing(c.scale(4.)),
                    Message::Edit(other.rule),
                    false,
                    Length::Fill,
                ));
            } else if other.status == Status::Recording {
                list = list.push(c.muted(
                    format!("Recording now   ·   {note}"),
                    size(c, 16.),
                ));
            }
        }
    }
    if !j.shared
        && matches!(
            j.status,
            Status::Conflict | Status::Failed | Status::Partial
        )
        && s.guide
            .as_ref()
            .is_some_and(|guide| !guide.sources.is_empty())
    {
        list = list.push(action(
            c,
            "showings",
            "Search guide for this title",
            Message::Showings(j.programme.title.clone()),
            false,
        )).push(c.muted("Check the episode before booking. To record another copy, choose Allow repeats.", size(c, 15.)));
    }
    if let Some(until) = j.recover_until {
        return list
            .push(c.muted(
                format!("Recoverable until {}", when(until)),
                size(c, 16.),
            ))
            .push(action(
                c,
                "restore",
                "Restore",
                Message::Send(Command::Restore { recording: id }),
                true,
            ))
            .into();
    }
    let mut actions = row![].align_y(Alignment::Center).spacing(gap(c));
    if let Some(media) = j.media {
        actions = actions.push(play(
            c,
            "watch",
            "Play recording",
            Action::Play(media),
        ));
    } else if j.status == Status::Recording {
        actions = actions.push(play(
            c,
            "watch",
            "Watch from beginning",
            Action::Watch(Tune::Recording { recording: id }),
        ));
    }
    if j.shared {
        return list
            .push(c.muted("Shared recording. Only the person who scheduled it can make changes.",size(c,16.)))
            .push(actions.wrap())
            .into();
    }
    if matches!(
        j.status,
        Status::Conflict | Status::Upcoming | Status::Recording
    ) {
        let stop = j.status == Status::Recording;
        actions = actions.push(action(
            c,
            "cancel",
            if stop {
                "Stop recording"
            } else {
                "Cancel this airing"
            },
            Message::Confirm(
                if stop {
                    "Stop now and keep what has been recorded?"
                } else {
                    "Skip this airing? Other episodes will stay scheduled."
                }
                .into(),
                Command::Cancel { recording: id },
            ),
            false,
        ));
    }
    if matches!(
        j.status,
        Status::Conflict | Status::Failed | Status::Cancelled
    ) && (j.end > r.now || j.bytes > 0)
    {
        actions = actions.push(action(
            c,
            "retry",
            "Retry",
            Message::Send(Command::Retry { recording: id }),
            false,
        ));
    }
    if r.rules.iter().any(|rule| rule.id == j.rule) {
        actions = actions.push(action(
            c,
            "edit",
            if j.status == Status::Conflict {
                "Change priority or padding"
            } else {
                "Recording options"
            },
            Message::Edit(j.rule),
            false,
        ));
    }
    if !j.permanent {
        actions = actions.push(action(
            c,
            "protect",
            if j.protected { "Unprotect" } else { "Protect" },
            Message::Send(Command::Protect {
                recording: id,
                protected: !j.protected,
            }),
            j.protected,
        ));
        if matches!(
            j.status,
            Status::Completed
                | Status::Failed
                | Status::Partial
                | Status::Cancelled
        ) {
            let warning = format!(
                "Move this recording to Trash? You can restore it for {} hours.",
                r.storage.trash_hours,
            );
            actions = actions.push(action(
                c,
                "delete",
                "Move to Trash",
                Message::Confirm(warning, Command::Delete { recording: id }),
                false,
            ));
        }
    }
    list = list.push(actions.wrap());
    if j.permanent {
        list = list.push(c.muted(
            "Filed permanently. Automatic DVR cleanup cannot remove this edition.",
            size(c, 16.),
        ));
    } else if let Some(media) = j.media {
        list = list
            .push(c.label("Add to Library", size(c, 20.)))
            .push(c.muted(
                "Protect keeps this item in Recordings. Adding it to a library keeps it permanently with its watch history.",
                size(c, 16.),
            ));
        let mut count = 0;
        for d in r.destinations.iter().filter(|d| {
            d.sources.contains(&j.source) && d.series == media.series.is_some()
        }) {
            count += 1;
            list = list.push(action(
                c,
                d.id.to_string(),
                d.name.clone(),
                Message::Confirm(
                    format!("Keep this recording permanently in {}?", d.name),
                    Command::Retain {
                        recording: id,
                        library: d.id,
                    },
                ),
                false,
            ));
        }
        if count == 0 {
            list = list.push(c.muted(
                "No eligible library. Check the library type, who can watch it and whether you can add recordings.",
                size(c, 16.),
            ));
        }
    }
    list.into()
}

pub(super) fn rules<'a>(c: Context<'a>, s: &'a Live) -> Face<'a> {
    let mut list =
        column![c.label("Recording rules", size(c, 24.))].spacing(gap(c));
    let Some(r) = &s.recorder else {
        return list.into();
    };
    if r.rules.is_empty() {
        list = list.push(c.muted(
            "Schedule a series or set a timer from a channel.",
            size(c, 17.),
        ));
    }
    for rule in &r.rules {
        let mut body = column![
            c.label(rule.title.as_str(), size(c, 19.)),
            c.muted(
                format!(
                    "{}    ·    Priority {}",
                    kind(&rule.schedule),
                    rule.options.priority
                ),
                size(c, 15.)
            ),
        ]
        .spacing(gap(c));
        if let Some(e) = &rule.problem {
            body = body.push(c.label(e.as_str(), size(c, 16.)));
        }
        list = list.push(card(
            c,
            rule.id.to_string(),
            body,
            Message::Edit(rule.id),
            false,
            Length::Fill,
        ));
    }
    list.into()
}
