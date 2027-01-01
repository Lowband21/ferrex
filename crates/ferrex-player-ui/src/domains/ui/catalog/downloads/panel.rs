use super::*;
use iced::{
    Element, Length,
    widget::{Space, Stack, button, column, container, row, scrollable, text},
};
use std::sync::atomic::Ordering;

pub(crate) fn offline_player(state: &State) -> bool {
    let d = &state.catalog.downloads;
    d.reader.is_some()
        && plays(state)
        && d.matches(state)
        && !matches!(
            state.connection.state(),
            Some(ConnectionState::Ready { .. })
        )
}

pub(crate) fn outage_button(
    state: &State,
) -> Option<Element<'_, DomainMessage>> {
    let d = &state.catalog.downloads;
    if !d.present()
        || !d.matches(state)
        || d.reader.is_some()
        || !matches!(
            state.connection.state(),
            Some(ConnectionState::Unavailable { .. })
        )
    {
        return None;
    }
    if !state.interface_mode.is_tenfoot() {
        let k = &state.domains.ui.state.size_provider.kit();
        return Some(
            container(
                ferrex_player_kit::action(k, "Open downloads")
                    .icon(ferrex_player_kit::Icon::Download)
                    .on_press(event(d.stamp, Event::Toggle)),
            )
            .padding(k.px(22.))
            .align_x(iced::Alignment::End)
            .width(Length::Fill)
            .into(),
        );
    }
    Some(
        container(
            button("Open downloads").on_press(event(d.stamp, Event::Toggle)),
        )
        .padding(22)
        .align_x(iced::Alignment::End)
        .width(Length::Fill)
        .into(),
    )
}

pub(crate) fn panel(state: &State) -> Option<Element<'_, DomainMessage>> {
    let d = &state.catalog.downloads;
    if !d.shown || !d.matches(state) {
        return None;
    }
    if !state.interface_mode.is_tenfoot() {
        return Some(shelf::view(state));
    }
    let send = |action| event(d.stamp, action);
    let mut content = column![
        row![
            text("Downloads").size(28),
            Space::new().width(Length::Fill),
            button("Back").on_press(send(Event::Toggle))
        ]
        .spacing(12),
        text("Signing out removes these copies.").size(14),
    ]
    .spacing(14);
    if !d.limits_gib.is_empty() {
        let stamp = d.stamp;
        let mut budget = row![text(format!(
            "{} MiB reserved · Download limit (GiB)",
            d.reserved_bytes.div_ceil(1 << 20)
        ))]
        .spacing(10);
        if d.busy || d.saving.is_some() || d.reader.is_some() {
            budget = budget.push(text(d.limit_gib.to_string()));
        } else {
            budget = budget.push(iced::widget::pick_list(
                d.limits_gib.as_slice(),
                Some(d.limit_gib),
                move |gib| event(stamp, Event::Limit(gib)),
            ));
        }
        content = content.push(budget.wrap());
    }
    if let Some(job) = &d.saving {
        content = content.push(
            row![
                text(format!(
                    "Downloading · {}%",
                    job.percent.load(Ordering::Relaxed)
                )),
                button("Pause").on_press(send(Event::Cancel))
            ]
            .spacing(12),
        );
    }
    if let Some(notice) = d.notice {
        let mut note = row![text(notice)].spacing(10);
        if reader::failed(d) {
            note = note.push(button("Retry save").on_press(send(Event::Retry)));
        } else {
            note = note.push(button("Dismiss").on_press(send(Event::Dismiss)));
        }
        content = content.push(note);
    }
    let mut entries = column![].spacing(12);
    let now = chrono::Utc::now().timestamp_millis();
    let online = network(state).is_some();
    let available = d.saving.is_none() && d.reader.is_none() && !d.busy;
    if let Some(selected) = &d.list {
        if let Some(list) = d.lists.iter().find(|l| l.id == *selected) {
            entries = entries.push(
                row![
                    button("All downloads").on_press(send(Event::List(None))),
                    text(if list.record_listens {
                        list.name.clone()
                    } else {
                        format!("{} · Independent", list.name)
                    })
                    .size(20)
                    .width(Length::Fill),
                    button(if list.album {
                        "Remove album grouping"
                    } else {
                        "Remove list only"
                    })
                    .on_press_maybe(
                        available.then(|| send(Event::Forget(list.id.clone())))
                    )
                ]
                .spacing(10),
            );
        }
    } else {
        for list in &d.lists {
            entries = entries.push(
                button(text(format!(
                    "{}{} · {} {}",
                    if list.album { "Album · " } else { "" },
                    list.name,
                    list.count,
                    if list.count == 1 { "track" } else { "tracks" }
                )))
                .on_press(send(Event::List(Some(list.id.clone())))),
            );
        }
    }
    for (index, row) in d.rows.iter().enumerate() {
        let complete = row.byte_len == row.received;
        let ready = complete && row.expires_ms > now;
        let status = if !complete {
            format!("{}% saved", row.received * 100 / row.byte_len)
        } else if ready {
            format!(
                "Until {}",
                chrono::DateTime::from_timestamp_millis(row.expires_ms)?
                    .with_timezone(&chrono::Local)
                    .format("%b %e, %H:%M")
            )
        } else {
            "Expired".into()
        };
        let mut fields: Vec<String> =
            row.artist.iter().chain(row.album.iter()).cloned().collect();
        if let Some(rate) = row.audio_kbps {
            fields.push(format!("AAC {rate} kbps"));
        }
        fields.push(status);
        if row.local_position_only {
            fields.push(
                "Position saved on this device only. Renew to resume syncing."
                    .into(),
            );
        }
        let line = row![
            column![
                text(&row.title.title).size(20),
                text(fields.join(" · ")).size(14)
            ]
            .width(Length::Fill),
            button(if row.resume_ms.is_some() {
                "Resume"
            } else {
                "Play"
            })
            .on_press_maybe((available && ready).then(|| send(
                Event::Open(
                    d.page * 50 + index as u32,
                    row.key.clone(),
                    d.list.clone()
                )
            ))),
            button(if complete { "Renew" } else { "Continue" }).on_press_maybe(
                (available && online)
                    .then(|| send(Event::Renew(row.key.clone())))
            ),
            button("Remove").on_press_maybe(
                available.then(|| send(Event::Remove(row.key.clone())))
            ),
        ]
        .spacing(10);
        entries = entries.push(line);
    }
    content = content.push(scrollable(entries).height(Length::Fill));
    content = content.push(
        row![
            button("Previous").on_press_maybe(
                (d.page > 0).then(|| send(Event::Page(d.page - 1)))
            ),
            text(format!("Page {}", d.page + 1)),
            button("More")
                .on_press_maybe(d.more.then(|| send(Event::Page(d.page + 1)))),
        ]
        .spacing(12),
    );
    Some(
        container(
            container(content)
                .padding(22)
                .max_width(1060)
                .height(Length::Fill),
        )
        .center_x(Length::Fill)
        .style(iced::widget::container::dark)
        .into(),
    )
}

pub(crate) fn overlay<'a>(
    state: &'a State,
    base: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let Some(reader) = &state.catalog.downloads.reader else {
        return base;
    };
    let copy = &reader.input.item;
    if copy.playback.video || !reader.input.valid() {
        return base;
    }
    if !state.interface_mode.is_tenfoot() {
        return if let Some(player) = listening::view(state) {
            Stack::new().push(base).push(player).into()
        } else {
            base
        };
    }
    let mut lines = column![
        text(&copy.title.title).size(24),
        text("Playing from downloads").size(14)
    ]
    .spacing(8);
    if let Some(cover) = &reader.input.cover {
        let side = if copy.media.as_ref().is_some_and(|m| m.lyrics.is_some()) {
            78.0
        } else {
            248.0
        };
        lines = lines.push(
            iced::widget::image(cover.clone())
                .width(side)
                .height(side)
                .content_fit(iced::ContentFit::Contain),
        );
    }
    if let Some(notes) = copy.media.as_ref()
        && let Some(clock) = sequence::cue_clock(state)
    {
        let offset = notes.viewer.as_ref().map_or(0, |v| v.lyric_offset_ms);
        let sheet = reader.lyrics.sheet;
        let cue = notes.cue_for(clock, offset, sheet);
        if let Some(lyrics) = reader.lyrics.view(notes, &cue, |action| {
            event(
                state.catalog.downloads.stamp,
                Event::Lyrics(reader.attempt, sheet, action),
            )
        }) {
            lines = lines.push(lyrics);
        }
    }
    Stack::new()
        .push(base)
        .push(
            container(
                container(lines)
                    .padding(18)
                    .max_width(700)
                    .style(iced::widget::container::dark),
            )
            .padding(44)
            .center_x(Length::Fill),
        )
        .into()
}
