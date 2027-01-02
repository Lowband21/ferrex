//! The watch surface uses published identities, never titles, to group a
//! series. A growing capture has its own transport until publication.
use super::*;
use ferrex_player_kit::label;
use iced::widget::{Space, column, stack};
use std::collections::{HashMap, HashSet};

struct Item<'a> {
    lead: &'a Recording,
    mark: Option<WatchEdition>,
    episodes: usize,
}

fn items(r: &Recorder, genre: Option<Genre>) -> Vec<Item<'_>> {
    let available = r.recordings.iter().filter(|j| {
        Filter::Saved.accepts(j) && genre.is_none_or(|g| g == j.programme.genre)
    });
    let by_id = available
        .clone()
        .map(|j| (j.id, j))
        .collect::<HashMap<_, _>>();
    let mut seen = HashSet::<Uuid>::new();
    let mut items = Vec::new();
    for j in available.clone().filter(|j| j.media.is_none()) {
        seen.insert(j.id);
        items.push(Item {
            lead: j,
            mark: None,
            episodes: 1,
        });
    }
    for group in &r.shelf {
        let editions = group
            .editions
            .iter()
            .filter(|e| by_id.contains_key(&e.id))
            .collect::<Vec<_>>();
        let Some(mark) = editions
            .iter()
            .find(|e| e.id == group.lead)
            .or_else(|| editions.first())
        else {
            continue;
        };
        let lead = by_id[&mark.id];
        if seen.contains(&lead.id) {
            continue;
        }
        seen.extend(editions.iter().map(|e| e.id));
        items.push(Item {
            lead,
            mark: Some(**mark),
            episodes: editions.len(),
        });
    }
    // Earlier servers can publish a recording without a watch projection.
    // Keep each of those editions visible and let normal playback resolve it.
    for j in available.filter(|j| !seen.contains(&j.id)) {
        items.push(Item {
            lead: j,
            mark: None,
            episodes: 1,
        });
    }
    items
}

pub(super) fn count(r: &Recorder) -> usize {
    items(r, None).len()
}

pub(super) fn first(s: &Live, r: &Recorder) -> Option<Uuid> {
    let items = items(r, s.category);
    items
        .get(s.list_offset)
        .or_else(|| items.first())
        .map(|i| i.lead.id)
}

pub(super) fn mark(r: &Recorder, id: Uuid) -> Option<WatchEdition> {
    r.shelf
        .iter()
        .flat_map(|g| &g.editions)
        .find(|m| m.id == id)
        .copied()
}

fn position(ms: u64) -> String {
    let n = ms / 1000;
    if n >= 3600 {
        format!("{}:{:02}:{:02}", n / 3600, n / 60 % 60, n % 60)
    } else {
        format!("{}:{:02}", n / 60, n % 60)
    }
}

pub(super) fn play_name(r: &Recorder, j: &Recording) -> String {
    match mark(r, j.id) {
        Some(m) if m.resume => format!("Resume at {}", position(m.position_ms)),
        Some(m) if m.watched => "Watch again".into(),
        _ => "Play recording".into(),
    }
}

fn episode(p: &Programme) -> Option<String> {
    let number = match (p.season, p.episode) {
        (Some(s), Some(e)) => Some(format!("S{s} E{e}")),
        (_, Some(e)) => Some(format!("Episode {e}")),
        _ => None,
    };
    let text = p.subtitle.as_deref().filter(|title| *title != p.title);
    match (number, text) {
        (Some(n), Some(t)) => Some(format!("{n}   ·   {t}")),
        (Some(n), None) => Some(n),
        (None, text) => text.map(String::from),
    }
}

fn picture<'a>(c: Context<'a>, item: &Item<'_>, width: f32) -> Face<'a> {
    let j = item.lead;
    let mut badges = column![].spacing(gap(c));
    let (caption, color) = match j.status {
        Status::Recording => ("Recording now", word::danger()),
        Status::Finalizing => ("Finishing", word::good()),
        Status::Partial => ("Partial", word::attention()),
        _ if j.permanent => ("In library", c.palette.ink),
        _ if j.protected => ("Protected", c.palette.ink),
        _ if j.shared => ("Shared", c.palette.ink),
        _ if item.mark.is_some_and(|m| m.watched && !m.resume) => {
            ("Watched", word::good())
        }
        _ => ("", c.palette.ink),
    };
    if !caption.is_empty() {
        let sign = match j.status {
            Status::Recording => Icon::CircleDot,
            Status::Finalizing => Icon::RefreshCw,
            Status::Partial => Icon::TriangleAlert,
            _ if j.permanent => Icon::Folder,
            _ if j.protected => Icon::Shield,
            _ if j.shared => Icon::Tv,
            _ => Icon::Check,
        };
        badges = badges.push(
            container(
                row![
                    icon_text_with_size(sign, c.scale(size(c, 14.)))
                        .color(color),
                    c.label(caption, size(c, 13.)).color(color)
                ]
                .spacing(gap(c) * 0.58)
                .align_y(Alignment::Center),
            )
            .padding([c.scale(5.), gap(c)])
            .style(move |_| {
                c.palette.panel(c.palette.background.scale_alpha(0.92))
            }),
        );
    }
    let height = width * 9. / 16.;
    let mut overlay = column![
        container(badges).padding(gap(c)),
        Space::new().height(Length::Fill)
    ]
    .width(Length::Fill)
    .height(height);
    if let Some(m) = item.mark
        && (m.resume || m.watched)
    {
        let ratio = if m.resume {
            m.position_ms as f32 / j.duration_ms.max(1) as f32
        } else {
            1.
        };
        overlay = overlay.push(
            progress_bar(0.0..=1.0, ratio.clamp(0., 1.))
                .length(Length::Fill)
                .girth(c.scale(size(c, 5.)))
                .style(theme::Progress::style()),
        );
    }
    stack![cover::image(&j.programme, height), overlay]
        .width(Length::Fill)
        .height(height)
        .into()
}

fn card_for<'a>(c: Context<'a>, item: Item<'a>, width: f32) -> Face<'a> {
    let j = item.lead;
    let kit = controls(c.root);
    let p = &j.programme;
    let play = match j.media {
        Some(media) => Action::Play(media),
        None => Action::Watch(Tune::Recording { recording: j.id }),
    };
    let secondary = episode(p).unwrap_or_else(|| {
        format!("{}   ·   {}", j.station, stamp(p.start, "%a %-d %b"))
    });
    let title = label(&kit, p.title.as_str())
        .size(Type::Heading)
        .strong()
        .fill();
    let details = label(&kit, secondary)
        .size(Type::Small)
        .ink(Ink::Soft)
        .fill();
    let left = match item.mark {
        Some(m) if m.resume => format!("Resume   {}", position(m.position_ms)),
        Some(m) if m.watched => "Watch again".into(),
        _ if j.media.is_none() => "From beginning".into(),
        _ if j.duration_ms > 0 => {
            format!("Play   {} min", j.duration_ms.div_ceil(60000))
        }
        _ => "Play recording".into(),
    };
    let caption = row![
        icon_text_with_size(Icon::Play, c.scale(size(c, 15.)))
            .color(word::lead()),
        label(&kit, left)
            .size(Type::Body)
            .ink(Ink::Text)
            .medium()
            .fill()
    ]
    .spacing(gap(c) * 0.58)
    .align_y(Alignment::Center);
    let content = column![
        picture(c, &item, width),
        container(column![title, details, caption].spacing(c.scale(4.)))
            .padding(gap(c))
    ];
    let palette = c.palette;
    let link = ui(playback::message(play));
    let id = key(j.id.to_string());
    let control = button(content)
        .padding(0)
        .width(Length::Fill)
        .on_press(link.clone())
        .style(move |_, status| {
            let hot = matches!(
                status,
                button::Status::Hovered | button::Status::Pressed
            );
            button::Style {
                background: Some(
                    if hot { palette.raised } else { palette.panel }.into(),
                ),
                text_color: palette.ink,
                ..Default::default()
            }
        });
    let control = couch_action_with_ring(
        container(control).width(Length::Fill).id(id.clone()),
        link,
        c.scale(1.),
        id,
        palette.ink,
    );
    let name = if item.episodes > 1 {
        format!("{} episodes", item.episodes)
    } else {
        "Details".into()
    };
    let options = tool(
        c,
        &format!("detail-{}", j.id),
        Icon::ChevronRight,
        &name,
        Message::Go(Page::Recording(j.id)),
        false,
    );
    column![control, options]
        .width(Length::Fill)
        .spacing(c.scale(2.))
        .into()
}

pub(super) fn grid<'a>(
    c: Context<'a>,
    s: &'a Live,
    r: &'a Recorder,
    category: Option<Genre>,
) -> Face<'a> {
    let items = items(r, category);
    let count = items.len();
    if count == 0 {
        if !s.permits(Page::Guide) {
            return c.label("Nothing to watch yet", size(c, 23.)).into();
        }
        return column![
            c.label("Nothing to watch yet",size(c,23.)),
            c.muted("Choose a programme in Live TV. You can start watching as soon as recording begins.",size(c,16.)),
            action(c,"browse","Browse guide",Message::Go(Page::Guide),true)
        ].spacing(gap(c)).into();
    }
    let offset = s.list_offset.min((count - 1) / PAGE * PAGE);
    let spacing = gap(c) * 1.55;
    let room = (c.bounds.width - c.inset() * 2.).max(1.);
    let n = (((room + spacing) / (c.scale(size(c, 238.)) + spacing)).floor()
        as usize)
        .clamp(1, 6);
    let width = ((room + spacing) / n as f32 - spacing).max(1.);
    let mut grid = column![].spacing(spacing);
    let mut row = row![].spacing(spacing).width(Length::Fill);
    let mut index = 0;
    for item in items.into_iter().skip(offset).take(PAGE) {
        row = row.push(card_for(c, item, width));
        index += 1;
        if index == n {
            grid = grid.push(row);
            row = row![].spacing(spacing).width(Length::Fill);
            index = 0;
        }
    }
    if index > 0 {
        for _ in index..n {
            row = row.push(Space::new().width(Length::Fill));
        }
        grid = grid.push(row);
    }
    if count > PAGE {
        grid = grid.push(pages(c, offset, count, PAGE, true))
    }
    grid.into()
}

pub(super) fn others<'a>(
    c: Context<'a>,
    r: &'a Recorder,
    current: Uuid,
) -> Face<'a> {
    let Some(group) = r.shelf.iter().find(|g| {
        g.editions.len() > 1 && g.editions.iter().any(|m| m.id == current)
    }) else {
        return Space::new().into();
    };
    let mut list =
        column![c.label("Other episodes", size(c, 21.))].spacing(gap(c));
    let jobs = r
        .recordings
        .iter()
        .map(|job| (job.id, job))
        .collect::<HashMap<_, _>>();
    for m in &group.editions {
        let Some(j) = jobs.get(&m.id) else { continue };
        if j.id == current {
            continue;
        }
        let title =
            episode(&j.programme).unwrap_or_else(|| j.programme.title.clone());
        let note = if m.resume {
            format!("Resume at {}", position(m.position_ms))
        } else if m.watched {
            "Watched".to_owned()
        } else if j.status == Status::Partial {
            "Partial".to_owned()
        } else {
            "Unwatched".to_owned()
        };
        list = list.push(card(
            c,
            format!("edition-{}", j.id),
            column![
                c.label(title, size(c, 18.)),
                c.muted(
                    format!("{}   ·   {note}", when(j.start)),
                    size(c, 14.)
                )
            ]
            .spacing(c.scale(4.)),
            Message::Go(Page::Recording(j.id)),
            false,
            Length::Fill,
        ));
    }
    list.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn active_and_finished_recordings_stay_distinct_and_every_episode_is_reachable()
     {
        let data: serde_json::Value =
            serde_json::from_str(include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../ferrex-api-types/fixtures/broadcast/series.json"
            )))
            .unwrap();
        let mut r: Recorder =
            serde_json::from_value(data["recorder"].clone()).unwrap();
        let mut second = r.recordings[1].clone();
        second.id = Uuid::new_v4();
        r.shelf[0].editions.push(WatchEdition {
            id: second.id,
            position_ms: 0,
            resume: false,
            watched: false,
        });
        r.recordings.push(second);
        let all = items(&r, None);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].lead.status, Status::Recording);
        assert_eq!(all[1].episodes, 2);
        assert_eq!(all[1].lead.id, r.recordings[1].id);
        assert_eq!(play_name(&r, all[1].lead), "Resume at 12:14");
        assert!(items(&r, Some(Genre::Film)).is_empty());
        // A deleted lead or a legacy response must not strand the second episode.
        r.recordings[1].status = Status::Deleted;
        assert_eq!(items(&r, None)[1].lead.id, r.recordings[2].id);
        let r: Recorder =
            serde_json::from_value(data["household"].clone()).unwrap();
        let old = items(&r, None);
        assert_eq!(old.len(), 1);
        assert!(old[0].mark.is_none() && old[0].lead.shared);
    }
}
