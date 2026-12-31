//! Width-aware native captions. The retained Iced tree keeps the shaped
//! paragraph when a poster changes texture, hover or watch progress.
use crate::domains::ui::{
    messages::UiMessage,
    widgets::keyboard_action::{Ring, media_card},
};
use ferrex_player_kit::word;
use iced::{
    Color, Element, Font, Length, Rectangle, Size,
    advanced::{
        Layout, Widget, layout, mouse, renderer,
        text::{LineHeight, Shaping, Text, Wrapping},
        widget::{Operation, Tree, text as native, tree},
    },
    widget::column,
};

type Paragraph = <iced::Renderer as iced::advanced::text::Renderer>::Paragraph;
type Label = native::State<Paragraph>;

use crate::{common::messages::ContentTaskAuthority, state::State};
use std::{cell::RefCell, collections::VecDeque};

const CAPACITY: usize = 128;
const MAX_CONTENT_BYTES: usize = 1024;

/// A role changes both glyph metrics and the truncation boundary. Include
/// it in the retained shape so a reused card cannot inherit the wrong cut.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Treatment {
    #[default]
    Label,
    /// Factual metadata is shortened between facts, preserving units.
    Facts,
    Heading,
    /// A heading that stays in Inter. The app ships one variable Inter, which
    /// the text stack matches by its nominal weight: asked for Semibold it
    /// takes any other typeface with exactly that, where Medium has none to
    /// prefer.
    Title,
    Synopsis,
    // Keep the portrait's two captions on the same axis as its image.
    PersonName,
    PersonRole,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Key {
    treatment: Treatment,
    content: String,
    size: u32,
    width: u32,
    lines: usize,
}
#[derive(Debug, Default)]
struct Retained {
    authority: Option<ContentTaskAuthority>,
    paragraphs: VecDeque<(Key, Shaped)>,
    #[cfg(debug_assertions)]
    profile: Profile,
}
#[derive(Debug, Default, Clone, Copy)]
pub struct Profile {
    pub lookups: u64,
    pub hits: u64,
    pub layouts: u64,
    pub layout_ns: u64,
    pub entries: usize,
}
#[derive(Debug, Default)]
pub struct Cache(RefCell<Retained>);
impl Cache {
    pub(super) fn profile(&self) -> Profile {
        let retained = self.0.borrow();
        #[cfg(debug_assertions)]
        let profile = retained.profile;
        #[cfg(not(debug_assertions))]
        let profile = Profile::default();
        Profile {
            entries: retained.paragraphs.len(),
            ..profile
        }
    }
    pub(super) fn authorize(&self, state: &State) {
        let mut retained = self.0.borrow_mut();
        if retained
            .authority
            .as_ref()
            .is_some_and(|a| a.is_current(state))
        {
            return;
        }
        retained.paragraphs.clear();
        retained.authority = ContentTaskAuthority::capture(state)
            .filter(|a| a.is_current(state));
    }
    fn get(&self, key: &Key) -> Option<Shaped> {
        let mut retained = self.0.borrow_mut();
        #[cfg(debug_assertions)]
        {
            retained.profile.lookups += 1;
        }
        let index = retained.paragraphs.iter().position(|(k, _)| k == key)?;
        let entry = retained.paragraphs.remove(index)?;
        let paragraph = entry.1.clone();
        retained.paragraphs.push_back(entry);
        #[cfg(debug_assertions)]
        {
            retained.profile.hits += 1;
        }
        Some(paragraph)
    }
    fn put(&self, key: Key, paragraph: Shaped) {
        let mut retained = self.0.borrow_mut();
        if retained.authority.is_none() {
            return;
        }
        if let Some(index) =
            retained.paragraphs.iter().position(|(k, _)| *k == key)
        {
            retained.paragraphs.remove(index);
        }
        if retained.paragraphs.len() == CAPACITY {
            retained.paragraphs.pop_front();
        }
        retained.paragraphs.push_back((key, paragraph));
    }
}

/// Reuse paragraphs on reentry only while the catalogue grant is current.
pub(crate) fn cache(state: &State) -> &Cache {
    let cache = &super::retained(state).card_text;
    cache.authorize(state);
    cache
}

pub(crate) const CAPTION_HEIGHT: f32 = 15. * 2. * 1.2 + 2. + 13. * 1.2;

/// A poster and its caption form one keyboard stop. The image retains
/// its own pointer routes for Play and the flip menu. Only the adjacent
/// caption button forwards clicks to Details.
pub(crate) fn poster<'a>(
    image: impl Into<Element<'a, UiMessage>>,
    caption: Element<'a, UiMessage>,
    width: f32,
    scale: f32,
    details: Option<(
        iced::widget::Id,
        UiMessage,
        crate::domains::ui::menu::DesktopMenu,
        Ring,
    )>,
) -> Element<'a, UiMessage> {
    use iced::widget::button;
    let image: Element<'a, UiMessage> = image.into();
    let card = |caption: Element<'a, UiMessage>| {
        column![image, caption].width(width).spacing(8. * scale)
    };
    let Some((id, open, menu, ring)) = details else {
        return card(caption).into();
    };
    let caption = button(caption)
        .width(Length::Fill)
        .padding(0)
        .on_press(open.clone())
        .style(move |_, status| button::Style {
            background: match status {
                button::Status::Hovered => {
                    Some(Color::WHITE.scale_alpha(0.065).into())
                }
                button::Status::Pressed => {
                    Some(Color::WHITE.scale_alpha(0.12).into())
                }
                _ => None,
            },
            ..Default::default()
        });
    media_card(card(caption.into()), open, scale, id, Some(menu), ring)
}

/// Visible lines never exceed the caller's budget. The outer card reserves
/// its full stride, including the metadata slot, before the image arrives.
pub(crate) fn caption<'a, Message: 'a>(
    cache: Option<&'a Cache>,
    title: String,
    metadata: String,
    scale: f32,
    treatment: Treatment,
) -> Element<'a, Message> {
    column![
        if treatment == Treatment::PersonRole {
            styled(
                cache,
                title,
                15. * scale,
                2,
                word::text(),
                Treatment::PersonName,
            )
        } else {
            bounded_text(cache, title, 15. * scale, 2, word::text())
        },
        styled(cache, metadata, 13. * scale, 1, word::soft(), treatment),
    ]
    .spacing(2. * scale)
    .width(Length::Fill)
    .into()
}

pub(crate) fn facts<'a, Message: 'a>(
    cache: Option<&'a Cache>,
    content: String,
    size: f32,
    color: Color,
) -> Element<'a, Message> {
    styled(cache, content, size, 1, color, Treatment::Facts)
}

pub(crate) fn bounded_text<'a, Message: 'a>(
    cache: Option<&'a Cache>,
    content: String,
    size: f32,
    lines: usize,
    color: Color,
) -> Element<'a, Message> {
    styled(cache, content, size, lines, color, Treatment::Label)
}

pub(crate) fn styled<'a, Message: 'a>(
    cache: Option<&'a Cache>,
    content: String,
    size: f32,
    lines: usize,
    color: Color,
    treatment: Treatment,
) -> Element<'a, Message> {
    Element::new(BoundedText {
        treatment,
        content: if content.contains(['\r', '\n']) {
            content.replace(['\r', '\n'], " ")
        } else {
            content
        },
        cache,
        size,
        lines: lines.max(1),
        color,
    })
}

struct BoundedText<'a> {
    treatment: Treatment,
    cache: Option<&'a Cache>,
    content: String,
    size: f32,
    lines: usize,
    color: Color,
}

#[derive(Debug, Clone, Default)]
struct Shaped {
    full: Label,
    shortened: Option<Label>,
    treatment: Treatment,
}

impl Shaped {
    fn visible(&self) -> &Label {
        self.shortened.as_ref().unwrap_or(&self.full)
    }

    fn update(&mut self, label: &BoundedText<'_>, width: f32) -> bool {
        // One extra line detects overflow without laying out an entire synopsis.
        let (weight, leading) = match label.treatment {
            Treatment::Label | Treatment::PersonRole | Treatment::Facts => {
                (iced::font::Weight::Normal, 1.2)
            }
            Treatment::Heading => (iced::font::Weight::Semibold, 1.2),
            Treatment::Title | Treatment::PersonName => {
                (iced::font::Weight::Medium, 1.2)
            }
            Treatment::Synopsis => (iced::font::Weight::Normal, 1.36),
        };
        let line = label.size * leading;
        let text = Text {
            content: label.content.as_str(),
            bounds: Size::new(width, (label.lines + 1) as f32 * line),
            size: label.size.into(),
            line_height: LineHeight::Relative(leading),
            font: Font {
                weight,
                ..Font::with_name("Inter")
            },
            align_x: match label.treatment {
                Treatment::PersonName | Treatment::PersonRole => {
                    iced::widget::text::Alignment::Center
                }
                _ => Default::default(),
            },
            align_y: iced::alignment::Vertical::Top,
            shaping: Shaping::Advanced,
            wrapping: Wrapping::WordOrGlyph,
        };
        if !self.full.update(text) && self.treatment == label.treatment {
            return false;
        }
        self.treatment = label.treatment;
        self.shortened = None;
        let mut runs = self.full.raw().buffer().layout_runs();
        let Some(last) = runs.nth(label.lines - 1) else {
            return true;
        };
        if runs.next().is_none() {
            return true;
        }
        if label.treatment == Treatment::Facts {
            // Measure again after dropping each complete low-priority fact.
            // The full text remains available to accessibility operations.
            let mut shortened = Label::default();
            let mut candidate = label.content.as_str();
            while let Some((head, _)) = candidate.rsplit_once(" · ") {
                candidate = head;
                shortened.update(text.with_content(head));
                if shortened.raw().buffer().layout_runs().nth(1).is_none() {
                    self.shortened = Some(shortened);
                    return true;
                }
            }
        }
        // Cosmic Text returns byte ranges of the shaped clusters. Keep the
        // logical prefix (also for RTL) and leave room for the ellipsis.
        let mut end =
            last.glyphs.iter().map(|g| g.end).max().unwrap_or_default();
        let mut shortened = Label::default();
        loop {
            let head = label.content[..end].trim_end();
            let candidate = format!("{head}…");
            shortened.update(text.with_content(candidate.as_str()));
            if shortened
                .raw()
                .buffer()
                .layout_runs()
                .nth(label.lines)
                .is_none()
            {
                break;
            }
            let Some(previous) = last
                .glyphs
                .iter()
                .filter(|g| g.start < head.len())
                .map(|g| g.start)
                .max()
            else {
                shortened.update(text.with_content("…"));
                break;
            };
            end = previous;
        }
        self.shortened = Some(shortened);
        true
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for BoundedText<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Shaped>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Shaped::default())
    }
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        _: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<Shaped>();
        let width = limits.max().width.max(1.);
        let key = || Key {
            treatment: self.treatment,
            content: self.content.clone(),
            size: self.size.to_bits(),
            width: width.to_bits(),
            lines: self.lines,
        };
        let cache = self
            .cache
            .filter(|_| self.content.len() <= MAX_CONTENT_BYTES);
        if let Some(cache) = cache
            && state.full.content() != self.content
            && let Some(cached) = cache.get(&key())
        {
            *state = cached;
        }
        #[cfg(debug_assertions)]
        let started = std::time::Instant::now();
        let changed = state.update(self, width);
        if let Some(cache) = cache {
            #[cfg(debug_assertions)]
            {
                let mut retained = cache.0.borrow_mut();
                retained.profile.layouts += 1;
                retained.profile.layout_ns +=
                    started.elapsed().as_nanos() as u64;
            }
            if changed {
                cache.put(key(), state.clone());
            }
        }
        layout::Node::new(limits.resolve(
            Length::Fill,
            Length::Shrink,
            state.visible().min_bounds(),
        ))
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if let Some(clip) = viewport.intersection(&bounds) {
            native::draw(
                renderer,
                style,
                bounds,
                tree.state.downcast_ref::<Shaped>().visible().raw(),
                native::Style {
                    color: Some(self.color),
                },
                &clip,
            );
        }
    }
    fn operate(
        &mut self,
        _: &mut Tree,
        layout: Layout<'_>,
        _: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.text(None, layout.bounds(), &self.content);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn label(content: &str) -> BoundedText<'static> {
        BoundedText {
            treatment: Treatment::Label,
            cache: None,
            content: content.into(),
            size: 15.,
            lines: 2,
            color: Color::WHITE,
        }
    }
    #[test]
    fn facts_fit_as_whole_values_and_recover_when_widened() {
        let mut shape = Shaped::default();
        let fact = BoundedText {
            treatment: Treatment::Facts,
            lines: 1,
            ..label("2h 14m · 2022 · PG-13 · 8.7/10")
        };
        for width in [110., 76., 152., 210., 500.] {
            assert!(shape.update(&fact, width));
            let visible = shape.visible().content();
            assert!(
                matches!(
                    visible,
                    "2h 14m"
                        | "2h 14m · 2022"
                        | "2h 14m · 2022 · PG-13"
                        | "2h 14m · 2022 · PG-13 · 8.7/10"
                ),
                "{visible}"
            );
            assert_eq!(shape.visible().raw().buffer().layout_runs().count(), 1);
        }
        assert_eq!(shape.visible().content(), fact.content);
    }

    #[test]
    fn overflowing_titles_reflow_by_width_and_recover_the_full_name() {
        let mut shape = Shaped::default();
        let name = label(
            "Amélie · The very long and extraordinary voyage of 千と千尋 to a faraway island",
        );
        assert!(shape.update(&name, 126.));
        let clipped = shape.visible().content();
        assert!(clipped.starts_with("Amélie"));
        assert!(clipped.ends_with('…'));
        assert!(shape.visible().raw().buffer().layout_runs().count() <= 2);
        assert!(!shape.update(&name, 126.));
        assert!(shape.update(&name, 1200.));
        assert_eq!(shape.visible().content(), name.content);
        let next = label("千と千尋の神隠し");
        assert!(shape.update(&next, 180.));
        assert_eq!(shape.visible().content(), next.content);
    }

    #[test]
    fn narrow_text_gets_more_characters_than_wide_text() {
        let mut shape = Shaped::default();
        let narrow = label("iiiiiiiiiiiiiiiiiiiiiiiiiiiiii");
        shape.update(&narrow, 95.);
        assert_eq!(shape.visible().content(), narrow.content);
        let wide = label("WWWWWWWWWWWWWWWWWWWWWWWWWWWWWW");
        shape.update(&wide, 95.);
        assert!(shape.visible().content().ends_with('…'));
        assert!(shape.visible().min_bounds().height <= 36.1);
    }
}
