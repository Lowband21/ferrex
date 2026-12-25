//! Keyboard focus and activation for Iced's pointer-only buttons.
//!
//! The square controls of this crate carry their focus themselves. These
//! wrappers are for buttons drawn elsewhere.

/// Adds native keyboard focus to the pinned Iced pointer-only button without
/// replacing its drawing or pointer behavior. Pass the same UI scale as the
/// wrapped button. The caller owns the action message and enabled state; wrap
/// enabled buttons only. Focus uses the current user accent.
pub fn keyboard_action<'a, Message: Clone + 'a + 'static>(
    content: impl Into<iced::Element<'a, Message>>,
    message: Message,
    scale: f32,
) -> iced::Element<'a, Message> {
    keyboard_action_inner(content, message, scale, None, None, None)
}

/// The existing action/focus paint with a stable native focus target.
pub fn keyboard_action_with_id<'a, Message: Clone + 'a + 'static>(
    content: impl Into<iced::Element<'a, Message>>,
    message: Message,
    scale: f32,
    id: impl Into<iced::advanced::widget::Id>,
) -> iced::Element<'a, Message> {
    keyboard_action_inner(content, message, scale, Some(id.into()), None, None)
}

/// Opt-in inset focus ring for a filled primary action whose fill already uses
/// the focus accent. Other actions retain their existing accent edge.
pub fn keyboard_action_with_id_and_focus_ring<
    'a,
    Message: Clone + 'a + 'static,
>(
    content: impl Into<iced::Element<'a, Message>>,
    message: Message,
    scale: f32,
    id: impl Into<iced::advanced::widget::Id>,
    color: iced::Color,
) -> iced::Element<'a, Message> {
    keyboard_action_inner(
        content,
        message,
        scale,
        Some(id.into()),
        Some(color.into()),
        None,
    )
}

/// Follow the shape and stroke of a remote control without moving its
/// pointer target or replacing the original native action.
#[derive(Debug, Clone, Copy)]
pub struct FocusOutline {
    /// The color of the ring.
    pub color: iced::Color,
    /// The radius of its corners at 100% scale.
    pub radius: f32,
    /// The width of its stroke at 100% scale.
    pub width: f32,
}

impl From<iced::Color> for FocusOutline {
    fn from(color: iced::Color) -> Self {
        Self {
            color,
            radius: 2.,
            width: 2.,
        }
    }
}

/// An action whose focus ring follows the given outline.
pub fn outlined_action<'a, Message: Clone + 'a + 'static>(
    content: impl Into<iced::Element<'a, Message>>,
    message: Message,
    scale: f32,
    id: impl Into<iced::advanced::widget::Id>,
    outline: FocusOutline,
) -> iced::Element<'a, Message> {
    keyboard_action_inner(
        content,
        message,
        scale,
        Some(id.into()),
        Some(outline),
        None,
    )
}

/// Extra keys that a focused action answers.
pub type Shortcut<Message> =
    Box<dyn Fn(&iced::keyboard::Event) -> Option<Message>>;

/// What artwork tells its owner besides its own action.
pub struct ArtworkBinding<Message> {
    /// Names the target whenever it takes the focus or acts, so that the
    /// owner can return to it later.
    pub remember: fn(iced::advanced::widget::Id) -> Message,
    /// Answers further keys, such as the one that opens a menu. With a
    /// shortcut the target also takes a secondary click as focus.
    pub shortcut: Option<Shortcut<Message>>,
}

impl<Message> std::fmt::Debug for ArtworkBinding<Message> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArtworkBinding")
            .field("shortcut", &self.shortcut.is_some())
            .finish_non_exhaustive()
    }
}

/// An action on artwork. The ring is painted in the gutter around it, and the
/// owner hears which target was used last. The button or poster inside is
/// still the only source of pointer actions.
pub fn artwork_action<'a, Message: Clone + 'a + 'static>(
    content: impl Into<iced::Element<'a, Message>>,
    message: Message,
    scale: f32,
    id: impl Into<iced::advanced::widget::Id>,
    ring: Option<iced::Color>,
    binding: ArtworkBinding<Message>,
) -> iced::Element<'a, Message> {
    keyboard_action_inner(
        content,
        message,
        scale,
        Some(id.into()),
        ring.map(Into::into),
        Some(binding),
    )
}

fn keyboard_action_inner<'a, Message: Clone + 'a + 'static>(
    content: impl Into<iced::Element<'a, Message>>,
    message: Message,
    scale: f32,
    id: Option<iced::advanced::widget::Id>,
    focus_ring: Option<FocusOutline>,
    media: Option<ArtworkBinding<Message>>,
) -> iced::Element<'a, Message> {
    iced::Element::new(KeyboardAction {
        id,
        content: content.into(),
        message,
        focus_ring,
        media,
        scale: if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        },
    })
}
struct KeyboardAction<'a, Message> {
    id: Option<iced::advanced::widget::Id>,
    content: iced::Element<'a, Message>,
    message: Message,
    scale: f32,
    focus_ring: Option<FocusOutline>,
    media: Option<ArtworkBinding<Message>>,
}
/// Read-only admission snapshot for the existing measured native dispatcher.
/// The widget retains the actual enabled action supplied by its owner.
#[derive(Debug, Clone)]
pub struct NativeAction<Message> {
    /// What activating the control sends.
    pub message: Message,
    /// Whether the control holds the keyboard.
    pub focused: bool,
}
#[derive(Default)]
struct ActionFocus {
    focused: bool,
    // A desktop context click routes keys to the poster without drawing
    // a keyboard outline around the artwork and caption.
    pointer_menu: bool,
    identity: Option<iced::advanced::widget::Id>,
}
impl iced::advanced::widget::operation::Focusable for ActionFocus {
    fn is_focused(&self) -> bool {
        self.focused
    }
    fn focus(&mut self) {
        self.focused = true;
        self.pointer_menu = false;
    }
    fn unfocus(&mut self) {
        self.focused = false;
        self.pointer_menu = false;
    }
}
impl<Message: Clone + 'static>
    iced::advanced::Widget<Message, iced::Theme, iced::Renderer>
    for KeyboardAction<'_, Message>
{
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<ActionFocus>()
    }
    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(ActionFocus {
            identity: self.id.clone(),
            ..ActionFocus::default()
        })
    }
    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        vec![iced::advanced::widget::Tree::new(&self.content)]
    }
    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        let focus = tree.state.downcast_mut::<ActionFocus>();
        if focus.identity != self.id {
            // A native Row may reuse a sibling slot for a different action.
            // Never let that action inherit focus or pointer interaction state.
            *focus = ActionFocus {
                identity: self.id.clone(),
                ..ActionFocus::default()
            };
            tree.children.clear();
        }
        tree.diff_children(std::slice::from_ref(&self.content));
    }
    fn size(&self) -> iced::Size<iced::Length> {
        self.content.as_widget().size()
    }
    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        self.content.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            limits,
        )
    }
    fn operate(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        operation.focusable(
            self.id.as_ref(),
            layout.bounds(),
            tree.state.downcast_mut::<ActionFocus>(),
        );
        operation.custom(
            self.id.as_ref(),
            layout.bounds(),
            &mut NativeAction {
                message: self.message.clone(),
                focused: tree.state.downcast_ref::<ActionFocus>().focused,
            },
        );
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            operation,
        );
    }
    fn update(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        event: &iced::Event,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, Message>,
        viewport: &iced::Rectangle,
    ) {
        let remember = |shell: &mut iced::advanced::Shell<'_, Message>| {
            if let (Some(target), Some(id)) =
                (self.media.as_ref(), self.id.as_ref())
            {
                shell.publish((target.remember)(id.clone()));
            }
        };
        let shortcut = self
            .media
            .as_ref()
            .and_then(|binding| binding.shortcut.as_ref());
        let secondary = matches!(
            event,
            iced::Event::Mouse(iced::mouse::Event::ButtonPressed(
                iced::mouse::Button::Right
            ))
        );
        if secondary
            || matches!(
                event,
                iced::Event::Mouse(iced::mouse::Event::ButtonPressed(
                    iced::mouse::Button::Left
                )) | iced::Event::Touch(
                    iced::touch::Event::FingerPressed { .. }
                )
            )
        {
            // Native text inputs focus themselves on this same pointer event.
            // Release stale action focus even when an earlier sibling captured
            // the press, before a later Space/Enter can activate that action.
            let position = match event {
                iced::Event::Touch(iced::touch::Event::FingerPressed {
                    position,
                    ..
                }) => Some(*position),
                _ => cursor.position(),
            };
            let focused = (!secondary || shortcut.is_some())
                && !shell.is_event_captured()
                && position.is_some_and(|position| {
                    layout.bounds().contains(position)
                        && viewport.contains(position)
                });
            if focused {
                remember(shell);
            }
            let state = tree.state.downcast_mut::<ActionFocus>();
            // Only posters with a desktop menu take secondary focus. Keep
            // it quiet through the subsequent press on a menu command.
            let pointer_menu = focused && (secondary || state.pointer_menu);
            if state.focused != focused || state.pointer_menu != pointer_menu {
                state.focused = focused;
                state.pointer_menu = pointer_menu;
                shell.request_redraw();
            }
        }
        let focused = !shell.is_event_captured()
            && tree.state.downcast_ref::<ActionFocus>().focused;
        if focused
            && let Some(handle) = shortcut
            && let iced::Event::Keyboard(key) = event
            && let Some(message) = handle(key)
        {
            let state = tree.state.downcast_mut::<ActionFocus>();
            if state.pointer_menu {
                state.pointer_menu = false;
                shell.request_redraw();
            }
            remember(shell);
            shell.publish(message);
            // Tab still belongs to window traversal after dismissing a menu.
            if !matches!(
                key,
                iced::keyboard::Event::KeyPressed {
                    key: iced::keyboard::Key::Named(
                        iced::keyboard::key::Named::Tab
                    ),
                    ..
                }
            ) {
                shell.capture_event();
            }
            return;
        }
        if focused
            && matches!(
                event,
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key: iced::keyboard::Key::Named(
                        iced::keyboard::key::Named::Enter
                            | iced::keyboard::key::Named::Space
                    ),
                    repeat: false,
                    modifiers,
                    ..
                }) if modifiers.is_empty()
            )
        {
            remember(shell);
            shell.publish(self.message.clone());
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
    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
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
        let focus = tree.state.downcast_ref::<ActionFocus>();
        if focus.focused && !focus.pointer_menu {
            use iced::advanced::Renderer;
            renderer.fill_quad(
                iced::advanced::renderer::Quad {
                    bounds: if self.focus_ring.is_some() {
                        // The owner button retains fixed native padding even
                        // when its label scales. Keep the inset off the text.
                        layout.bounds().shrink(1.0)
                    } else if self.media.is_some() {
                        // Media captions sit flush with their artwork. Paint
                        // in the gutter without moving either hit target.
                        let bounds = layout.bounds();
                        let gap = 4. * self.scale;
                        iced::Rectangle {
                            x: bounds.x - gap,
                            y: bounds.y - gap,
                            width: bounds.width + 2. * gap,
                            height: bounds.height + 2. * gap,
                        }
                    } else {
                        layout.bounds()
                    },
                    border: iced::Border {
                        color: self
                            .focus_ring
                            .map(|ring| ring.color)
                            .unwrap_or_else(|| {
                                let accent = crate::accent::accent();
                                if self.media.is_some() {
                                    crate::accent::focus_on_slate(accent)
                                } else {
                                    accent
                                }
                            }),
                        width: self.focus_ring.map_or(2., |ring| ring.width)
                            * self.scale,
                        radius: ((if self.media.is_some() {
                            6.0
                        } else {
                            self.focus_ring.map_or(2., |ring| ring.radius)
                        }) * self.scale)
                            .into(),
                    },
                    ..Default::default()
                },
                iced::Color::TRANSPARENT,
            );
        }
    }
    fn mouse_interaction(
        &self,
        tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &iced::Renderer,
    ) -> iced::advanced::mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }
}

/// An opt-in native horizontal row whose child state follows stable identities.
/// Use the same keys as named actions, including stable keys for non-actions.
/// Keys must be unique within this row. Surviving children retain focus and
/// pointer/overlay state across reordering; removed children are dropped. The
/// owner chooses any focus fallback for a removed action via its current scene.
/// Anonymous keyboard_action callers and ordinary Row callers are unchanged.
pub fn keyed_action_row<
    'a,
    Message: 'a,
    Key: Into<iced::advanced::widget::Id>,
>(
    children: impl IntoIterator<Item = (Key, iced::Element<'a, Message>)>,
) -> KeyedActionRow<'a, Message> {
    let (keys, children): (Vec<_>, Vec<_>) = children
        .into_iter()
        .map(|(key, child)| (key.into(), child))
        .unzip();
    assert!(
        keys.iter()
            .enumerate()
            .all(|(i, key)| !keys[..i].contains(key)),
        "keyed_action_row requires unique child identities"
    );
    KeyedActionRow {
        keys,
        row: iced::widget::Row::with_children(children),
        fallback: None,
    }
}

/// See [`keyed_action_row`].
pub struct KeyedActionRow<'a, Message> {
    keys: Vec<iced::advanced::widget::Id>,
    row: iced::widget::Row<'a, Message>,
    fallback: Option<
        Box<
            dyn Fn(
                    &iced::advanced::widget::Id,
                ) -> Option<iced::advanced::widget::Id>
                + 'a,
        >,
    >,
}
impl<Message> std::fmt::Debug for KeyedActionRow<'_, Message> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyedActionRow")
            .field("keys", &self.keys)
            .finish_non_exhaustive()
    }
}
impl<'a, Message> KeyedActionRow<'a, Message> {
    /// Called only when a previously focused native ID no longer has focus after
    /// reconciliation. Return a visible native target inside this row, or None.
    /// This also covers native text inputs; no feature mapping is built in.
    pub fn focus_fallback(
        mut self,
        fallback: impl Fn(
            &iced::advanced::widget::Id,
        ) -> Option<iced::advanced::widget::Id>
        + 'a,
    ) -> Self {
        self.fallback = Some(Box::new(fallback));
        self
    }
    /// The gap between children.
    pub fn spacing(mut self, value: impl Into<iced::Pixels>) -> Self {
        self.row = self.row.spacing(value);
        self
    }
    /// The room around the children.
    pub fn padding(mut self, value: impl Into<iced::Padding>) -> Self {
        self.row = self.row.padding(value);
        self
    }
    /// The width of the row.
    pub fn width(mut self, value: impl Into<iced::Length>) -> Self {
        self.row = self.row.width(value);
        self
    }
    /// The height of the row.
    pub fn height(mut self, value: impl Into<iced::Length>) -> Self {
        self.row = self.row.height(value);
        self
    }
    /// Where children sit across the row.
    pub fn align_y(
        mut self,
        value: impl Into<iced::alignment::Vertical>,
    ) -> Self {
        self.row = self.row.align_y(value);
        self
    }
    /// Whether children are cut at the edge of the row.
    pub fn clip(mut self, value: bool) -> Self {
        self.row = self.row.clip(value);
        self
    }
}
struct ActionRowKeys {
    keys: Vec<iced::advanced::widget::Id>,
    focused: Option<iced::advanced::widget::Id>,
}
#[derive(Default)]
struct FocusedNativeId(Option<iced::advanced::widget::Id>);
impl iced::advanced::widget::Operation for FocusedNativeId {
    fn traverse(
        &mut self,
        operate: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation),
    ) {
        operate(self);
    }
    fn focusable(
        &mut self,
        id: Option<&iced::advanced::widget::Id>,
        _: iced::Rectangle,
        state: &mut dyn iced::advanced::widget::operation::Focusable,
    ) {
        if state.is_focused() {
            self.0 = id.cloned();
        }
    }
}
impl<Message> iced::advanced::Widget<Message, iced::Theme, iced::Renderer>
    for KeyedActionRow<'_, Message>
{
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<ActionRowKeys>()
    }
    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(ActionRowKeys {
            keys: self.keys.clone(),
            focused: None,
        })
    }
    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        self.row.children()
    }
    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        let state = tree.state.downcast_mut::<ActionRowKeys>();
        if state.keys != self.keys {
            let mut retained: Vec<_> = state
                .keys
                .iter()
                .cloned()
                .zip(std::mem::take(&mut tree.children))
                .collect();
            tree.children = self
                .keys
                .iter()
                .zip(self.row.children())
                .map(|(key, fresh)| {
                    retained
                        .iter()
                        .position(|(old, _)| old == key)
                        .map_or(fresh, |index| retained.remove(index).1)
                })
                .collect();
            state.keys.clone_from(&self.keys);
        }
        self.row.diff(tree);
    }
    fn size(&self) -> iced::Size<iced::Length> {
        self.row.size()
    }
    fn size_hint(&self) -> iced::Size<iced::Length> {
        self.row.size_hint()
    }
    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        let node = self.row.layout(tree, renderer, limits);
        let layout = iced::advanced::Layout::new(&node);
        let previous =
            tree.state.downcast_ref::<ActionRowKeys>().focused.clone();
        let mut focused = FocusedNativeId::default();
        self.row.operate(tree, layout, renderer, &mut focused);
        if focused.0.is_none()
            && let Some(target) = previous.as_ref().and_then(|old| {
                self.fallback.as_ref().and_then(|fallback| fallback(old))
            })
        {
            self.row.operate(
                tree,
                layout,
                renderer,
                &mut iced::advanced::widget::operation::focusable::focus::<()>(
                    target,
                ),
            );
            self.row.operate(tree, layout, renderer, &mut focused);
        }
        tree.state.downcast_mut::<ActionRowKeys>().focused = focused.0;
        node
    }
    fn operate(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        self.row.operate(tree, layout, renderer, operation);
        let mut focused = FocusedNativeId::default();
        self.row.operate(tree, layout, renderer, &mut focused);
        tree.state.downcast_mut::<ActionRowKeys>().focused = focused.0;
    }
    fn update(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        event: &iced::Event,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, Message>,
        viewport: &iced::Rectangle,
    ) {
        self.row.update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
        let mut focused = FocusedNativeId::default();
        self.row.operate(tree, layout, renderer, &mut focused);
        tree.state.downcast_mut::<ActionRowKeys>().focused = focused.0;
    }
    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        self.row
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
    }
    fn mouse_interaction(
        &self,
        tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::advanced::mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &iced::Renderer,
    ) -> iced::advanced::mouse::Interaction {
        self.row
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &iced::Rectangle,
        translation: iced::Vector,
    ) -> Option<
        iced::advanced::overlay::Element<
            'b,
            Message,
            iced::Theme,
            iced::Renderer,
        >,
    > {
        self.row
            .overlay(tree, layout, renderer, viewport, translation)
    }
}
impl<'a, Message: 'a> From<KeyedActionRow<'a, Message>>
    for iced::Element<'a, Message>
{
    fn from(row: KeyedActionRow<'a, Message>) -> Self {
        Self::new(row)
    }
}
