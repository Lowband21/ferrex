//! Continue listening and viewing use the same wide layout and controls
//! as film and series progress. The player's current visit owns the actions.
use super::*;
use crate::domains::ui::{
    home_rows::view::layout_card_geometry,
    theme,
    views::library_surface::{ItemKey, LibraryCard, view as surface},
};
use iced::{Size, widget::progress_bar};

fn facts(
    title: &CatalogTitle,
    card: Option<&CatalogCard>,
) -> (String, Option<String>, Option<f32>) {
    let Some(card) = card else {
        return (poster::metadata(title), None, None);
    };
    let mut facts = Vec::new();
    // Use the wide card's second line for the two short playback facts.
    // A long album or series name must never displace time remaining.
    let mut playback = Vec::new();
    if title.kind == "music.recording" {
        facts.extend(card.artist.clone());
        facts.extend(card.album.clone().filter(|a| *a != title.title));
    } else if title.kind == "tv.episode" {
        facts.extend(
            card.series
                .clone()
                .filter(|name| !title.title.starts_with(name.as_str())),
        );
        if let Some(number) = &card.episode {
            let place = card.season.map_or_else(
                || format!("E{number}"),
                |s| format!("S{s} E{number}"),
            );
            if !title.title.ends_with(&place)
                && !title.title.ends_with(&format!(" E{number}"))
            {
                playback.push(place);
            }
        }
    } else {
        facts.extend(card.year.map(|year| year.to_string()));
    }
    let progress = card
        .position_ms
        .zip(card.duration_ms)
        .filter(|(at, end)| *at > 0 && *at < *end)
        .map(|(at, end)| {
            let seconds = (end - at).div_ceil(1000);
            let time = match seconds {
                0..=3599 => format!("{}:{:02}", seconds / 60, seconds % 60),
                _ => format!(
                    "{}:{:02}:{:02}",
                    seconds / 3600,
                    seconds / 60 % 60,
                    seconds % 60
                ),
            };
            playback.push(format!("{time} left"));
            at as f32 / end as f32
        });
    if facts.is_empty() {
        facts.push(poster::metadata(title));
    }
    let timing = (!playback.is_empty()).then(|| playback.join(" · "));
    (facts.join(" · "), timing, progress)
}

pub(super) fn render<'a>(
    state: &'a State,
    shelf: &CatalogShelf,
    row: usize,
    slot: usize,
) -> Option<Element<'a, UiMessage>> {
    let feed = &state.catalog.feed;
    let title = shelf.titles.get(slot)?;
    let info = shelf.cards.get(slot);
    let (metadata, technical, progress) = facts(title, info);
    let id = format!("catalog-home-{}-{row}-{slot}", feed.id);
    let scale = state.domains.ui.state.size_provider.scale;
    let mut controls = row![].spacing(8. * scale);
    let button = |key: &str, label: &'static str, event| {
        surface::wide_action(
            state,
            format!("{id}-{key}"),
            label,
            key == "play",
            UiMessage::Catalog(Message::Feed(feed.id, event)),
        )
    };
    if poster::playable(state, title) {
        let label = if shelf.key == "next" {
            "Play"
        } else {
            "Resume"
        };
        controls = controls.push(button("play", label, Event::Play(row, slot)));
    }
    controls =
        controls.push(button("details", "Details", Event::Open(row, slot)));
    if let Some(save) = poster::Shortcut::saving(state, title) {
        controls = controls.push(button(
            "save",
            "Save",
            Event::Shortcut(row, slot, save),
        ));
    }
    if may_finish(state, shelf, slot) {
        controls = controls.push(if pending(feed, title) {
            surface::wide_button(state, "Saving…", false).into()
        } else {
            button("finish", "Finish", Event::Finish(row, slot))
        });
    }
    let mut actions = iced::widget::column![].spacing(8. * scale);
    if let Some(value) = progress {
        actions = actions.push(
            progress_bar(0.0..=1.0, value)
                .style(theme::Progress::style())
                .girth(4.0 * scale),
        );
    }
    let square = title.kind.starts_with("music.");
    let size = Size::new(if square { 114. } else { 76. } * scale, 114. * scale);
    let art = title.cover_path.as_ref().and_then(|p| feed.covers.get(p));
    let cover = view::scoped_cover(
        title,
        size,
        art,
        feed.pictures.pending(title),
        None,
    );
    let scene = info
        .and_then(|card| CatalogImage::episode_still(title, card))
        .and_then(|image| feed.covers.get(&image.path))
        .or(art)
        .cloned();
    Some(surface::wide_scoped(
        state,
        LibraryCard {
            key: ItemKey(id),
            media: None,
            title: title.title.clone(),
            metadata,
            technical,
            synopsis: None,
            backdrop: None,
        },
        layout_card_geometry(state, ViewMode::Wide),
        surface::ScopedArt {
            cover,
            scene,
            square,
        },
        actions.push(controls.wrap()).into(),
    ))
}

fn may_finish(state: &State, shelf: &CatalogShelf, slot: usize) -> bool {
    shelf.key == "watching"
        && shelf.cards.get(slot).is_some_and(|v| !v.finished)
        && shelf.titles.get(slot).is_some_and(|title| {
            title.available
                && matches!(title.kind.as_str(), "tv.episode" | "film.movie")
                && active(state).is_some_and(|s| {
                    s.session().is_some_and(|session| {
                        session.can_mark_video(&s.grant, title)
                    })
                })
        })
}

fn pending(feed: &Feed, title: &CatalogTitle) -> bool {
    feed.finishing
        .iter()
        .any(|(_, target)| target == &title.target)
}

pub(super) fn finish(
    state: &mut State,
    row: usize,
    slot: usize,
) -> DomainUpdateResult {
    let Some(shelf) = home_rows(state)
        .get(row)
        .filter(|r| may_finish(state, r, slot))
    else {
        return none();
    };
    let title = shelf.titles[slot].clone();
    if pending(&state.catalog.feed, &title) {
        return none();
    }
    let Some(s) = active(state) else {
        return none();
    };
    let connection = s.connection.clone();
    let grant = s.grant.clone();
    let ticket = Uuid::new_v4();
    state
        .catalog
        .feed
        .finishing
        .push((ticket, title.target.clone()));
    done(Task::perform(
        async move {
            // A single title has an explicit destination state. A newer
            // completion on another device must never be toggled back off.
            let plan =
                connection.video_watch(&grant, &title, true, None).await?;
            if plan.changed > 0 {
                connection
                    .video_watch(&grant, &title, true, Some(&plan))
                    .await?;
            }
            Ok(())
        },
        move |reply| msg(Message::Feed(ticket, Event::Finished(reply))),
    ))
}

/// A reply may arrive during Search or after the order of the titles changed.
/// The pending operation belongs to the login, independent of the old slot.
pub(super) fn finished(
    state: &mut State,
    ticket: Uuid,
    result: Result<(), HistoryError>,
) -> DomainUpdateResult {
    let Some(owner) = active(state).map(|s| s.id) else {
        return none();
    };
    let c = &mut state.catalog;
    let found = std::iter::once(&mut c.feed)
        .chain(c.home.as_deref_mut())
        .filter(|f| f.owner == owner)
        .any(|f| {
            if let Some(at) =
                f.finishing.iter().position(|(key, _)| *key == ticket)
            {
                f.finishing.swap_remove(at);
                true
            } else {
                false
            }
        });
    if !found {
        return none();
    }
    invalidate(c);
    match result {
        Ok(()) => state
            .domains
            .ui
            .state
            .toast_manager
            .success("Marked as watched."),
        Err(err)
            if matches!(
                err.failure,
                HistoryFailure::IdentityChanged
                    | HistoryFailure::AccessDenied
                    | HistoryFailure::Reauthentication
            ) =>
        {
            return refused(state, err);
        }
        Err(_) => {
            let toast =
                crate::domains::ui::feedback_ui::ToastNotification::warning(
                    "Couldn’t confirm watched status. Check the latest progress before trying again.",
                );
            state
                .domains
                .ui
                .state
                .toast_manager
                .push(toast, Duration::from_secs(6));
        }
    }
    done(sync(state))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_credits_never_push_progress_off_a_continue_card() {
        let mut title = super::super::super::desktop_tests::title(true, 1);
        title.kind = "music.recording".into();
        let mut card = CatalogCard {
            artist: Some("Artist ".repeat(40)),
            album: Some("Album ".repeat(40)),
            position_ms: Some(1_000),
            duration_ms: Some(2_001),
            ..Default::default()
        };
        let (credit, timing, fraction) = facts(&title, Some(&card));
        assert!(credit.starts_with("Artist"));
        assert_eq!(timing.as_deref(), Some("0:02 left"));
        assert!(fraction.is_some());
        title.kind = "tv.episode".into();
        card.series = Some("Series ".repeat(40));
        card.season = Some(2);
        card.episode = Some("13".into());
        card.duration_ms = Some(3_602_000);
        let (_, timing, _) = facts(&title, Some(&card));
        assert_eq!(timing.as_deref(), Some("S2 E13 · 1:00:01 left"));
    }
}
