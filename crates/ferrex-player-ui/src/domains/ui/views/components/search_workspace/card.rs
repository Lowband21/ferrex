//! One title that was found or suggested: its artwork, what is known about it
//! and, for a series, the episodes that matched.
use super::{Message, UiMessage, result_id};
use crate::domains::ui::views::components::metadata::{
    explanation, fact, facts,
};
use crate::{
    domains::{
        search::{SearchMessage, SearchResponse, types::SearchMediaTab},
        ui::{
            collection_save::{CollectionSaveMessage, search_media_id},
            exploration::{self, view as draft_view},
            views::library_surface,
            widgets::image_for,
        },
    },
    infra::{
        api_types::{ImageSize, Media, Priority},
        shader_widgets::poster::{
            PosterInstanceKey,
            artwork::{ReflectedArtwork, ReflectionAxis},
        },
    },
    state::State,
};
use ferrex_core::api::types::semantic_discovery::DiscoveryRationaleBasis;
use ferrex_model::{BackdropSize, ImageRequest, MediaID};
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, ends, framed, icon, label, paint::Paint,
    picture::corner, prose, scroll, space, surface, tip::Place, tone,
};
use iced::{
    Alignment, Background, Element, Font, Length, Padding, Radians, Size,
    advanced::text::{LineHeight, Shaping},
    border,
    font::Weight,
    gradient,
    widget::{
        self, Column, Id, Row, Space, Stack, column, container, opaque, row,
    },
};
use std::{
    borrow::Cow,
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
};
use uuid::Uuid;

const POSTER: Size = Size::new(76.0, 114.0);
const STILL: Size = Size::new(112.0, 63.0);
/// How far the poster reaches over the artwork.
const OVERLAP: f32 = 30.0;
/// The size of a title and of its line, as on the wide cards of a library.
const TITLE: (f32, f32) = (22.0, 28.0);

/// What one card shows, and the room it has for that.
pub(crate) struct Card<'a> {
    pub result: &'a SearchResponse,
    /// Its place among the results. Its matching episodes lie in the rest.
    pub places: Range<usize>,
    /// Which title it is, if it was considered for a draft and not picked.
    pub considered: Option<MediaID>,
    /// Whether it belongs to a draft.
    pub draft: bool,
    /// Puts the artwork beside the words, where a page is wide and low.
    pub sideways: bool,
    /// The width of the card, and the height of the page.
    pub room: Size,
}

/// How a card divides its room. All cards of a page have the same height, so
/// that they line up; what is longer scrolls inside.
struct Shape {
    /// How far the sharp artwork reaches, down or to the right.
    artwork: f32,
    height: f32,
}

impl<'a> Card<'a> {
    pub(crate) fn view(self, state: &'a State) -> Element<'a, Message> {
        let kit = &state.domains.ui.state.size_provider.kit();
        let (result, sideways) = (self.result, self.sideways);
        if result.is_episode_match {
            return episode(state, kit, result, self.places.start);
        }
        let shape = self.shape(state, kit);
        let words = surface(Paint::none(), self.words(state, kit))
            .padding(kit.px(16.0))
            .fill();
        let content: Element<'a, Message> = if result.media_ref.is_none() {
            words.into()
        } else if sideways {
            let beside = Space::new().width(shape.artwork);
            Stack::new()
                .push(row![beside, words])
                .push_under(backdrop(state, result, &shape, sideways))
                .into()
        } else {
            let above = Space::new().height(shape.artwork);
            // The poster lies over the seam, and can be pressed.
            let over = Padding {
                top: shape.artwork - kit.px(OVERLAP),
                left: kit.px(16.0),
                ..Padding::ZERO
            };
            Stack::new()
                .push(column![above, words])
                .push_under(backdrop(state, result, &shape, sideways))
                .push(container(poster(state, kit, result, 1.0)).padding(over))
                .into()
        };
        let corner = library_surface::view::corner(state);
        let paint = Paint::fill(tone::canvas()).text(kit.ink(Ink::Text));
        let card = surface(paint.round(corner), content)
            .width(Length::Fill)
            .height(shape.height)
            .padding(1.0)
            .outline(tone::seam_strong());
        let card = framed(kit, self.is_selected(state), corner, card);
        // An artwork does not keep a press from what lies below the page.
        opaque(self.explained(state, kit, card))
    }

    /// Whether the keyboard is on it.
    fn is_selected(&self, state: &State) -> bool {
        self.considered.is_none()
            && state.domains.search.state.selected_index
                == Some(self.places.start)
    }

    /// Whether it belongs to a draft that can still be changed.
    fn is_reviewed(&self, state: &State) -> bool {
        self.draft && draft_view::is_showing(state)
    }

    /// Whether the reasons open over the card. The television shows them in
    /// the card.
    fn has_reasons(&self, state: &State) -> bool {
        self.is_reviewed(state) && !state.interface_mode.is_tenfoot()
    }

    fn shape(&self, state: &State, kit: &Kit) -> Shape {
        let reasons = self.has_reasons(state);
        let series =
            state.domains.search.state.media_tab == SearchMediaTab::Series;
        let tall = self.draft || series;
        if self.sideways {
            return Shape {
                artwork: (self.room.width * 0.45).round(),
                height: kit.px(if tall { 450.0 } else { 350.0 }),
            };
        }
        let most = kit.px(if reasons { 210.0 } else { 270.0 });
        let most = (self.room.height * 0.34).clamp(kit.px(130.0), most);
        let artwork = (self.room.width * 0.41).min(most).round();
        let words = kit.px(if reasons {
            342.0
        } else if tall {
            420.0
        } else {
            288.0
        });
        Shape {
            artwork,
            height: artwork + words,
        }
    }

    /// Puts the way to its reasons into the corner of a title in a draft.
    fn explained(
        &self,
        state: &'a State,
        kit: &Kit,
        card: Element<'a, Message>,
    ) -> Element<'a, Message> {
        if !self.has_reasons(state) {
            return card;
        }
        let media = self.result.media_ref.as_ref();
        let id = self
            .considered
            .or_else(|| exploration::row_id(state, self.result))
            .or_else(|| media.and_then(search_media_id));
        match id {
            Some(id) => draft_view::why::card(state, id, card, kit.scale()),
            None => card,
        }
    }

    /// Everything that is written on it, and its controls.
    fn words(&self, state: &'a State, kit: &Kit) -> Element<'a, Message> {
        let result = self.result;
        let search = &state.domains.search.state;
        let reasons = self.has_reasons(state);
        // A result without a draft has nothing that its reasons could open
        // from. It keeps them in the card.
        let can_explain = !reasons && self.draft && search.discovery.is_some();
        let explains = can_explain
            && search.explanation_id.as_ref() == Some(&result.group_id);

        let decision = self.decision(state, kit);
        // On the desktop they stand beside the title, before a synopsis that
        // may be long. The remote needs them in a fixed row.
        let (beside, below) = if reasons {
            (decision, None)
        } else {
            (None, decision)
        };
        let heading = self.heading(state, kit);
        let mut copy = Column::new().spacing(kit.px(space::GAP));
        copy = match beside {
            Some(tools) if self.considered.is_none() => copy.push(
                ends(heading, tools)
                    .gap(kit.px(space::GAP))
                    .keep(kit.px(300.0))
                    .wraps(),
            ),
            other => copy.push(heading).push(other),
        };
        if !explains && let Some(people) = credits(result) {
            copy = copy.push(prose(kit, people, Type::Body, Ink::Dim));
        }
        if !self.draft
            && let Some(matched) = result.visible_match_evidence()
        {
            copy = copy.push(prose(kit, matched, Type::Body, Ink::Live));
        }
        if explains {
            copy = copy.push(self.evidence(state, kit));
        } else if let Some(synopsis) = self.synopsis(kit) {
            copy = if reasons {
                copy.push(explanation(kit, synopsis))
            } else {
                copy.push(prose(kit, synopsis, Type::Body, Ink::Soft))
            };
        }

        let episodes = self.places.start + 1..self.places.end;
        let count = result
            .subtitle
            .as_deref()
            .filter(|words| words.contains("matching episode"));
        let count = match count {
            Some(words) => {
                let words = words.split_once(" · ").map_or(words, |(_, n)| n);
                Some(words.to_owned())
            }
            None if episodes.is_empty() => None,
            None if episodes.len() == 1 => Some("1 matching episode".into()),
            None => Some(format!("{} matching episodes", episodes.len())),
        };
        let key = format!("search-reading:{}", result.group_id);
        let copy = container(reading(kit, copy, key)).height(Length::Fill);
        let copy = if count.is_some() {
            copy.max_height(kit.px(172.0))
        } else {
            copy
        };
        let list = (!episodes.is_empty()).then(|| {
            let list = episodes.map(|at| -> Element<'a, Message> {
                let result = &search.results[at];
                container(episode(state, kit, result, at))
                    .id(result_id(at))
                    .into()
            });
            let list = Column::with_children(list).spacing(kit.px(6.0));
            let key = format!("search-episodes:{}", result.group_id);
            reading(kit, list, key)
        });
        let count = count.map(|words| {
            label(kit, words).size(Type::Small).medium().ink(Ink::Soft)
        });
        Column::new()
            .push(copy)
            .push(self.actions(state, kit, can_explain, explains))
            .push(below)
            .push(count)
            .push(list)
            .spacing(kit.px(10.0))
            .height(Length::Fill)
            .into()
    }

    /// Its name and the facts that tell it from others of that name.
    fn heading(&self, state: &'a State, kit: &Kit) -> Element<'a, Message> {
        let result = self.result;
        let query = &state.domains.search.state.query;
        let mut words = Column::new()
            .push(title(kit, result, query, TITLE))
            .spacing(kit.px(6.0))
            .width(Length::Fill);
        if self.has_reasons(state) {
            let info = media_facts(result);
            if !info.is_empty() {
                words = words.push(facts(
                    kit,
                    info.into_iter().map(|(icon, value)| {
                        let item = fact(icon, value);
                        if matches!(icon, Icon::Film | Icon::Tv | Icon::Star) {
                            item.primary()
                        } else {
                            item
                        }
                    }),
                ));
            }
            let genres = genres(result);
            if !genres.is_empty() {
                words = words.push(facts(kit, [fact(Icon::Tag, genres)]));
            }
        } else {
            for line in [metadata(result), genres(result)] {
                if !line.is_empty() {
                    words = words.push(prose(kit, line, Type::Body, Ink::Soft));
                }
            }
        }
        if result.media_ref.is_none() {
            return words.into();
        }
        if self.sideways {
            let poster = poster(state, kit, result, 64.0 / POSTER.width);
            return row![poster, words]
                .spacing(kit.px(space::GAP))
                .align_y(Alignment::Center)
                .into();
        }
        // As far down as the poster reaches.
        let beside = Space::new().height(kit.px(POSTER.height - OVERLAP));
        container(row![beside, words])
            .padding(Padding::ZERO.left(kit.px(POSTER.width + 14.0)))
            .into()
    }

    /// Keeps it in a draft or takes it out.
    fn decision(
        &self,
        state: &'a State,
        kit: &Kit,
    ) -> Option<Element<'a, Message>> {
        let scale = kit.scale();
        if let Some(id) = self.considered {
            let decision = column![
                draft_view::considered_confidence(state, id, scale),
                draft_view::considered_actions(state, id, scale),
            ];
            return Some(decision.spacing(kit.px(space::SMALL)).into());
        }
        if !self.is_reviewed(state) {
            return None;
        }
        exploration::row_id(state, self.result)
            .map(|id| draft_view::card_actions(state, id, scale))
    }

    fn synopsis(&self, kit: &Kit) -> Option<String> {
        let Some(Media::Movie(movie)) = self.result.media_ref.as_ref() else {
            return None;
        };
        let words = movie.details.overview.as_deref()?;
        if words.trim().is_empty() {
            return None;
        }
        // About four lines.
        let part = if self.sideways { 0.55 } else { 1.0 };
        let line = self.room.width * part - kit.px(42.0);
        let letters = line / (7.5 * kit.scale());
        Some(shortened(
            words,
            (letters * 4.0).clamp(180.0, 360.0) as usize,
        ))
    }

    /// What can be done with it.
    fn actions(
        &self,
        state: &'a State,
        kit: &Kit,
        can_explain: bool,
        explains: bool,
    ) -> Element<'a, Message> {
        let result = self.result;
        let search = &state.domains.search.state;
        let identity = focus_key(result);
        let opens = result.media_ref.clone();
        let details = if opens.is_some() {
            "Details"
        } else {
            "Details unavailable"
        };
        let details = action(kit, details)
            .id(format!("search-details:{identity}"))
            .on_press_maybe(opens.map(|media| {
                Message::Search(SearchMessage::SelectResult(media))
            }));

        let journal = &state.domains.ui.state.exploration.journal;
        let saves_all = self.is_reviewed(state)
            && journal.as_ref().is_some_and(|draft| draft.save.is_some());
        let media = result.media_ref.as_ref().and_then(search_media_id);
        let media = media.filter(|_| state.is_authenticated && !saves_all);
        let save = media.map(|media| {
            let saves = CollectionSaveMessage::OpenFromSearch(media);
            let word = if self.draft {
                "Save title separately"
            } else {
                "Save to collection"
            };
            let save = action(kit, word)
                .id(format!("search-save-action:{identity}"))
                .on_press(Message::Ui(saves.into()));
            let save = if self.has_reasons(state) {
                save.only_icon(Icon::BookmarkPlus).quiet()
            } else {
                save
            };
            let here = self.is_selected(state) && search.save_focused;
            named(
                format!("search-save:{}", media.as_uuid()),
                framed(kit, here, 0.0, save),
            )
        });
        let why = can_explain.then(|| {
            let group = result.group_id.clone();
            let toggles = SearchMessage::ToggleExplanation(group);
            let word = if explains {
                "Hide evidence"
            } else {
                "Why this?"
            };
            let why = action(kit, word)
                .bare()
                .id(format!("search-why-action:{identity}"))
                .on_press(Message::Search(toggles));
            named(format!("search-why:{}", result.group_id), why)
        });
        Row::new()
            .push(details)
            .push(save)
            .push(why)
            .spacing(kit.px(space::SMALL))
            .wrap()
            .into()
    }

    /// Why it was suggested. It takes the place of the synopsis, so that it
    /// can be read without scrolling first.
    fn evidence(&self, state: &'a State, kit: &Kit) -> Element<'a, Message> {
        let result = self.result;
        let group = &result.group_id;
        let search = &state.domains.search.state;
        let small =
            |words: Cow<'a, str>, ink| prose(kit, words, Type::Small, ink);
        let noted = |name: &str, words: Cow<'a, str>, size, ink| {
            let words = prose(kit, words, size, ink);
            named(format!("search-{name}:{group}"), words)
        };

        let media = result.media_ref.as_ref().and_then(search_media_id);
        let id = self.considered.or(media);
        let details = id.and_then(|id| {
            let candidates = &search.discovery.as_ref()?.candidates;
            let mut candidates = candidates.iter();
            candidates
                .find(|one| one.metadata.media_id == id)?
                .details
                .as_ref()
        });
        let considered = self.considered.and_then(|id| {
            let draft = &state.domains.ui.state.exploration;
            draft.displayed_considered_card(id)
        });
        let catalog = details.is_some_and(|one| one.deterministic_match)
            || considered.is_some_and(|one| one.deterministic_match);

        let basis = if catalog {
            "Catalog match"
        } else {
            "Model interpretation"
        };
        let mut reason = column![
            row![
                label(kit, "Selection reason").strong(),
                label(kit, basis).size(Type::Fine).ink(Ink::Dim),
            ]
            .spacing(kit.px(space::SMALL))
            .align_y(Alignment::Center),
        ]
        .spacing(kit.px(5.0));
        let rationale = match self.considered {
            Some(_) => None,
            None => search.selection_rationale(result),
        };
        if let Some(rationale) = rationale {
            let name = "selection-rationale";
            let words = noted(name, rationale.into(), Type::Body, Ink::Text);
            reason = reason.push(words);
            let known = DiscoveryRationaleBasis::ModelKnowledge;
            let known = result
                .discovery_selection_rationale
                .as_ref()
                .is_some_and(|reason| reason.basis.contains(&known));
            if known {
                let words = "Includes model knowledge".into();
                reason = reason.push(small(words, Ink::Dim));
            }
            if let Some(caveat) = search.selection_caveat(result) {
                let name = "selection-caveat";
                let words = noted(name, caveat.into(), Type::Body, Ink::Soft);
                reason = reason.push(words);
            }
        } else {
            let words = if self.considered.is_some() {
                "This considered alternative has no final selection reason."
            } else {
                "No selection reason is available for this result."
            };
            let name = "rationale-unavailable";
            let words = words.into();
            reason = reason.push(noted(name, words, Type::Body, Ink::Soft));
        }

        let words = "Catalog support".into();
        let support = noted("catalog-support", words, Type::Body, Ink::Soft);
        let mut lines = column![reason, support].spacing(kit.px(space::GAP));
        if catalog {
            let words = "Matches catalog conditions".into();
            lines = lines.push(small(words, Ink::Live));
            let facts = details
                .map(|one| one.matched_filter_facts.as_slice())
                .filter(|facts| !facts.is_empty())
                .or(considered.map(|one| one.matched_filter_facts.as_slice()));
            for fact in facts.unwrap_or_default() {
                lines = lines.push(small(fact.as_str().into(), Ink::Soft));
            }
        } else if considered
            .is_some_and(|one| one.estimated_match_probability.is_some())
        {
            let words = "Estimated fit is a model estimate of relevance to \
                         this request. It is not an observed success rate.";
            lines = lines.push(small(words.into(), Ink::Soft));
        }
        if let Some(details) = details {
            for criterion in &details.pending_criteria {
                let words = format!("Still to evaluate: {criterion}");
                lines = lines.push(small(words.into(), Ink::Soft));
            }
            for missing in &details.missing_information {
                let words = format!("Evidence unavailable: {missing}");
                lines = lines.push(small(words.into(), Ink::Soft));
            }
        }
        if !result.discovery_facts.is_empty() {
            let words = result.discovery_facts.join(" · ").into();
            let name = "catalog-facts";
            lines = lines.push(noted(name, words, Type::Body, Ink::Soft));
        }
        let explanation = result
            .discovery_interpretation
            .as_deref()
            .filter(|words| !words.trim().is_empty())
            .filter(|_| search.supports_discovery_explanations());
        let last = match explanation {
            Some(words) => {
                noted("explanation", words.into(), Type::Body, Ink::Text)
            }
            None => {
                let words = catalog_facts(result).into();
                noted("catalog-fallback", words, Type::Body, Ink::Soft)
            }
        };
        lines.push(last).into()
    }
}

/// Gives content a name by which its place is found.
fn named<'a>(
    name: String,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    container(content).id(Id::from(name)).into()
}

/// Which title a control belongs to, whatever its place among the results.
fn focus_key(result: &SearchResponse) -> String {
    let entity = match result.media_ref.as_ref() {
        Some(Media::Movie(value)) => format!("movie:{}", value.id),
        Some(Media::Series(value)) => format!("series:{}", value.id),
        Some(Media::Season(value)) => format!("season:{}", value.id),
        Some(Media::Episode(value)) => format!("episode:{}", value.id),
        None => "unavailable".into(),
    };
    format!("{}:{entity}", result.group_id)
}

/// A part of a card that scrolls by itself. The page keeps its place.
fn reading<'a>(
    kit: &Kit,
    content: impl Into<Element<'a, Message>>,
    key: String,
) -> Element<'a, Message> {
    scroll(kit, content)
        .beside()
        .id(key.clone())
        .on_scroll(move |viewport| {
            Message::Search(SearchMessage::CardScrolled(
                key.clone(),
                viewport.absolute_offset().y,
            ))
        })
        .into()
}

/// A title, with the part that was searched for in the accent.
fn title<'a>(
    kit: &Kit,
    result: &'a SearchResponse,
    query: &str,
    (size, line): (f32, f32),
) -> Element<'a, Message> {
    let title = result.title.as_str();
    let size = kit.px(size);
    let line = LineHeight::Absolute(kit.px(line).into());
    let font = Kit::font(Weight::Semibold);
    let ranges = result
        .search_match
        .filter(|matched| matched.highlight_title)
        .map(|_| {
            ferrex_player_search::presentation::title_highlights(title, query)
        })
        .unwrap_or_default();
    if ranges.is_empty() {
        return widget::text(title)
            .size(size)
            .line_height(line)
            .font(font)
            .shaping(Shaping::Advanced)
            .color(kit.ink(Ink::Text))
            .into();
    }
    let mut spans: Vec<widget::text::Span<'a, (), Font>> = Vec::new();
    let mut start = 0;
    for range in ranges {
        spans.push(widget::span(&title[start..range.start]));
        spans.push(
            widget::span(&title[range.clone()])
                .color(kit.ink(Ink::Live))
                .font(Kit::font(Weight::Bold)),
        );
        start = range.end;
    }
    spans.push(widget::span(&title[start..]));
    spans.retain(|span| !span.text.is_empty());
    widget::rich_text(spans)
        .size(size)
        .line_height(line)
        .font(font)
        .color(kit.ink(Ink::Text))
        .into()
}

/// An episode that matched, in a row of its own.
fn episode<'a>(
    state: &'a State,
    kit: &Kit,
    result: &'a SearchResponse,
    place: usize,
) -> Element<'a, Message> {
    let search = &state.domains.search.state;
    let selected = search.selected_index == Some(place);
    let number = match result.media_ref.as_ref() {
        Some(Media::Episode(episode)) => format!(
            "S{:02} E{:02}",
            episode.details.season_number, episode.details.episode_number,
        ),
        _ => result.subtitle.clone().unwrap_or_default(),
    };
    let fine = |words: String| {
        let some = !words.is_empty();
        some.then(|| prose(kit, words, Type::Fine, Ink::Soft))
    };
    let matched = result.visible_match_evidence();
    let words = Column::new()
        .push(fine(number))
        .push(title(kit, result, &search.query, (17.0, 22.0)))
        .push(fine(metadata(result)))
        .push(matched.map(|words| prose(kit, words, Type::Fine, Ink::Live)))
        .spacing(kit.px(2.0))
        .width(Length::Fill);
    let opens = result.media_ref.clone();
    let details =
        action(kit, "Episode details")
            .bare()
            .only_icon(Icon::ChevronRight)
            .hint(Place::Right)
            .id(format!("search-episode-details:{}", focus_key(result)))
            .on_press_maybe(opens.map(|media| {
                Message::Search(SearchMessage::SelectResult(media))
            }));
    let details = named(format!("search-episode-details:{place}"), details);
    let line = row![still(state, kit, result), words, details]
        .spacing(kit.px(10.0))
        .align_y(Alignment::Center);
    let tone = if selected {
        tone::selected()
    } else {
        tone::panel()
    };
    let line = surface(Paint::fill(tone).text(kit.ink(Ink::Text)), line)
        .width(Length::Fill)
        .padding(kit.px(space::SMALL))
        .outline(tone::seam_strong());
    framed(kit, selected, 0.0, line)
}

/// Which picture stands for a title, and in which size it is asked for.
fn picture(media: &Media, wide: bool) -> (Uuid, Option<Uuid>, ImageSize) {
    let backdrop = ImageSize::Backdrop(BackdropSize::W1280);
    let poster = ImageSize::poster();
    match media {
        Media::Movie(movie) => {
            let (id, details) = (movie.id.to_uuid(), &movie.details);
            if wide {
                (id, details.primary_backdrop_iid, backdrop)
            } else {
                (id, details.primary_poster_iid, poster)
            }
        }
        Media::Series(series) => {
            let (id, details) = (series.id.to_uuid(), &series.details);
            if wide {
                (id, details.primary_backdrop_iid, backdrop)
            } else {
                (id, details.primary_poster_iid, poster)
            }
        }
        Media::Season(season) => (
            season.id.to_uuid(),
            season.details.primary_poster_iid,
            poster,
        ),
        Media::Episode(episode) => (
            episode.id.to_uuid(),
            episode.details.primary_still_iid,
            ImageSize::thumbnail(),
        ),
    }
}

/// The poster of a title, at a part of its usual size.
fn poster<'a>(
    state: &'a State,
    kit: &Kit,
    result: &'a SearchResponse,
    part: f32,
) -> Element<'a, Message> {
    let width = kit.px(POSTER.width * part);
    let height = kit.px(POSTER.height * part);
    sharp(state, kit, result, Size::new(width, height), false)
}

fn still<'a>(
    state: &'a State,
    kit: &Kit,
    result: &'a SearchResponse,
) -> Element<'a, Message> {
    let size = Size::new(kit.px(STILL.width), kit.px(STILL.height));
    sharp(state, kit, result, size, true)
}

/// A picture of its own beside the words.
fn sharp<'a>(
    state: &'a State,
    kit: &Kit,
    result: &'a SearchResponse,
    size: Size,
    wide: bool,
) -> Element<'a, Message> {
    let Some(media) = &result.media_ref else {
        let sign = icon(kit, Icon::Film).size(24.0).ink(Ink::Dim);
        return surface(
            Paint::fill(tone::selected()).round(corner(size)),
            sign,
        )
        .width(size.width)
        .height(size.height)
        .center()
        .into();
    };
    let (id, iid, asked) = picture(media, wide);
    let place = if wide { "backdrop" } else { "poster" };
    let identity = format!("search:{}:{place}", result.group_id);
    let mut image = image_for(id)
        .iid(iid)
        .skip_request(iid.is_none())
        .request_size(asked)
        .display_size(size.width, size.height)
        .placeholder(Icon::Film)
        .theme_color(tone::selected())
        .priority(Priority::Visible)
        .tight_bounds()
        .no_animation()
        .hover_scale_enabled(false)
        .context_menu(!wide)
        .item_identity(identity.clone());
    let key =
        PosterInstanceKey::standalone(id).with_item_identity(Some(identity));
    if !wide
        && let Some(menu) = state.domains.ui.state.poster_menu_states.get(&key)
    {
        image = image.face(menu.face_from_angle()).rotation_y(menu.angle);
    }
    image
        .artwork(!wide && !state.interface_mode.is_tenfoot())
        .map(Message::Ui)
}

/// The artwork of a title behind its card, sharp at first and then mirrored
/// below the words.
fn backdrop<'a>(
    state: &State,
    result: &SearchResponse,
    shape: &Shape,
    sideways: bool,
) -> Element<'a, Message> {
    let corner = library_surface::view::corner(state);
    let media = result.media_ref.as_ref();
    let service = &state.image_service;
    let loaded = |request: &ImageRequest| {
        service
            .take_loaded_entry(request)
            .map(|(handle, ..)| handle)
    };
    let wide = media.and_then(|media| {
        let (_, iid, size) = picture(media, true);
        let request =
            ImageRequest::new(iid?, size).with_priority(Priority::Visible);
        let handle = loaded(&request);
        if handle.is_none() {
            service.request_image(request);
        }
        handle
    });
    // Without one the poster may stand in, but only once the card has loaded
    // it for itself.
    let handle = wide.or_else(|| {
        let media = media.filter(|media| {
            matches!(media, Media::Movie(_) | Media::Series(_))
        })?;
        let (_, iid, size) = picture(media, false);
        loaded(&ImageRequest::new(iid?, size).with_priority(Priority::Visible))
    });
    let Some(handle) = handle else {
        // It says that there is a place for a picture, and nothing more.
        let fill = if state.interface_mode.is_tenfoot() {
            Background::Color(tone::canvas())
        } else {
            gradient::Linear::new(Radians::PI)
                .add_stop(0.0, tone::selected())
                .add_stop(0.85, tone::canvas())
                .into()
        };
        return container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(fill),
                border: border::rounded(corner),
                ..container::Style::default()
            })
            .into();
    };
    let mut hash = DefaultHasher::new();
    ("search-artwork", &result.group_id).hash(&mut hash);
    let (axis, side) = if sideways {
        (ReflectionAxis::Beside, shape.artwork.min(shape.height))
    } else {
        (ReflectionAxis::Below, shape.artwork)
    };
    let artwork: Element<'a, UiMessage> = widget::shader(ReflectedArtwork {
        handle,
        id: hash.finish(),
        axis,
        extent: shape.artwork,
        // As soft as on the wide cards of a library.
        blur_radius: side * (52.0 / 313.76),
        corner,
        fallback: tone::canvas(),
    })
    .width(Length::Fill)
    .height(Length::Fill)
    .into();
    artwork.map(Message::Ui)
}

/// What the library knows about a title, for a result without reasons of its
/// own. It does not judge the choice.
fn catalog_facts(result: &SearchResponse) -> String {
    let mut details = Vec::new();
    if let Some(year) = result.year {
        details.push(format!("Release year: {year}"));
    }
    let genres = genres(result);
    if !genres.is_empty() {
        details.push(format!("Catalog genres: {}", shortened(&genres, 160)));
    }
    let (runtime, summary) = match result.media_ref.as_ref() {
        Some(Media::Movie(movie)) => {
            (movie.details.runtime, movie.details.overview.as_deref())
        }
        Some(Media::Series(series)) => {
            (None, series.details.overview.as_deref())
        }
        _ => (None, None),
    };
    if let Some(minutes) = runtime.filter(|minutes| *minutes > 0) {
        details.push(format!("Runtime: {minutes} minutes"));
    }
    if let Some(summary) = summary.filter(|summary| !summary.trim().is_empty())
    {
        details.push(format!("Catalog summary: {}", shortened(summary, 360)));
    }
    if !details.is_empty() {
        format!("Catalog details. {}", details.join("; "))
    } else if !result.discovery_facts.is_empty() {
        "Catalog facts are shown above.".into()
    } else {
        "No usable catalog details are available.".into()
    }
}

/// The beginning of a text, up to a whole word.
fn shortened(words: &str, limit: usize) -> String {
    let text = words.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= limit {
        return text;
    }
    let preview = text.chars().take(limit).collect::<String>();
    let preview = preview
        .rsplit_once(char::is_whitespace)
        .map_or(preview.as_str(), |(body, _)| body);
    format!("{}…", preview.trim_end())
}

/// What kind of title it is, from when, how long and how good.
fn metadata(result: &SearchResponse) -> String {
    media_facts(result)
        .into_iter()
        .map(|(sign, value)| match sign {
            Icon::Star => format!("★ {value}"),
            _ => value,
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn media_facts(result: &SearchResponse) -> Vec<(Icon, String)> {
    let mut parts = Vec::new();
    let mut rating = None;
    let mut score = None;
    if !result.is_episode_match
        && let Some(media) = &result.media_ref
    {
        let kind = match media {
            Media::Movie(_) => (Icon::Film, "Movie"),
            Media::Series(_) => (Icon::Tv, "Series"),
            Media::Season(_) => (Icon::Layers, "Season"),
            Media::Episode(_) => (Icon::Tv, "Episode"),
        };
        parts.push((kind.0, kind.1.to_owned()));
    }
    if let Some(Media::Episode(episode)) = result.media_ref.as_ref()
        && let Some(date) = episode
            .details
            .air_date
            .as_deref()
            .filter(|s| !s.is_empty())
    {
        parts.push((Icon::Calendar, date.to_owned()));
    } else if let Some(year) = result.year {
        parts.push((Icon::Calendar, year.to_string()));
    }
    let duration = |minutes: u32| {
        if minutes >= 60 {
            format!("{}h {}m", minutes / 60, minutes % 60)
        } else {
            format!("{minutes}m")
        }
    };
    match &result.media_ref {
        Some(Media::Movie(movie)) => {
            if let Some(runtime) = movie.details.runtime.filter(|v| *v > 0) {
                parts.push((Icon::Clock, duration(runtime)));
            }
            rating = movie.details.content_rating.as_deref();
            score = movie.details.vote_average;
        }
        Some(Media::Series(series)) => {
            let total = series.details.number_of_seasons;
            if let Some(available) =
                series.details.available_seasons.filter(|n| *n > 0)
            {
                let seasons = if total.is_some_and(|n| n > available) {
                    format!("{available} of {} seasons", total.unwrap())
                } else {
                    format!(
                        "{available} season{}",
                        if available == 1 { "" } else { "s" }
                    )
                };
                parts.push((Icon::Layers, seasons));
            } else if let Some(total) = total.filter(|n| *n > 0) {
                parts.push((
                    Icon::Layers,
                    format!(
                        "{total} season{}",
                        if total == 1 { "" } else { "s" }
                    ),
                ));
            }
            rating = series.details.content_rating.as_deref();
            score = series.details.vote_average;
        }
        Some(Media::Episode(episode)) => {
            if let Some(runtime) = episode.details.runtime.filter(|v| *v > 0) {
                parts.push((Icon::Clock, duration(runtime)));
            }
            score = episode.details.vote_average;
        }
        Some(Media::Season(season)) => {
            if season.details.episode_count > 0 {
                parts.push((
                    Icon::ListVideo,
                    format!("{} episodes", season.details.episode_count),
                ));
            }
        }
        None => {}
    }
    if let Some(rating) = rating.filter(|v| !v.trim().is_empty()) {
        parts.push((Icon::Ticket, rating.to_owned()));
    }
    if let Some(score) = score.filter(|v| v.is_finite() && *v > 0.0) {
        parts.push((Icon::Star, format!("{score:.1}/10")));
    }
    parts
}

fn genres(result: &SearchResponse) -> String {
    let genres = match &result.media_ref {
        Some(Media::Movie(movie)) => &movie.details.genres,
        Some(Media::Series(series)) => &series.details.genres,
        _ => return String::new(),
    };
    genres
        .iter()
        .map(|genre| genre.name.as_str())
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The people that are named first.
fn credits(result: &SearchResponse) -> Option<String> {
    let cast = match &result.media_ref {
        Some(Media::Movie(movie)) => &movie.details.cast,
        Some(Media::Series(series)) => &series.details.cast,
        _ => return None,
    };
    let names = cast
        .iter()
        .take(3)
        .map(|person| person.name.as_str())
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    (!names.is_empty()).then_some(names)
}
