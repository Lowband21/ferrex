//! Bounded native paragraph reuse when virtual Wide rows leave and reenter view.
use crate::{common::messages::ContentTaskAuthority, state::State};
use iced::{
    Color, Element, Length, Rectangle, Size,
    advanced::{
        Layout, Widget, layout, mouse, renderer,
        widget::{Operation, Tree, tree},
    },
    widget::text,
};
use std::{cell::RefCell, collections::VecDeque};

type Paragraph = <iced::Renderer as iced::advanced::text::Renderer>::Paragraph;
type NativeState = iced::advanced::widget::text::State<Paragraph>;
const CAPACITY: usize = 128;
const MAX_CONTENT_BYTES: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Key {
    content: String,
    size: u32,
    width: u32,
    height: u32,
}
#[derive(Debug, Default)]
struct Retained {
    authority: Option<ContentTaskAuthority>,
    paragraphs: VecDeque<(Key, NativeState)>,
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
    fn get(&self, key: &Key) -> Option<NativeState> {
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
    fn put(&self, key: Key, paragraph: NativeState) {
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

pub(super) fn retained_text<'a, Message: 'a>(
    cache: &'a Cache,
    content: String,
    size: f32,
    color: Color,
) -> Element<'a, Message> {
    Element::new(RetainedText {
        inner: text(content.clone()).size(size).color(color),
        cache,
        content,
        size,
    })
}

struct RetainedText<'a> {
    inner: iced::widget::Text<'a>,
    cache: &'a Cache,
    content: String,
    size: f32,
}
impl<Message> Widget<Message, iced::Theme, iced::Renderer>
    for RetainedText<'_>
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<NativeState>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(NativeState::default())
    }
    fn size(&self) -> Size<Length> {
        <iced::widget::Text<'_> as Widget<Message, _, _>>::size(&self.inner)
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let key = (self.content.len() <= MAX_CONTENT_BYTES).then(|| Key {
            content: self.content.clone(),
            size: self.size.to_bits(),
            width: limits.max().width.to_bits(),
            height: limits.max().height.to_bits(),
        });
        if let Some(paragraph) = key.as_ref().and_then(|k| self.cache.get(k)) {
            tree.state = tree::State::new(paragraph);
        }
        // Native Text still checks content, font-system version, formatting and
        // bounds before reuse. This cache changes neither shaping nor geometry.
        #[cfg(debug_assertions)]
        let started = std::time::Instant::now();
        let node = <iced::widget::Text<'_> as Widget<Message, _, _>>::layout(
            &mut self.inner,
            tree,
            renderer,
            limits,
        );
        #[cfg(debug_assertions)]
        {
            let mut retained = self.cache.0.borrow_mut();
            retained.profile.layouts += 1;
            retained.profile.layout_ns += started.elapsed().as_nanos() as u64;
        }
        if let Some(key) = key {
            self.cache
                .put(key, tree.state.downcast_ref::<NativeState>().clone());
        }
        node
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        <iced::widget::Text<'_> as Widget<Message, _, _>>::draw(
            &self.inner,
            tree,
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        <iced::widget::Text<'_> as Widget<Message, _, _>>::operate(
            &mut self.inner,
            tree,
            layout,
            renderer,
            operation,
        );
    }
}
