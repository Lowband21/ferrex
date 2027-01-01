//! What a ten-foot details page shows, read from the repository and the watch
//! caches once per message or frame. Which controls there are, whether they can
//! be used and what they are called come from `ferrex_presentation`; this file
//! only names the media and messages behind them.

use super::view::Metrics;
use crate::{
    common::messages::DomainMessage,
    domains::{
        library::series::{self, SeriesStatus},
        media::selectors,
        ui::{
            messages::UiMessage,
            playback_ui::{
                PlaybackMessage, plays_from, start::resume_policy, trailers,
            },
            shell_ui::UiShellMessage,
            types::ViewState,
            views::detail::page::{self, DetailSite, PersonalWatch, Targets},
        },
    },
    state::State,
};
use ferrex_core::{
    api::types::trailers::Trailer,
    player_prelude::{
        EpisodeID, EpisodeReference, Media, MediaID, MediaIDLike, MovieLike,
        SeasonID, SeriesID, SeriesLike,
    },
};
use ferrex_presentation::{
    Availability,
    couch_detail::{self, CouchRowFact},
    detail_page::{
        self, DetailActionKind, DetailEffect, DetailFacts, DetailKind,
        DetailPageView, EpisodeProgress, PlaySubject, PlaybackFacts, SaveFacts,
        SectionKind,
    },
    play_intent::{
        self, EpisodeWatch, MediaKey, ProgressFact, StartChoice, StartRequest,
    },
    watch_bar::{
        self, BarControl, BarIcon, BarPlace, BarRoom, BarScope, BarSlot,
        BarWidths, WatchBar,
    },
};
use lucide_icons::Icon;
use uuid::Uuid;

/// The title's own artwork.
#[derive(Debug, Clone, Copy)]
pub(super) enum Art {
    Poster {
        media: Uuid,
        iid: Option<Uuid>,
        icon: Icon,
    },
    Still {
        media: Uuid,
        iid: Option<Uuid>,
    },
    None,
}

/// What a control is to the bar that every client shares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Shared(BarControl),
    // The local Story alternative shares the primary controller action
    // but has no separate cross-platform watch-bar control.
    CatchUp,
    Finder,
    Trailer,
}

/// One control, and what pressing it does.
#[derive(Debug, Clone)]
pub(super) struct Control {
    kind: Kind,
    pub(super) label: String,
    /// Why it cannot be used.
    pub(super) reason: Option<String>,
    pub(super) press: Option<DomainMessage>,
    /// Several of its kind. Pressing it lists them in a panel.
    pub(super) list: Vec<Control>,
    /// The Rust action it shows, stepped as Activate when pressed (I2).
    pub(super) source: Option<(DetailSite, DetailActionKind)>,
}

impl Control {
    fn host(
        control: BarControl,
        label: impl Into<String>,
        press: Option<DomainMessage>,
        reason: Option<String>,
    ) -> Self {
        Self {
            kind: Kind::Shared(control),
            label: label.into(),
            reason,
            press,
            list: Vec::new(),
            source: None,
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.press.is_some() || !self.list.is_empty()
    }

    fn catch_up(&self) -> bool {
        matches!(self.kind, Kind::CatchUp | Kind::Finder)
    }

    /// Its sign. The shared bar has none for what only this app offers.
    pub(super) fn icon(&self, shared: BarIcon) -> Icon {
        match self.kind {
            Kind::Shared(_) => page::bar_icon(shared),
            Kind::CatchUp => Icon::History,
            Kind::Finder => Icon::Film,
            Kind::Trailer => Icon::Clapperboard,
        }
    }
}

/// A page's or a season's controls, where the shared bar places them.
#[derive(Debug, Clone, Default)]
pub(super) struct Bar {
    controls: Vec<Control>,
    placed: WatchBar,
}

impl Bar {
    fn new(controls: Vec<Control>, scope: BarScope) -> Self {
        // What the shared bar does not know goes last and is placed here.
        let (mut controls, own): (Vec<_>, Vec<_>) = controls
            .into_iter()
            .partition(|control| matches!(control.kind, Kind::Shared(_)));
        let kinds = controls
            .iter()
            .filter_map(|control| match control.kind {
                Kind::Shared(kind) => Some(kind),
                _ => None,
            })
            .collect::<Vec<_>>();
        let mut placed = watch_bar::watch_bar(&kinds, scope, BarRoom::Wide);
        for control in own {
            let index = controls.len();
            if control.catch_up() {
                placed.more.insert(0, page::catch_up_slot(index));
            } else {
                placed.inline.insert(0, page::trailer_slot(index));
            }
            controls.push(control);
        }
        Self { placed, controls }
    }

    fn of(&self, slot: &BarSlot) -> &Control {
        &self.controls[slot.index as usize]
    }

    /// Leaves behind `⋯` whatever a row `width` wide has no room for.
    fn fit(&mut self, metrics: &Metrics, width: f32) {
        if let (Some(primary), Some(story)) =
            (&self.placed.primary, self.placed.more.first())
            && self.of(story).catch_up()
            && metrics.control_width(primary.place, self.name(primary))
                + metrics.control_width(story.place, self.name(story))
                + metrics.more_width()
                + 2.0 * metrics.bar_gap()
                <= width
        {
            self.placed.inline.insert(0, self.placed.more.remove(0));
        }
        let mut widths = BarWidths {
            controls: vec![0.0; self.controls.len()],
            more: metrics.more_width().into(),
            gap: metrics.bar_gap().into(),
            row: width.into(),
        };
        for slot in self.placed.primary.iter().chain(&self.placed.inline) {
            widths.controls[slot.index as usize] =
                metrics.control_width(slot.place, self.name(slot)).into();
        }
        self.placed = std::mem::take(&mut self.placed).fit(&widths);
    }

    /// What `slot` says in the row; its control's own label is the full name.
    pub(super) fn name<'a>(&'a self, slot: &'a BarSlot) -> &'a str {
        slot.short
            .as_ref()
            .map_or(&self.of(slot).label, |short| &short.en)
    }

    /// The row's places, `⋯` last when anything waits behind it.
    pub(super) fn row(&self) -> Vec<BarPlace> {
        self.placed.row()
    }

    /// The control drawn at `place` in the row.
    pub(super) fn at(&self, place: BarPlace) -> Option<(&BarSlot, &Control)> {
        self.placed
            .primary
            .iter()
            .chain(&self.placed.inline)
            .find(|slot| slot.place == place)
            .map(|slot| (slot, self.of(slot)))
    }

    /// What waits behind `⋯`, with a list's entries one by one.
    pub(super) fn more(&self) -> Vec<(BarIcon, &Control)> {
        self.placed
            .more
            .iter()
            .flat_map(|slot| {
                let control = self.of(slot);
                let entries = if control.list.is_empty() {
                    std::slice::from_ref(control)
                } else {
                    &control.list
                };
                entries.iter().map(|entry| (slot.icon, entry))
            })
            .collect()
    }

    /// The trailers, where the row has one control for several.
    pub(super) fn trailers(&self) -> Vec<(BarIcon, &Control)> {
        self.controls
            .iter()
            .flat_map(|control| &control.list)
            .map(|trailer| (BarIcon::Play, trailer))
            .collect()
    }

    /// Every control in order, for a panel that has no row of its own.
    pub(super) fn all(&self) -> Vec<(BarIcon, &Control)> {
        self.placed
            .list()
            .into_iter()
            .map(|slot| (slot.icon, &self.controls[slot.index as usize]))
            .collect()
    }

    fn retries(&self) -> impl Iterator<Item = &Control> {
        self.placed.retries.iter().map(|slot| self.of(slot))
    }
}

/// Something that failed, with what can be done about it.
#[derive(Debug, Clone)]
pub(super) struct Notice {
    pub(super) title: &'static str,
    pub(super) message: Option<String>,
    pub(super) retry: Option<Control>,
    pub(super) failed_action: bool,
}

#[derive(Debug, Clone)]
pub(super) struct SeasonTab {
    pub(super) id: SeasonID,
    pub(super) label: String,
    pub(super) watched: u32,
    pub(super) total: u32,
}

/// The seasons as tabs, and the shown one's own controls.
#[derive(Debug, Clone)]
pub(super) struct Seasons {
    pub(super) series: SeriesID,
    pub(super) tabs: Vec<SeasonTab>,
    pub(super) shown: Option<usize>,
    pub(super) bar: Bar,
}

#[derive(Debug, Clone)]
pub(super) struct EpisodeCard {
    pub(super) id: EpisodeID,
    pub(super) still: Option<Uuid>,
    /// Its number and name; the season is already named beside it.
    pub(super) title: String,
    pub(super) minutes: Option<u32>,
    pub(super) badge: Option<String>,
    /// The share played; one when it counts as watched.
    pub(super) progress: f32,
    pub(super) synopsis: String,
}

#[derive(Debug, Clone)]
pub(super) struct PersonCard {
    pub(super) tmdb: u64,
    pub(super) key: String,
    pub(super) media: Uuid,
    pub(super) image: Option<Uuid>,
    pub(super) name: String,
    pub(super) role: String,
}

#[derive(Debug, Clone)]
pub(super) enum Cards {
    Episodes(Vec<EpisodeCard>),
    People(Vec<PersonCard>),
    Films(Box<crate::domains::ui::connections::credits::Row>),
}

#[derive(Debug, Clone)]
pub(super) struct Rail {
    pub(super) kind: SectionKind,
    /// Its heading; none where the season tabs already name it.
    pub(super) title: Option<String>,
    pub(super) selected: Option<usize>,
    /// What it lists, where that changes under it.
    subject: Option<MediaKey>,
    pub(super) cards: Cards,
}

impl Rail {
    pub(super) fn films(
        credit: &crate::domains::ui::connections::credits::Row,
    ) -> Self {
        Self {
            kind: SectionKind::Recommendations,
            title: None,
            selected: Some(credit.tv_index(0)),
            subject: Some(MediaKey(credit.ticket)),
            cards: Cards::Films(Box::new(credit.clone())),
        }
    }

    pub(super) fn len(&self) -> usize {
        match &self.cards {
            Cards::Episodes(cards) => cards.len(),
            Cards::People(cards) => cards.len(),
            Cards::Films(row) => row.len() + row.offset(),
        }
    }

    /// A selected person's About button is part of the focus order,
    /// but stays in the heading while the films scroll past it.
    pub(super) fn pinned(&self) -> usize {
        match &self.cards {
            Cards::Films(row) => row.offset(),
            _ => 0,
        }
    }

    pub(super) fn episode(&self, index: usize) -> Option<&EpisodeCard> {
        match &self.cards {
            Cards::Episodes(cards) => cards.get(index),
            Cards::People(_) | Cards::Films(_) => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct Page {
    pub(super) media: Option<MediaID>,
    /// What an episode or a season belongs to.
    pub(super) parent: Option<String>,
    pub(super) title: String,
    pub(super) meta: Vec<String>,
    /// Which source plays it, and whether nothing comes from there.
    pub(super) source: Option<(String, bool)>,
    pub(super) overview: Option<String>,
    pub(super) art: Art,
    pub(super) bar: Bar,
    /// How far the resumable item got.
    pub(super) progress: Option<f32>,
    /// Where playback stands, under the bar.
    pub(super) status: Option<String>,
    pub(super) notices: Vec<Notice>,
    pub(super) seasons: Option<Seasons>,
    pub(super) rails: Vec<Rail>,
    pub(super) facts: Vec<(String, String)>,
}

#[cfg(test)]
thread_local! {
    /// How often this thread read a page.
    pub(super) static READS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

impl Page {
    pub(super) fn read(state: &State) -> Self {
        #[cfg(test)]
        READS.set(READS.get() + 1);
        let page = match state.domains.ui.state.view {
            ViewState::MovieDetail { movie_id } => {
                Self::movie(state, MediaID::Movie(movie_id))
            }
            ViewState::SeriesDetail { series_id } => {
                Self::series(state, series_id)
            }
            ViewState::SeasonDetail {
                series_id,
                season_id,
            } => Self::season(state, series_id, season_id),
            ViewState::EpisodeDetail { episode_id } => {
                Self::episode(state, episode_id)
            }
            _ => None,
        };
        let mut page = page.unwrap_or_else(|| Self::absent(state));
        page.source = page
            .media
            .and_then(|media| plays_from::words(state, media))
            .map(|(words, is_away)| (words.to_owned(), is_away));
        let metrics = Metrics::new(state);
        page.bar.fit(&metrics, metrics.hero(&page.art).words);
        if page.media.is_some()
            && let Some(credit) =
                crate::domains::ui::connections::credits::row(state)
                    .filter(|r| r.visible())
        {
            let at = if let Some((kind, index)) = credit.position() {
                let Some(at)=page.rails.iter().position(|rail|rail.kind==kind
                    && matches!(&rail.cards,Cards::People(people) if people.get(index).is_some_and(|p|credit.chosen_at(p.tmdb,kind,index)))) else {
                    return page
                };
                page.rails[at].selected = Some(index);
                at + 1
            } else {
                page.rails
                    .iter()
                    .position(|rail| matches!(rail.cards, Cards::People(_)))
                    .unwrap_or(page.rails.len())
            };
            page.rails.insert(at, Rail::films(credit));
        }
        page
    }

    /// The rows this page draws, for the shared controller.
    pub(super) fn rows(&self, about_pages: u32) -> Vec<CouchRowFact> {
        let mut rows = vec![CouchRowFact::Bar {
            controls: self.bar.row(),
        }];
        if let Some(seasons) = &self.seasons {
            rows.push(CouchRowFact::Section {
                kind: SectionKind::Seasons,
                count: seasons.tabs.len() as u32,
                selected: seasons.shown.map(|index| index as u32),
                subject: None,
            });
        }
        rows.extend(self.rails.iter().map(|rail| CouchRowFact::Section {
            kind: rail.kind,
            count: rail.len() as u32,
            selected: rail.selected.map(|index| index as u32),
            subject: rail.subject,
        }));
        rows.push(CouchRowFact::About {
            pages: if self.has_about() { about_pages } else { 0 },
        });
        rows
    }

    pub(super) fn has_about(&self) -> bool {
        self.overview.is_some() || !self.facts.is_empty()
    }

    pub(super) fn retries(&self) -> impl Iterator<Item = &Control> {
        self.notices
            .iter()
            .filter_map(|notice| notice.retry.as_ref())
    }

    pub(super) fn rail(&self, kind: SectionKind) -> Option<&Rail> {
        self.rails.iter().find(|rail| rail.kind == kind)
    }

    /// The page of a title that this device does not hold, or not yet.
    fn absent(state: &State) -> Self {
        let series = match state.domains.ui.state.view {
            ViewState::SeriesDetail { series_id }
            | ViewState::SeasonDetail { series_id, .. } => {
                series::status(state, series_id)
            }
            ViewState::EpisodeDetail { episode_id } => {
                series::status_of_episode(state, episode_id)
            }
            // A film has no series to wait for.
            _ => SeriesStatus::Loaded,
        };
        match series {
            SeriesStatus::Loading | SeriesStatus::NotLoaded => Self {
                status: None,
                ..Self::unavailable("Loading the series…")
            },
            SeriesStatus::Loaded | SeriesStatus::Failed => {
                Self::unavailable("Details unavailable")
            }
        }
    }

    fn unavailable(title: &str) -> Self {
        Self {
            media: None,
            parent: None,
            title: title.into(),
            meta: Vec::new(),
            source: None,
            overview: None,
            art: Art::None,
            bar: Bar::default(),
            progress: None,
            status: Some("This title isn’t in the library right now.".into()),
            notices: Vec::new(),
            seasons: None,
            rails: Vec::new(),
            facts: Vec::new(),
        }
    }

    fn movie(state: &State, media: MediaID) -> Option<Self> {
        let Ok(Media::Movie(movie)) =
            state.domains.ui.state.repo_accessor.get(&media)
        else {
            return None;
        };
        let details = &movie.details;
        let minutes = details.runtime.or_else(|| {
            let seconds = movie.file.media_file_metadata.as_ref()?.duration?;
            Some((seconds / 60.0).round().max(0.0) as u32)
        });
        let genres =
            names(details.genres.iter().map(|genre| genre.name.as_str()));
        let mut facts = Facts::default();
        facts.push("Tagline", details.tagline.as_deref());
        facts.push("Release date", details.release_date.as_deref());
        facts.push("Genres", Some(&genres));
        facts.push(
            "Director",
            Some(&names(
                details
                    .crew
                    .iter()
                    .filter(|crew| crew.job == "Director")
                    .map(|crew| crew.name.as_str()),
            )),
        );
        facts.push(
            "Production",
            Some(&names(
                details
                    .production_companies
                    .iter()
                    .map(|company| company.name.as_str()),
            )),
        );
        facts.push("Status", details.status.as_deref());
        facts.viewings(state, media);
        facts.technical(&movie.file);
        let mut page = Self::item(
            state,
            media,
            DetailKind::Movie,
            page::progress(state, media),
        );
        page.title = movie.title().to_string();
        page.meta = [
            movie.release_year().map(|year| year.to_string()),
            minutes.map(length),
            details.content_rating.clone(),
            details.vote_average.map(|rating| format!("★ {rating:.1}")),
        ]
        .into_iter()
        .flatten()
        .chain(details.genres.iter().take(2).map(|g| g.name.clone()))
        .collect();
        page.overview = text(details.overview.as_deref());
        page.art = Art::Poster {
            media: media.to_uuid(),
            iid: details.primary_poster_iid,
            icon: Icon::Film,
        };
        page.rails = credits(&details.cast, &[], &details.crew);
        page.facts = facts.0;
        Some(page)
    }

    fn episode(state: &State, id: EpisodeID) -> Option<Self> {
        let accessor = &state.domains.ui.state.repo_accessor;
        let media = MediaID::Episode(id);
        let Ok(Media::Episode(episode)) = accessor.get(&media) else {
            return None;
        };
        let details = &episode.details;
        let (season, number) = coordinates(&episode);
        let parents =
            detail_page::parent_actions(&detail_page::DetailParents {
                series: MediaKey(episode.series_id.to_uuid()),
                series_title: series_title(state, episode.series_id)
                    .unwrap_or_else(|| "Series".into()),
                season: MediaKey(episode.season_id.to_uuid()),
                season_number: season,
                episode: Some(MediaKey(id.to_uuid())),
            });
        let mut page = Self::item(
            state,
            media,
            DetailKind::Episode,
            page::progress(state, media),
        );
        // Both parents open the series at this season, so the season's says it
        // all.
        if let Some(parent) = parents.into_iter().next_back() {
            page.add(Control::host(
                BarControl::OpenSeason,
                parent.label.en,
                Some(
                    UiMessage::from(UiShellMessage::ViewSeason(
                        episode.series_id,
                        episode.season_id,
                    ))
                    .into(),
                ),
                None,
            ));
        }
        let mut siblings = accessor
            .get_season_episodes(&episode.season_id)
            .unwrap_or_default();
        siblings.sort_by_key(|episode| episode.episode_number.value());
        page.parent = Some(
            [
                series_title(state, episode.series_id),
                Some(format!("S{season} E{number}")),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" • "),
        );
        page.title = if details.name.is_empty() {
            format!("Episode {number}")
        } else {
            details.name.clone()
        };
        page.meta = [
            year(details.air_date.as_deref()),
            details.runtime.map(length),
            details.vote_average.map(|rating| format!("★ {rating:.1}")),
        ]
        .into_iter()
        .flatten()
        .collect();
        page.overview = text(details.overview.as_deref());
        page.art = Art::Still {
            media: id.to_uuid(),
            iid: details.primary_still_iid,
        };
        page.rails.push(Rail {
            kind: SectionKind::SiblingEpisodes,
            title: Some(format!(
                "More from {}",
                detail_page::season_label(season)
            )),
            selected: siblings.iter().position(|sibling| sibling.id == id),
            subject: None,
            cards: Cards::Episodes(
                siblings.iter().map(|e| episode_card(state, e)).collect(),
            ),
        });
        page.rails.extend(credits(
            &details.cast,
            &details.guest_stars,
            &details.crew,
        ));
        let mut facts = Facts::default();
        facts.push("Air date", details.air_date.as_deref());
        facts.push("Production code", details.production_code.as_deref());
        facts.viewings(state, media);
        facts.technical(&episode.file);
        page.facts = facts.0;
        Some(page)
    }

    /// The part a movie's and an episode's page share: their own playback and
    /// global watch record.
    fn item(
        state: &State,
        media: MediaID,
        kind: DetailKind,
        progress: ProgressFact,
    ) -> Self {
        let watch = page::personal_watch(state, media);
        let targets = Targets {
            item: Some(media),
            save: Some(media),
            watch: Some(media),
            ..Default::default()
        };
        let (mut controls, view) = controls(
            state,
            DetailSite::TenFoot,
            kind,
            PlaybackFacts::Item {
                progress,
                playable: true,
            },
            // Saving keeps a title; an episode belongs to its series.
            kind == DetailKind::Movie,
            &targets,
            watch.as_ref(),
        );
        if let MediaID::Episode(id) = media {
            name_episode(state, &mut controls, Some(id));
        }
        controls.push(Control::host(
            BarControl::PlayOn,
            "Play on…",
            Some(DomainMessage::Remote(crate::remote::Message::PlayOn {
                item: ferrex_remote_core::wire::Item {
                    id: media.to_uuid(),
                    kind: ferrex_remote_core::wire::Kind::Video,
                },
                from: page::start_elsewhere(state, media),
            })),
            None,
        ));
        controls.extend(trailer(state, media));
        let mut page = Self::unavailable("");
        page.media = Some(media);
        page.progress = played(state, &progress);
        page.status = match view.item_note.map(|note| note.watch) {
            Some(EpisodeWatch::Completed) => Some("Watched".into()),
            _ => time_left(state, &progress),
        };
        page.set_bar(controls, BarScope::Title);
        page.notices.extend(refused(state, media));
        page
    }

    fn series(state: &State, id: SeriesID) -> Option<Self> {
        let accessor = &state.domains.ui.state.repo_accessor;
        let media = MediaID::Series(id);
        let Ok(Media::Series(series)) = accessor.get(&media) else {
            return None;
        };
        let details = &series.details;
        let walk = Walk::read(state, id);
        // `episodes` is in the selectors' canonical order, so choose from it
        // instead of walking every season again.
        let next =
            selectors::select_next_episode_from_ordered(state, &walk.episodes);
        let first = walk
            .episodes
            .iter()
            .find(|episode| episode.season_number.value() != 0)
            .map(|episode| episode.id);
        let shown = crate::domains::ui::shell_ui::navigation::selected_season(
            state, id,
        );
        let watch = page::series_watch(state, id);
        let targets = Targets {
            next: next.map(MediaID::Episode),
            first: first.map(MediaID::Episode),
            series: Some(id),
            save: Some(media),
            watch: Some(media),
            ..Default::default()
        };
        let (mut controls, _) = controls(
            state,
            DetailSite::TenFoot,
            DetailKind::Series,
            episodes_playback(state, next, first, false),
            true,
            &targets,
            watch.as_ref(),
        );
        name_episode(state, &mut controls, next);
        controls.extend(follow(state, id));
        controls.extend(trailer(state, media));

        let genres =
            names(details.genres.iter().map(|genre| genre.name.as_str()));
        let mut facts = Facts::default();
        facts.push("Tagline", details.tagline.as_deref());
        facts.push("Genres", Some(&genres));
        facts.push("First aired", details.first_air_date.as_deref());
        facts.push("Last aired", details.last_air_date.as_deref());
        facts.push(
            "Networks",
            Some(&names(details.networks.iter().map(|n| n.name.as_str()))),
        );
        facts.push(
            "Production",
            Some(&names(
                details
                    .production_companies
                    .iter()
                    .map(|company| company.name.as_str()),
            )),
        );
        facts.push("Status", details.status.as_deref());

        let mut page = Self::unavailable("");
        page.media = Some(media);
        page.title = series.title().to_string();
        page.meta = [
            year(details.first_air_date.as_deref()),
            Some(counted(walk.regular_seasons(), "season")),
            Some(counted(walk.regular_episodes(), "episode")),
            details.content_rating.clone(),
            details.vote_average.map(|rating| format!("★ {rating:.1}")),
        ]
        .into_iter()
        .flatten()
        .chain(details.genres.iter().take(2).map(|g| g.name.clone()))
        .collect();
        page.overview = text(details.overview.as_deref());
        page.art = Art::Poster {
            media: id.to_uuid(),
            iid: details.primary_poster_iid,
            icon: Icon::Tv,
        };
        page.progress = next.and_then(|id| {
            played(state, &page::progress(state, MediaID::Episode(id)))
        });
        page.status = Some(
            next.and_then(|id| {
                walk.episodes.iter().find(|episode| episode.id == id)
            })
            .map(|episode| episode.details.name.clone())
            .filter(|name| !name.is_empty())
            .into_iter()
            .chain(next.and_then(|id| {
                time_left(state, &page::progress(state, MediaID::Episode(id)))
            }))
            .chain(walk.watched(state))
            .collect::<Vec<_>>()
            .join("  ·  "),
        )
        .filter(|status| !status.is_empty());
        page.set_bar(controls, BarScope::Episodes);
        if walk.failed {
            match series::status(state, id) {
                SeriesStatus::Loading | SeriesStatus::NotLoaded => {
                    page.status = Some("Loading episodes…".into());
                }
                SeriesStatus::Loaded | SeriesStatus::Failed => {
                    page.notices.push(Notice {
                        title: "Some episodes can’t be read right now.",
                        message: None,
                        retry: None,
                        failed_action: false,
                    });
                }
            }
        }
        page.seasons = (!walk.seasons.is_empty())
            .then(|| seasons(state, id, &walk, shown));
        let selected = ferrex_presentation::navigation::series_selection(
            &state.domains.ui.state.navigation.view().top,
        )
        .and_then(|selection| selection.episode)
        .or(next.map(|id| MediaKey(id.to_uuid())));
        let episodes = walk
            .episodes
            .iter()
            .filter(|episode| shown.is_none_or(|id| episode.season_id == id))
            .collect::<Vec<_>>();
        if !episodes.is_empty() {
            page.rails.push(Rail {
                kind: SectionKind::Episodes,
                title: page.seasons.is_none().then(|| "Episodes".into()),
                selected: episodes.iter().position(|episode| {
                    selected == Some(MediaKey(episode.id.to_uuid()))
                }),
                subject: shown.map(|id| MediaKey(id.to_uuid())),
                cards: Cards::Episodes(
                    episodes.iter().map(|e| episode_card(state, e)).collect(),
                ),
            });
        }
        page.rails
            .extend(credits(&details.cast, &[], &details.crew));
        page.facts = facts.0;
        Some(page)
    }

    /// A season on its own page: the series' page shows it as a tab.
    fn season(state: &State, series: SeriesID, id: SeasonID) -> Option<Self> {
        let accessor = &state.domains.ui.state.repo_accessor;
        let media = MediaID::Season(id);
        let Ok(Media::Season(season)) = accessor.get(&media) else {
            return None;
        };
        let mut episodes =
            accessor.get_season_episodes(&id).unwrap_or_default();
        episodes.sort_by_key(|episode| episode.episode_number.value());
        let (mut controls, view, next) =
            season_controls(state, id, &episodes, DetailSite::TenFoot);
        controls.push(Control::host(
            BarControl::OpenSeason,
            series_title(state, series).unwrap_or_else(|| "Series".into()),
            Some(UiMessage::from(UiShellMessage::ViewTvShow(series)).into()),
            None,
        ));
        let mut page = Self::unavailable("");
        page.media = Some(media);
        page.parent = series_title(state, series);
        page.title = if season.details.name.is_empty() {
            detail_page::season_label(u32::from(season.season_number.value()))
        } else {
            season.details.name.clone()
        };
        page.meta = [
            year(season.details.air_date.as_deref()),
            Some(counted(
                episodes
                    .len()
                    .max(usize::from(season.details.episode_count)),
                "episode",
            )),
        ]
        .into_iter()
        .flatten()
        .collect();
        page.overview = text(season.details.overview.as_deref());
        page.art = Art::Poster {
            media: id.to_uuid(),
            iid: season.details.primary_poster_iid,
            icon: Icon::Tv,
        };
        page.progress = next.and_then(|id| {
            played(state, &page::progress(state, MediaID::Episode(id)))
        });
        page.status = view.status.map(|status| status.en);
        page.set_bar(controls, BarScope::Episodes);
        if !episodes.is_empty() {
            page.rails.push(Rail {
                kind: SectionKind::Episodes,
                title: Some("Episodes".into()),
                selected: next.and_then(|id| {
                    episodes.iter().position(|episode| episode.id == id)
                }),
                subject: Some(MediaKey(id.to_uuid())),
                cards: Cards::Episodes(
                    episodes.iter().map(|e| episode_card(state, e)).collect(),
                ),
            });
        }
        Some(page)
    }

    fn set_bar(&mut self, controls: Vec<Control>, scope: BarScope) {
        self.bar = Bar::new(controls, scope);
        self.notices = self
            .bar
            .retries()
            .map(|retry| Notice {
                title: "Watch progress unavailable",
                message: retry.reason.clone(),
                retry: Some(retry.clone()),
                failed_action: matches!(
                    retry.source,
                    Some((_, DetailActionKind::RetryWatchWrite))
                ),
            })
            .collect();
    }

    fn add(&mut self, control: Control) {
        let mut controls = std::mem::take(&mut self.bar.controls);
        controls.push(control);
        self.set_bar(controls, BarScope::Title);
    }
}

/// A watch change the server refused, and why.
fn refused(state: &State, media: MediaID) -> Option<Notice> {
    use crate::domains::ui::channels::authoring::personal::model::WritePhase;
    let personal = &state.domains.ui.state.channels.personal;
    if personal.pending_manual(media).is_some() {
        return None;
    }
    let refusal = personal
        .writes
        .values()
        .filter(|attempt| {
            attempt.phase == WritePhase::Rejected
                && personal.manual_attempt_matches(attempt, media)
        })
        .find_map(|attempt| attempt.failure.as_ref())?;
    Some(Notice {
        title: "The watch change wasn’t saved.",
        message: Some(refusal.to_string()),
        retry: None,
        failed_action: true,
    })
}

/// The page's Rust actions as controls, shown to `site`'s controller.
fn controls(
    state: &State,
    site: DetailSite,
    kind: DetailKind,
    playback: PlaybackFacts,
    save: bool,
    targets: &Targets,
    watch: Option<&PersonalWatch>,
) -> (Vec<Control>, DetailPageView) {
    let facts = DetailFacts {
        kind,
        playback,
        watch: watch.map(|watch| watch.facts),
        save: save.then_some(SaveFacts {
            network_gated: false,
        }),
        readiness: page::readiness(state),
        policy: resume_policy(state),
        mpv: false,
        recovery: Vec::new(),
        sections: Vec::new(),
    };
    let (view, _) = page::shown(state, site, &facts);
    let mut controls = view
        .actions
        .iter()
        .map(|action| {
            let (press, reason) = match &action.availability {
                Availability::Enabled => {
                    (press(action.effect, targets, watch), None)
                }
                Availability::Disabled { reason } => {
                    (None, Some(reason.en.clone()))
                }
            };
            Control {
                kind: Kind::Shared(BarControl::Action {
                    kind: action.kind,
                    enabled: press.is_some(),
                }),
                label: action.label.en.clone(),
                reason,
                press: press.map(DomainMessage::Ui),
                list: Vec::new(),
                source: Some((site, action.kind)),
            }
        })
        .collect::<Vec<_>>();
    if site == DetailSite::TenFoot
        && kind != DetailKind::Season
        && let Some(action) = page::catch_up(state, &view, targets, None)
        && let Some(source) = controls.first().and_then(|c| c.source)
    {
        controls.push(Control {
            kind: Kind::CatchUp,
            label: action.label,
            reason: action.subtitle,
            press: action.on_press.map(DomainMessage::Ui),
            list: Vec::new(),
            source: Some(source),
        });
    }
    if site == DetailSite::TenFoot
        && kind != DetailKind::Season
        && let Some(action) = page::find_place(state, &view, targets, None)
        && let Some(source) = controls.first().and_then(|c| c.source)
    {
        controls.push(Control {
            kind: Kind::Finder,
            label: action.label,
            reason: action.subtitle,
            press: action.on_press.map(DomainMessage::Ui),
            list: Vec::new(),
            source: Some(source),
        });
    }
    (controls, view)
}

fn press(
    effect: DetailEffect,
    targets: &Targets,
    watch: Option<&PersonalWatch>,
) -> Option<UiMessage> {
    // A series start asks the server for its next episode.
    if let DetailEffect::Play {
        subject: PlaySubject::Next,
        start: StartRequest::Saved | StartRequest::At { .. },
        ..
    } = effect
        && let Some(series) = targets.series
    {
        return Some(PlaybackMessage::PlaySeriesNextEpisode(series).into());
    }
    page::message(effect, targets, watch)
}

/// Play and Resume name the episode they start, and where.
fn name_episode(
    state: &State,
    controls: &mut [Control],
    episode: Option<EpisodeID>,
) {
    let Some(id) = episode else { return };
    let Ok(Media::Episode(episode)) = state
        .domains
        .ui
        .state
        .repo_accessor
        .get(&MediaID::Episode(id))
    else {
        return;
    };
    let (season, number) = coordinates(&episode);
    for control in controls {
        if control.catch_up() {
            continue;
        }
        let resume = match control.source {
            Some((_, DetailActionKind::Resume)) => true,
            Some((
                _,
                DetailActionKind::Play
                | DetailActionKind::PlayNext
                | DetailActionKind::PlayAgain,
            )) if control.enabled() => false,
            _ => continue,
        };
        control.label = detail_page::episode_play_label(
            resume,
            season,
            number,
            position(state, &page::progress(state, MediaID::Episode(id))),
        );
    }
}

fn seasons(
    state: &State,
    series: SeriesID,
    walk: &Walk,
    shown: Option<SeasonID>,
) -> Seasons {
    let tabs = walk
        .seasons
        .iter()
        .map(|season| {
            let (watched, total) = walk
                .episodes
                .iter()
                .filter(|episode| episode.season_id == season.id)
                .fold((0, 0), |(watched, total), episode| {
                    (
                        watched + u32::from(is_watched(state, episode.id)),
                        total + 1,
                    )
                });
            SeasonTab {
                id: season.id,
                label: detail_page::season_label(u32::from(
                    season.season_number.value(),
                )),
                watched,
                total,
            }
        })
        .collect::<Vec<_>>();
    let bar = shown.map_or_else(Bar::default, |id| {
        let episodes = walk
            .episodes
            .iter()
            .filter(|episode| episode.season_id == id)
            .cloned()
            .collect::<Vec<_>>();
        Bar::new(
            season_controls(state, id, &episodes, DetailSite::TenFootSeason).0,
            BarScope::Episodes,
        )
    });
    Seasons {
        series,
        shown: shown
            .and_then(|id| tabs.iter().position(|season| season.id == id)),
        tabs,
        bar,
    }
}

/// A season's own controls: its next episode, its first to start over from,
/// and marking it whole.
fn season_controls(
    state: &State,
    season: SeasonID,
    episodes: &[EpisodeReference],
    site: DetailSite,
) -> (Vec<Control>, DetailPageView, Option<EpisodeID>) {
    let first = episodes.first().map(|episode| episode.id);
    // Specials play when asked for; ordinary next-up never picks them.
    let next =
        selectors::select_next_episode_from_ordered(state, episodes).or(first);
    let watch = page::season_watch(state, season);
    let targets = Targets {
        next: next.map(MediaID::Episode),
        first: first.map(MediaID::Episode),
        watch: Some(MediaID::Season(season)),
        ..Default::default()
    };
    let (mut controls, view) = controls(
        state,
        site,
        DetailKind::Season,
        episodes_playback(state, next, first, true),
        false,
        &targets,
        watch.as_ref(),
    );
    name_episode(state, &mut controls, next);
    (controls, view, next)
}

/// A series' or season's playback facts.
fn episodes_playback(
    state: &State,
    next: Option<EpisodeID>,
    first: Option<EpisodeID>,
    season: bool,
) -> PlaybackFacts {
    let progress = next.map(|id| page::progress(state, MediaID::Episode(id)));
    let next_is_first = next.is_some() && next == first;
    PlaybackFacts::Episodes {
        next: progress,
        next_is_first,
        has_first: first.is_some(),
        server_resume: false,
        // D7 picks the first episode only when every episode counts as watched.
        completed: next_is_first
            && progress.is_some_and(|fact| {
                play_intent::episode_watch(&fact, &resume_policy(state))
                    == EpisodeWatch::Completed
            }),
        // D12 waits for progress on a season; a series start asks the server.
        progress: if season {
            page::episode_progress(state)
        } else {
            EpisodeProgress::Ready
        },
    }
}

/// Follow, while the server offers it.
fn follow(state: &State, series: SeriesID) -> Option<Control> {
    let personal = &state.domains.ui.state.channels.personal;
    if personal.capability_checked
        && !personal.limits.as_ref().is_some_and(|limits| limits.follow)
    {
        return None;
    }
    let action =
        crate::domains::ui::views::tv::series_follow_action(personal, series);
    Some(Control::host(
        BarControl::Follow,
        action.label,
        action.on_press.map(DomainMessage::Ui),
        action.subtitle,
    ))
}

/// One trailer plays at once. Several share a control that lists them.
fn trailer(state: &State, media: MediaID) -> Option<Control> {
    let files = trailers::offered(state, media);
    let reason = trailers::blocked(state);
    let control = |label: String, file: Option<&Trailer>| Control {
        kind: Kind::Trailer,
        label,
        reason: reason.clone(),
        press: file
            .filter(|_| reason.is_none())
            .map(|file| DomainMessage::Ui(trailers::press(file))),
        list: Vec::new(),
        source: None,
    };
    let name = trailers::name(files).into();
    match files {
        [] => None,
        [file] => Some(control(name, Some(file))),
        files => {
            let list = files
                .iter()
                .filter(|_| reason.is_none())
                .map(|file| control(trailers::line(file), Some(file)))
                .collect();
            Some(Control {
                list,
                ..control(name, None)
            })
        }
    }
}

fn episode_card(state: &State, episode: &EpisodeReference) -> EpisodeCard {
    let progress = page::progress(state, MediaID::Episode(episode.id));
    let watched = is_watched(state, episode.id);
    let share = played(state, &progress);
    let number = episode.episode_number.value();
    EpisodeCard {
        id: episode.id,
        still: episode.details.primary_still_iid,
        title: if episode.details.name.is_empty() {
            format!("Episode {number}")
        } else {
            format!("{number}. {}", episode.details.name)
        },
        minutes: episode.details.runtime,
        badge: ferrex_presentation::watch_actions::watch_badge(
            u32::from(watched),
            1,
            u32::from(share.is_some()),
        ),
        progress: if watched { 1.0 } else { share.unwrap_or(0.0) },
        synopsis: episode.details.overview.clone().unwrap_or_default(),
    }
}

/// The verified global record where there is one, else the saved progress.
fn is_watched(state: &State, episode: EpisodeID) -> bool {
    let media = MediaID::Episode(episode);
    page::verified_watch_item(state, media).map_or_else(
        || {
            matches!(
                page::progress(state, media),
                ProgressFact::Recorded { row }
                    if play_intent::counts_as_watched(&row, &resume_policy(state))
            )
        },
        |item| item.watched,
    )
}

fn position(state: &State, progress: &ProgressFact) -> Option<u64> {
    match play_intent::start_choice(progress, &resume_policy(state)) {
        StartChoice::Resume { position_ms } => Some(position_ms),
        StartChoice::Beginning => None,
    }
}

/// A resumable item's position and length.
fn extent(state: &State, progress: &ProgressFact) -> Option<(u64, u64)> {
    let position = position(state, progress)?;
    let ProgressFact::Recorded { row } = progress else {
        return None;
    };
    let duration = row.duration_ms.filter(|duration| *duration > 0)?;
    Some((position, duration))
}

/// The share of a resumable item that has been played.
fn played(state: &State, progress: &ProgressFact) -> Option<f32> {
    let (position, duration) = extent(state, progress)?;
    Some((position as f32 / duration as f32).clamp(0.0, 1.0))
}

fn time_left(state: &State, progress: &ProgressFact) -> Option<String> {
    let (position, duration) = extent(state, progress)?;
    couch_detail::time_left(position, duration).map(|left| left.en)
}

fn coordinates(episode: &EpisodeReference) -> (u32, u32) {
    (
        u32::from(episode.season_number.value()),
        u32::from(episode.episode_number.value()),
    )
}

/// Read from the archived record, without deserializing the series' credits
/// just for its name.
fn series_title(state: &State, series: SeriesID) -> Option<String> {
    state
        .domains
        .ui
        .state
        .repo_accessor
        .get_series_yoke(&MediaID::Series(series))
        .ok()
        .map(|series| series.get().title.to_string())
}

/// A series' seasons and episodes in canonical play order: seasons in tab
/// order, episodes by season and number, a season that cannot be read left out.
struct Walk {
    seasons: Vec<ferrex_core::player_prelude::SeasonReference>,
    episodes: Vec<EpisodeReference>,
    failed: bool,
}

impl Walk {
    fn read(state: &State, series: SeriesID) -> Self {
        let accessor = &state.domains.ui.state.repo_accessor;
        let seasons = accessor.get_series_seasons(&series);
        let mut failed = seasons.is_err();
        let mut seasons = seasons.unwrap_or_default();
        seasons.sort_by_key(|season| {
            detail_page::season_order(u32::from(season.season_number.value()))
        });
        let mut episodes = Vec::new();
        for season in &seasons {
            match accessor.get_season_episodes(&season.id) {
                Ok(mut read) => {
                    read.sort_by_key(|episode| episode.episode_number.value());
                    episodes.extend(read);
                }
                Err(_) => failed = true,
            }
        }
        episodes.sort_by_key(coordinates);
        Self {
            seasons,
            episodes,
            failed,
        }
    }

    fn regular_seasons(&self) -> usize {
        self.seasons
            .iter()
            .filter(|season| season.season_number.value() != 0)
            .count()
    }

    fn regular(&self) -> impl Iterator<Item = &EpisodeReference> {
        self.episodes
            .iter()
            .filter(|episode| episode.season_number.value() != 0)
    }

    fn regular_episodes(&self) -> usize {
        self.regular().count()
    }

    /// "10 of 24 watched", once anything has been.
    fn watched(&self, state: &State) -> Option<String> {
        let watched = self
            .regular()
            .filter(|episode| is_watched(state, episode.id))
            .count();
        ferrex_presentation::watch_actions::watch_badge(
            watched as u32,
            self.regular_episodes() as u32,
            0,
        )
    }
}

fn credits(
    cast: &[ferrex_model::details::CastMember],
    guests: &[ferrex_model::details::CastMember],
    crew: &[ferrex_model::details::CrewMember],
) -> Vec<Rail> {
    let person = |key: String,
                  person: Option<Uuid>,
                  id: u64,
                  image: Option<Uuid>,
                  name: &str,
                  role: &str| PersonCard {
        tmdb: id,
        key,
        media: image
            .or(person)
            .unwrap_or_else(|| Uuid::from_u128(u128::from(id))),
        image,
        name: if name.trim().is_empty() {
            "Unknown".into()
        } else {
            name.into()
        },
        role: role.trim().into(),
    };
    let actors = |members: &[ferrex_model::details::CastMember]| {
        members
            .iter()
            .enumerate()
            .map(|(index, member)| {
                person(
                    format!("cast:{index}:{}", member.id),
                    member.person_id,
                    member.id,
                    member.image_id,
                    &member.name,
                    &member.character,
                )
            })
            .collect::<Vec<_>>()
    };
    [
        (SectionKind::Cast, "Cast", actors(cast)),
        (SectionKind::GuestCast, "Guest cast", actors(guests)),
        (
            SectionKind::Crew,
            "Crew",
            crew.iter()
                .enumerate()
                .map(|(index, member)| {
                    person(
                        format!("crew:{index}:{}", member.id),
                        member.person_id,
                        member.id,
                        member.profile_iid,
                        &member.name,
                        &member.job,
                    )
                })
                .collect(),
        ),
    ]
    .into_iter()
    .filter(|(_, _, people)| !people.is_empty())
    .map(|(kind, title, people)| Rail {
        kind,
        title: Some(title.into()),
        selected: None,
        subject: None,
        cards: Cards::People(people),
    })
    .collect()
}

/// The facts under About, in reading order; an empty one is left out.
#[derive(Default)]
struct Facts(Vec<(String, String)>);

impl Facts {
    fn push(&mut self, label: &str, value: Option<&str>) {
        if let Some(value) = text(value) {
            self.0.push((label.into(), value));
        }
    }

    /// How often it was watched to the end.
    fn viewings(&mut self, state: &State, media: MediaID) {
        let count = page::verified_watch_item(state, media)
            .map_or(0, |item| item.completion_count);
        if count > 0 {
            self.push("Watched", Some(&counted(count as usize, "time")));
        }
    }

    fn technical(&mut self, file: &ferrex_core::player_prelude::MediaFile) {
        let Some(metadata) = file.media_file_metadata.as_ref() else {
            return;
        };
        let hdr = metadata.color_transfer.as_ref().and_then(|transfer| {
            let transfer = transfer.to_ascii_lowercase();
            if transfer.contains("2084") {
                Some("HDR10")
            } else if transfer.contains("hlg") {
                Some("HLG")
            } else {
                None
            }
        });
        let video = [
            metadata
                .width
                .zip(metadata.height)
                .map(|(w, h)| format!("{w}×{h}")),
            metadata.video_codec.clone(),
            hdr.map(str::to_owned),
            metadata.bit_depth.map(|bits| format!("{bits} bit")),
            metadata
                .framerate
                .filter(|rate| rate.is_finite())
                .map(|rate| format!("{rate:.2} fps")),
        ];
        self.push(
            "Video",
            Some(&video.into_iter().flatten().collect::<Vec<_>>().join(" · ")),
        );
        self.push("Audio", metadata.audio_codec.as_deref());
        let file = [
            Some(format!(
                "{:.2} GB",
                file.size as f64 / (1024.0 * 1024.0 * 1024.0)
            )),
            metadata.bitrate.map(|bitrate| {
                format!("{:.1} Mbps", bitrate as f64 / 1_000_000.0)
            }),
        ];
        self.push(
            "File",
            Some(&file.into_iter().flatten().collect::<Vec<_>>().join(" · ")),
        );
    }
}

fn text(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn names<'a>(values: impl Iterator<Item = &'a str>) -> String {
    values
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

fn counted(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

fn year(date: Option<&str>) -> Option<String> {
    text(date?.split('-').next())
}

pub(super) fn length(minutes: u32) -> String {
    format!("{minutes} min")
}
