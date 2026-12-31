//! The lists of a page: tracks, albums, seasons, episodes and what else in the
//! library belongs to the title.
use super::*;
use crate::domains::ui::views::detail::{
    DetailRailActivationPolicy, DetailRailCardVariant, DetailRailItem,
    DetailRailKind, DetailRelationshipRail,
};
use crate::infra::design_tokens::SizeProvider;
use ferrex_player_kit::ruled;
use iced::widget::column;

type Part = Element<'static, UiMessage>;

/// Names of one group that show before somebody asks for all of them.
const FEW: usize = 8;

/// What the server says about a recording in one line, in this order: a video,
/// its disc and track, its length, and then who plays it and on what.
///
/// A part that is missing or written another way stays in the words.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Line<'a> {
    pub(super) video: bool,
    pub(super) disc: Option<u16>,
    pub(super) track: Option<u16>,
    pub(super) length: Option<&'a str>,
    pub(super) words: &'a str,
}

impl<'a> Line<'a> {
    pub(super) fn read(line: &'a str) -> Self {
        let split =
            |line: &'a str| line.split_once(" · ").unwrap_or((line, ""));
        let mut this = Self {
            words: line,
            ..Self::default()
        };
        let (head, tail) = split(this.words);
        if head == "Video" {
            this.video = true;
            this.words = tail;
        }
        let (head, tail) = split(this.words);
        let place = match (head.strip_prefix('#'), head.split_once('.')) {
            (Some(track), _) => track.parse().ok().map(|track| (None, track)),
            (None, Some((disc, track))) => {
                let disc = disc.parse().ok();
                disc.zip(track.parse().ok())
                    .map(|(disc, track)| (Some(disc), track))
            }
            _ => None,
        };
        if let Some((disc, track)) = place {
            this.disc = disc;
            this.track = Some(track);
            this.words = tail;
        }
        let (head, tail) = split(this.words);
        let digits = |part: &str| {
            !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())
        };
        if let Some((minutes, seconds)) = head.split_once(':')
            && digits(minutes)
            && digits(seconds)
            && seconds.len() == 2
        {
            this.length = Some(head);
            this.words = tail;
        }
        this
    }

    /// The words without the album and the artists that the page has on top.
    fn beside(&self, album: &str, artists: &str) -> &'a str {
        let words = self.words;
        let words = if words == album {
            ""
        } else {
            words
                .strip_suffix(album)
                .and_then(|words| words.strip_suffix(" · "))
                .unwrap_or(words)
        };
        if words == artists { "" } else { words }
    }
}

fn soft(kit: &Kit, words: impl Into<String>) -> Part {
    label(kit, words.into()).ink(Ink::Soft).into()
}

fn send(s: &Surface, input: Input) -> UiMessage {
    s.click(Action::Inline(input))
}

/// Keeps the room that the answer will take, so that the page below it does
/// not jump.
fn waiting(kit: &Kit, height: f32) -> Part {
    container(soft(kit, "Loading…"))
        .width(Length::Fill)
        .height(height)
        .into()
}

fn failed(s: &Surface, kit: &Kit) -> Part {
    row![
        soft(kit, "This list could not be read."),
        action(kit, "Try again")
            .id("catalog-inline-again")
            .on_press(send(s, Input::Again)),
    ]
    .spacing(kit.px(12.0))
    .align_y(iced::Alignment::Center)
    .into()
}

fn panel(
    title: &str,
    body: impl Into<Part>,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Part {
    stage::view_projection_shelf(Some(title), body.into(), plan, sizes)
}

/// The same metrics with square covers in place of posters.
fn squared(plan: &DetailLayoutPlan) -> DetailLayoutPlan {
    let mut plan = *plan;
    let poster = &mut plan.rail.variant_metrics.poster;
    let saved = poster.art_height - poster.art_width;
    poster.art_height -= saved;
    poster.card_height -= saved;
    poster.scroll_height -= saved;
    plan
}

fn may_play(state: &State) -> bool {
    playback::supported(state) && playback::can_start(state)
}

fn plays_here(title: &CatalogTitle) -> bool {
    title.available
        && matches!(
            title.kind.as_str(),
            "music.recording" | "tv.episode" | "film.movie"
        )
}

/// Whether this is what the device plays now, on the page or in the dock.
fn sounds(state: &State, title: &CatalogTitle) -> bool {
    plays(state)
        && state
            .catalog
            .output()
            .and_then(|output| output.detail.as_ref())
            .is_some_and(|detail| detail.summary.target == title.target)
}

fn badge(title: &CatalogTitle) -> Option<String> {
    if !title.available {
        Some("Unavailable".into())
    } else if title.gap_from.is_some() {
        Some("Numbering gap".into())
    } else {
        None
    }
}

/// Covers next to each other, as on the pages of films and series.
struct Rail<'a> {
    id: &'static str,
    heading: String,
    kind: DetailRailKind,
    stills: bool,
    /// Whether its titles start in this order from here.
    plays: bool,
    titles: &'a [CatalogTitle],
}

impl Rail<'_> {
    fn view(self, state: &State, s: &Surface, plan: &DetailLayoutPlan) -> Part {
        let sizes = &state.domains.ui.state.size_provider;
        let may_play = self.plays && may_play(state);
        let music = self.titles.iter().all(|t| t.kind.starts_with("music."));
        let items = self.titles.iter().enumerate().map(|(at, title)| {
            let item = title.target.item.clone();
            let line = title.byline.clone();
            DetailRailItem {
                on_play: (may_play && plays_here(title)).then(|| {
                    let input = Input::Play(at, item.clone());
                    (format!("Play {}", title.title), send(s, input))
                }),
                badge: badge(title),
                progress: None,
                selected: sounds(state, title),
                // An order may hold a title more than once.
                id: format!("{at}-{item}"),
                title: title.title.clone(),
                subtitle: Some(
                    line.unwrap_or_else(|| kind(&title.kind).to_owned()),
                )
                .filter(|_| !self.stills),
                artwork: picture_of(s, title),
                on_press: Some(send(s, Input::Open(item))),
            }
        });
        let rail = DetailRelationshipRail {
            id: self.id.into(),
            kind: self.kind,
            card_variant: if self.stills {
                DetailRailCardVariant::StillWide
            } else {
                DetailRailCardVariant::Poster
            },
            activation_policy: DetailRailActivationPolicy::Navigate,
            carousel_key: None,
            title: self.heading,
            items: items.collect(),
            empty_message: None,
        };
        let square = squared(plan);
        let plan = if music { &square } else { plan };
        stage::view_relationship_rail_deck(&rail, plan, sizes)
    }
}

/// One line of a list: Play, its number or cover, its name, and its length.
fn line(
    state: &State,
    s: &Surface,
    kit: &Kit,
    at: usize,
    title: &CatalogTitle,
    detail: &CatalogDetail,
) -> Part {
    let item = title.target.item.clone();
    let album = s.inline.rows.scheme == "album";
    let read = title.byline.as_deref().map(Line::read).unwrap_or_default();
    let ready = may_play(state) && plays_here(title);
    let play = action(kit, format!("Play {}", title.title))
        .only_icon(Icon::Play)
        .quiet()
        .id(format!("catalog-line-play-{at}"))
        .on_press_maybe(ready.then(|| send(s, Input::Play(at, item.clone()))));
    let lead: Part = if album || !title.kind.starts_with("music.") {
        let number = match read.track.filter(|_| album) {
            Some(track) => usize::from(track),
            None => at + 1,
        };
        label(kit, number.to_string())
            .ink(Ink::Dim)
            .width(kit.px(36.0))
            .right()
            .into()
    } else {
        let side = kit.px(40.0);
        s.art_view(title, Size::new(side, side))
    };
    let on_top = |names: &[String]| names.join(", ");
    let artists = detail.media.as_ref().map_or_else(String::new, |notes| {
        if notes.album_artists.is_empty() {
            on_top(&notes.artists)
        } else {
            on_top(&notes.album_artists)
        }
    });
    let words = if title.kind == "music.recording" {
        let page = &detail.summary;
        let (on, by) = if album {
            (page.title.as_str(), artists.as_str())
        } else {
            ("", page.title.as_str())
        };
        read.beside(on, by).to_owned()
    } else if title.byline.is_some() {
        title.byline.clone().unwrap_or_default()
    } else if title.kind == "film.movie" {
        "Movie".into()
    } else {
        String::new()
    };
    let words = [Some(words), badge(title)]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let names =
        column![label(kit, title.title.clone()).medium().fill()]
            .push((!words.is_empty()).then(|| {
                label(kit, words).size(Type::Small).ink(Ink::Dim).fill()
            }))
            .width(Length::Fill);
    let video = read
        .video
        .then(|| ferrex_player_kit::icon(kit, Icon::Video).ink(Ink::Dim));
    let length = read.length.map(|length| {
        label(kit, length.to_owned())
            .size(Type::Small)
            .ink(Ink::Dim)
            .right()
    });
    let content = row![lead, names]
        .push(video)
        .push(length)
        .spacing(kit.px(14.0))
        .align_y(iced::Alignment::Center);
    let entry = ruled(kit, content)
        .measured()
        .selected(sounds(state, title))
        .id(format!("catalog-line-{at}"))
        .on_press(send(s, Input::Open(item)));
    row![play, container(entry).width(Length::Fill)]
        .spacing(kit.px(4.0))
        .align_y(iced::Alignment::Center)
        .into()
}

fn list(state: &State, s: &Surface, kit: &Kit, detail: &CatalogDetail) -> Part {
    let rows = &s.inline.rows;
    let disc_of = |title: &CatalogTitle| {
        title
            .byline
            .as_deref()
            .and_then(|line| Line::read(line).disc)
    };
    let mut discs: Vec<_> = rows.titles.iter().filter_map(disc_of).collect();
    discs.dedup();
    let several = rows.scheme == "album" && discs.len() > 1;
    let mut lines = column![].width(Length::Fill);
    let mut last = None;
    for (at, title) in rows.titles.iter().enumerate() {
        let disc = disc_of(title).filter(|_| several);
        if disc.is_some() && disc != last {
            last = disc;
            let name = format!("Disc {}", disc.unwrap_or_default());
            let name = label(kit, name).strong();
            lines = lines.push(container(name).padding(kit.pad(12.0, 0.0)));
        }
        lines = lines.push(line(state, s, kit, at, title, detail));
    }
    lines.into()
}

/// The choices of a row, of which one holds.
fn choices<'a>(
    kit: &Kit,
    all: impl Iterator<Item = (String, String, bool, UiMessage)> + 'a,
) -> Part {
    row(all.map(|(id, name, on, message)| {
        action(kit, name)
            .quiet()
            .on(on)
            .id(id)
            .on_press(message)
            .into()
    }))
    .spacing(kit.px(4.0))
    .wrap()
    .into()
}

/// What the title is made of, in the order that is chosen.
pub(super) fn program(
    state: &State,
    s: &Surface,
    detail: &CatalogDetail,
    plan: &DetailLayoutPlan,
) -> Option<Part> {
    let sizes = &state.domains.ui.state.size_provider;
    let kit = &sizes.kit();
    let inline = &s.inline;
    let orders: Vec<_> = detail
        .orderings
        .iter()
        .filter_map(|order| ordering_label(order))
        .collect();
    if orders.is_empty() {
        return None;
    }
    let mut body = column![].spacing(sizes.spacing.sm).width(Length::Fill);
    if orders.len() > 1 {
        let tabs = orders.iter().map(|&(order, name)| {
            let message = send(s, Input::Order(order));
            let id = format!("catalog-order-{order}");
            (id, name.to_owned(), order == inline.order, message)
        });
        body = body.push(choices(kit, tabs));
    }
    let by_season = inline.order == "season";
    if by_season && inline.seasons.titles.len() > 1 {
        let seasons = inline.seasons.titles.iter().map(|season| {
            let item = &season.target.item;
            let on = inline.season.as_ref() == Some(item);
            let message = send(s, Input::Season(item.clone()));
            let id = format!("catalog-season-{item}");
            (id, season.title.clone(), on, message)
        });
        body = body.push(choices(kit, seasons));
    }
    let season = inline.seasons.titles.iter().find(|season| {
        by_season && inline.season.as_ref() == Some(&season.target.item)
    });
    let heading = season.map_or_else(
        || {
            let mut names = orders.iter();
            let name = names.find(|(order, _)| *order == inline.order);
            name.map_or("Titles", |(_, name)| name).to_owned()
        },
        |season| season.title.clone(),
    );
    let rows = &inline.rows;
    let waits = rows.waits() || by_season && inline.seasons.waits();
    let broken = rows.reading == Reading::Failed
        || by_season && inline.seasons.reading == Reading::Failed;
    if broken && rows.titles.is_empty() {
        body = body.push(panel(&heading, failed(s, kit), plan, sizes));
    } else if rows.titles.is_empty() {
        let stills = plan.rail.variant_metrics.still_wide.scroll_height;
        let words = if waits {
            let height = match inline.order {
                "season" | "episode" => stills,
                _ => kit.px(240.0),
            };
            waiting(kit, height)
        } else {
            soft(kit, "Nothing here yet.")
        };
        body = body.push(panel(&heading, words, plan, sizes));
    } else if rows.scheme == "episode"
        || rows.titles.iter().any(|title| !plays_like_a_line(title))
    {
        let rail = Rail {
            id: "catalog-children",
            heading,
            kind: if rows.scheme == "episode" {
                DetailRailKind::Episodes
            } else {
                DetailRailKind::Related
            },
            stills: rows.scheme == "episode",
            plays: true,
            titles: &rows.titles,
        };
        body = body.push(rail.view(state, s, plan));
    } else {
        let list = list(state, s, kit, detail);
        body = body.push(panel(&heading, list, plan, sizes));
    }
    if broken && !rows.titles.is_empty() {
        // What was there is still worth more than nothing.
        body = body.push(failed(s, kit));
    } else if rows.next.is_some() && !waits {
        body = body.push(
            action(kit, "Show more")
                .id("catalog-inline-more")
                .on_press(send(s, Input::More)),
        );
    }
    Some(body.into())
}

/// A title that a line says enough about. An album or a folder has a cover.
fn plays_like_a_line(title: &CatalogTitle) -> bool {
    matches!(
        title.kind.as_str(),
        "music.recording" | "tv.episode" | "film.movie"
    )
}

/// Other editions, versions, and the video or the sound of the same thing.
pub(super) fn related(
    s: &Surface,
    detail: &CatalogDetail,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Option<Part> {
    let related = &detail.media.as_ref()?.related;
    let release = detail.summary.kind == "music.release";
    let heading = if release {
        "Other editions"
    } else if detail.summary.kind == "tv.episode" {
        "Other versions"
    } else {
        "Audio and video"
    };
    if related.is_empty() {
        return None;
    }
    let kit = &sizes.kit();
    let rows = related.iter().enumerate().map(|(at, other)| {
        let timing = if release {
            "View track list"
        } else if other.same_timeline {
            "Linked timing"
        } else {
            "Separate cut"
        };
        entry(kit, other.title.clone())
            .icon(if other.video {
                Icon::Video
            } else {
                Icon::Music
            })
            .detail(timing, Ink::Dim)
            .id(format!("catalog-related-{at}"))
            .on_press(send(s, Input::Open(other.item.clone())))
            .into()
    });
    Some(panel(heading, column(rows), plan, sizes))
}

/// The songs of an episode or a series, where the account has them.
pub(super) fn themes(
    s: &Surface,
    detail: &CatalogDetail,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Option<Part> {
    if detail.themes.is_empty() {
        return None;
    }
    let kit = &sizes.kit();
    let rows = detail.themes.iter().enumerate().map(|(at, link)| {
        let mut role = link.role.clone();
        if let Some(first) = role.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        let words = [Some(role), link.song.byline.clone()];
        let words: Vec<_> = words.into_iter().flatten().collect();
        entry(kit, link.song.title.clone())
            .icon(Icon::Music)
            .detail(words.join(" · "), Ink::Dim)
            .id(format!("catalog-theme-{at}"))
            .on_press(s.click(Action::Theme(at)))
            .into()
    });
    Some(panel("Music", column(rows), plan, sizes))
}

/// The people and the tags of a title, and what one of them also stands for.
pub(super) fn explore(
    state: &State,
    s: &Surface,
    groups: Vec<(&'static str, Vec<Topic>)>,
    plan: &DetailLayoutPlan,
) -> Option<Part> {
    let sizes = &state.domains.ui.state.size_provider;
    let kit = &sizes.kit();
    let open = s.inline.topic.as_ref();
    if groups.is_empty() && open.is_none() {
        return None;
    }
    let mut body = column![].spacing(sizes.spacing.md).width(Length::Fill);
    if !groups.is_empty() {
        let mut lines = column![].spacing(sizes.spacing.xs);
        for (group, names) in groups {
            let all = s.inline.expanded.contains(&group);
            let rest = names.len().saturating_sub(FEW);
            let shown = if all { names.len() } else { FEW };
            let names =
                names.into_iter().take(shown).enumerate().map(|(at, to)| {
                    let on = open.is_some_and(|(open, _)| *open == to);
                    let id = format!("catalog-topic-{group}-{at}");
                    let name = to.name.clone();
                    (id, name, on, send(s, Input::Topic(to)))
                });
            let more = (rest > 0 && !all).then(|| {
                (
                    format!("catalog-topic-{group}-all"),
                    format!("{rest} more"),
                    false,
                    send(s, Input::Expand(group)),
                )
            });
            lines = lines.push(
                row![
                    label(kit, group)
                        .size(Type::Small)
                        .ink(Ink::Dim)
                        .width(kit.px(96.0)),
                    container(choices(kit, names.chain(more)))
                        .width(Length::Fill),
                ]
                .spacing(kit.px(8.0))
                .align_y(iced::Alignment::Center),
            );
        }
        body = body.push(panel("Explore", lines, plan, sizes));
    }
    let Some((topic, window)) = open else {
        return Some(body.into());
    };
    let titles: Vec<_> = window
        .titles
        .iter()
        .filter(|title| {
            s.detail
                .as_ref()
                .is_none_or(|detail| detail.summary.target != title.target)
        })
        .cloned()
        .collect();
    let part = if window.reading == Reading::Failed {
        panel(&topic.name, failed(s, kit), plan, sizes)
    } else if !titles.is_empty() {
        Rail {
            id: "catalog-topic-titles",
            heading: topic.name.clone(),
            kind: DetailRailKind::Related,
            stills: false,
            plays: false,
            titles: &titles,
        }
        .view(state, s, plan)
    } else if window.waits() {
        let height = plan.rail.variant_metrics.poster.scroll_height;
        panel(&topic.name, waiting(kit, height), plan, sizes)
    } else {
        let words = soft(kit, "Nothing else in this library.");
        panel(&topic.name, words, plan, sizes)
    };
    body = body.push(part);
    if window.next.is_some() && !window.waits() {
        body = body.push(
            action(kit, "Show more")
                .id("catalog-topic-more")
                .on_press(send(s, Input::MoreOfTopic)),
        );
    }
    Some(body.into())
}
