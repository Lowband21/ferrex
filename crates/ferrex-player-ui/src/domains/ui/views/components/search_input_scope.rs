//! In-app desktop search owns navigation keys while its text input keeps editing/IME.
use crate::common::messages::DomainMessage;
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, overlay, renderer,
    widget::{Id, Operation, Tree, operation, tree},
};
use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, keyboard,
    mouse,
};

pub(super) fn scope(
    content: Element<'_, DomainMessage>,
    result_mode: bool,
    result_count: usize,
    scroll_offset: f32,
    selected: Option<usize>,
) -> Element<'_, DomainMessage> {
    Element::new(SearchInputScope {
        content,
        result_mode,
        result_count,
        scroll_offset,
        selected,
    })
}
struct SearchInputScope<'a> {
    content: Element<'a, DomainMessage>,
    result_mode: bool,
    result_count: usize,
    scroll_offset: f32,
    selected: Option<usize>,
}
#[derive(Default)]
struct InputState {
    composing: bool,
    synchronized_offset: Option<f32>,
    revealed: Option<usize>,
    measured_offset: Option<f32>,
    last_size: Option<Size>,
    row_sizes: Vec<Size>,
    anchor: Option<(usize, f32)>,
}
#[derive(Default)]
struct QueryFocus(bool);
impl Operation for QueryFocus {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        focus: &mut dyn operation::focusable::Focusable,
    ) {
        if id
            == Some(&Id::from(
                crate::domains::ui::windows::focus::SEARCH_WINDOW_INPUT_ID,
            ))
        {
            self.0 = focus.is_focused();
        }
    }
}
pub(super) fn result_id(index: usize) -> Id {
    Id::from(format!("search-result:{index}"))
}
struct MeasureResult {
    target: Id,
    row: Option<Rectangle>,
    targets: Vec<Id>,
    rows: Vec<(usize, Rectangle)>,
    scroll: Option<(Rectangle, Rectangle, Vector)>,
}
impl Operation for MeasureResult {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&self.target) {
            self.row = Some(bounds);
        }
        if let Some(index) =
            self.targets.iter().position(|target| Some(target) == id)
        {
            self.rows.push((index, bounds));
        }
    }
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        _: &mut dyn operation::Scrollable,
    ) {
        if id
            == Some(&Id::from(
                crate::domains::search::types::SEARCH_RESULTS_SCROLL_ID,
            ))
        {
            self.scroll = Some((bounds, content, translation));
        }
    }
}
fn set_scroll(
    content: &mut Element<'_, DomainMessage>,
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
    offset: f32,
) {
    content.as_widget_mut().operate(
        tree,
        layout,
        renderer,
        &mut operation::scrollable::scroll_to::<()>(
            Id::from(crate::domains::search::types::SEARCH_RESULTS_SCROLL_ID),
            operation::scrollable::AbsoluteOffset {
                x: Some(0.0),
                y: Some(offset),
            },
        ),
    );
}
impl Widget<DomainMessage, Theme, Renderer> for SearchInputScope<'_> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }
    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<InputState>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(InputState::default())
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.content.as_widget())]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&[self.content.as_widget()]);
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let node = self.content.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            limits,
        );
        // The overlay tree is removed while Save owns the screen. Rebuilding
        // it must display the retained absolute position, including on Back.
        let local = tree.state.downcast_mut::<InputState>();
        if local.synchronized_offset != Some(self.scroll_offset) {
            set_scroll(
                &mut self.content,
                &mut tree.children[0],
                Layout::new(&node),
                renderer,
                self.scroll_offset,
            );
            local.synchronized_offset = Some(self.scroll_offset);
        }
        let mut measured = MeasureResult {
            target: result_id(usize::MAX),
            row: None,
            targets: (0..self.result_count).map(result_id).collect(),
            rows: Vec::new(),
            scroll: None,
        };
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            Layout::new(&node),
            renderer,
            &mut measured,
        );
        if let Some((viewport, content, translation)) = measured.scroll {
            let maximum = (content.height - viewport.height).max(0.0);
            let mut offset = translation.y.clamp(0.0, maximum);
            let row_sizes: Vec<_> = measured
                .rows
                .iter()
                .map(|(_, bounds)| bounds.size())
                .collect();
            if local.last_size.is_some_and(|size| size != node.size())
                || (!local.row_sizes.is_empty() && local.row_sizes != row_sizes)
            {
                if let Some((index, relative)) = local.anchor {
                    if let Some((_, bounds)) =
                        measured.rows.iter().find(|(i, _)| *i == index)
                    {
                        offset = (bounds.y
                            - content.y
                            - relative.max(-bounds.height + 1.0))
                        .clamp(0.0, maximum);
                        set_scroll(
                            &mut self.content,
                            &mut tree.children[0],
                            Layout::new(&node),
                            renderer,
                            offset,
                        );
                        local.synchronized_offset = Some(offset);
                        local.measured_offset = Some(offset);
                    }
                }
            }
            local.row_sizes = row_sizes;
            local.anchor = measured
                .rows
                .iter()
                .find(|(_, bounds)| {
                    bounds.y - content.y + bounds.height > offset
                })
                .map(|(index, bounds)| (*index, bounds.y - content.y - offset));
        }
        local.last_size = Some(node.size());
        // Reveal actual laid-out geometry, including wrapped title/metadata
        // heights. A pointer scroll does not reset an unchanged selection.
        if self.result_mode && local.revealed != self.selected {
            if let Some(selected) = self.selected {
                let mut measure = MeasureResult {
                    target: result_id(selected),
                    row: None,
                    targets: Vec::new(),
                    rows: Vec::new(),
                    scroll: None,
                };
                self.content.as_widget_mut().operate(
                    &mut tree.children[0],
                    Layout::new(&node),
                    renderer,
                    &mut measure,
                );
                if let (Some(row), Some((viewport, content, translation))) =
                    (measure.row, measure.scroll)
                {
                    let maximum = (content.height - viewport.height).max(0.0);
                    let old = translation.y.clamp(0.0, maximum);
                    let top = (row.y - content.y).max(0.0);
                    let offset = if row.height > viewport.height || top < old {
                        top
                    } else if top + row.height > old + viewport.height {
                        top + row.height - viewport.height
                    } else {
                        old
                    }
                    .clamp(0.0, maximum);
                    set_scroll(
                        &mut self.content,
                        &mut tree.children[0],
                        Layout::new(&node),
                        renderer,
                        offset,
                    );
                    local.synchronized_offset = Some(offset);
                    local.measured_offset = Some(offset);
                }
            }
            local.revealed = self.selected;
        } else if !self.result_mode {
            local.revealed = None;
        }
        node
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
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
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            operation,
        );
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, DomainMessage>,
        viewport: &Rectangle,
    ) {
        let local = tree.state.downcast_mut::<InputState>();
        if let Some(offset) = local.measured_offset.take() {
            if (offset - self.scroll_offset).abs() > 0.5 {
                shell.publish(DomainMessage::Search(crate::domains::search::messages::SearchMessage::ResultsScrolled(offset)));
            }
        }
        match event {
            Event::InputMethod(
                iced::advanced::input_method::Event::Preedit(text, _),
            ) => local.composing = !text.is_empty(),
            Event::InputMethod(
                iced::advanced::input_method::Event::Commit(_)
                | iced::advanced::input_method::Event::Closed,
            ) => local.composing = false,
            _ => {}
        }
        if !local.composing {
            if crate::domains::search::messages::subscriptions::is_search_shortcut(event) {
                shell.publish(DomainMessage::Ui(
                    crate::domains::ui::shell_ui::UiShellMessage::OpenSearchOverlay.into(),
                ));
                shell.capture_event();
                return;
            }
            if let Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                repeat,
                modifiers,
                ..
            }) = event
            {
                if modifiers.control()
                    && !modifiers.alt()
                    && !modifiers.logo()
                    && matches!(
                        key,
                        keyboard::Key::Named(keyboard::key::Named::Enter)
                    )
                    && !repeat
                {
                    shell.publish(DomainMessage::Search(
                        crate::domains::search::SearchMessage::Discover,
                    ));
                    shell.capture_event();
                    return;
                }
                let mut query_focus = QueryFocus::default();
                self.content.as_widget_mut().operate(
                    &mut tree.children[0],
                    layout,
                    renderer,
                    &mut query_focus,
                );
                use keyboard::key::Named;
                // Query editing and submission stay with the actual text input.
                let owns = match key {
                    keyboard::Key::Named(Named::Enter) => {
                        self.result_mode && !query_focus.0 && !repeat
                    }
                    keyboard::Key::Named(Named::Tab) => self.result_count > 0,
                    keyboard::Key::Named(Named::Escape) => !repeat,
                    keyboard::Key::Named(Named::ArrowUp | Named::ArrowDown) => {
                        self.result_count > 0
                    }
                    keyboard::Key::Character(value)
                        if value.eq_ignore_ascii_case("j")
                            || value.eq_ignore_ascii_case("k") =>
                    {
                        self.result_mode && !query_focus.0
                    }
                    keyboard::Key::Character(value)
                        if value.eq_ignore_ascii_case("s") =>
                    {
                        true
                    }
                    _ => false,
                };
                if owns {
                    if let Some(message) = crate::domains::ui::messages::subscriptions::search_surface_key_handler(event.clone(), false, false) {
                        shell.publish(message);
                        shell.capture_event();
                        return;
                    }
                }
            }
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if self.result_mode
            && matches!(
                event,
                Event::Mouse(mouse::Event::ButtonPressed(_)) | Event::Touch(_)
            )
        {
            let mut query_focus = QueryFocus::default();
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout,
                renderer,
                &mut query_focus,
            );
            if query_focus.0 {
                shell.publish(DomainMessage::Search(crate::domains::search::messages::SearchMessage::QueryFocused));
            }
        }
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }
    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'a, DomainMessage, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
