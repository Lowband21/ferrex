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
mod tests;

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
        && s.is_collection()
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

fn shape(kind: &str, video: bool) -> Shape {
    match kind {
        "tv.episode" => Shape::Still,
        "music.recording" if video => Shape::Still,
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

fn picture_of(s: &Surface, title: &CatalogTitle) -> DetailArtwork {
    let handle = title
        .cover_path
        .as_ref()
        .and_then(|path| s.covers.get(path))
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
    viewer.position_ms.filter(|ms| !viewer.finished && *ms > 0)
}

/// Why nothing plays, if nothing does.
fn reason(state: &State, s: &Surface, detail: &CatalogDetail) -> &'static str {
    if !detail.summary.available {
        "This source is unavailable."
    } else if !playback::supported(state) {
        "Playback requires the embedded player and a compatible display."
    } else if dock::accepts(state, s) {
        "Something else is playing. Add this to its queue instead."
    } else if !playback::can_start(state) {
        "Finish the current session or pending save before playing."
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
    back: Option<Control>,
    /// A save that was not confirmed stays in the open.
    save: Option<Control>,
    rates: bool,
}

/// Beside what plays, the first of these that the page has.
const SIDE: [&str; 5] =
    ["start", "play-next", "add-queue", "favorite", "radio"];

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
            "back" => placed.back = Some(control),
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
    // A line below what plays makes it wide. The row should still fit beside
    // the picture, so that no empty hero stands above it.
    let wide = begun || placed.lead.as_ref().is_some_and(|c| !c.enabled);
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
        "start" if word == "Resume track" => "Resume".into(),
        "playlists" if !detail.choices.is_empty() => "Add to playlist…".into(),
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
        "radio" => Icon::Radio,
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
        let message = s.click(control.action);
        let button = if lead {
            DetailAction::primary(id, word, message)
        } else {
            DetailAction::secondary(id, word, message)
        };
        match position(detail).filter(|_| resumes) {
            Some(ms) => button.with_subtitle(format!("From {}", clock(ms))),
            None => button,
        }
    };
    match icon {
        Some(icon) => button.with_icon(icon),
        None => button,
    }
}

fn actions(
    state: &State,
    s: &Surface,
    detail: &CatalogDetail,
    placed: &mut Placed,
) -> Vec<DetailAction> {
    let lead = placed.lead.take();
    let lead = lead.map(|control| button_of(state, s, control, detail, true));
    let side = std::mem::take(&mut placed.side);
    let side = side
        .into_iter()
        .map(|control| button_of(state, s, control, detail, false));
    let mut row: Vec<_> = lead.into_iter().chain(side).collect();
    let lines: Vec<_> = std::mem::take(&mut placed.more)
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
    let line = title.byline.as_deref().map(rows::Line::read);
    if !title.available {
        pills.push(DetailMetadataPill::playback_state(
            "Unavailable",
            DetailTone::Warning,
        ));
    }
    let year = detail.published_on.as_ref().and_then(|date| date.get(..4));
    pills.extend(year.map(|year| first(year.to_owned())));
    if let Some(track) = notes.and_then(|notes| notes.track) {
        let disc = notes.and_then(|notes| notes.disc);
        pills.push(first(match disc {
            Some(disc) => format!("Disc {disc}, track {track}"),
            None => format!("Track {track}"),
        }));
    }
    if let Some(length) = line.and_then(|line| line.length) {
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
        let words = match viewer.plays {
            0 => None,
            1 => Some(word.to_owned()),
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
    model.metadata = pills(detail);
    model.actions = actions(state, s, detail, placed);
    model.show_watch_menu(state.domains.ui.state.navigation.watch_menu());
    model
}

/// Where the title belongs, and what somebody thinks of it, on one line.
fn belongs(
    s: &Surface,
    kit: &Kit,
    detail: &CatalogDetail,
    rates: bool,
) -> Option<Element<'static, UiMessage>> {
    let owners = owners(detail).into_iter().enumerate();
    let mut all: Vec<Element<'static, UiMessage>> = owners
        .map(|(at, (word, icon, to))| {
            action(kit, word)
                .icon(icon)
                .id(format!("catalog-owner-{at}"))
                .on_press(s.click(Action::Inline(Input::Topic(to))))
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
        let mut art = detail.artwork.iter();
        let backdrop = art.find(|image| image.slot == "backdrop")?;
        s.covers.get(&backdrop.path)
    });
    let cover = title.cover_path.as_ref().and_then(|p| s.covers.get(p));
    let picture: Element<'static, UiMessage> = match wide.or(cover) {
        Some(handle) => image(handle.clone())
            .content_fit(ContentFit::Cover)
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
        None => Space::new().width(Length::Fill).height(Length::Fill).into(),
    };
    // A cover is small and square. Stretched over the window it only lends
    // its colours.
    let least = if wide.is_some() { 0.72 } else { 0.86 };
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
        let back = action(kit, "Back").on_press(s.click(Action::Back));
        let again = action(kit, "Try again")
            .on_press_maybe((!s.busy).then(|| s.click(Action::Refresh)));
        return page.action(back).action(again).into();
    };
    let video = detail
        .and_then(|detail| detail.media.as_ref())
        .is_some_and(|notes| notes.video);
    let plan = plan(state, shape(&title.kind, video));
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
    for control in placed.back.into_iter().chain(placed.save).chain(again) {
        head = head.push(control.view(state, s));
    }
    let mut body = column![head, stage::view_stage_hero(&model, &plan, sizes)]
        .spacing(plan.section_grid.gap)
        .width(Length::Fill)
        .max_width(plan.content_width);
    if let Some(detail) = detail {
        let notes = detail.media.as_ref();
        body = body.push(belongs(s, kit, detail, placed.rates));
        let synopsis = notes.and_then(|notes| notes.synopsis.as_ref());
        if let Some(words) = synopsis.filter(|w| !w.trim().is_empty()) {
            let section = DetailSection::Overview(DetailOverviewSection {
                title: "Synopsis".into(),
                body: words.clone(),
            });
            body = body.push(stage::view_stage_section(
                &section,
                &plan,
                sizes,
                &[],
            ));
        }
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
