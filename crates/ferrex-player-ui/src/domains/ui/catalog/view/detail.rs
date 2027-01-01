//! The page of one song, album, artist, episode, film or series of the Music
//! and Anime libraries on the desktop.
//!
//! It has the hero, the type, the row of controls and the panels of the pages
//! for films and series. What can be done with a title is still decided by
//! [`controls`]. Here each control only gets its place: what plays first, a
//! few beside it, and the rest behind More.
mod inline;
mod rows;
#[cfg(test)]
pub(in crate::domains::ui::catalog) mod tests;

use super::*;
use crate::domains::ui::views::detail::{
    self as stage, DetailAction, DetailActionMenuItem, DetailArtAspect,
    DetailArtwork, DetailComposition, DetailContentKind, DetailFact,
    DetailFactPanel, DetailLayoutPlan, DetailMetadataImportance,
    DetailMetadataPill, DetailOverviewSection, DetailPageModel, DetailSection,
    DetailTone,
};
use ferrex_player_api::catalog::CatalogNotes;
use ferrex_player_kit::{Ink, Kit, Type, entry, label, tone};
use iced::widget::column;
pub use inline::{Event, Input, Ticket};
pub(in super::super) use inline::{
    Inline, Seed, act, leaving, opened, received, returned, top,
};
use inline::{Reading, Topic};

/// Whether this page takes the place of the library's own controls.
pub(in super::super) fn shows(state: &State, s: &Surface) -> bool {
    !state.interface_mode.is_tenfoot()
        && (s.is_collection() || (s.browser.enabled && s.video_profile()))
        && matches!(s.nav.visit().route, CatalogRoute::Detail { .. })
        && !s.lists.visible
        && !s.room_controls
        && !s.transfer.visible
        && !s.refining
}

/// A cover of music is square, and an episode has a still.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Square,
    Still,
    Poster,
}

// Choose the frame from the available artwork, before waiting for its bytes.
// A music video may only have an album cover and an episode a series poster.
fn shape(s: &Surface, title: &CatalogTitle) -> Shape {
    if let Some(still) = front(s, title) {
        return if still.width > still.height {
            Shape::Still
        } else if still.width == still.height {
            Shape::Square
        } else {
            Shape::Poster
        };
    }
    match title.kind.as_str() {
        "tv.episode" if title.cover_path.is_none() => Shape::Still,
        kind if kind.starts_with("music.") => Shape::Square,
        _ => Shape::Poster,
    }
}

fn sign(kind: &str) -> Icon {
    match kind {
        "music.folder" => Icon::Folder,
        kind if kind.starts_with("music.") => Icon::Music,
        "tv.series" | "tv.season" | "tv.franchise" => Icon::Tv,
        _ => Icon::Film,
    }
}

fn plan(state: &State, shape: Shape) -> DetailLayoutPlan {
    let aspect = match shape {
        Shape::Still => DetailArtAspect::Still,
        Shape::Square | Shape::Poster => DetailArtAspect::Poster,
    };
    let mut plan = stage::layout_for_state(state, aspect);
    if shape == Shape::Square {
        // Between the width and the height of the poster it stands in for.
        let side = (plan.hero_art.width * 1.28)
            .min(plan.hero_art.height)
            .min(plan.content_width);
        plan.hero_art.width = side;
        plan.hero_art.height = side;
    }
    plan
}

fn front<'a>(s: &'a Surface, title: &CatalogTitle) -> Option<&'a CatalogImage> {
    // The reply may mask the episode or change the still. Only this detail
    // decides which art can stay once the reply arrives.
    let matches = |t: &CatalogTitle| {
        t.target == title.target && t.revision == title.revision
    };
    match &s.detail {
        Some(d) if matches(&d.summary) => artwork::Picture::frame(d),
        None if s.inline.opening.as_ref().is_some_and(matches) => {
            s.inline.opening_frame.as_ref()
        }
        _ => None,
    }
}

fn picture_of(s: &Surface, title: &CatalogTitle) -> DetailArtwork {
    let still = front(s, title).and_then(|shot| s.covers.get(&shot.path));
    picture_for(s, title, still)
}

fn picture_with_still(
    s: &Surface,
    title: &CatalogTitle,
    card: Option<&CatalogCard>,
) -> DetailArtwork {
    picture_for(s, title, s.still(title, card))
}

fn picture_for(
    s: &Surface,
    title: &CatalogTitle,
    frame: Option<&image::Handle>,
) -> DetailArtwork {
    let handle = frame
        .or_else(|| title.cover_path.as_ref().and_then(|p| s.covers.get(p)))
        .cloned();
    DetailArtwork::Cover {
        handle,
        alt: title.title.clone(),
        placeholder: sign(&title.kind),
    }
}

fn clock(ms: u64) -> String {
    let seconds = ms / 1000;
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{:02}", seconds % 60)
    } else {
        format!("{minutes}:{:02}", seconds % 60)
    }
}

/// Where somebody stopped, while the title is not over.
fn position(detail: &CatalogDetail) -> Option<u64> {
    let viewer = detail.media.as_ref()?.viewer.as_ref()?;
    // Watched is per work. An unfinished rewatch still owns a file bookmark.
    viewer.position_ms.filter(|ms| {
        *ms > 0
            && (!viewer.finished || !detail.summary.kind.starts_with("music."))
    })
}

/// Why nothing plays, if nothing does.
fn reason(state: &State, s: &Surface, detail: &CatalogDetail) -> &'static str {
    if !detail.summary.available {
        "This source is unavailable."
    } else if dock::accepts(state, s) {
        "Something else is playing. Add this to its queue instead."
    } else if !playback::can_select(state) {
        "Finish the current session or pending save before playing."
    } else if !playback::ready(state, s) {
        playback::unavailable(s, detail)
    } else {
        "No supported playback for this title."
    }
}

/// The controls of a page in their places.
#[derive(Default)]
struct Placed {
    lead: Option<Control>,
    side: Vec<Control>,
    more: Vec<Control>,
    /// A save that was not confirmed stays in the open.
    save: Option<Control>,
    rates: bool,
}

/// Beside what plays, the first of these that the page has.
const SIDE: [&str; 10] = [
    "start",
    "play-next",
    "add-queue",
    "collection",
    "favorite",
    "shuffle-order",
    "mark",
    "radio",
    "view",
    "download",
];

fn place(
    all: Vec<Control>,
    detail: Option<&CatalogDetail>,
    room: usize,
) -> Placed {
    let mut placed = Placed::default();
    for control in all {
        let order = detail.is_some_and(|detail| {
            matches!(control.action, Action::Ordered(_))
                && detail.orderings.iter().any(|o| o == control.id)
        });
        match control.id {
            // The global header owns Back, including its keyboard shortcut.
            "back" => {}
            "save" => placed.save = Some(control),
            "rate" => placed.rates = true,
            // They have a place of their own further down.
            "children" | "related" => {}
            _ if order => {}
            "play" | "order-play" if placed.lead.is_none() => {
                placed.lead = Some(control);
            }
            _ => placed.more.push(control),
        }
    }
    // Without a place to go on from, Play and From start are the same.
    let begun = detail.and_then(position).is_some();
    if !begun
        && detail
            .and_then(|d| d.media.as_ref()?.viewer.as_ref())
            .is_some()
    {
        placed.more.retain(|control| control.id != "start");
    }
    // A line below what plays makes it wide. The row should still fit beside
    // the picture, so that no empty hero stands above it.
    let guided = detail.is_some_and(|d| {
        d.overview
            .as_ref()
            .is_some_and(|o| o.following.is_some() || o.listening.is_some())
    });
    let wide =
        begun || guided || placed.lead.as_ref().is_some_and(|c| !c.enabled);
    let room = if wide { room.min(1) } else { room };
    for id in SIDE.into_iter().filter(|id| begun || *id != "start") {
        if placed.side.len() < room
            && let Some(at) = placed.more.iter().position(|c| c.id == id)
        {
            placed.side.push(placed.more.remove(at));
        }
    }
    placed
}

/// What a control is called here. The state it shows needs a name beside it,
/// now that it does not stand among others of its kind.
fn episode_action(detail: &CatalogDetail) -> Option<(String, String)> {
    let overview = detail.overview.as_ref()?;
    let target = overview.following.as_ref()?;
    let label = if target.film {
        "film".to_owned()
    } else {
        match (&target.episode, target.season) {
            (Some(episode), Some(season)) => format!("S{season} E{episode}"),
            (Some(episode), None) => format!("episode {episode}"),
            _ => "episode".to_owned(),
        }
    };
    let verb = if target.position_ms.is_some() {
        "Resume"
    } else if target.gap || overview.watched == 0 {
        "Play"
    } else {
        "Next"
    };
    let hint = if let Some(ms) = target.position_ms {
        format!("From {}", clock(ms))
    } else if target.gap {
        "Gap before this episode".to_owned()
    } else {
        ordering_label(&target.scheme)
            .map(|(_, label)| label.to_owned())
            .unwrap_or_default()
    };
    Some((format!("{verb} {label}"), hint))
}

fn named(control: &Control, detail: &CatalogDetail) -> String {
    let word = control.label;
    match control.id {
        "play"
            if detail.media.as_ref().is_some_and(|m| m.viewer.is_some())
                && word == "Play / resume" =>
        {
            match position(detail) {
                Some(_) => "Resume".into(),
                None => "Play".into(),
            }
        }
        "order-play" if matches!(control.action, Action::PlaySuggested) => {
            episode_action(detail)
                .map(|(label, _)| label)
                .unwrap_or_else(|| word.into())
        }
        "order-play"
            if detail.overview.as_ref().is_some_and(|o| {
                o.watched > 0 && o.watched == o.episodes.saturating_add(o.films)
            }) =>
        {
            "Watch again".into()
        }
        "start" if word == "Resume track" => "Resume".into(),
        "playlists" if !detail.choices.is_empty() => "Add to playlist…".into(),
        "collection" => "Save".into(),
        "bitrate" => format!("Audio · {word}"),
        "gain" => format!("Volume · {word}"),
        _ => word.into(),
    }
}

fn icon_of(control: &Control) -> Option<Icon> {
    Some(match control.id {
        "play" | "order-play" => Icon::Play,
        "start" if control.label == "Resume track" => Icon::Play,
        "start" => Icon::RotateCcw,
        "favorite" => Icon::Heart,
        "collection" => Icon::Bookmark,
        "mark" => Icon::CircleCheck,
        "shuffle-order" => Icon::Shuffle,
        "radio" => Icon::Radio,
        "download" => Icon::Download,
        "view" => Icon::Info,
        "play-next" => Icon::ListStart,
        "add-queue" => Icon::ListEnd,
        _ => return None,
    })
}

fn button_of(
    state: &State,
    s: &Surface,
    control: Control,
    detail: &CatalogDetail,
    lead: bool,
) -> DetailAction {
    let word = named(&control, detail);
    let icon = icon_of(&control);
    let resumes = matches!(word.as_str(), "Resume");
    let id = control.id;
    let button = if !control.enabled {
        let button = DetailAction::disabled(id, word);
        if lead {
            button.with_subtitle(reason(state, s, detail))
        } else {
            button
        }
    } else {
        let suggestion = match &control.action {
            Action::PlaySuggested => {
                episode_action(detail).map(|(_, hint)| hint)
            }
            Action::ResumeAlbum => detail
                .overview
                .as_ref()
                .and_then(|o| o.listening.as_ref())
                .map(|track| {
                    track
                        .position_ms
                        .map(clock)
                        .into_iter()
                        .chain(track.title.clone())
                        .collect::<Vec<_>>()
                        .join(" · ")
                }),
            _ => None,
        };
        let message = s.click(control.action);
        let button = if lead {
            DetailAction::primary(id, word, message)
        } else {
            DetailAction::secondary(id, word, message)
        };
        if let Some(hint) = suggestion
            && !hint.is_empty()
        {
            button.with_subtitle(hint)
        } else {
            match position(detail).filter(|_| resumes) {
                Some(ms) => button.with_subtitle(format!("From {}", clock(ms))),
                None => button,
            }
        }
    };
    match icon {
        Some(icon) => button.with_icon(icon),
        None => button,
    }
}

/// A playing track owns the album action only when the server identifies
/// this exact release as its parent. Never compare display titles.
fn now_playing(
    state: &State,
    detail: &CatalogDetail,
    id: &'static str,
) -> Option<DetailAction> {
    if !minimized(state) {
        return None;
    }
    let output = state.catalog.listening.as_ref()?;
    let current = output.detail.as_ref()?;
    if current.summary.kind != "music.recording"
        || !output.current(state)
        || !crate::remote::party::transport(state).can_play()
    {
        return None;
    }
    let target = &detail.summary.target;
    let same = current.summary.target == *target;
    let album = detail.summary.kind == "music.release"
        && current.overview.as_ref().is_some_and(|overview| {
            overview.parents.iter().any(|parent| {
                parent.kind == "music.release"
                    && CatalogTarget::from(parent.target) == *target
            })
        });
    if !same && !album {
        return None;
    }
    let playing = state.domains.player.state.playback_snapshot()?.is_playing();
    let (name, icon) = if playing {
        ("Pause", Icon::Pause)
    } else {
        ("Resume", Icon::Play)
    };
    let button = DetailAction::primary(
        id,
        name,
        UiMessage::Catalog(Message::Transport(
            output.token(),
            Transport::Pause,
        )),
    )
    .with_icon(icon);
    Some(if album {
        button.with_subtitle(current.summary.title.clone())
    } else {
        button
    })
}

fn actions(
    state: &State,
    s: &Surface,
    detail: &CatalogDetail,
    placed: &mut Placed,
) -> Vec<DetailAction> {
    let mut lead = placed.lead.take();
    if let Some(play) = &mut lead
        && let Action::PlayOrder(scheme) = play.action
        && let Some(at) =
            detail.overview.as_ref().and_then(|o| o.following.as_ref())
        && at.scheme == scheme
    {
        if at.position > 0 {
            placed.more.insert(
                0,
                Control::new(
                    "first-episode",
                    "Play from the beginning",
                    Action::PlayOrder(scheme),
                )
                .primary(play.enabled),
            );
        }
        play.action = Action::PlaySuggested;
    } else if let Some(play) = &mut lead
        && matches!(play.action, Action::PlayOrder("album"))
        && let Some(track) =
            detail.overview.as_ref().and_then(|o| o.listening.as_ref())
    {
        placed.more.insert(
            0,
            Control::new(
                "first-track",
                "Play album from start",
                Action::PlayOrder("album"),
            )
            .primary(play.enabled),
        );
        play.label = if track.position_ms.is_some() {
            "Resume album"
        } else {
            "Continue album"
        };
        play.action = Action::ResumeAlbum;
    }
    let lead = lead.map(|control| {
        now_playing(state, detail, control.id)
            .unwrap_or_else(|| button_of(state, s, control, detail, true))
    });
    let side = std::mem::take(&mut placed.side);
    let side = side
        .into_iter()
        .map(|control| button_of(state, s, control, detail, false));
    let mut row: Vec<_> = lead.into_iter().chain(side).collect();
    let mut lines: Vec<_> = std::mem::take(&mut placed.more)
        .into_iter()
        .map(|control| {
            let word = named(&control, detail);
            if control.enabled {
                DetailActionMenuItem::new(word, s.click(control.action))
            } else {
                let why = reason(state, s, detail);
                DetailActionMenuItem::disabled(word, why)
            }
        })
        .collect();
    if cover_editor::allowed(s) {
        lines.push(DetailActionMenuItem::new(
            "Edit cover…",
            s.click(Action::EditCover(cover_editor::Input::Show)),
        ));
    }
    if !lines.is_empty() {
        let mut more = DetailAction::menu("more", "More", lines);
        more.narrow = true;
        row.push(more);
    }
    row
}

fn topic(axis: &'static str, name: &str) -> Topic {
    Topic {
        axis,
        name: name.to_owned(),
        opens: None,
    }
}

fn item(axis: &'static str, name: &str, kind: &'static str) -> Topic {
    Topic {
        opens: Some(kind),
        ..topic(axis, name)
    }
}

fn franchise(notes: &CatalogNotes) -> Option<&str> {
    let mut all = notes.descriptors.iter();
    all.find_map(|line| line.strip_prefix("Franchise · "))
}

fn descriptors(notes: &CatalogNotes) -> Vec<&str> {
    notes
        .descriptors
        .iter()
        .map(String::as_str)
        .filter(|line| !line.starts_with("Franchise · "))
        .collect()
}

/// The album, the artists or the series this title belongs to.
fn owners(detail: &CatalogDetail) -> Vec<(String, Icon, Topic)> {
    let mut all = Vec::new();
    let title = &detail.summary;
    let Some(notes) = &detail.media else {
        return all;
    };
    if title.kind == "music.recording"
        && let Some(album) = &detail.album
    {
        let to = item("albums", album, "music.release");
        all.push((album.clone(), Icon::Disc3, to));
    }
    if matches!(title.kind.as_str(), "music.recording" | "music.release") {
        let artists = if notes.album_artists.is_empty()
            || title.kind == "music.recording" && !notes.artists.is_empty()
        {
            &notes.artists
        } else {
            &notes.album_artists
        };
        for artist in artists.iter().take(3) {
            let to = item("artists", artist, "music.artist");
            all.push((artist.clone(), Icon::User, to));
        }
    }
    if title.kind != "tv.series"
        && let Some(series) = &notes.series
    {
        let to = item("series", series, "tv.series");
        all.push((series.clone(), Icon::Tv, to));
    }
    if title.kind != "tv.franchise"
        && let Some(name) = franchise(notes)
    {
        let to = item("franchises", name, "tv.franchise");
        all.push((name.to_owned(), Icon::Layers, to));
    }
    all
}

/// Names that lead to other titles of the library, in groups.
fn topics(detail: &CatalogDetail) -> Vec<(&'static str, Vec<Topic>)> {
    let anime = !detail.summary.kind.starts_with("music.");
    let mut groups: Vec<(&'static str, Vec<Topic>)> = Vec::new();
    let mut add = |group: &'static str, to: Topic| match groups
        .iter_mut()
        .find(|(name, _)| *name == group)
    {
        Some((_, all)) if all.contains(&to) => {}
        Some((_, all)) => all.push(to),
        None => groups.push((group, vec![to])),
    };
    for genre in detail.media.iter().flat_map(|notes| &notes.genres) {
        // A genre of music is an item with albums of its own.
        add(
            "Genres",
            if anime {
                topic("genres", genre)
            } else {
                item("genres", genre, "music.genre")
            },
        );
    }
    for credit in &detail.credits {
        let (group, axis) = match credit.role.as_str() {
            "studio" => ("Studios", "studios"),
            "director" => ("Directors", "staff"),
            "writer" => ("Writers", "staff"),
            "cast" => ("Cast", "cast"),
            "composer" => ("Composers", "composers"),
            "conductor" => ("Conductors", "conductors"),
            "performer" => ("Performers", "performers"),
            _ => continue,
        };
        add(group, topic(axis, &credit.name));
    }
    groups
}

fn eyebrow(title: &CatalogTitle, notes: Option<&CatalogNotes>) -> String {
    let Some(notes) = notes else {
        return kind(&title.kind).into();
    };
    if title.kind == "music.recording" {
        return if notes.video { "Music video" } else { "Song" }.into();
    }
    let Some(episode) = &notes.episode else {
        return kind(&title.kind).into();
    };
    let season = match notes.season {
        Some(0) => "Specials · ".into(),
        Some(n) => format!("Season {n} · "),
        None => String::new(),
    };
    let absolute = notes
        .absolute
        .as_ref()
        .filter(|n| *n != episode)
        .map(|n| format!(" · Absolute {n}"))
        .unwrap_or_default();
    format!("{season}Episode {episode}{absolute}")
}

fn subtitle(title: &CatalogTitle, notes: &CatalogNotes) -> Option<String> {
    let names = match title.kind.as_str() {
        "music.release" if !notes.album_artists.is_empty() => {
            &notes.album_artists
        }
        "music.release" | "music.recording" => &notes.artists,
        "tv.episode" | "film.movie" => return notes.series.clone(),
        _ => return None,
    };
    (!names.is_empty()).then(|| names.join(", "))
}

fn pills(detail: &CatalogDetail) -> Vec<DetailMetadataPill> {
    let mut pills = Vec::new();
    let first = |words: String| {
        DetailMetadataPill::neutral(words)
            .with_importance(DetailMetadataImportance::Primary)
    };
    let title = &detail.summary;
    let notes = detail.media.as_ref();
    let length = title
        .byline
        .as_deref()
        .and_then(|s| rows::Line::read(s).length);
    if !title.available {
        pills.push(DetailMetadataPill::playback_state(
            "Unavailable",
            DetailTone::Warning,
        ));
    }
    let year = detail.published_on.as_ref().and_then(|date| date.get(..4));
    pills.extend(year.map(|year| first(year.to_owned())));
    if let Some(overview) = &detail.overview {
        for (count, word) in [
            (overview.seasons, "season"),
            (overview.episodes, "episode"),
            (overview.films, "film"),
            (overview.albums, "album"),
            (overview.tracks, "track"),
            (overview.discs, "disc"),
        ] {
            if count > 0 && (word != "disc" || count > 1) {
                let suffix = if count == 1 { "" } else { "s" };
                pills.push(first(format!("{count} {word}{suffix}")));
            }
        }
        // A recording can carry an exact clock in its byline. Avoid a
        // second, rounded version of the same running time.
        if let Some(ms) = overview.duration_ms.filter(|_| length.is_none()) {
            let total = ms.saturating_add(30_000) / 60_000;
            let duration = match total {
                0 => clock(ms),
                1..=59 => format!("{total} min"),
                _ if total % 60 == 0 => format!("{} hr", total / 60),
                _ => format!("{} hr {} min", total / 60, total % 60),
            };
            pills.push(first(duration));
        }
        if overview.watched > 0 {
            pills.push(
                DetailMetadataPill::playback_state(
                    format!("{} watched", overview.watched),
                    DetailTone::Success,
                )
                .with_icon(Icon::Check),
            );
        }
    }
    if let Some(track) = notes.and_then(|notes| notes.track) {
        let disc = notes.and_then(|notes| notes.disc);
        pills.push(first(match disc {
            Some(disc) => format!("Disc {disc}, track {track}"),
            None => format!("Track {track}"),
        }));
    }
    if let Some(length) = length {
        pills.push(first(length.to_owned()));
    }
    let Some(notes) = notes else {
        return pills;
    };
    pills.extend(
        descriptors(notes)
            .into_iter()
            .filter(|line| Some(*line) != year)
            .take(3)
            .map(DetailMetadataPill::neutral),
    );
    if let Some(viewer) = &notes.viewer {
        let word = if title.kind.starts_with("music.") {
            "Played"
        } else {
            "Watched"
        };
        // A later manual Unwatched mark keeps prior play counts.
        let words = match viewer.plays {
            _ if !title.kind.starts_with("music.") && !viewer.finished => None,
            0 if title.kind.starts_with("music.") || !viewer.finished => None,
            0 | 1 => Some(word.to_owned()),
            n => Some(format!("{word} {n} times")),
        };
        pills.extend(words.map(|words| {
            DetailMetadataPill::playback_state(words, DetailTone::Success)
                .with_icon(Icon::Check)
        }));
    }
    stage::prioritize_metadata_items(&mut pills);
    pills
}

fn panels(s: &Surface, detail: &CatalogDetail) -> Vec<DetailSection> {
    let mut facts = Vec::new();
    let mut add = |name: &str, value: String| {
        if !value.trim().is_empty() {
            facts.push(DetailFact::neutral(name, value));
        }
    };
    add("Released", detail.published_on.clone().unwrap_or_default());
    if let Some(notes) = &detail.media {
        add("Release", descriptors(notes).join(" · "));
        add("Also known as", notes.aliases.join(" · "));
        add("Quality", notes.quality.clone());
        add("Audio", notes.languages.join(", "));
        add("Subtitles", notes.subtitles.join(", "));
        add("Dialogue", dialogue(notes).unwrap_or_default());
    }
    if detail.summary.kind == "music.release"
        && let Some(status) = detail
            .overview
            .as_ref()
            .and_then(|o| o.match_status.as_ref())
    {
        add("MusicBrainz", status.clone());
    }
    let versions =
        detail.choices.iter().take(4).map(|choice| {
            let name = choice.label.as_deref().unwrap_or(
                match choice.content.as_str() {
                    "audio_video" => "Video with audio",
                    "video" => "Video",
                    "audio" => "Audio",
                    "text" => "Text",
                    "pages" => "Pages",
                    _ => "Media",
                },
            );
            match (choice.available, choice.playable) {
                (false, _) => format!("{name} (unavailable)"),
                (true, false) => format!("{name} (unsupported playback)"),
                _ => name.to_owned(),
            }
        });
    add("Files", versions.collect::<Vec<_>>().join(" · "));
    if let Some(room) = s.selected_room() {
        add("Music Assistant", room.name.clone());
    }
    if detail.more_credits {
        add("Credits", "More credits exist than are shown here.".into());
    }
    if facts.is_empty() {
        return Vec::new();
    }
    vec![DetailSection::Facts(DetailFactPanel {
        title: "Details".into(),
        facts,
    })]
}

fn dialogue(notes: &CatalogNotes) -> Option<String> {
    let viewer = notes.viewer.as_ref()?;
    let own = viewer.dialogue.as_deref();
    let code = own.or(viewer.inherited_dialogue.as_deref())?;
    let all = ferrex_presentation::dialogue::choices(
        &notes.languages,
        &notes.subtitles,
        Some(code),
    );
    let choice = all.into_iter().find(|c| c.code.as_deref() == Some(code))?;
    Some(if own.is_some() {
        choice.label
    } else {
        format!("{} (from the series)", choice.label)
    })
}

fn model(
    state: &State,
    s: &Surface,
    title: &CatalogTitle,
    placed: &mut Placed,
) -> DetailPageModel {
    let content = match title.kind.as_str() {
        "tv.series" | "tv.franchise" => DetailContentKind::Series,
        "tv.season" => DetailContentKind::Season,
        "tv.episode" => DetailContentKind::Episode,
        _ => DetailContentKind::Movie,
    };
    let detail = s.detail.as_ref();
    let notes = detail.and_then(|detail| detail.media.as_ref());
    let mut model = DetailPageModel::new(content, title.title.clone())
        .with_eyebrow(eyebrow(title, notes))
        .with_hero_art(picture_of(s, title));
    model.subtitle = notes.and_then(|notes| subtitle(title, notes));
    let Some(detail) = detail else {
        // The row keeps its height, so that nothing moves once it is filled.
        let word = if s.busy { "Loading…" } else { "Not loaded" };
        model.metadata = vec![DetailMetadataPill::neutral(word)];
        model.actions =
            vec![DetailAction::disabled("play", "Play").with_icon(Icon::Play)];
        return model;
    };
    if let Some(words) = notes
        .and_then(|n| n.synopsis.as_ref())
        .filter(|w| !w.trim().is_empty())
    {
        model
            .sections
            .push(DetailSection::Overview(DetailOverviewSection {
                title: "Synopsis".into(),
                body: words.clone(),
            }));
    }
    model.metadata = pills(detail);
    // Use the server's viewer-specific suggestion. A visible row can be
    // from another order or season and may contain a different cut.
    if let Some(Control {
        action: Action::PlayOrder(scheme),
        ..
    }) = &placed.lead
        && let Some(next) =
            detail.overview.as_ref().and_then(|o| o.following.as_ref())
        && next.scheme == *scheme
    {
        model.action_heading = next.title.clone();
    }
    model.actions = actions(state, s, detail, placed);
    model.show_watch_menu(state.domains.ui.state.navigation.watch_menu());
    model
}

/// Prefer the placement on this detail over a search by label. Several
/// editions can have the same name. A missing or ambiguous relationship
/// keeps the ordinary chooser, including on servers without parent links.
fn owner_links(detail: &CatalogDetail) -> Vec<(String, Icon, Input)> {
    let parents = detail
        .overview
        .as_ref()
        .map_or(&[][..], |o| o.parents.as_slice());
    let mut owners = owners(detail);
    // A verified placement still leads back to its parent when a title
    // has no text credits. Never select one of several editions by name.
    let parent = match detail.summary.kind.as_str() {
        "tv.season" | "tv.episode" => Some(("tv.series", Icon::Tv, "series")),
        "music.recording" => Some(("music.release", Icon::Disc3, "albums")),
        _ => None,
    };
    if let Some((kind, icon, axis)) = parent
        && !owners.iter().any(|(_, _, t)| t.opens == Some(kind))
    {
        let mut links = parents.iter().filter(|p| p.kind == kind);
        if let (Some(p), None) = (links.next(), links.next()) {
            owners
                .insert(0, (p.title.clone(), icon, item(axis, &p.title, kind)));
        }
    }
    let has_artist = owners
        .iter()
        .any(|(_, _, topic)| topic.opens == Some("music.artist"));
    let has_franchise = owners
        .iter()
        .any(|(_, _, topic)| topic.opens == Some("tv.franchise"));
    let mut inputs = owners
        .into_iter()
        .map(|(word, icon, to)| {
            let mut matches = parents.iter().filter(|p| {
                to.opens == Some(p.kind.as_str())
                    && (p.kind != "music.artist"
                        || p.title.to_lowercase() == word.to_lowercase())
            });
            if let (Some(p), None) = (matches.next(), matches.next()) {
                (
                    p.title.clone(),
                    icon,
                    Input::Open(p.target.item.0.to_string()),
                )
            } else {
                (word, icon, Input::Topic(to))
            }
        })
        .collect::<Vec<_>>();
    // A placement can arrive without a display credit. Preserve the
    // precise artist or franchise ID even when a label is shared.
    for (kind, shown, icon, limit) in [
        ("music.artist", has_artist, Icon::User, 3),
        ("tv.franchise", has_franchise, Icon::Layers, 3),
    ] {
        if !shown {
            inputs.extend(
                parents.iter().filter(|p| p.kind == kind).take(limit).map(
                    |p| {
                        (
                            p.title.clone(),
                            icon,
                            Input::Open(p.target.item.0.to_string()),
                        )
                    },
                ),
            );
        }
    }
    if detail.summary.kind == "tv.episode" {
        let mut seasons = parents.iter().filter(|p| p.kind == "tv.season");
        if let (Some(p), None) = (seasons.next(), seasons.next()) {
            inputs.push((
                p.title.clone(),
                Icon::Layers,
                Input::Open(p.target.item.0.to_string()),
            ));
        }
    }
    inputs
}

/// Where the title belongs, and what somebody thinks of it, on one line.
fn belongs(
    s: &Surface,
    kit: &Kit,
    detail: &CatalogDetail,
    rates: bool,
) -> Option<Element<'static, UiMessage>> {
    let owners = owner_links(detail).into_iter().enumerate();
    let mut all: Vec<Element<'static, UiMessage>> = owners
        .map(|(at, (word, icon, to))| {
            action(kit, word)
                .icon(icon)
                .id(format!("catalog-owner-{at}"))
                .on_press(s.click(Action::Inline(to)))
                .into()
        })
        .collect();
    let viewer = detail.media.as_ref().and_then(|n| n.viewer.as_ref());
    if let Some(viewer) = viewer.filter(|_| rates) {
        all.push(stars(s, kit, viewer.rating));
    }
    (!all.is_empty()).then(|| {
        row(all)
            .spacing(kit.px(10.0))
            .align_y(iced::Alignment::Center)
            .wrap()
            .into()
    })
}

/// Five stars that can each be pressed. The one that holds now takes the
/// rating back.
fn stars(s: &Surface, kit: &Kit, rating: u8) -> Element<'static, UiMessage> {
    row((1..=5).map(|star| {
        let to = if star == rating { 0 } else { star };
        action(kit, format!("Rate {star} of 5"))
            .only_icon(Icon::Star)
            .quiet()
            .on(star <= rating)
            .id(format!("catalog-rate-{star}"))
            .on_press(s.click(Action::Rate(to)))
            .into()
    }))
    .into()
}

/// The picture behind the page, under the same shade as behind a film.
fn ground(s: &Surface, title: &CatalogTitle) -> Element<'static, UiMessage> {
    let wide = s.detail.as_ref().and_then(|detail| {
        let backdrop = artwork::Picture::scene(detail)?;
        s.covers.get(&backdrop.path)
    });
    let Some(wide) = wide else {
        let cover = title.cover_path.as_ref().and_then(|p| s.covers.get(p));
        let background = artwork::wash(cover);
        return container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style::default().background(background))
            .into();
    };
    let picture = image(wide.clone())
        .content_fit(ContentFit::Cover)
        .width(Length::Fill)
        .height(Length::Fill);
    let least = 0.72;
    let shade = container(Space::new())
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| {
            let shade = iced::gradient::Linear::new(iced::Radians::PI)
                .add_stop(0., tone::canvas().scale_alpha(least))
                .add_stop(0.24, tone::canvas().scale_alpha(least + 0.06))
                .add_stop(0.57, tone::canvas().scale_alpha(0.94))
                .add_stop(1., tone::canvas().scale_alpha(0.97));
            container::Style::default().background(shade)
        });
    iced::widget::stack![picture, shade]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// The page, or `None` when nothing is known about its title yet.
fn shown(s: &Surface) -> Option<&CatalogTitle> {
    s.detail
        .as_ref()
        .map(|detail| &detail.summary)
        .or(s.inline.opening.as_ref())
}

pub(super) fn view<'a>(
    state: &'a State,
    s: &'a Surface,
) -> Element<'a, UiMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let kit = &sizes.kit();
    let detail = s.detail.as_ref();
    let Some(title) = shown(s) else {
        let page = if s.busy {
            ferrex_player_kit::loading(kit, "Loading…", "")
        } else {
            ferrex_player_kit::failed(
                kit,
                "This page could not be read",
                "Try again, or go back to the library.",
            )
        };
        let again = action(kit, "Try again")
            .on_press_maybe((!s.busy).then(|| s.click(Action::Refresh)));
        return page.action(again).into();
    };
    if s.editor.visible {
        return cover_editor::view(state, s, title);
    }
    let plan = plan(state, shape(s, title));
    // Two beside what plays fit a wide page. A narrow one has More.
    let room = match plan.composition {
        DetailComposition::CinematicWide
        | DetailComposition::BalancedDesktop => 2,
        _ => 1,
    };
    // A press waits for the edit before it, but the row need not blink.
    let mut placed = place(controls(state, s), detail, room);
    let model = model(state, s, title, &mut placed);

    let mut head = row![].spacing(sizes.spacing.sm);
    // Without a page there is no More that could hold it.
    let again = placed
        .more
        .iter()
        .position(|control| control.id == "refresh")
        .filter(|_| detail.is_none() && !s.busy)
        .map(|at| placed.more.remove(at));
    let mut has_header = false;
    for control in placed.save.into_iter().chain(again) {
        head = head.push(control.view(state, s));
        has_header = true;
    }
    let mut body = column![]
        .push(has_header.then_some(head))
        .push(stage::view_cinematic_hero(&model, &plan, sizes))
        .spacing(plan.section_grid.gap)
        .width(Length::Fill)
        .max_width(plan.content_width);
    if let Some(detail) = detail {
        body = body.push(belongs(s, kit, detail, placed.rates));
        body = body
            .push(rows::program(state, s, detail, &plan))
            .push(rows::related(s, detail, &plan, sizes))
            .push(rows::themes(s, detail, &plan, sizes))
            .push(rows::explore(state, s, topics(detail), &plan));
        let panels = panels(s, detail);
        if !panels.is_empty() {
            body = body.push(stage::view_stage_sections(
                &panels,
                &plan,
                sizes,
                &[],
            ));
        }
    }
    let ticket = inline::ticket(s);
    let page = scrollable(
        container(body)
            .padding([plan.page_padding_y, plan.page_padding_x])
            .width(Length::Fill)
            .align_x(iced::alignment::Horizontal::Center),
    )
    .id(iced::widget::Id::new(inline::PAGE))
    .on_scroll(move |viewport| {
        let y = viewport.absolute_offset().y;
        UiMessage::Catalog(Message::Inline(ticket, Event::Scrolled(y)))
    })
    .width(Length::Fill)
    .height(Length::Fill);
    container(iced::widget::stack![ground(s, title), page])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(stage::ground)
        .into()
}
