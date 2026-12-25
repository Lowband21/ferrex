//! History owns action traversal while the native text field owns editing and IME.
use super::{Focus, Message, message};
use crate::{common::messages::DomainMessage, state::State};
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, input_method, layout, overlay, renderer,
    widget::{Id, Operation, Tree, operation, tree},
};
use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector,
    keyboard::{self, Key, Modifiers, key::Named},
    mouse,
};
pub(super) fn scope<'a>(
    content: Element<'a, DomainMessage>,
    state: &State,
) -> Element<'a, DomainMessage> {
    let sessions = &state.domains.ui.state.search_sessions;
    let order = super::view::focus_order(state, &[]);
    let asks = sessions.asks();
    Element::new(HistoryScope {
        content,
        focus: sessions.focused.clone(),
        builder: sessions.workspace.builder()
            && !sessions.confirm_clear
            && sessions.rename.is_none()
            && !matches!(
                state.domains.ui.state.view,
                crate::domains::ui::types::ViewState::Search(
                    super::Route::History
                )
            ),
        question: if asks { order.clone() } else { Vec::new() },
        renaming: sessions.rename.is_some(),
        page: sessions.page(),
        own: order
            .into_iter()
            .chain([
                Focus::Lookup,
                Focus::Discover,
                Focus::Retry,
                Focus::Previous,
                Focus::Next,
                Focus::RenameSave,
            ])
            .map(|focus| (focus_id(&focus), focus))
            .collect(),
    })
}
/// Where a key leads inside a question. As in every other dialog the arrows
/// stop at both ends, so that none of them goes around to the answer that
/// deletes. Left and right stay below the input for a name.
fn answer(
    key: &Key,
    question: &[Focus],
    focus: Option<&Focus>,
) -> Option<Focus> {
    let at = question.iter().position(|one| Some(one) == focus)?;
    let first = question.iter().position(|one| *one != Focus::RenameQuery)?;
    let last = question.len() - 1;
    let to = match key {
        Key::Named(Named::ArrowRight | Named::ArrowDown) => (at + 1).min(last),
        Key::Named(Named::ArrowLeft) => at.saturating_sub(1).max(first),
        Key::Named(Named::ArrowUp) => at.saturating_sub(1),
        Key::Named(Named::Home) => first,
        Key::Named(Named::End) => last,
        _ => return None,
    };
    question.get(to).cloned()
}
fn key_message(
    key: &Key,
    modifiers: Modifiers,
    repeat: bool,
    editing: bool,
    local: &HistoryLocal,
    question: &[Focus],
    focus: Option<&Focus>,
    page: usize,
) -> Option<DomainMessage> {
    if local.composing || repeat {
        return None;
    }
    if modifiers.control() || modifiers.alt() || modifiers.logo() {
        return None;
    }
    let step = |reverse| Message::Step {
        reverse,
        controls: local.controls.clone(),
    };
    let action = match key {
        Key::Named(Named::Tab) => step(modifiers.shift()),
        Key::Named(Named::Escape) => {
            if question.is_empty() {
                Message::Back
            } else {
                Message::CancelClear
            }
        }
        Key::Named(Named::Enter | Named::Space) if !editing => match focus {
            Some(Focus::Previous) => Message::Page(page.saturating_sub(1)),
            Some(Focus::Next) => Message::Page(page + 1),
            _ => Message::Activate,
        },
        _ if editing => return None,
        key if !question.is_empty() => {
            Message::Focus(answer(key, question, focus)?)
        }
        Key::Named(Named::ArrowDown) => step(false),
        Key::Named(Named::ArrowUp) => step(true),
        _ => return None,
    };
    Some(message(action))
}
struct HistoryScope<'a> {
    content: Element<'a, DomainMessage>,
    focus: Option<Focus>,
    builder: bool,
    /// What Tab goes through in the question that is open, if there is one.
    question: Vec<Focus>,
    renaming: bool,
    page: usize,
    /// The controls of the page itself, also those that cannot be pressed
    /// right now. What the builder adds is not known before it is laid out.
    own: Vec<(Id, Focus)>,
}

fn focus_id(target: &Focus) -> Id {
    match target {
        Focus::BuilderControl(id) => id.clone(),
        Focus::Query => name_input_id(),
        Focus::RenameQuery => Id::from("history-rename-input"),
        _ => target.id(),
    }
}
fn scroll_id() -> Id {
    Id::from("history-scroll")
}
fn name_input_id() -> Id {
    Id::from(crate::domains::ui::windows::focus::SEARCH_WINDOW_INPUT_ID)
}
#[derive(Debug, Default)]
struct HistoryLocal {
    controls: Vec<Id>,
    reveal_key: Option<(Focus, Rectangle, Rectangle, Rectangle)>,
    composing: bool,
}
/// Whether it takes keys itself. All others are pressed by the page, which
/// then knows where the keyboard goes from there.
fn takes_keys(target: &Focus) -> bool {
    matches!(
        target,
        Focus::Query | Focus::RenameQuery | Focus::BuilderControl(_)
    )
}
// The title-count editor and build actions are native widgets inside the
// entry body. Include only the currently rendered, enabled controls in Tab
// order, keeping text and IME events with exactly one focused field.
struct EditorFocus<'a> {
    own: &'a [(Id, Focus)],
    builder: bool,
    synchronize: bool,
    desired: Option<Id>,
    focused: Option<Focus>,
    controls: Vec<Id>,
}
impl<'a> EditorFocus<'a> {
    fn new(
        own: &'a [(Id, Focus)],
        focus: Option<&Focus>,
        builder: bool,
        synchronize: bool,
    ) -> Self {
        Self {
            own,
            builder,
            synchronize,
            desired: focus.map(focus_id),
            focused: None,
            controls: Vec::new(),
        }
    }
}
impl HistoryScope<'_> {
    fn native_focus(&self) -> bool {
        self.focus.as_ref().is_some_and(takes_keys)
    }
    /// Whether only a question can be answered right now.
    fn modal(&self) -> bool {
        !self.question.is_empty()
    }
}
impl Operation for EditorFocus<'_> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        let Some(id) = id else {
            return;
        };
        let own = self.own.iter().find(|(own, _)| own == id);
        let target = if let Some((_, target)) = own {
            target.clone()
        } else if self.builder {
            self.controls.push(id.clone());
            Focus::BuilderControl(id.clone())
        } else {
            return;
        };
        if self.synchronize {
            let desired = self.desired.as_ref() == Some(id);
            if desired && !state.is_focused() {
                state.focus();
            }
            if !desired && state.is_focused() {
                state.unfocus();
            }
        }
        if state.is_focused() && takes_keys(&target) {
            self.focused = Some(target);
        }
    }
}
struct MeasureFocus {
    target: Id,
    control: Option<Rectangle>,
    scroll: Option<(Rectangle, Rectangle, Vector)>,
}
impl Operation for MeasureFocus {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&self.target) {
            self.control = Some(bounds);
        }
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _: &mut dyn operation::Focusable,
    ) {
        self.container(id, bounds);
    }
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        _: &mut dyn operation::Scrollable,
    ) {
        if id == Some(&scroll_id()) {
            self.scroll = Some((bounds, content, translation));
        }
    }
}

impl Widget<DomainMessage, Theme, Renderer> for HistoryScope<'_> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }
    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<HistoryLocal>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(HistoryLocal::default())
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
        let mut editor = EditorFocus::new(
            &self.own,
            self.focus.as_ref(),
            self.builder,
            true,
        );
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            Layout::new(&node),
            renderer,
            &mut editor,
        );
        tree.state.downcast_mut::<HistoryLocal>().controls = editor.controls;
        if !self.native_focus() {
            tree.state.downcast_mut::<HistoryLocal>().composing = false;
        }
        if let Some(target) = self
            .focus
            .as_ref()
            .filter(|target| !self.modal() && **target != Focus::Back)
        {
            let mut measure = MeasureFocus {
                target: focus_id(target),
                control: None,
                scroll: None,
            };
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                Layout::new(&node),
                renderer,
                &mut measure,
            );
            if let (Some(control), Some((viewport, content, translation))) =
                (measure.control, measure.scroll)
            {
                let key = (target.clone(), control, viewport, content);
                let local = tree.state.downcast_mut::<HistoryLocal>();
                if local.reveal_key.as_ref() != Some(&key) {
                    // Measure the actual wrapped control and scroll viewport;
                    // no assumed row height or font-scale approximation.
                    let margin = 8.0;
                    let top = (control.y - content.y).max(0.0);
                    let maximum = (content.height - viewport.height).max(0.0);
                    let previous = translation.y.max(0.0).min(maximum);
                    let offset = if control.height
                        > viewport.height - 2.0 * margin
                        || top < previous + margin
                    {
                        (top - margin).max(0.0)
                    } else if top + control.height
                        > previous + viewport.height - margin
                    {
                        (top + control.height - viewport.height + margin)
                            .max(0.0)
                    } else {
                        previous
                    };
                    let mut operation = operation::scrollable::scroll_to(
                        scroll_id(),
                        operation::scrollable::AbsoluteOffset {
                            x: None,
                            y: Some(offset.min(maximum)),
                        },
                    );
                    self.content.as_widget_mut().operate(
                        &mut tree.children[0],
                        Layout::new(&node),
                        renderer,
                        &mut operation,
                    );
                    local.reveal_key = Some(key);
                }
            }
        } else {
            tree.state.downcast_mut::<HistoryLocal>().reveal_key = None;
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
        if !self.modal() && !tree.state.downcast_ref::<HistoryLocal>().composing && crate::domains::search::messages::subscriptions::is_search_shortcut(event) {
            shell.publish(message(Message::Fresh));shell.capture_event();return;
        }
        let native_focus = self.native_focus();
        if let Event::InputMethod(event) = event {
            tree.state.downcast_mut::<HistoryLocal>().composing = native_focus
                && match event {
                    input_method::Event::Preedit(content, _) => {
                        !content.is_empty()
                    }
                    _ => false,
                };
        }
        if let Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            repeat,
            ..
        }) = event
            && let Some(message) = key_message(
                key,
                *modifiers,
                *repeat,
                native_focus,
                tree.state.downcast_ref::<HistoryLocal>(),
                &self.question,
                self.focus.as_ref(),
                self.page,
            )
        {
            let message =
                if self.renaming && matches!(key, Key::Named(Named::Escape)) {
                    super::message(Message::RenameCancel)
                } else {
                    message
                };
            shell.publish(message);
            shell.capture_event();
            return;
        }
        let text_event =
            matches!(event, Event::Keyboard(_) | Event::InputMethod(_));
        if text_event && !native_focus {
            shell.capture_event();
            return;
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
        if matches!(event, Event::Mouse(_) | Event::Touch(_)) {
            let mut focus = EditorFocus::new(
                &self.own,
                self.focus.as_ref(),
                self.builder,
                false,
            );
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout,
                renderer,
                &mut focus,
            );
            if let Some(target) = focus.focused
                && self.focus.as_ref() != Some(&target)
            {
                shell.publish(message(Message::Focus(target)));
            }
            if self.modal() {
                shell.capture_event();
            }
        } else if text_event {
            shell.capture_event();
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
