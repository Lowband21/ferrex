//! Preview-only keyboard scope. Intercept before text input consumes Escape;
//! all other events retain the production widgets' ordinary pointer behavior.
use super::{Action, DomainMessage, FocusTarget, Surface, message, surface_id};
use ferrex_player_ui::infra::design_preview::curation::RevealGeometry;
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, overlay, renderer,
    widget::{Id, Operation, Tree, operation, tree},
};
use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, keyboard,
    mouse,
};

pub(super) fn search_id(session: uuid::Uuid) -> Id {
    Id::from(format!("assisted-curation-search:{session}"))
}
pub(super) fn target_id(target: &FocusTarget, session: uuid::Uuid) -> Id {
    Id::from(format!("assisted-curation-focus:{session}:{target:?}"))
}

pub(super) fn root_id(generation: u64, epoch: u64) -> Id {
    Id::from(format!("assisted-curation-root:{generation}:{epoch}"))
}

pub(super) fn scope<'a>(
    content: Element<'a, DomainMessage>,
    generation: u64,
    session: uuid::Uuid,
    epoch: u64,
) -> Element<'a, DomainMessage> {
    Element::new(KeyboardScope {
        content: iced::widget::container(content)
            .id(root_id(generation, epoch))
            .into(),
        generation,
        session,
    })
}
struct KeyboardScope<'a> {
    content: Element<'a, DomainMessage>,
    generation: u64,
    session: uuid::Uuid,
}
#[derive(Default)]
struct InputState {
    composing: bool,
}

fn key_action(
    event: &Event,
    search_focused: bool,
    composing: bool,
) -> Option<Action> {
    let Event::Keyboard(keyboard::Event::KeyPressed {
        key,
        modifiers,
        repeat,
        ..
    }) = event
    else {
        return None;
    };
    if modifiers.control()
        || modifiers.alt()
        || modifiers.logo()
        || (search_focused && composing)
    {
        return None;
    }
    match key {
        keyboard::Key::Named(keyboard::key::Named::Tab) => {
            Some(Action::TraverseFocus {
                backwards: modifiers.shift(),
                search_focused,
            })
        }
        keyboard::Key::Named(keyboard::key::Named::Enter) if !repeat => {
            Some(Action::ActivateFocused { search_focused })
        }
        keyboard::Key::Named(keyboard::key::Named::Escape) if !repeat => {
            Some(Action::Back)
        }
        _ => None,
    }
}
struct SearchFocus {
    id: Id,
    focused: bool,
}
impl Operation for SearchFocus {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        if id == Some(&self.id) {
            self.focused = state.is_focused();
        }
    }
}
impl Widget<DomainMessage, Theme, Renderer> for KeyboardScope<'_> {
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
        self.content.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            limits,
        )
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
        let mut focused = SearchFocus {
            id: search_id(self.session),
            focused: false,
        };
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            &mut focused,
        );
        let local = tree.state.downcast_mut::<InputState>();
        match event {
            Event::InputMethod(
                iced::advanced::input_method::Event::Preedit(text, _),
            ) => local.composing = !text.is_empty(),
            Event::InputMethod(
                iced::advanced::input_method::Event::Commit(_)
                | iced::advanced::input_method::Event::Closed,
            ) => local.composing = false,
            _ if !focused.focused => local.composing = false,
            _ => {}
        }
        if let Some(action) =
            key_action(event, focused.focused, local.composing)
        {
            shell.publish(DomainMessage::DesignPreview(
                ferrex_player_ui::infra::design_preview::DesignPreviewMessage::Routed {
                    generation: self.generation,
                    message: Box::new(message(action)),
                },
            ));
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

/// Content-space rectangles are collected from the laid-out widget tree; no
/// assumptions about card size, row count, wrapping, or user scale are needed.
struct Measure {
    session: uuid::Uuid,
    target: FocusTarget,
    epoch: u64,
    surface: Surface,
    control: Option<Rectangle>,
    scroll: Option<(Rectangle, Rectangle, Vector)>,
}
fn reveal(
    control: Rectangle,
    viewport: Rectangle,
    content: Rectangle,
    translation: Vector,
) -> RevealGeometry {
    let top = (control.y - content.y).max(0.0);
    let maximum = (content.height - viewport.height).max(0.0);
    let previous_offset = translation.y.max(0.0).min(maximum);
    let margin = 8.0;
    let offset = if top < previous_offset + margin {
        (top - margin).max(0.0)
    } else if top + control.height > previous_offset + viewport.height - margin
    {
        (top + control.height + margin - viewport.height).max(0.0)
    } else {
        previous_offset
    }
    .min(maximum);
    RevealGeometry {
        top,
        height: control.height,
        viewport_height: viewport.height,
        content_height: content.height,
        previous_offset,
        offset,
    }
}
impl Operation<DomainMessage> for Measure {
    fn traverse(
        &mut self,
        operate: &mut dyn FnMut(&mut dyn Operation<DomainMessage>),
    ) {
        operate(self);
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&target_id(&self.target, self.session)) {
            self.control = Some(bounds);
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
        if id == Some(&Id::from(surface_id(self.surface))) {
            self.scroll = Some((bounds, content, translation));
        }
    }
    fn finish(&self) -> operation::Outcome<DomainMessage> {
        match (self.control, self.scroll) {
            (Some(control), Some((viewport, content, translation))) => {
                operation::Outcome::Some(message(Action::FocusMeasured {
                    target: self.target.clone(),
                    epoch: self.epoch,
                    surface: self.surface,
                    geometry: reveal(control, viewport, content, translation),
                }))
            }
            _ => operation::Outcome::None,
        }
    }
}
/// Only touch this session's text field, and do not reset an existing selection.
struct SearchFocusUpdate {
    id: Id,
    focused: bool,
}
impl Operation<DomainMessage> for SearchFocusUpdate {
    fn traverse(
        &mut self,
        operate: &mut dyn FnMut(&mut dyn Operation<DomainMessage>),
    ) {
        operate(self);
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        if id != Some(&self.id) {
            return;
        }
        if self.focused && !state.is_focused() {
            state.focus();
        } else if !self.focused && state.is_focused() {
            state.unfocus();
        }
    }
}

pub(super) fn synchronize(
    target: FocusTarget,
    epoch: u64,
    surface: Option<Surface>,
    generation: u64,
    session: uuid::Uuid,
) -> iced::Task<DomainMessage> {
    let focus = iced::advanced::widget::operate(operation::scope(
        root_id(generation, epoch),
        SearchFocusUpdate {
            id: search_id(session),
            focused: target == FocusTarget::Search,
        },
    ));
    // Retry floats above the list. It never needs a scroll adjustment.
    let measure = surface
        .filter(|_| target != FocusTarget::Retry)
        .map(|surface| {
            iced::advanced::widget::operate(operation::scope(
                root_id(generation, epoch),
                Measure {
                    session,
                    target,
                    epoch,
                    surface,
                    control: None,
                    scroll: None,
                },
            ))
        })
        .unwrap_or_else(iced::Task::none);
    crate::design_preview::fence(focus.chain(measure), generation)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(
        named: keyboard::key::Named,
        modifiers: keyboard::Modifiers,
    ) -> Event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(named),
            modified_key: keyboard::Key::Named(named),
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers,
            text: None,
            repeat: false,
        })
    }
    #[test]
    fn search_keys_have_one_owner_but_ime_and_editing_keep_native_input() {
        assert!(matches!(
            key_action(
                &key(keyboard::key::Named::Tab, keyboard::Modifiers::SHIFT),
                true,
                false
            ),
            Some(Action::TraverseFocus {
                backwards: true,
                search_focused: true
            })
        ));
        assert!(matches!(
            key_action(
                &key(keyboard::key::Named::Enter, keyboard::Modifiers::empty()),
                true,
                false
            ),
            Some(Action::ActivateFocused {
                search_focused: true
            })
        ));
        assert!(matches!(
            key_action(
                &key(
                    keyboard::key::Named::Escape,
                    keyboard::Modifiers::empty()
                ),
                true,
                false
            ),
            Some(Action::Back)
        ));
        for named in [
            keyboard::key::Named::Enter,
            keyboard::key::Named::Escape,
            keyboard::key::Named::Tab,
        ] {
            assert!(
                key_action(
                    &key(named, keyboard::Modifiers::empty()),
                    true,
                    true
                )
                .is_none()
            );
            assert!(
                key_action(&key(named, keyboard::Modifiers::CTRL), true, false)
                    .is_none()
            );
        }
        assert!(
            key_action(
                &key(
                    keyboard::key::Named::ArrowLeft,
                    keyboard::Modifiers::empty()
                ),
                true,
                false
            )
            .is_none()
        );
    }
    #[test]
    fn measured_reveal_handles_wrapped_rows_and_viewport_origin_without_resetting_visible_controls()
     {
        let viewport = Rectangle {
            x: 0.0,
            y: 100.0,
            width: 800.0,
            height: 400.0,
        };
        let content = Rectangle {
            height: 1500.0,
            ..viewport
        };
        let button = Rectangle {
            x: 20.0,
            y: 1050.0,
            width: 90.0,
            height: 40.0,
        };
        let below = reveal(button, viewport, content, Vector::new(0.0, 120.0));
        assert_eq!(below.top, 950.0);
        assert_eq!(below.offset, 598.0);
        let visible =
            reveal(button, viewport, content, Vector::new(0.0, 650.0));
        assert_eq!(visible.offset, 650.0);
        let above = reveal(button, viewport, content, Vector::new(0.0, 1000.0));
        assert_eq!(above.offset, 942.0);
    }
    #[test]
    fn focus_operations_are_idempotent_and_reject_other_windows_generations_and_epochs()
     {
        #[derive(Default)]
        struct Field {
            focused: bool,
            moves_to_end: usize,
        }
        impl operation::Focusable for Field {
            fn is_focused(&self) -> bool {
                self.focused
            }
            fn focus(&mut self) {
                self.focused = true;
                self.moves_to_end += 1;
            }
            fn unfocus(&mut self) {
                self.focused = false;
            }
        }
        let id = search_id(uuid::Uuid::new_v4());
        let bounds = Rectangle::default();
        let root = root_id(7, 12);
        let mut update = operation::scope(
            root.clone(),
            SearchFocusUpdate {
                id: id.clone(),
                focused: true,
            },
        );
        let mut field = Field::default();
        for wrong_root in
            [Id::from("secondary-window"), root_id(8, 12), root_id(7, 13)]
        {
            update.container(Some(&wrong_root), bounds);
            update.traverse(&mut |op| {
                op.focusable(Some(&id), bounds, &mut field)
            });
        }
        assert!(!field.focused);
        for _ in 0..2 {
            update.container(Some(&root), bounds);
            update.traverse(&mut |op| {
                op.focusable(Some(&id), bounds, &mut field)
            });
        }
        assert!(field.focused);
        assert_eq!(
            field.moves_to_end, 1,
            "editing an already-focused input must retain its selection"
        );
        let mut other = Field {
            focused: true,
            moves_to_end: 0,
        };
        let mut unfocus = SearchFocusUpdate { id, focused: false };
        unfocus.focusable(
            Some(&Id::from("production-search")),
            bounds,
            &mut other,
        );
        assert!(other.focused);
    }
}
