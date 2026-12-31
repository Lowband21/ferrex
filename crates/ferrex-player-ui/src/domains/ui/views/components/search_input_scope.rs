//! In-app desktop search owns navigation keys while its text input keeps editing/IME.
use crate::common::messages::DomainMessage;
use crate::domains::search::types::SearchMediaTab;
use crate::domains::ui::catalog::search as catalog_search;
use crate::domains::ui::windows::focus::SEARCH_WINDOW_INPUT_ID;
use ferrex_core::player_prelude::MediaID;
use ferrex_player_kit::focus;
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
    considered: Vec<Id>,
    scroll_offset: f32,
    selected: Option<usize>,
    card_offsets: &'a std::collections::HashMap<String, f32>,
    card_keys: Vec<String>,
    media_tab: SearchMediaTab,
    catalog: Option<catalog_search::Tabs>,
    keys: Keys,
    viewport: Option<crate::domains::ui::search_surface::viewport::Identity>,
) -> Element<'a, DomainMessage> {
    Element::new(SearchInputScope {
        content,
        result_mode,
        result_indices,
        considered,
        scroll_offset,
        selected,
        card_offsets,
        card_keys,
        media_tab,
        catalog,
        keys,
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
    /// The titles below the picks of a draft.
    considered: Vec<Id>,
    scroll_offset: f32,
    selected: Option<usize>,
    card_offsets: &'a std::collections::HashMap<String, f32>,
    card_keys: Vec<String>,
    media_tab: SearchMediaTab,
    catalog: Option<catalog_search::Tabs>,
    keys: Keys,
    viewport: Option<crate::domains::ui::search_surface::viewport::Identity>,
    results_id: Id,
}

/// What a draft says about itself, above its titles.
pub(super) const ABOUT_DRAFT: &str = "search-draft-about";

/// Which keys the page keeps for itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Keys {
    /// None of them. The remote has ways of its own.
    Rest,
    /// Those that lead through the titles. Tab goes from the input to a title
    /// and back. While there is no title, it goes through every control.
    Titles,
    /// The same on the page of a draft. It has forms and many buttons, so Tab
    /// always goes through all of them.
    Draft,
}

impl SearchInputScope<'_> {
    fn bind(&self, message: DomainMessage) -> DomainMessage {
        match self.viewport {
            Some(identity) => identity.bind(message),
            None => message,
        }
    }

    /// Takes the keyboard from a button that was clicked. The keys lead
    /// through the titles now, where Space must not press it again.
    fn release(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
    ) {
        self.content.as_widget_mut().operate(
            tree,
            layout,
            renderer,
            &mut operation::focusable::unfocus::<()>(),
        );
    }

    /// Goes on to the next control, or back to the one before. From a title
    /// that the arrows selected it goes into that title, or to the input.
    fn walk(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        back: bool,
        taken: bool,
    ) {
        let title = self.selected.filter(|title| {
            self.result_mode && !taken && self.result_indices.contains(title)
        });
        let goes: Box<dyn Operation> = match (title, back) {
            (Some(title), false) => {
                Box::new(focus::inside::<()>(result_id(title)))
            }
            (Some(_), true) => {
                Box::new(focus::on::<()>(SEARCH_WINDOW_INPUT_ID))
            }
            (None, false) => Box::new(focus::next::<()>()),
            (None, true) => Box::new(focus::previous::<()>()),
        };
        self.run(tree, layout, renderer, goes);
    }

    /// Runs an operation in the page, and what follows from it.
    fn run(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: Box<dyn Operation>,
    ) {
        let content = self.content.as_widget_mut();
        focus::complete(operation, |operation| {
            content.operate(tree, layout, renderer, operation);
        });
    }
}
/// The title at the top of the page. It stays there, whatever happens around
/// it, until somebody scrolls. So all titles are back in their places when a
/// form beside them is closed again.
struct Anchor {
    title: Id,
    /// How far below the edge it begins.
    below: f32,
    /// Where the page is scrolled to.
    offset: f32,
    /// Whether everything that is said about a draft was out of sight. If not,
    /// it can be seen how more or fewer words move the titles.
    past: bool,
}
#[derive(Default)]
struct InputState {
    composing: bool,
    last_tab: Option<catalog_search::Tab>,
    synchronized_offset: Option<f32>,
    revealed: Option<usize>,
    revealed_editor: Option<Id>,
    measured_offset: Option<f32>,
    last_size: Option<Size>,
    row_sizes: Vec<Size>,
    /// How much room everything takes that is said above the titles.
    about: Option<f32>,
    anchor: Option<Anchor>,
    measured_cards: Vec<(String, f32)>,
    synchronized_cards: std::collections::HashMap<String, f32>,
}
use crate::common::input_focus::TextInputFocus as QueryFocus;
pub(crate) fn result_id(index: usize) -> Id {
    Id::from(format!("search-result:{index}"))
}
pub(super) fn considered_id(title: MediaID) -> Id {
    Id::from(format!("considered-candidate:{title}"))
}
pub(super) fn tab_id(tab: SearchMediaTab) -> Id {
    Id::from(format!("search-tab:{}", tab.label()))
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
    rows: Vec<(Id, Rectangle)>,
    about: Option<f32>,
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
        if id.is_some_and(|id| *id == Id::new(ABOUT_DRAFT)) {
            self.about = Some(bounds.height);
        }
        if let Some(id) = id.filter(|id| self.targets.contains(id)) {
            // Only outer cards anchor the results grid. Episode positions are
            // local to a bounded scroller and must not stretch its scroll range.
            if self.ancestors.len() <= 1 {
                self.rows.push((id.clone(), bounds));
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
            crate::domains::ui::exploration::view::FAILED_INPUT,
        ]
        .iter()
        .any(|key| *id == Id::from(*key));
        if inline
            && state.is_focused()
            && let Some(region) = self.ancestors.last()
            && region.id == self.scroll_id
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
        let tab = self
            .catalog
            .map_or(catalog_search::Tab::Indexed(self.media_tab), |t| {
                t.selected
            });
        if local.last_tab != Some(tab) {
            *local = InputState {
                last_tab: Some(tab),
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
                .chain(self.considered.iter().cloned())
                .collect(),
            rows: Vec::new(),
            about: None,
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
        let resized = local.last_size.is_some_and(|size| size != node.size());
        if let Some((viewport, content, translation)) = measured.scroll {
            let maximum = (content.height - viewport.height).max(0.0);
            let mut offset = translation.y.clamp(0.0, maximum);
            let row_sizes: Vec<_> = measured
                .rows
                .iter()
                .map(|(_, bounds)| bounds.size())
                .collect();
            let known = !local.row_sizes.is_empty();
            let reflowed = resized || (known && local.row_sizes != row_sizes);
            let moved = local.about != measured.about;
            let kept = local.anchor.take().and_then(|anchor| {
                let still = (anchor.offset - self.scroll_offset).abs() < 1.0;
                let mut rows = measured.rows.iter().filter(|_| still);
                let (_, title) = rows.find(|(id, _)| *id == anchor.title)?;
                Some((anchor, *title))
            });
            local.anchor = match kept {
                Some((anchor, title)) if reflowed || (moved && anchor.past) => {
                    let below = anchor.below.max(1.0 - title.height);
                    offset = (title.y - content.y - below).clamp(0.0, maximum);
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
                    Some(Anchor { offset, ..anchor })
                }
                Some((anchor, title)) if moved => Some(Anchor {
                    below: title.y - content.y - offset,
                    ..anchor
                }),
                Some((anchor, _)) => Some(anchor),
                // The top of the page needs none, it stays the top.
                None => measured
                    .rows
                    .iter()
                    .filter(|_| offset > 0.0)
                    .find(|(_, title)| {
                        title.y - content.y + title.height > offset
                    })
                    .map(|(id, title)| Anchor {
                        title: id.clone(),
                        below: title.y - content.y - offset,
                        offset,
                        past: measured
                            .about
                            .is_some_and(|about| offset >= about),
                    }),
            };
            local.about = measured.about;
            local.row_sizes = row_sizes;
        }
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
                    about: None,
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
                if let Some(t) = self.catalog.filter(|t| t.shows_results()) {
                    shell.publish(
                        t.offset_message(self.viewport.is_some(), offset),
                    );
                } else {
                    shell.publish(self.bind(DomainMessage::Search(crate::domains::search::messages::SearchMessage::ResultsScrolled(offset))));
                }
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
        // A key that the title below should hear only if the control that holds
        // the keyboard has no use for it.
        let mut left = false;
        if !local.composing && self.keys != Keys::Rest {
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
                let mut held = QueryFocus::default();
                self.content.as_widget_mut().operate(
                    &mut tree.children[0],
                    layout,
                    renderer,
                    &mut held,
                );
                let titles = !self.result_indices.is_empty();
                let extra = self.catalog.filter(|t| t.shows_results());
                let walks =
                    self.keys == Keys::Draft || !titles || extra.is_some();
                if modifiers.control()
                    && !modifiers.alt()
                    && !modifiers.logo()
                    && matches!(
                        key,
                        keyboard::Key::Named(keyboard::key::Named::Tab)
                    )
                    && !repeat
                {
                    let (from, to, change) = if let Some(tabs) = self.catalog {
                        let (id, change) = tabs.step(modifiers.shift());
                        (tabs.selected.id(), id, change)
                    } else {
                        let tab = match self.media_tab {
                            SearchMediaTab::Movies => SearchMediaTab::Series,
                            SearchMediaTab::Series => SearchMediaTab::Movies,
                        };
                        (tab_id(self.media_tab),tab_id(tab),DomainMessage::Search(
                            crate::domains::search::SearchMessage::SetMediaTab(tab)))
                    };
                    let content = &mut tree.children[0];
                    if !walks && !held.focused {
                        self.release(content, layout, renderer);
                    } else if held.holder == Some(from) {
                        // The ring goes along with the choice.
                        let chosen = Box::new(focus::on::<()>(to));
                        self.run(content, layout, renderer, chosen);
                    }
                    shell.publish(change);
                    shell.capture_event();
                    return;
                }
                use keyboard::{Modifiers, key::Named};
                if walks
                    && matches!(key, keyboard::Key::Named(Named::Tab))
                    && modifiers.difference(Modifiers::SHIFT).is_empty()
                {
                    let content = &mut tree.children[0];
                    let back = modifiers.shift();
                    self.walk(content, layout, renderer, back, held.taken);
                    let mut held = QueryFocus::default();
                    self.content
                        .as_widget_mut()
                        .operate(content, layout, renderer, &mut held);
                    let query = Id::new(SEARCH_WINDOW_INPUT_ID);
                    if self.result_mode && held.holder == Some(query) {
                        shell.publish(extra.map_or_else(|| DomainMessage::Search(
                            crate::domains::search::messages::SearchMessage::QueryFocused),|t|t.focus(None)));
                    }
                    shell.capture_event();
                    shell.request_redraw();
                    return;
                }
                // A button that Tab went to keeps its keys, and so does an
                // input in a form.
                let button = walks && held.taken && !held.focused;
                let form = walks
                    && held.focused
                    && held.holder != Some(Id::new(SEARCH_WINDOW_INPUT_ID));
                // Route these keys to the visible results only. The indexed
                // tabs may retain a completely different selection.
                if let Some(t) = extra {
                    let mut moving = false;
                    let control = if !modifiers.is_empty() || button || form {
                        None
                    } else {
                        match key {
                            keyboard::Key::Named(
                                Named::ArrowUp | Named::ArrowDown,
                            ) if titles => {
                                moving = true;
                                Some(t.next(matches!(
                                    key,
                                    keyboard::Key::Named(Named::ArrowUp)
                                )))
                            }
                            keyboard::Key::Character(k)
                                if !held.focused
                                    && titles
                                    && (k.eq_ignore_ascii_case("j")
                                        || k.eq_ignore_ascii_case("k")) =>
                            {
                                moving = true;
                                Some(t.next(k.eq_ignore_ascii_case("k")))
                            }
                            keyboard::Key::Named(Named::Enter)
                                if !held.focused && !repeat =>
                            {
                                t.open()
                            }
                            keyboard::Key::Named(Named::Escape)
                                if t.cursor.is_some() && !repeat =>
                            {
                                Some(t.focus(None))
                            }
                            _ => None,
                        }
                    };
                    if let Some(message) = control {
                        if moving {
                            self.release(
                                &mut tree.children[0],
                                layout,
                                renderer,
                            );
                        }
                        shell.publish(message);
                        shell.capture_event();
                        shell.request_redraw();
                        return;
                    }
                }
                // Query editing and submission stay with the actual text input.
                let owns = match key {
                    keyboard::Key::Named(Named::Enter) => {
                        self.result_mode && !held.focused && !button && !repeat
                    }
                    keyboard::Key::Named(Named::Tab) => titles,
                    keyboard::Key::Named(Named::Escape) => !repeat,
                    keyboard::Key::Named(Named::ArrowUp | Named::ArrowDown) => {
                        left = titles && button && extra.is_none();
                        titles && !button && !form
                    }
                    keyboard::Key::Character(value)
                        if value.eq_ignore_ascii_case("j")
                            || value.eq_ignore_ascii_case("k") =>
                    {
                        left = titles && button && extra.is_none();
                        self.result_mode && !held.focused && !button
                    }
                    keyboard::Key::Character(value)
                        if value.eq_ignore_ascii_case("s") =>
                    {
                        true
                    }
                    _ => false,
                };
                if owns
                    && (extra.is_none()
                        || matches!(key, keyboard::Key::Named(Named::Escape)))
                {
                    if let Some(message) = crate::domains::ui::messages::subscriptions::search_surface_key_handler(event.clone(), false, false) {
                        let leads = !matches!(
                            key,
                            keyboard::Key::Named(Named::Enter | Named::Escape)
                        );
                        if leads && !held.focused {
                            self.release(
                                &mut tree.children[0],
                                layout,
                                renderer,
                            );
                            shell.request_redraw();
                        }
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
        if left
            && !shell.is_event_captured()
            && let Some(message) = crate::domains::ui::messages::subscriptions::search_surface_key_handler(event.clone(), false, false)
        {
            self.release(&mut tree.children[0], layout, renderer);
            shell.publish(message);
            shell.capture_event();
            shell.request_redraw();
        }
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
                let extra = self.catalog.filter(|t| t.shows_results());
                shell.publish(extra.map_or_else(||DomainMessage::Search(
                    crate::domains::search::messages::SearchMessage::QueryFocused),|t|t.focus(None)));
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
