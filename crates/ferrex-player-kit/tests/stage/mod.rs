//! A window without a window: it lays an interface out, sends it events and
//! draws it, all with the real renderer. The tests and the gallery share it.
#![allow(dead_code)]

use iced::advanced::renderer::{Headless, Style};
use iced::advanced::widget::{Operation, operation};
use iced::keyboard::{
    self, Key, Location, Modifiers,
    key::{Named, NativeCode, Physical},
};
use iced::time::{Duration, Instant};
use iced::{
    Color, Element, Event, Font, Pixels, Point, Rectangle, Size, Theme, mouse,
    window,
};
use iced_test::Selector;
use iced_test::core::{SmolStr, clipboard};
use iced_test::futures::futures::executor::block_on;
use iced_test::runtime::{UserInterface, user_interface::Cache};
use iced_test::selector::Bounded;

/// A view as it lies in the window.
pub type Page<'a, Message> = UserInterface<'a, Message, Theme, iced::Renderer>;

/// The window and what its widgets remember between two views.
pub struct Stage {
    pub renderer: iced::Renderer,
    pub size: Size,
    cache: Cache,
    cursor: mouse::Cursor,
    now: Instant,
}

impl Stage {
    pub fn new(width: f32, height: f32) -> Self {
        let mut fonts = iced::advanced::graphics::text::font_system()
            .write()
            .expect("write the font system");
        fonts.load_font(
            include_bytes!("../../../../design/assets/fonts/Inter.ttf")
                .as_slice()
                .into(),
        );
        fonts.load_font(lucide_icons::lucide_font_bytes().into());
        drop(fonts);
        let renderer = block_on(<iced::Renderer as Headless>::new(
            Font::with_name("Inter"),
            Pixels(14.0),
            None,
        ))
        .expect("a graphics driver, if only one in software");
        Self {
            renderer,
            size: Size::new(width, height),
            cache: Cache::default(),
            cursor: mouse::Cursor::Unavailable,
            now: Instant::now(),
        }
    }

    /// Starts over in a window of another size.
    pub fn reset(&mut self, size: Size) {
        self.size = size;
        self.cache = Cache::default();
        self.cursor = mouse::Cursor::Unavailable;
    }

    /// Lays a view out once, for whoever wants to do a lot with it.
    pub fn with<Message, T>(
        &mut self,
        view: Element<'_, Message>,
        act: impl FnOnce(
            &mut Page<'_, Message>,
            &mut iced::Renderer,
            mouse::Cursor,
        ) -> T,
    ) -> T {
        let mut interface = UserInterface::build(
            view,
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let result = act(&mut interface, &mut self.renderer, self.cursor);
        self.cache = interface.into_cache();
        result
    }

    /// Sends events and returns the messages they caused.
    pub fn send<Message>(
        &mut self,
        view: Element<'_, Message>,
        events: &[Event],
    ) -> Vec<Message> {
        self.with(view, |interface, renderer, cursor| {
            let mut messages = Vec::new();
            interface.update(
                events,
                cursor,
                renderer,
                &mut clipboard::Null,
                &mut messages,
            );
            messages
        })
    }

    /// Lets some time pass and draws a frame, as a window does.
    pub fn wait<Message>(
        &mut self,
        view: Element<'_, Message>,
        millis: u64,
    ) -> Vec<Message> {
        self.now += Duration::from_millis(millis);
        let frame = window::Event::RedrawRequested(self.now);
        self.send(view, &[Event::Window(frame)])
    }

    /// Moves the pointer.
    pub fn point<Message>(
        &mut self,
        view: Element<'_, Message>,
        x: f32,
        y: f32,
    ) -> Vec<Message> {
        let position = Point::new(x, y);
        self.cursor = mouse::Cursor::Available(position);
        self.send(
            view,
            &[Event::Mouse(mouse::Event::CursorMoved { position })],
        )
    }

    /// Takes the pointer out of the window.
    pub fn leave(&mut self) {
        self.cursor = mouse::Cursor::Unavailable;
    }

    /// Presses the left button where the pointer is.
    pub fn press<Message>(
        &mut self,
        view: Element<'_, Message>,
    ) -> Vec<Message> {
        let button = mouse::Button::Left;
        self.send(view, &[Event::Mouse(mouse::Event::ButtonPressed(button))])
    }

    /// Releases the left button.
    pub fn release<Message>(
        &mut self,
        view: Element<'_, Message>,
    ) -> Vec<Message> {
        let button = mouse::Button::Left;
        self.send(view, &[Event::Mouse(mouse::Event::ButtonReleased(button))])
    }

    /// Turns the wheel by lines. A positive number scrolls down.
    pub fn wheel<Message>(
        &mut self,
        view: Element<'_, Message>,
        lines: f32,
    ) -> Vec<Message> {
        let delta = mouse::ScrollDelta::Lines { x: 0.0, y: -lines };
        self.send(view, &[Event::Mouse(mouse::Event::WheelScrolled { delta })])
    }

    /// Presses a key.
    pub fn key<Message>(
        &mut self,
        view: Element<'_, Message>,
        key: Named,
        modifiers: Modifiers,
    ) -> Vec<Message> {
        self.send(view, &[pressed(Key::Named(key), modifiers, None)])
    }

    /// Types a letter.
    pub fn letter<Message>(
        &mut self,
        view: Element<'_, Message>,
        letter: &str,
    ) -> Vec<Message> {
        let text = SmolStr::new(letter);
        let key = Key::Character(text.clone());
        self.send(view, &[pressed(key, Modifiers::empty(), Some(text))])
    }

    /// Runs an operation and what follows from it, as the runtime does.
    pub fn operate<Message>(
        &mut self,
        view: Element<'_, Message>,
        operation: impl Operation + 'static,
    ) {
        self.with(view, |page, renderer, _| run(page, renderer, operation));
    }

    /// Where something is that a selector finds, such as a word or an ID.
    pub fn find<Message, S>(
        &mut self,
        view: Element<'_, Message>,
        selector: S,
    ) -> Option<Rectangle>
    where
        S: Selector + Send,
        S::Output: Bounded + Clone + Send,
    {
        self.with(view, |interface, renderer, _| {
            let mut finder = selector.find();
            interface.operate(renderer, &mut operation::black_box(&mut finder));
            match finder.finish() {
                operation::Outcome::Some(target) => {
                    target.and_then(|target| target.visible_bounds())
                }
                _ => None,
            }
        })
    }

    /// Draws a frame and returns its pixels as RGBA.
    pub fn draw<Message>(&mut self, view: Element<'_, Message>) -> Vec<u8> {
        let (size, now) = (self.size, self.now);
        self.with(view, |page, renderer, cursor| {
            frame(page, renderer, cursor, now, size, 1.0)
        })
    }
}

/// What a window reports when a key goes down.
pub fn pressed(key: Key, modifiers: Modifiers, text: Option<SmolStr>) -> Event {
    Event::Keyboard(keyboard::Event::KeyPressed {
        modified_key: key.clone(),
        key,
        physical_key: Physical::Unidentified(NativeCode::Unidentified),
        location: Location::Standard,
        modifiers,
        text,
        repeat: false,
    })
}

/// Runs an operation and what follows from it on a page.
pub fn run<Message>(
    page: &mut Page<'_, Message>,
    renderer: &iced::Renderer,
    operation: impl Operation + 'static,
) {
    let mut operation: Box<dyn Operation> = Box::new(operation);
    loop {
        page.operate(renderer, operation.as_mut());
        match operation.finish() {
            operation::Outcome::Chain(next) => operation = next,
            _ => break,
        }
    }
}

/// Draws a frame of a page at a share of its size.
pub fn frame<Message>(
    page: &mut Page<'_, Message>,
    renderer: &mut iced::Renderer,
    cursor: mouse::Cursor,
    now: Instant,
    size: Size,
    share: f32,
) -> Vec<u8> {
    let frame = window::Event::RedrawRequested(now);
    page.update(
        &[Event::Window(frame)],
        cursor,
        renderer,
        &mut clipboard::Null,
        &mut Vec::new(),
    );
    page.draw(
        renderer,
        &Theme::Dark,
        &Style {
            text_color: Color::WHITE,
        },
        cursor,
    );
    let size = size * share;
    <iced::Renderer as Headless>::screenshot(
        renderer,
        Size::new(size.width as u32, size.height as u32),
        share,
        Color::BLACK,
    )
}
