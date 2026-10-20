//! In-app desktop search owns navigation keys while its text input keeps editing/IME.
use crate::common::messages::DomainMessage;
use crate::domains::search::types::SearchMediaTab;
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, overlay, renderer,
    widget::{Id, Operation, Tree, operation, tree},
};
use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, keyboard,
    mouse,
};

pub(super) fn scope<'a>(
    content: Element<'a, DomainMessage>,
    result_mode: bool,
    result_indices: Vec<usize>,
    scroll_offset: f32,
    selected: Option<usize>,
    card_offsets: &'a std::collections::HashMap<String, f32>,
    card_keys: Vec<String>,
    media_tab: SearchMediaTab,
    navigation: bool,
    viewport: Option<crate::domains::ui::search_surface::viewport::Identity>,
) -> Element<'a, DomainMessage> {
    Element::new(SearchInputScope {
        content,
        result_mode,
        result_indices,
        scroll_offset,
        selected,
        card_offsets,
        card_keys,
        media_tab,
        navigation,
        viewport,
        results_id: viewport
            .map(|identity| identity.results_id())
            .unwrap_or_else(|| {
                Id::from(
                    crate::domains::search::types::SEARCH_RESULTS_SCROLL_ID,
                )
            }),
    })
}
struct SearchInputScope<'a> {
    content: Element<'a, DomainMessage>,
    result_mode: bool,
    result_indices: Vec<usize>,
    scroll_offset: f32,
    selected: Option<usize>,
    card_offsets: &'a std::collections::HashMap<String, f32>,
    card_keys: Vec<String>,
    media_tab: SearchMediaTab,
    navigation: bool,
    viewport: Option<crate::domains::ui::search_surface::viewport::Identity>,
    results_id: Id,
}
impl SearchInputScope<'_> {
    fn bind(&self, message: DomainMessage) -> DomainMessage {
        match self.viewport {
            Some(identity) => identity.bind(message),
            None => message,
        }
    }
}
#[derive(Default)]
struct InputState {
    composing: bool,
    last_tab: Option<SearchMediaTab>,
    synchronized_offset: Option<f32>,
    revealed: Option<usize>,
    revealed_editor: Option<Id>,
    measured_offset: Option<f32>,
    last_size: Option<Size>,
    row_sizes: Vec<Size>,
    anchor: Option<(usize, f32)>,
    measured_cards: Vec<(String, f32)>,
    synchronized_cards: std::collections::HashMap<String, f32>,
}
use crate::common::input_focus::TextInputFocus as QueryFocus;
pub(super) fn result_id(index: usize) -> Id {
    Id::from(format!("search-result:{index}"))
}
#[derive(Clone)]
struct ScrollRegion {
    id: Id,
    bounds: Rectangle,
    content: Rectangle,
    translation: Vector,
}
struct MeasureResult {
    scroll_id: Id,
    target: Id,
    row: Option<Rectangle>,
    targets: Vec<Id>,
    rows: Vec<(usize, Rectangle)>,
    scroll: Option<(Rectangle, Rectangle, Vector)>,
    pending_scroll: Option<ScrollRegion>,
    ancestors: Vec<ScrollRegion>,
    row_ancestors: Vec<ScrollRegion>,
    focused_editor: Option<(Id, Rectangle, ScrollRegion)>,
}
impl Operation for MeasureResult {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        let nested = self.pending_scroll.take();
        if let Some(region) = nested.as_ref() {
            self.ancestors.push(region.clone());
        }
        operate(self);
        if nested.is_some() {
            self.ancestors.pop();
        }
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&self.target) {
            self.row = Some(bounds);
            self.row_ancestors = self.ancestors.clone();
        }
        if let Some(index) =
            self.targets.iter().position(|target| Some(target) == id)
        {
            // Only outer cards anchor the results grid. Episode positions are
            // local to a bounded scroller and must not stretch its scroll range.
            if self.ancestors.len() <= 1 {
                self.rows.push((index, bounds));
            }
        }
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        let Some(id) = id else { return };
        let inline = [
            crate::domains::ui::exploration::view::REFINEMENT_INPUT,
            crate::domains::ui::exploration::view::QUALITY_INPUT,
            "exploration-failed-prompt",
        ]
        .iter()
        .any(|key| *id == Id::from(*key));
        if inline
            && state.is_focused()
            && let Some(region) = self.ancestors.last()
            && region.id
                == Id::from(
                    crate::domains::search::types::SEARCH_RESULTS_SCROLL_ID,
                )
        {
            self.focused_editor = Some((id.clone(), bounds, region.clone()));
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
        if id == Some(&self.scroll_id) {
            self.scroll = Some((bounds, content, translation));
        }
        self.pending_scroll = id.cloned().map(|id| ScrollRegion {
            id,
            bounds,
            content,
            translation,
        });
    }
}
fn set_scroll(
    content: &mut Element<'_, DomainMessage>,
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
    offset: f32,
    id: Id,
) {
    set_scroll_id(content, tree, layout, renderer, id, offset);
}
fn set_scroll_id(
    content: &mut Element<'_, DomainMessage>,
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
    id: Id,
    offset: f32,
) {
    content.as_widget_mut().operate(
        tree,
        layout,
        renderer,
        &mut operation::scrollable::scroll_to::<()>(
            id,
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
        if local.last_tab != Some(self.media_tab) {
            *local = InputState {
                last_tab: Some(self.media_tab),
                ..InputState::default()
            };
        }
        if local.synchronized_offset != Some(self.scroll_offset) {
            set_scroll(
                &mut self.content,
                &mut tree.children[0],
                Layout::new(&node),
                renderer,
                self.scroll_offset,
                self.results_id.clone(),
            );
            local.synchronized_offset = Some(self.scroll_offset);
        }
        // Retain per-card offsets when the native tree is recreated or a
        // responsive grid moves a card to another row. These are view offsets,
        // not independent artwork lifetime or synchronization state.
        for key in &self.card_keys {
            let offset = self.card_offsets.get(key).copied().unwrap_or(0.0);
            if local.synchronized_cards.get(key) != Some(&offset)
                || local.last_size != Some(node.size())
            {
                set_scroll_id(
                    &mut self.content,
                    &mut tree.children[0],
                    Layout::new(&node),
                    renderer,
                    Id::from(key.clone()),
                    offset,
                );
                local.synchronized_cards.insert(key.clone(), offset);
            }
        }
        local
            .synchronized_cards
            .retain(|key, _| self.card_keys.contains(key));
        let mut measured = MeasureResult {
            scroll_id: self.results_id.clone(),
            target: result_id(usize::MAX),
            row: None,
            targets: self
                .result_indices
                .iter()
                .copied()
                .map(result_id)
                .collect(),
            rows: Vec::new(),
            scroll: None,
            pending_scroll: None,
            ancestors: Vec::new(),
            row_ancestors: Vec::new(),
            focused_editor: None,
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
                            self.results_id.clone(),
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
        let resized = local.last_size.is_some_and(|size| size != node.size());
        local.last_size = Some(node.size());
        // Opening an inline editor from the pinned footer must reveal the
        // actual field. Do this only on focus entry or resize: typing and manual
        // scrolling must not repeatedly snap the viewport back to the editor.
        let editor = measured
            .focused_editor
            .as_ref()
            .map(|(id, _, _)| id.clone());
        if (local.revealed_editor != editor || resized)
            && let Some((_, field, region)) = measured.focused_editor
        {
            let maximum =
                (region.content.height - region.bounds.height).max(0.0);
            let old = region.translation.y.clamp(0.0, maximum);
            let top = (field.y - region.content.y).max(0.0);
            let context = (region.bounds.height - field.height).max(0.0) / 3.0;
            let offset = if top < old
                || top + field.height > old + region.bounds.height
            {
                (top - context).floor().clamp(0.0, maximum)
            } else {
                old
            };
            set_scroll(
                &mut self.content,
                &mut tree.children[0],
                Layout::new(&node),
                renderer,
                offset,
                self.results_id.clone(),
            );
            local.synchronized_offset = Some(offset);
            local.measured_offset = Some(offset);
        }
        local.revealed_editor = editor.clone();
        // Reveal actual laid-out geometry, including wrapped title/metadata
        // heights. A pointer scroll does not reset an unchanged selection.
        if self.result_mode
            && editor.is_none()
            && (local.revealed != self.selected || resized)
        {
            if let Some(selected) = self.selected {
                let mut measure = MeasureResult {
                    scroll_id: self.results_id.clone(),
                    target: result_id(selected),
                    row: None,
                    targets: Vec::new(),
                    rows: Vec::new(),
                    scroll: None,
                    pending_scroll: None,
                    ancestors: Vec::new(),
                    row_ancestors: Vec::new(),
                    focused_editor: None,
                };
                self.content.as_widget_mut().operate(
                    &mut tree.children[0],
                    Layout::new(&node),
                    renderer,
                    &mut measure,
                );
                if let Some(mut row) = measure.row {
                    // Reveal from the innermost episode list outwards. Widget
                    // operation bounds are unscrolled; subtract each applied
                    // translation before revealing its enclosing viewport.
                    for region in measure.row_ancestors.iter().rev() {
                        let maximum = (region.content.height
                            - region.bounds.height)
                            .max(0.0);
                        let old = region.translation.y.clamp(0.0, maximum);
                        let top = (row.y - region.content.y).max(0.0);
                        let offset = if row.height > region.bounds.height
                            || top < old
                        {
                            top
                        } else if top + row.height > old + region.bounds.height
                        {
                            top + row.height - region.bounds.height
                        } else {
                            old
                        }
                        .clamp(0.0, maximum);
                        set_scroll_id(
                            &mut self.content,
                            &mut tree.children[0],
                            Layout::new(&node),
                            renderer,
                            region.id.clone(),
                            offset,
                        );
                        if region.id == self.results_id {
                            local.synchronized_offset = Some(offset);
                            local.measured_offset = Some(offset);
                        } else if let Some(key) = self
                            .card_keys
                            .iter()
                            .find(|key| region.id == Id::from((*key).clone()))
                        {
                            local.measured_cards.push((key.clone(), offset));
                        }
                        row.y -= offset;
                    }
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
                shell.publish(self.bind(DomainMessage::Search(crate::domains::search::messages::SearchMessage::ResultsScrolled(offset))));
            }
        }
        for (key, offset) in local.measured_cards.drain(..) {
            shell.publish(self.bind(DomainMessage::Search(
                crate::domains::search::SearchMessage::CardScrolled(
                    key, offset,
                ),
            )));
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
        if !local.composing && self.navigation {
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
                        keyboard::Key::Named(keyboard::key::Named::Tab)
                    )
                    && !repeat
                {
                    let tab = match self.media_tab {
                        SearchMediaTab::Movies => SearchMediaTab::Series,
                        SearchMediaTab::Series => SearchMediaTab::Movies,
                    };
                    shell.publish(DomainMessage::Search(
                        crate::domains::search::SearchMessage::SetMediaTab(tab),
                    ));
                    shell.capture_event();
                    return;
                }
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
                        self.result_mode && !query_focus.focused && !repeat
                    }
                    keyboard::Key::Named(Named::Tab) => {
                        !self.result_indices.is_empty()
                    }
                    keyboard::Key::Named(Named::Escape) => !repeat,
                    keyboard::Key::Named(Named::ArrowUp | Named::ArrowDown) => {
                        !self.result_indices.is_empty()
                    }
                    keyboard::Key::Character(value)
                        if value.eq_ignore_ascii_case("j")
                            || value.eq_ignore_ascii_case("k") =>
                    {
                        self.result_mode && !query_focus.focused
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
        let mut messages = Vec::new();
        let mut child_shell = Shell::new(&mut messages);
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            &mut child_shell,
            viewport,
        );
        shell.merge(child_shell, |message| self.bind(message));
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
            if query_focus.focused {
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
