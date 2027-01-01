//! Drawing the ten-foot details page.
//!
//! Sizes are the Android TV page's own, in its density-independent units: a
//! 1080p screen is 960 by 540 of them on both, so the two pages match.

use super::{
    super::components::{self, label, measure},
    super::content_width,
    Drawn, Options, Panel, TenFootDetailMessage as Message, couch,
    data::{
        Art, Bar, Cards, Control, EpisodeCard, Page, PersonCard, Rail, Seasons,
    },
    presentation_active,
};
use crate::domains::ui::connections::credits;
use crate::{
    common::ui_utils::{elide_label, icon_text_with_size, label_width},
    domains::ui::{
        messages::UiMessage,
        theme,
        views::library_surface::card_text::{self, Treatment},
        widgets::image_for,
    },
    infra::{
        shader_widgets::poster::animation::AnimationBehavior,
        theme::amount_on_slate,
    },
    state::State,
};
use ferrex_core::player_prelude::{ImageSize, MediaID, Priority};
use ferrex_player_kit::{picture::corner, reaching, tone, word};
use ferrex_presentation::{
    couch_detail::{CouchFocus, CouchRow},
    detail_page::SectionKind,
    watch_bar::{BarIcon, BarPlace},
};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Length, Rectangle,
    font::Weight,
    gradient::Linear,
    widget::{
        Column, Id, Row, Space, button, column, container, mouse_area, opaque,
        row, scrollable, stack, text::Wrapping,
    },
};
use lucide_icons::Icon;
use std::f32::consts::{FRAC_PI_2, PI};

/// One control of the bar, in units.
const BAR: f32 = 36.0;
const BAR_PADDING: f32 = 12.0;
const BAR_ICON: f32 = 15.0;
const BAR_ICON_GAP: f32 = 7.0;

/// What is selected or watched has the first color of the app.
fn signal() -> Color {
    theme::design_accent()
}

fn font(weight: Weight) -> Font {
    Font {
        weight,
        ..Font::with_name("Inter")
    }
}

/// The size, in units, and font of a control's name in the row.
fn bar_font(place: BarPlace) -> (f32, Font) {
    if place == BarPlace::Primary {
        (13.0, font(Weight::Semibold))
    } else {
        (12.0, font(Weight::Medium))
    }
}

/// The top of the page: its artwork, and the width left for words.
pub(super) struct Hero {
    art: Option<(f32, f32)>,
    pub(super) words: f32,
}

pub(super) struct Metrics {
    /// Pixels in one unit.
    unit: f32,
    /// The page's width between its insets.
    pub(super) width: f32,
    height: f32,
}

impl Metrics {
    pub(super) fn new(state: &State) -> Self {
        let unit = super::super::unit(state);
        let content = content_width(state);
        Self {
            unit,
            width: (content - 2.0 * inset(unit, content)).max(1.0),
            height: state.window_size.height,
        }
    }

    fn px(&self, units: f32) -> f32 {
        units * self.unit
    }

    fn inset(&self, state: &State) -> f32 {
        inset(self.unit, content_width(state))
    }

    pub(super) fn hero(&self, art: &Art) -> Hero {
        let (width, height) = match art {
            Art::Poster { .. } => (self.px(136.0), self.px(204.0)),
            // As wide as the episode cards under it.
            Art::Still { .. } => (self.px(208.0), self.px(117.0)),
            Art::None => (self.width, 0.0),
        };
        let beside = self.width - width - self.px(24.0);
        // At a very large text size the words need the width more.
        if beside >= self.px(280.0) {
            Hero {
                art: Some((width, height)),
                words: beside,
            }
        } else {
            Hero {
                art: None,
                words: self.width,
            }
        }
    }

    pub(super) fn bar_gap(&self) -> f32 {
        self.px(8.0)
    }

    pub(super) fn more_width(&self) -> f32 {
        self.px(BAR)
    }

    /// What the control at `place`, called `name`, takes of the row.
    pub(super) fn control_width(&self, place: BarPlace, name: &str) -> f32 {
        let (size, font) = bar_font(place);
        self.px(2.0 * BAR_PADDING + BAR_ICON + BAR_ICON_GAP)
            + label_width(name, self.px(size), font)
    }

    /// Kept clear around what has focus.
    pub(super) fn margin(&self) -> f32 {
        self.px(28.0).min(self.height * 0.08)
    }

    /// How much of About one press reads.
    pub(super) fn about_page(&self) -> f32 {
        (self.height - 2.0 * self.margin()).max(1.0)
    }

    /// A card's width. However large the text, its picture leaves room for the
    /// words under it, so the focused card is always wholly on screen.
    fn label_width(&self, rail: &Rail) -> f32 {
        if let Cards::Films(credit) = &rail.cards
            && self.width >= self.px(550.)
        {
            self.px(if credit.offset() > 0 || !credit.team.is_empty() {
                196.
            } else {
                148.
            })
        } else {
            0.
        }
    }
    fn card(&self, rail: &Rail) -> f32 {
        let (width, aspect, words) = match rail.cards {
            Cards::Episodes(_) => (208.0, 16.0 / 9.0, 66.0),
            Cards::People(_) => (92.0, 2.0 / 3.0, 66.0),
            Cards::Films(_) => (110., 2. / 3., 88.),
        };
        let tallest = self.height - 2.0 * self.margin() - self.px(words);
        self.px(width)
            .min(self.width)
            .min(tallest.max(self.px(12.0)) * aspect)
    }

    /// How many whole cards of `rail` fit.
    pub(super) fn visible(&self, rail: &Rail) -> usize {
        let gap = self.px(12.0);
        (((self.width - self.label_width(rail) + gap) / (self.card(rail) + gap))
            .floor() as usize)
            .max(1)
    }
}

fn inset(unit: f32, content: f32) -> f32 {
    (24.0 * unit).min(content * 0.05)
}

fn key(row: CouchRow) -> String {
    match row {
        CouchRow::Bar => "bar".into(),
        CouchRow::Notices => "notices".into(),
        CouchRow::About => "about".into(),
        CouchRow::Section { kind } => format!("{kind:?}").to_lowercase(),
    }
}

/// A row with its heading, for the shared scroll rule.
pub(super) fn row_id(row: CouchRow) -> Id {
    Id::from(format!("tenfoot-detail-row:{}", key(row)))
}

/// The control or card at `focus`.
pub(crate) fn focus_id(focus: CouchFocus) -> Id {
    Id::from(format!("tenfoot-detail:{}:{}", key(focus.row), focus.index))
}

pub(super) fn tabs_id() -> Id {
    Id::new("tenfoot-detail-seasons")
}

pub(super) fn options_id() -> Id {
    Id::new("tenfoot-detail-options")
}

/// A line of the open panel.
pub(crate) fn option_id(index: usize) -> Id {
    Id::from(format!("tenfoot-detail-option:{index}"))
}

/// What a view of the page needs beside the page.
struct Draw<'a> {
    state: &'a State,
    m: Metrics,
    /// Drawn focus: none while the sidebar or a panel has the remote.
    focus: Option<CouchFocus>,
    drawn: Drawn,
}

impl Draw<'_> {
    fn focused(&self, focus: CouchFocus) -> bool {
        self.focus == Some(focus)
    }

    fn press(&self, focus: CouchFocus) -> UiMessage {
        Message::Press {
            focus,
            drawn: self.drawn,
        }
        .into()
    }

    /// The focus ring every ten-foot page draws.
    fn ring(&self, focused: bool) -> Border {
        Border {
            color: if focused {
                word::text()
            } else {
                Color::TRANSPARENT
            },
            width: if focused { self.m.px(1.5) } else { 0.0 },
            ..Default::default()
        }
    }
}

pub(crate) fn view_with_reports<'a>(
    state: &'a State,
    reports: &mut Option<Vec<super::Alert>>,
) -> Element<'a, UiMessage> {
    let page = Page::read(state);
    *reports = Some(super::reports(state, &page));
    let detail = &state.domains.ui.state.tenfoot_detail;
    let at = couch(state, &page).view().focus;
    let draw = Draw {
        state,
        m: Metrics::new(state),
        focus: at.filter(|_| {
            detail.options.is_none()
                && state.domains.ui.state.tenfoot_shell.header_focus.is_none()
        }),
        drawn: Drawn::current(state),
    };
    let m = &draw.m;
    let mut rows = Column::new().spacing(m.px(18.0)).width(Length::Fill);
    if let Some(seasons) = &page.seasons {
        rows = rows.push(season_tabs(&draw, seasons));
    }
    // Group the watch-bar suggestion with the first people rail. Both slots
    // keep their place as the single focusable rail moves. The retracting
    // band is painted here, outside the remote's navigation order.
    let retiring = credits::retiring(state);
    let mut rails = page.rails.iter().peekable();
    let mut title = None;
    let mut first = true;
    while let Some(rail) = rails.next() {
        let item = rail_row(&draw, rail);
        if matches!(rail.cards, Cards::Films(_)) {
            title = Some(item);
            continue;
        }
        if matches!(rail.cards, Cards::People(_)) {
            let mut group = Column::new().width(Length::Fill);
            if first {
                first = false;
                let mut slot = Column::new().width(Length::Fill);
                if let Some(band) = title.take() {
                    slot = slot.push(band);
                } else if let Some(row) =
                    retiring.filter(|r| r.position().is_none())
                {
                    slot = slot.push(rail_row(&draw, &Rail::films(row)));
                }
                group = group.push(slot);
            }
            group = group.push(item);
            if rail.selected.is_some()
                && let Some(films) =
                    rails.next_if(|r| matches!(r.cards, Cards::Films(_)))
            {
                group = group.push(rail_row(&draw, films));
            } else if let Some(row) = retiring.filter(|r| {
                r.position().is_some_and(|(kind, _)| kind == rail.kind)
            }) {
                group = group.push(rail_row(&draw, &Rail::films(row)));
            }
            rows = rows.push(group);
        } else {
            rows = rows.push(item);
        }
    }
    if let Some(item) = title {
        rows = rows.push(item);
    }
    if page.has_about() {
        rows = rows.push(about(&draw, &page));
    }
    let inset = m.inset(state);
    // One field under everything the page says and down to the end of the
    // screen, so no edge shows where the rows begin or end: darkest under the
    // words at the left, and everywhere further down.
    let shade = |radians: f32, stops: [(f32, f32); 3]| {
        let mut gradient = Linear::new(iced::Radians(radians));
        for (offset, alpha) in stops {
            gradient =
                gradient.add_stop(offset, tone::canvas().scale_alpha(alpha));
        }
        move |_: &iced::Theme| container::Style {
            background: Some(Background::Gradient(gradient.into())),
            ..Default::default()
        }
    };
    let content = container(reaching(
        components::content_height(state),
        container(hero(&draw, &page)).padding([m.px(20.0), inset]),
        container(rows)
            .width(Length::Fill)
            .padding(iced::Padding {
                top: m.px(4.0),
                bottom: m.px(24.0),
                left: inset,
                right: 0.0,
            })
            .style(shade(PI, [(0.0, 0.0), (0.14, 0.7), (1.0, 0.7)])),
    ))
    .width(Length::Fill)
    .style(shade(FRAC_PI_2, [(0.0, 0.88), (0.55, 0.6), (1.0, 0.1)]));
    let scroll = scrollable(super::super::scroll::layer(content.into()))
        .id(detail.scrollable_id.clone())
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::hidden(),
        ))
        .on_scroll(|viewport| Message::Scrolled(viewport).into())
        .width(Length::Fill)
        .height(Length::Fill);

    // Focus, or anything that moves what has it, is looked at once laid out.
    let receipt = at.zip(
        presentation_active(state)
            .then(|| measure::LayoutWitness::capture(state))
            .flatten(),
    );
    let shape = page.rows(super::about_pages(state, &page)).len();
    let observed = receipt.as_ref().map_or_else(
        || "detail:inactive".to_owned(),
        |(focus, witness)| {
            format!(
                "detail:{:?}:{focus:?}:{shape}:{}",
                page.media,
                witness.key()
            )
        },
    );
    let view =
        measure::observe_height(scroll.into(), observed, 0.0, move |_| {
            receipt.as_ref().map(|(focus, witness)| {
                Message::LayoutReady {
                    focus: *focus,
                    witness: witness.clone(),
                }
                .into()
            })
        });
    match detail.options {
        Some(options) => {
            stack![view, options_panel(&draw, &page, options)].into()
        }
        None => view,
    }
}

/// Title, facts, the first lines of the synopsis and the watch bar: everything
/// needed to press Play, on the first screen.
fn hero<'a>(draw: &Draw<'a>, page: &Page) -> Element<'a, UiMessage> {
    let m = &draw.m;
    let text = Some(card_text::cache(draw.state));
    let hero = m.hero(&page.art);
    let mut copy = Column::new().spacing(m.px(6.0)).width(hero.words);
    if let Some(parent) = &page.parent {
        copy = copy.push(label(parent.clone(), m.px(12.0)).color(signal()));
    }
    copy = copy.push(card_text::styled(
        text,
        page.title.clone(),
        m.px(27.0),
        2,
        word::text(),
        Treatment::Title,
    ));
    copy = copy.push(facts(m, page, hero.words));
    if let Some(overview) = &page.overview {
        copy = copy.push(
            container(card_text::styled(
                text,
                overview.clone(),
                m.px(13.0),
                3,
                word::soft(),
                Treatment::Synopsis,
            ))
            .width(hero.words.min(m.px(480.0))),
        );
    }
    copy = copy.push(Space::new().height(m.px(2.0))).push(bar(
        draw,
        &page.bar,
        page.progress,
        hero.words,
    ));
    if let Some(status) = status(draw, page) {
        copy = copy.push(
            label(status, m.px(10.0))
                .color(word::soft())
                .width(Length::Fill),
        );
    }
    match hero.art {
        Some((width, height)) => row![art(draw, page, width, height), copy]
            .spacing(m.px(24.0))
            .into(),
        None => copy.into(),
    }
}

/// What lies between two facts about the title.
const BETWEEN: &str = "  ·  ";

/// The facts that leave room in the line for which source plays the title.
/// The last ones, such as the genres, say the least.
fn beside(meta: &[String], words: &str, size: f32, room: f32) -> String {
    (0..=meta.len())
        .rev()
        .map(|some| meta[..some].join(BETWEEN))
        .find(|facts| {
            let line = format!("{facts}{BETWEEN}{words}");
            label_width(&line, size, font(Weight::Normal)) <= room
        })
        .unwrap_or_default()
}

/// The facts about the title, and which source plays it at the end.
fn facts<'a>(
    m: &Metrics,
    page: &Page,
    room: f32,
) -> Option<Element<'a, UiMessage>> {
    let size = m.px(12.0);
    let Some((words, is_away)) = &page.source else {
        let facts = page.meta.join(BETWEEN);
        let facts = (!facts.is_empty()).then(|| label(facts, size))?;
        return Some(facts.width(Length::Fill).into());
    };
    if !is_away {
        let mut line = beside(&page.meta, words, size, room);
        if !line.is_empty() {
            line.push_str(BETWEEN);
        }
        let line = label(line + words, size);
        return Some(line.width(Length::Fill).into());
    }
    let (sign, gap) = (m.px(11.0), m.px(5.0));
    // Each part is measured alone, so the line may turn out a little longer.
    let facts = beside(&page.meta, words, size, room - sign - gap - 2.0);
    let facts = (!facts.is_empty()).then(|| label(facts + BETWEEN, size));
    let sign = icon_text_with_size(Icon::TriangleAlert, sign);
    let words = label(words.clone(), size).width(Length::Fill);
    Some(
        Row::new()
            .push(facts)
            .push(sign.color(word::attention()))
            .push(Space::new().width(gap))
            .push(words.color(word::attention()))
            .align_y(Alignment::Center)
            .into(),
    )
}

/// Why the focused control is off, or where playback stands.
fn status(draw: &Draw<'_>, page: &Page) -> Option<String> {
    draw.focus
        .filter(|focus| focus.row == CouchRow::Bar)
        .and_then(|focus| {
            let place = *page.bar.row().get(focus.index as usize)?;
            page.bar.at(place)?.1.reason.clone()
        })
        .or_else(|| page.status.clone())
}

fn art<'a>(
    draw: &Draw<'a>,
    page: &Page,
    width: f32,
    height: f32,
) -> Element<'a, UiMessage> {
    let settings = &draw.state.domains.settings.display;
    let image = match page.art {
        Art::Poster { media, iid, icon } => image_for(media)
            .iid(iid)
            .skip_request(iid.is_none())
            .request_size(ImageSize::Poster(settings.detail_poster_quality))
            .placeholder(icon)
            .animation_behavior(AnimationBehavior::flip_then_fade()),
        Art::Still { media, iid } => image_for(media)
            .iid(iid)
            .skip_request(iid.is_none())
            .request_size(ImageSize::thumbnail())
            .placeholder(Icon::Clapperboard)
            .no_animation(),
        Art::None => return Space::new().into(),
    };
    let art = image
        .display_size(width, height)
        .reduce_motion(settings.reduce_poster_motion)
        .priority(Priority::Visible)
        .hover_scale_enabled(false)
        .tight_bounds()
        .into();
    crate::domains::ui::connections::detail_art(art)
}

/// The page's watch controls in one row: what Play does first, `⋯` last. A
/// control that cannot be used keeps its place, and the line under the bar
/// says why while it has focus.
fn bar<'a>(
    draw: &Draw<'a>,
    bar: &Bar,
    progress: Option<f32>,
    room: f32,
) -> Element<'a, UiMessage> {
    let m = &draw.m;
    let mut controls = Row::new().spacing(m.bar_gap());
    for (index, place) in bar.row().into_iter().enumerate() {
        let focus = CouchFocus {
            row: CouchRow::Bar,
            index: index as u32,
        };
        let primary = place == BarPlace::Primary;
        let (content, width, enabled): (Element<'a, UiMessage>, _, _) =
            match bar.at(place) {
                Some((slot, control)) => {
                    let name = bar.name(slot);
                    let width = m.control_width(place, name);
                    let (size, font) = bar_font(place);
                    // Even alone, Play can be wider than the screen.
                    let name = if width > room {
                        let words = room - m.control_width(place, "");
                        elide_label(name, words, m.px(size), font)
                    } else {
                        name.to_owned()
                    };
                    let tint = control_tint(control, primary);
                    let mark = mark_tint(slot.icon, control, tint);
                    let icon = control.icon(slot.icon);
                    (
                        row![
                            icon_text_with_size(icon, m.px(BAR_ICON))
                                .color(mark),
                            label(name, m.px(size))
                                .font(font)
                                .color(tint)
                                .wrapping(Wrapping::None),
                        ]
                        .spacing(m.px(BAR_ICON_GAP))
                        .align_y(Alignment::Center)
                        .into(),
                        width.min(room),
                        control.enabled(),
                    )
                }
                None => (
                    icon_text_with_size(Icon::Ellipsis, m.px(16.0))
                        .color(word::text())
                        .into(),
                    m.more_width(),
                    true,
                ),
            };
        let play = primary && enabled;
        let mut layers = stack![container(content).center(Length::Fill)];
        if let Some(progress) = progress.filter(|_| play) {
            layers = layers.push(
                container(line(
                    progress,
                    m.px(3.0),
                    tone::canvas(),
                    tone::canvas(),
                ))
                .padding([m.px(2.0), m.px(4.0)])
                .align_bottom(Length::Fill),
            );
        }
        let fill = if play { word::lead() } else { tone::selected() };
        let ring = draw.ring(draw.focused(focus));
        controls = controls.push(
            container(
                button(layers)
                    .width(width)
                    .height(m.px(BAR))
                    .padding(0)
                    .on_press(draw.press(focus))
                    .style(move |_, status| button::Style {
                        background: Some(
                            if matches!(status, button::Status::Hovered) {
                                lighter(fill)
                            } else {
                                fill
                            }
                            .into(),
                        ),
                        text_color: word::text(),
                        border: ring,
                        ..Default::default()
                    }),
            )
            .id(focus_id(focus)),
        );
    }
    container(controls).id(row_id(CouchRow::Bar)).into()
}

/// The watched state shows in its icon before the label is read.
fn mark_tint(icon: BarIcon, control: &Control, tint: Color) -> Color {
    if icon == BarIcon::MarkUnwatched && control.enabled() {
        signal()
    } else {
        tint
    }
}

fn control_tint(control: &Control, primary: bool) -> Color {
    if !control.enabled() {
        word::soft().scale_alpha(0.6)
    } else if primary {
        word::on_lead()
    } else {
        word::text()
    }
}

/// How far something got, `height` thick.
fn line<'a>(
    share: f32,
    height: f32,
    track: Color,
    played: Color,
) -> Element<'a, UiMessage> {
    let part = |portion: f32, color: Color| {
        container(Space::new())
            .width(Length::FillPortion((portion * 1000.0).round() as u16))
            .height(height)
            .style(move |_| container::Style {
                background: Some(color.into()),
                ..Default::default()
            })
    };
    let share = share.clamp(0.0, 1.0);
    row![
        part(share, played),
        part(1.0 - share, track.scale_alpha(0.3))
    ]
    .width(Length::Fill)
    .into()
}

/// Seasons as tabs. Focus on one shows its episodes; OK opens the season's own
/// controls.
fn season_tabs<'a>(
    draw: &Draw<'a>,
    seasons: &Seasons,
) -> Element<'a, UiMessage> {
    let m = &draw.m;
    let at = CouchRow::Section {
        kind: SectionKind::Seasons,
    };
    let mut tabs = Row::new().spacing(m.px(4.0));
    for (index, season) in seasons.tabs.iter().enumerate() {
        let focus = CouchFocus {
            row: at,
            index: index as u32,
        };
        let shown = seasons.shown == Some(index);
        let tint = if shown { word::text() } else { word::soft() };
        let mut name = row![
            label(season.label.clone(), m.px(14.0))
                .font(font(Weight::Medium))
                .color(tint)
                .wrapping(Wrapping::None)
        ]
        .spacing(m.px(7.0))
        .align_y(Alignment::Center);
        if season.total > 0 && season.watched >= season.total {
            name = name.push(
                icon_text_with_size(Icon::Check, m.px(11.0)).color(signal()),
            );
        } else if season.watched > 0 {
            name = name.push(
                label(
                    format!("{}/{}", season.watched, season.total),
                    m.px(10.0),
                )
                .color(word::soft()),
            );
        }
        let ring = draw.ring(draw.focused(focus));
        let tab = container(name)
            .center_y(m.px(34.0))
            .padding([0.0, m.px(12.0)]);
        // The underline is as wide as its tab.
        tabs = tabs.push(
            container(stack![
                button(tab).padding(0).on_press(draw.press(focus)).style(
                    move |_, _| button::Style {
                        background: None,
                        text_color: tint,
                        border: ring,
                        ..Default::default()
                    }
                ),
                container(
                    container(Space::new())
                        .width(Length::Fill)
                        .height(m.px(2.0))
                        .style(move |_| container::Style {
                            background: shown.then(|| signal().into()),
                            ..Default::default()
                        })
                )
                .align_bottom(Length::Fill),
            ])
            .id(focus_id(focus)),
        );
    }
    let list = scrollable(tabs)
        .id(tabs_id())
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::hidden(),
        ))
        .width(Length::Fill);
    let mut content = row![list].align_y(Alignment::Center);
    // Only while a tab has focus: the one thing here a label cannot say.
    if m.width >= m.px(520.0) && draw.focus.is_some_and(|focus| focus.row == at)
    {
        content = content.push(
            container(
                label("OK for season options", m.px(10.0)).color(word::soft()),
            )
            .padding([0.0, m.px(12.0)]),
        );
    }
    container(content).id(row_id(at)).width(m.width).into()
}

fn rail_row<'a>(draw: &Draw<'a>, rail: &Rail) -> Element<'a, UiMessage> {
    let m = &draw.m;
    let at = CouchRow::Section { kind: rail.kind };
    let pinned = rail.pinned();
    let total = rail.len() - pinned;
    let visible = m.visible(rail);
    let focused = draw
        .focus
        .filter(|focus| focus.row == at)
        .map(|focus| (focus.index as usize).saturating_sub(pinned));
    let detail = &draw.state.domains.ui.state.tenfoot_detail;
    let entered = detail.windows.iter().any(|(kind, _)| *kind == rail.kind);
    let first = super::window_start(
        detail.window(rail.kind),
        focused
            .or(rail
                .selected
                .filter(|_| !entered)
                .map(|i| i.saturating_sub(pinned)))
            .unwrap_or(detail.window(rail.kind)),
        total,
        visible,
    );
    let mut content = Column::new().spacing(m.px(8.0));
    if let Some(title) = &rail.title {
        let caption = heading(title.clone(), m);
        let title: Element<'a, UiMessage> =
            if matches!(rail.cards, Cards::People(_)) {
                credits::glass::heading(caption, m.unit)
            } else {
                caption.width(Length::Fill).into()
            };
        let mut heading = row![title].align_y(Alignment::Center).width(m.width);
        if let Some(index) = focused.filter(|_| total > visible) {
            heading = heading.push(
                label(format!("{} of {total}", index + 1), m.px(10.0))
                    .color(word::soft()),
            );
        }
        content = content.push(heading);
    }
    let width = m.card(rail);
    let initials = matches!(&rail.cards,Cards::People(people) if people.iter().all(|card|card.image.is_none()));
    let side = m.label_width(rail);
    let mut evidence = None;
    if let Cards::Films(credit) = &rail.cards {
        let mut heading = column![
            label(credit.lead.to_owned(), m.px(12.))
                .font(font(Weight::Medium))
                .color(signal())
        ]
        .spacing(m.px(4.));
        if credit.team.is_empty() {
            heading = heading.push(words(
                draw,
                &credit.title,
                17.,
                4,
                word::text(),
                Treatment::Title,
            ));
        } else {
            for fact in &credit.team {
                heading = heading
                    .push(words(
                        draw,
                        &fact.label,
                        11.,
                        2,
                        word::soft(),
                        Treatment::Synopsis,
                    ))
                    .push(words(
                        draw,
                        &fact.value,
                        14.,
                        2,
                        word::text(),
                        Treatment::Title,
                    ));
            }
        }
        if let Some(summary) = credit.summary() {
            heading = heading.push(words(
                draw,
                &summary,
                12.,
                3,
                word::soft(),
                Treatment::Synopsis,
            ));
        }
        if credit.has_about() {
            let focus = CouchFocus {
                row: at,
                index: u32::from(credit.has_all()),
            };
            let ring = draw.ring(draw.focused(focus));
            let action =
                button(label("About  ›".to_owned(), m.px(13.)).color(signal()))
                    .padding([m.px(8.), m.px(12.)])
                    .on_press(draw.press(focus))
                    .style(move |_, _| button::Style {
                        background: Some(tone::selected().into()),
                        border: ring,
                        ..Default::default()
                    });
            heading = heading.push(container(action).id(focus_id(focus)));
        }
        if credit.has_all() {
            let focus = CouchFocus { row: at, index: 0 };
            let ring = draw.ring(draw.focused(focus));
            let action =
                button(label("Clear selection", m.px(12.)).color(word::soft()))
                    .padding([m.px(8.), m.px(12.)])
                    .on_press(draw.press(focus))
                    .style(move |_, _| button::Style {
                        background: None,
                        border: ring,
                        ..Default::default()
                    });
            heading = heading.push(container(action).id(focus_id(focus)));
        }
        if let Some(status) = credit.status() {
            heading = heading.push(words(
                draw,
                status,
                11.,
                4,
                word::soft(),
                Treatment::Synopsis,
            ));
        }
        if side > 0. {
            evidence = Some(heading.width(side - m.px(12.)))
        } else {
            content = content.push(heading.width(Length::Fill));
        }
    }
    // One card past the last whole one shows that the rail goes on.
    let drawn = first..(first + visible + 1).min(total);
    let mut cards = Row::new().spacing(m.px(12.0));
    if matches!(&rail.cards, Cards::Films(credit) if !credit.has_all()) {
        cards = cards.align_y(Alignment::Center);
    }
    for index in drawn {
        let focus = CouchFocus {
            row: at,
            index: (index + pinned) as u32,
        };
        let card = match &rail.cards {
            Cards::Episodes(episodes) => episode(
                draw,
                &episodes[index],
                rail.selected == Some(index),
                draw.focused(focus),
                width,
            ),
            Cards::People(people) => {
                let selected =
                    credits::portrait_row(draw.state).is_some_and(|r| {
                        r.chosen_at(people[index].tmdb, rail.kind, index)
                    });
                person(
                    draw,
                    &people[index],
                    draw.focused(focus),
                    width,
                    initials,
                    selected,
                )
            }
            Cards::Films(credit) => {
                match_film(draw, credit, index, draw.focused(focus), width)
            }
        };
        cards = cards.push(
            container(
                button(card).padding(0).on_press(draw.press(focus)).style(
                    |_, _| button::Style {
                        background: None,
                        text_color: word::text(),
                        ..Default::default()
                    },
                ),
            )
            .id(focus_id(focus)),
        );
    }
    let strip = container(cards).width(Length::Fill).clip(true);
    content = if let Some(heading) = evidence {
        content.push(
            row![heading, strip]
                .align_y(Alignment::Center)
                .spacing(m.px(12.))
                .width(Length::Fill),
        )
    } else {
        content.push(strip)
    };
    let body = if matches!(rail.cards, Cards::Films(_)) {
        credits::glass::band(content.into(), m.unit, m.px(10.))
    } else {
        content.into()
    };
    let row = container(body).id(row_id(at)).width(Length::Fill).into();
    if let Cards::Films(credit) = &rail.cards {
        let row = if credit.person().is_none() {
            column![row, iced::widget::Space::new().height(m.px(18.0))].into()
        } else {
            row
        };
        credits::drawer::reveal(credit, row, m.unit)
    } else {
        row
    }
}

/// A picture with its focus ring over it, so the text under it never shifts.
/// The ring is as round as the picture.
fn picture<'a>(
    draw: &Draw<'a>,
    image: Element<'a, UiMessage>,
    marks: Option<Element<'a, UiMessage>>,
    selected: bool,
    focused: bool,
    size: (f32, f32),
) -> Element<'a, UiMessage> {
    let mut border = draw.ring(focused);
    border.radius = if size.0 == size.1 {
        size.0 * 0.5
    } else {
        corner(size.into())
    }
    .into();
    if selected && !focused {
        border.color = signal().scale_alpha(0.55);
        border.width = draw.m.px(1.0);
    }
    let ring =
        container(Space::new())
            .width(size.0)
            .height(size.1)
            .style(move |_| container::Style {
                border,
                ..Default::default()
            });
    stack![image, marks.unwrap_or_else(|| Space::new().into()), ring].into()
}

fn episode<'a>(
    draw: &Draw<'a>,
    card: &EpisodeCard,
    selected: bool,
    focused: bool,
    width: f32,
) -> Element<'a, UiMessage> {
    let m = &draw.m;
    let size = (width, width * 9.0 / 16.0);
    let image = image_for(card.id.to_uuid())
        .iid(card.still)
        .skip_request(card.still.is_none())
        .request_size(ImageSize::thumbnail())
        .display_size(size.0, size.1)
        .priority(if focused {
            Priority::Visible
        } else {
            Priority::Preload
        })
        .placeholder(Icon::Clapperboard)
        .hover_scale_enabled(false)
        .tight_bounds()
        .no_animation()
        .item_identity(format!("tenfoot-detail:{}", card.id.to_uuid()));
    let marks: Option<Element<'a, UiMessage>> = if card.progress >= 1.0 {
        Some(
            container(
                container(
                    icon_text_with_size(Icon::Check, m.px(11.0))
                        .color(signal()),
                )
                .center(m.px(18.0))
                .style(|_| {
                    container::background(tone::canvas().scale_alpha(0.8))
                }),
            )
            .width(size.0)
            .align_right(size.0)
            .padding(m.px(6.0))
            .into(),
        )
    } else if card.progress > 0.0 {
        Some(
            // It ends where the round corners begin.
            container(line(
                card.progress,
                m.px(3.0),
                word::text(),
                amount_on_slate(),
            ))
            .width(size.0)
            .align_bottom(size.1)
            .padding([0.0, corner(size.into())])
            .into(),
        )
    } else {
        None
    };
    let meta = card
        .minutes
        .map(super::data::length)
        .into_iter()
        .chain(card.badge.clone())
        .collect::<Vec<_>>()
        .join(" · ");
    column![
        picture(draw, image.into(), marks, selected, focused, size),
        Space::new().height(m.px(2.0)),
        lines(draw, &card.title, 12.0, 1, word::text(), Treatment::Title),
        lines(draw, &meta, 10.0, 1, word::soft(), Treatment::Synopsis),
        lines(
            draw,
            &card.synopsis,
            10.0,
            2,
            word::soft(),
            Treatment::Synopsis
        ),
    ]
    .spacing(m.px(2.0))
    .width(width)
    .into()
}

fn match_film<'a>(
    draw: &Draw<'a>,
    credit: &credits::Row,
    index: usize,
    focused: bool,
    width: f32,
) -> Element<'a, UiMessage> {
    let m = &draw.m;
    let portrait_row = credit.has_all()
        && credit
            .films
            .iter()
            .any(|item| !matches!(item.link.media_id, MediaID::Episode(_)));
    let Some(film) = credit.films.get(index) else {
        if credit.has_all() {
            let height = width * if portrait_row { 1.5 } else { 9. / 16. };
            let face = components::see_all(width, height, m.unit, focused);
            return picture(draw, face, None, false, focused, (width, height));
        }
        let border = draw.ring(focused);
        return container(
            label(credit.action_label(index).to_owned(), m.px(12.))
                .color(if focused { word::text() } else { signal() }),
        )
        .center_x(width)
        .center_y(m.px(40.))
        .style(move |_| container::Style {
            border,
            ..Default::default()
        })
        .into();
    };
    let still = matches!(film.link.media_id, MediaID::Episode(_));
    // One answer can use the free space beside the cover. Reserve room
    // for the clear action when this is a person the viewer picked.
    let single =
        !credit.has_all() && credit.films.len() == 1 && m.width >= m.px(620.);
    let art_width = if single && still { m.px(166.) } else { width };
    let height = art_width * if still { 9. / 16. } else { 1.5 };
    let image =
        credits::art::poster(credit, index, art_width, height, m.unit, true);
    if single {
        let last = if credit.person().is_some() {
            width + m.px(12.)
        } else {
            0.
        };
        let side = if credit.offset() > 0 || !credit.team.is_empty() {
            196.
        } else {
            148.
        };
        let space = (m.width - m.px(side + 12. + 18. + 20.) - art_width - last)
            .max(m.px(76.));
        let mut caption = column![words(
            draw,
            &film.title,
            16.,
            3,
            if focused { signal() } else { word::text() },
            Treatment::Title
        ),]
        .spacing(m.px(4.))
        .width(space.min(m.px(290.)));
        if !film.timing.is_empty() {
            caption = caption.push(words(
                draw,
                &film.timing,
                12.,
                2,
                word::soft(),
                Treatment::Synopsis,
            ));
        }
        if let Some(role) = &film.job {
            caption = caption.push(words(
                draw,
                role,
                12.,
                3,
                signal(),
                Treatment::Synopsis,
            ));
        }
        return row![
            picture(draw, image, None, false, focused, (art_width, height)),
            caption
        ]
        .align_y(Alignment::Center)
        .spacing(m.px(16.))
        .into();
    }
    let (image, height) = if still && portrait_row {
        let height = width * 1.5;
        let radius = corner((width, height).into());
        let centered = container(image).center_x(width).center_y(height).style(
            move |_| container::Style {
                background: Some(tone::raised().into()),
                border: Border::default().rounded(radius),
                ..Default::default()
            },
        );
        (centered.into(), height)
    } else {
        (image, height)
    };
    let mut cell = column![
        picture(draw, image, None, false, focused, (width, height)),
        Space::new().height(m.px(3.)),
        words(draw, &film.title, 12., 2, word::text(), Treatment::Title),
    ]
    .spacing(m.px(2.))
    .width(width);
    if !film.timing.is_empty() {
        cell = cell.push(words(
            draw,
            &film.timing,
            11.,
            2,
            word::soft(),
            Treatment::Synopsis,
        ));
    }
    if let Some(role) = &film.job {
        cell =
            cell.push(words(draw, role, 11., 2, signal(), Treatment::Synopsis));
    }
    cell.into()
}

/// Guest, cast or crew member. A selected person keeps a quiet ring when
/// the viewer moves into their other titles.
fn person<'a>(
    draw: &Draw<'a>,
    card: &PersonCard,
    focused: bool,
    width: f32,
    initials: bool,
    selected: bool,
) -> Element<'a, UiMessage> {
    let m = &draw.m;
    let size = if initials {
        let diameter = width.min(m.px(76.));
        (diameter, diameter)
    } else {
        (width, width * 1.5)
    };
    let image = image_for(card.media)
        .iid(card.image)
        .skip_request(card.image.is_none())
        .request_size(ImageSize::profile())
        .display_size(size.0, size.1)
        .priority(if focused {
            Priority::Visible
        } else {
            Priority::Preload
        })
        .placeholder(Icon::User)
        .initials_for(&card.name)
        .hover_scale_enabled(false)
        .tight_bounds()
        .no_animation()
        .item_identity(format!("tenfoot-detail:{}", card.key));
    let image = if initials {
        image.radius(size.0 * 0.5)
    } else {
        image
    };
    let radius = if initials {
        size.0 / 2.
    } else {
        corner(size.into())
    };
    let focus = focused.then(|| draw.ring(true));
    let edge = credits::glass::rim(size, radius, selected, m.unit, focus);
    let card = column![
        stack![image.artwork(false), edge],
        Space::new().height(m.px(2.0)),
        words(
            draw,
            &card.name,
            12.0,
            2,
            if selected { signal() } else { word::text() },
            Treatment::PersonName
        ),
        words(
            draw,
            &card.role,
            10.0,
            2,
            word::soft(),
            Treatment::PersonRole
        ),
    ]
    .spacing(m.px(2.0))
    .align_x(Alignment::Center)
    .width(width);
    if selected {
        card.push(credits::stage::stem(m.unit, width, m.px(16.)))
            .into()
    } else {
        card.into()
    }
}

/// The whole synopsis and the facts; the hero shows only its first lines.
fn about<'a>(draw: &Draw<'a>, page: &Page) -> Element<'a, UiMessage> {
    let m = &draw.m;
    let mut facts = Column::new().spacing(m.px(5.0));
    for (name, value) in &page.facts {
        facts = facts.push(
            row![
                label(name.clone(), m.px(10.0))
                    .color(word::soft())
                    .width(m.px(84.0)),
                label(value.clone(), m.px(10.0))
                    .wrapping(Wrapping::WordOrGlyph)
                    .width(Length::Fill),
            ]
            .spacing(m.px(10.0)),
        );
    }
    let overview = page.overview.as_ref().map(|overview| {
        label(overview.clone(), m.px(12.0))
            .line_height(1.45)
            .wrapping(Wrapping::WordOrGlyph)
    });
    let content: Element<'a, UiMessage> = match overview {
        Some(overview) if m.width >= m.px(460.0) => row![
            overview.width(Length::FillPortion(3)),
            facts.width(Length::FillPortion(2)),
        ]
        .spacing(m.px(28.0))
        .into(),
        Some(overview) => column![overview.width(Length::Fill), facts]
            .spacing(m.px(14.0))
            .into(),
        None => facts.into(),
    };
    let body = container(content)
        .width(Length::Fill)
        .padding([m.px(10.0), m.px(3.0)]);
    let width = m.width.to_bits();
    let media = page.media;
    let body = measure::observe_height(
        body.into(),
        format!("detail-about:{media:?}:{width}"),
        0.0,
        move |height| {
            media.map(|media| {
                Message::AboutMeasured {
                    media,
                    width,
                    height,
                }
                .into()
            })
        },
    );
    let pages = super::about_pages(draw.state, page) as f32;
    let target =
        draw.focus
            .filter(|focus| focus.row == CouchRow::About)
            .map(|focus| {
                (
                    focus_id(focus),
                    Rectangle {
                        x: 0.0,
                        y: focus.index as f32 / pages,
                        width: 1.0,
                        height: 1.0 / pages,
                    },
                )
            });
    container(
        column![
            heading("About".into(), m),
            // Room for the ring this draws around what is being read.
            container(measure::focus_fraction(body, target, m.px(0.5)))
                .padding(m.px(2.0)),
        ]
        .spacing(m.px(8.0)),
    )
    .id(row_id(CouchRow::About))
    .width(m.width)
    .into()
}

/// What waits behind `⋯`, a season's own controls or the trailers: full names,
/// one under another, and why any is off.
fn options_panel<'a>(
    draw: &Draw<'a>,
    page: &Page,
    options: Options,
) -> Element<'a, UiMessage> {
    let m = &draw.m;
    let (title, detail) = match options.panel {
        Panel::More => (page.title.clone(), None),
        Panel::Trailers => ("Trailers".into(), Some(page.title.clone())),
        Panel::Season => {
            let seasons = page.seasons.as_ref();
            let shown =
                seasons.and_then(|seasons| seasons.tabs.get(seasons.shown?));
            (
                shown.map_or_else(|| "Season".into(), |tab| tab.label.clone()),
                shown.and_then(|tab| {
                    ferrex_presentation::watch_actions::watch_badge(
                        tab.watched,
                        tab.total,
                        0,
                    )
                }),
            )
        }
    };
    let slots = options.slots(page);
    let mut list = Column::new().spacing(m.px(4.0));
    let connection_index = slots.len();
    for (index, (mark, control)) in slots.into_iter().enumerate() {
        let icon = control.icon(mark);
        let tint = control_tint(control, false);
        let mut copy =
            column![label(control.label.clone(), m.px(12.0)).color(tint)];
        if let Some(reason) = &control.reason {
            copy = copy
                .push(label(reason.clone(), m.px(10.0)).color(word::soft()));
        }
        let ring = draw.ring(options.index == index);
        let drawn = draw.drawn;
        list = list.push(
            container(
                button(
                    row![
                        icon_text_with_size(icon, m.px(BAR_ICON))
                            .color(mark_tint(mark, control, tint)),
                        copy.width(Length::Fill),
                    ]
                    .spacing(m.px(10.0))
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([m.px(9.0), m.px(12.0)])
                .on_press(Message::PressOption { index, drawn }.into())
                .style(move |_, status| button::Style {
                    background: matches!(status, button::Status::Hovered)
                        .then(|| tone::selected().into()),
                    text_color: word::text(),
                    border: ring,
                    ..Default::default()
                }),
            )
            .id(option_id(index)),
        );
    }
    if options.panel == Panel::More {
        let ring = draw.ring(options.index == connection_index);
        let caller = draw.state.domains.ui.state.navigation.caller();
        list = list.push(
            container(
                button(
                    row![
                        icon_text_with_size(Icon::Waypoints, m.px(BAR_ICON))
                            .color(signal()),
                        label("Connections", m.px(12.)).color(word::text()),
                    ]
                    .spacing(m.px(10.))
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([m.px(9.), m.px(12.)])
                .on_press(Message::Connections(caller).into())
                .style(move |_, status| button::Style {
                    background: matches!(status, button::Status::Hovered)
                        .then(|| tone::selected().into()),
                    text_color: word::text(),
                    border: ring,
                    ..Default::default()
                }),
            )
            .id(option_id(connection_index)),
        );
    }
    let mut top = column![heading(title, m)];
    if let Some(detail) = detail {
        top = top.push(label(detail, m.px(10.0)).color(word::soft()));
    }
    let list = scrollable(column![top, list].spacing(m.px(10.0)))
        .id(options_id())
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::hidden(),
        ));
    let panel = container(list)
        .width(m.px(300.0).min(m.width))
        .max_height(m.height * 0.86)
        .padding(m.px(16.0))
        .style(|_| container::Style {
            background: Some(tone::panel().into()),
            border: Border {
                color: components::edge(),
                width: 1.0,
                ..Default::default()
            },
            ..Default::default()
        });
    opaque(
        mouse_area(container(opaque(panel)).center(Length::Fill).style(|_| {
            container::Style {
                background: Some(Color::BLACK.scale_alpha(0.6).into()),
                ..Default::default()
            }
        }))
        .on_press(Message::CloseOptions.into()),
    )
}

fn lighter(color: Color) -> Color {
    Color {
        r: color.r + (1.0 - color.r) * 0.1,
        g: color.g + (1.0 - color.g) * 0.1,
        b: color.b + (1.0 - color.b) * 0.1,
        a: color.a,
    }
}

fn heading<'a>(title: String, m: &Metrics) -> iced::widget::Text<'a> {
    label(title, m.px(16.0)).font(font(Weight::Medium))
}

/// `text` in at most `count` lines.
fn words<'a>(
    draw: &Draw<'a>,
    text: &str,
    size: f32,
    count: usize,
    color: Color,
    treatment: Treatment,
) -> Element<'a, UiMessage> {
    card_text::styled(
        Some(card_text::cache(draw.state)),
        text.to_owned(),
        draw.m.px(size),
        count,
        color,
        treatment,
    )
}

/// [`words`], always `count` lines tall so the cards of a rail line up.
fn lines<'a>(
    draw: &Draw<'a>,
    text: &str,
    size: f32,
    count: usize,
    color: Color,
    treatment: Treatment,
) -> Element<'a, UiMessage> {
    let leading = match treatment {
        Treatment::Synopsis => 1.36,
        _ => 1.2,
    };
    container(words(draw, text, size, count, color, treatment))
        .height((draw.m.px(size) * leading * count as f32).ceil())
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genres_make_room_for_which_source_plays_it() {
        let meta = ["2018", "1h 55m", "Science Fiction", "Horror"];
        let meta = meta.map(String::from);
        let words = "From North TV";
        let wide = |line: &str| label_width(line, 24.0, font(Weight::Normal));
        let facts = |room| beside(&meta, words, 24.0, room);
        let all = meta.join(BETWEEN);
        let room = wide(&format!("{all}{BETWEEN}{words}"));
        assert_eq!(facts(room), all);
        assert_eq!(facts(room - 1.0), meta[..3].join(BETWEEN));
        // The words stay whole, and take more than one line if they must.
        assert_eq!(facts(wide(words)), "");
    }
}
