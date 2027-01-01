//! The desktop grid and Home use the normal poster shader and native captions.
//! A catalog action belongs to a particular row, library and checked visit.
//! Never resolve a catalog UUID through the movie repository.
use super::*;
use crate::{
    domains::ui::{
        menu::{MenuButton, Unavailable},
        views::{
            grid::cards::{PosterCardLayout, poster_card},
            virtual_carousel::CarouselKey,
        },
        widgets::image_for::{ImageFor, initials},
    },
    infra::{
        constants::layout::calculations::ScaledLayout,
        shader_widgets::poster::{PosterInstanceKey, PosterOwner},
    },
};
use iced::{Element, widget::Space};

#[derive(Clone, Copy)]
pub(super) enum Source {
    Browse(Visit, usize),
    Shelf(Uuid, usize, usize),
}

/// Resolve the poster action against a fresh detail, with the same
/// authorization and current item facts used by the detail toolbar.
#[derive(Clone, Copy)]
pub enum Shortcut {
    Watch,
    Ordered,
    Collection,
    Playlist,
}

impl Shortcut {
    pub(super) fn saving(state: &State, title: &CatalogTitle) -> Option<Self> {
        let s = active(state)?;
        let lib = s.folders.iter().find(|l| {
            l.id == title.target.library && l.enabled && !l.is_private
        })?;
        if !title.available {
            return None;
        }
        if play_order_ui::offered(state)
            && matches!(
                (lib.family.as_str(), title.kind.as_str()),
                (
                    "mixed_video",
                    "film.movie" | "tv.series" | "tv.season" | "tv.episode"
                ) | (
                    "music",
                    "music.recording" | "music.release" | "music.artist"
                )
            )
        {
            return Some(Self::Ordered);
        }
        match (lib.family.as_str(), title.kind.as_str()) {
            ("mixed_video", "film.movie" | "tv.series") => {
                Some(Self::Collection)
            }
            ("mixed_video", "tv.episode" | "tv.season")
            | ("music", "music.recording" | "music.release" | "music.artist") => {
                Some(Self::Playlist)
            }
            _ => None,
        }
    }

    pub(super) fn action(self, s: &Surface) -> Option<Action> {
        let d = s.detail.as_ref()?;
        if !d.summary.available || !s.browser.enabled {
            return None;
        }
        match self {
            Self::Watch => watch::action_for(s).map(|(_, action)| action),
            Self::Ordered if s.is_collection() => Some(Action::SaveCollection),
            Self::Collection
                if s.local_video()
                    && d.collection_video.is_some()
                    && matches!(
                        d.summary.kind.as_str(),
                        "film.movie" | "tv.series"
                    ) =>
            {
                Some(Action::SaveCollection)
            }
            Self::Playlist if playlists::group::label(s).is_some() => {
                Some(Action::Lists(ListInput::Group))
            }
            Self::Playlist
                if s.is_collection()
                    && !d.choices.is_empty()
                    && matches!(
                        d.summary.kind.as_str(),
                        "music.recording" | "tv.episode"
                    ) =>
            {
                Some(Action::Lists(ListInput::Index))
            }
            _ => None,
        }
    }
}

impl Source {
    fn shortcut(
        self,
        state: &State,
        title: &CatalogTitle,
        button: MenuButton,
    ) -> Option<UiMessage> {
        let action = match button {
            MenuButton::Watched
                if title.available
                    && active(state).is_some_and(|s| {
                        s.session().is_some_and(|session| {
                            session.can_mark_video(&s.grant, title)
                        })
                    }) =>
            {
                Shortcut::Watch
            }
            MenuButton::Save => Shortcut::saving(state, title)?,
            _ => return None,
        };
        let command = match self {
            Self::Browse(visit, _) => Message::Click(
                visit,
                Action::Shortcut(title.target.item.clone(), action),
            ),
            Self::Shelf(id, row, slot) => {
                Message::Feed(id, feed::Event::Shortcut(row, slot, action))
            }
        };
        Some(UiMessage::Catalog(command))
    }
}

impl Source {
    fn message(self, title: &CatalogTitle, play: bool) -> UiMessage {
        let command = match self {
            Self::Browse(visit, _) => {
                let item = title.target.item.clone();
                Message::Click(
                    visit,
                    if play {
                        Action::PlayTitle(item)
                    } else {
                        Action::Detail(item)
                    },
                )
            }
            Self::Shelf(id, row, item) => Message::Feed(
                id,
                if play {
                    feed::Event::Play(row, item)
                } else {
                    feed::Event::Open(row, item)
                },
            ),
        };
        UiMessage::Catalog(command)
    }

    fn occurrence(self, title: &CatalogTitle) -> Option<PosterInstanceKey> {
        let item = Uuid::parse_str(&title.target.item).ok()?;
        let lib = &title.target.library;
        let identity = match self {
            Self::Browse(Visit(visit, serial), index) => {
                format!("catalog-{visit}-{serial}-{lib}-{index}")
            }
            Self::Shelf(id, row, index) => {
                format!("catalog-shelf-{id}-{row}-{lib}-{index}")
            }
        };
        Some(
            PosterInstanceKey::new(item, None)
                .with_owner(PosterOwner::Catalog)
                .with_item_identity(Some(identity)),
        )
    }
}

pub(super) fn playable(state: &State, title: &CatalogTitle) -> bool {
    if active(state).is_some_and(|s| s.profile_library(&title.target.library))
        && (!matches!(title.kind.as_str(), "film.movie" | "tv.episode")
            || !viewing::ready(state))
    {
        return false;
    }
    title.available
        && playback::title_ready(state, title)
        && playback::can_select(state)
        && matches!(
            title.kind.as_str(),
            "music.release"
                | "music.artist"
                | "music.recording"
                | "tv.episode"
                | "tv.series"
                | "tv.season"
                | "film.movie"
        )
}

pub(super) fn metadata(title: &CatalogTitle) -> String {
    if !title.available {
        return "Unavailable".into();
    }
    if let Some(byline) = title.byline.as_ref().filter(|s| !s.trim().is_empty())
    {
        return byline.clone();
    }
    view::kind(&title.kind).into()
}

fn caption(title: &CatalogTitle, entry: Option<&CatalogCard>) -> String {
    if title.kind == "music.artist" && title.available {
        let byline = title.byline.as_deref().map(str::trim).filter(|line| {
            !line.is_empty() && *line != title.title && *line != "Artist"
        });
        return match (entry.is_some_and(|v| v.favorite), byline) {
            (true, Some(line)) => format!("♥  {line}"),
            (true, None) => "♥".into(),
            (false, line) => line.unwrap_or_default().into(),
        };
    }
    let Some(entry) = entry.filter(|_| title.available) else {
        return metadata(title);
    };
    let mut fields = Vec::new();
    match title.kind.as_str() {
        "music.release" | "music.recording" => {
            fields.extend(entry.artist.iter().cloned());
            fields.extend(entry.year.map(|v| v.to_string()));
        }
        "tv.episode" => {
            fields.extend(entry.series.iter().cloned());
            if let Some(n) = &entry.episode {
                fields.push(
                    entry.season.map_or_else(
                        || format!("E{n}"),
                        |s| format!("S{s} E{n}"),
                    ),
                );
            }
        }
        "tv.series" | "film.movie" => {
            fields.push(view::kind(&title.kind).into());
            fields.extend(entry.year.map(|v| v.to_string()));
        }
        _ => {}
    }
    if fields.is_empty() {
        fields.push(metadata(title));
    }
    if entry.finished && !title.kind.starts_with("music.") {
        fields.push("Watched".into());
    }
    let facts = fields.join(" · ");
    if entry.favorite {
        format!("♥  {facts}")
    } else {
        facts
    }
}

pub(super) fn layout(state: &State, square: bool) -> ScaledLayout {
    let mut layout = state.domains.ui.state.scaled_layout;
    if square {
        let delta = layout.poster_height - layout.poster_width;
        layout.poster_height = layout.poster_width;
        layout.row_height -= delta;
        layout.poster_total_height -= delta;
        layout.container_height -= delta;
    }
    layout
}

pub(super) fn card<'a>(
    state: &'a State,
    source: Source,
    title: &CatalogTitle,
    handle: Option<&image::Handle>,
    pictures: &artwork::Loader,
    mut grid: ScaledLayout,
    carousel: Option<CarouselKey>,
) -> Element<'a, UiMessage> {
    let Some(mut instance) = source.occurrence(title) else {
        return Space::new().into();
    };
    if carousel.is_some() {
        grid.container_width = grid.poster_width;
        grid.v_animation_padding = 4. * grid.scale;
        instance.carousel_key = carousel;
    }
    let info = match source {
        Source::Browse(_, index) => state
            .catalog
            .surface
            .as_ref()
            .and_then(|s| s.at(index))
            .and_then(|(_, info)| info),
        Source::Shelf(id, row, index) => feed::current(state)
            .filter(|(owner, _)| *owner == id)
            .and_then(|(_, rows)| rows.get(row))
            .and_then(|items| items.cards.get(index)),
    };
    let open = source.message(title, false);
    let play = playable(state, title).then(|| source.message(title, true));
    let unavailable = Unavailable::from_commands(&[
        play.clone(),
        Some(open.clone()),
        source.shortcut(state, title, MenuButton::Watched),
        source.shortcut(state, title, MenuButton::Save),
        None,
    ]);
    let hover =
        state.domains.ui.state.hovered_media_id.as_ref() == Some(&instance);
    if title.kind == "music.artist" {
        grid.corner_radius = grid.poster_width.min(grid.poster_height) / 2.;
    }
    let mut art = ImageFor::for_instance(instance)
        .display_size(grid.poster_width, grid.poster_height)
        .scoped_image(handle, pictures.pending(title))
        .radius(grid.corner_radius)
        .is_hovered(hover)
        .on_click(open.clone())
        .unavailable(unavailable);
    if title.kind.starts_with("music.") && title.kind != "music.folder" {
        art = art.placeholder_text(initials(&title.title));
    } else {
        art = art.placeholder(match title.kind.as_str() {
            "music.folder" => lucide_icons::Icon::Folder,
            "film.movie" => lucide_icons::Icon::Film,
            _ => lucide_icons::Icon::Tv,
        });
    }
    if let Some(play) = play {
        art = art.on_play(play);
    }
    if let Some(entry) = info
        && title.kind != "music.artist"
        && (!entry.finished || !title.kind.starts_with("music."))
        && let Some((ms, duration)) = entry.position_ms.zip(entry.duration_ms)
        && ms > 0
        && duration > 0
    {
        art = art.progress(ms as f32 / duration as f32);
    }
    let chosen = matches!(source,Source::Shelf(_,_,slot)
        if super::search::selected(state).is_some_and(|t|t.cursor==Some(slot)));
    poster_card(
        state,
        None,
        PosterCardLayout {
            geometry: grid,
            caption: true,
            chosen,
        },
        art,
        open,
        || (title.title.clone(), caption(title, info)),
    )
}

pub(crate) fn poster_message(
    state: &State,
    key: &PosterInstanceKey,
    button: MenuButton,
) -> Option<UiMessage> {
    if state.interface_mode.is_tenfoot() || key.owner != PosterOwner::Catalog {
        return None;
    }
    let resolve = |source: Source, title: &CatalogTitle| {
        let occurrence = source.occurrence(title)?;
        if occurrence.item_identity != key.item_identity
            || occurrence.media_id != key.media_id
        {
            return None;
        }
        match button {
            MenuButton::Details => Some(source.message(title, false)),
            MenuButton::Play if playable(state, title) => {
                Some(source.message(title, true))
            }
            _ => source.shortcut(state, title, button),
        }
    };
    if visible(state) {
        let s = active(state)?;
        if (s.mode != ViewMode::Posters
            && !s.selected().is_some_and(|f| f.family == "music"))
            || s.lists.visible
            || s.refining
            || s.transfer.visible
            || s.room_controls
            || s.detail.is_some()
        {
            return None;
        }
        let visit = s.token();
        return s
            .browse_range()
            .find_map(|i| resolve(Source::Browse(visit, i), s.at(i)?.0));
    }
    let (id, rows) = feed::current(state)?;
    let selected = search::selected(state).and_then(|tabs| tabs.row(state));
    let searching = state.catalog.feed.query.is_some();
    rows.iter().enumerate().find_map(|(r, shelf)| {
        if searching && selected != Some(r) {
            return None;
        }
        shelf
            .titles
            .iter()
            .enumerate()
            .find_map(|(i, t)| resolve(Source::Shelf(id, r, i), t))
    })
}
