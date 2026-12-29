//! Keyboard focus and activation for Iced's pointer-only buttons.
//!
//! The square controls of this crate carry their focus themselves. These
//! wrappers are for buttons drawn elsewhere.

use crate::paint;
use crate::tokens::Kit;

/// Adds native keyboard focus to the pinned Iced pointer-only button without
/// replacing its drawing or pointer behavior. Pass the same UI scale as the
/// wrapped button. The caller owns the action message and enabled state; wrap
/// enabled buttons only. The ring is the one that the controls of this crate
/// draw, which stays visible on any fill. The focus follows the ID.
pub fn keyboard_action_with_id<'a, Message: Clone + 'a + 'static>(
    content: impl Into<iced::Element<'a, Message>>,
    message: Message,
    scale: f32,
    id: impl Into<iced::advanced::widget::Id>,
) -> iced::Element<'a, Message> {
    let ring = Ring::Inside { corner: 0.0 };
    keyboard_action_inner(content, message, scale, id, ring, None)
}

/// A ring that a control chooses itself, as on television.
#[derive(Debug, Clone, Copy)]
pub struct FocusOutline {
    /// The color of the ring.
    pub color: iced::Color,
    /// The width of its stroke at 100% scale.
    pub width: f32,
    /// How far inside the control it lies, in logical pixels.
    pub inset: f32,
    /// How round it is, see [`crate::picture::corner`].
    pub corner: f32,
}

impl FocusOutline {
    fn draw(
        self,
        renderer: &mut iced::Renderer,
        bounds: iced::Rectangle,
        scale: f32,
    ) {
        use iced::advanced::Renderer as _;
        renderer.fill_quad(
            iced::advanced::renderer::Quad {
                bounds: bounds.shrink(self.inset),
                border: iced::Border {
                    color: self.color,
                    width: self.width * scale,
                    radius: self.corner.into(),
                },
                ..Default::default()
            },
            iced::Color::TRANSPARENT,
        );
    }
}

/// How a control shows that the keyboard is there.
#[derive(Debug, Clone, Copy)]
pub enum Ring {
    /// Inside the control, as everywhere in this crate.
    Inside {
        /// How round the control is, see [`FocusOutline::corner`].
        corner: f32,
    },
    /// In the gutter around it, for artwork whose caption lies flush with it.
    Around {
        /// How round the artwork is.
        corner: f32,
    },
    /// Inside the cover at the top of a card. The caption below it remains
    /// part of the same keyboard stop, with no stroke across its text.
    Cover {
        /// Height of the cover in logical pixels, excluding its caption.
        height: f32,
        /// How round the cover is.
        corner: f32,
    },
    /// As the control itself wants it.
    Outline(FocusOutline),
}

/// An action with another ring than the usual one.
pub fn keyboard_action_with_ring<'a, Message: Clone + 'a + 'static>(
    content: impl Into<iced::Element<'a, Message>>,
    message: Message,
    scale: f32,
    id: impl Into<iced::advanced::widget::Id>,
    ring: Ring,
) -> iced::Element<'a, Message> {
    keyboard_action_inner(content, message, scale, id, ring, None)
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

/// An action on artwork, whose owner hears which target was used last. The
/// button or poster inside is still the only source of pointer actions.
pub fn artwork_action<'a, Message: Clone + 'a + 'static>(
    content: impl Into<iced::Element<'a, Message>>,
    message: Message,
    scale: f32,
    id: impl Into<iced::advanced::widget::Id>,
    ring: Ring,
    binding: ArtworkBinding<Message>,
) -> iced::Element<'a, Message> {
    keyboard_action_inner(content, message, scale, id, ring, Some(binding))
}

fn keyboard_action_inner<'a, Message: Clone + 'a + 'static>(
    content: impl Into<iced::Element<'a, Message>>,
    message: Message,
    scale: f32,
    id: impl Into<iced::advanced::widget::Id>,
    ring: Ring,
    media: Option<ArtworkBinding<Message>>,
) -> iced::Element<'a, Message> {
    iced::Element::new(KeyboardAction {
        id: id.into(),
        content: content.into(),
        message,
        ring,
        media,
        scale: if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        },
    })
}
struct KeyboardAction<'a, Message> {
    id: iced::advanced::widget::Id,
    content: iced::Element<'a, Message>,
    message: Message,
    scale: f32,
    ring: Ring,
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
    // The pointer put the keyboard here. The ring waits for the first key, as
    // on the other controls of this crate.
    quiet: bool,
    identity: Option<iced::advanced::widget::Id>,
}
impl iced::advanced::widget::operation::Focusable for ActionFocus {
    fn is_focused(&self) -> bool {
        self.focused
    }
    fn focus(&mut self) {
        self.focused = true;
        self.quiet = false;
    }
    fn unfocus(&mut self) {
        self.focused = false;
        self.quiet = false;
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
            identity: Some(self.id.clone()),
            ..ActionFocus::default()
        })
    }
    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        vec![iced::advanced::widget::Tree::new(&self.content)]
    }
    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        let focus = tree.state.downcast_mut::<ActionFocus>();
        if focus.identity.as_ref() != Some(&self.id) {
            // A native Row may reuse a sibling slot for a different action.
            // Never let that action inherit focus or pointer interaction state.
            *focus = ActionFocus {
                identity: Some(self.id.clone()),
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
            Some(&self.id),
            layout.bounds(),
            tree.state.downcast_mut::<ActionFocus>(),
        );
        operation.custom(
            Some(&self.id),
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
            if let Some(target) = &self.media {
                shell.publish((target.remember)(self.id.clone()));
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
            if state.focused != focused || state.quiet != focused {
                state.focused = focused;
                state.quiet = focused;
                shell.request_redraw();
            }
        }
        let state = tree.state.downcast_mut::<ActionFocus>();
        let focused = state.focused && !shell.is_event_captured();
        if focused
            && state.quiet
            && matches!(
                event,
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { .. })
            )
        {
            state.quiet = false;
            shell.request_redraw();
        }
        if focused
            && let Some(handle) = shortcut
            && let iced::Event::Keyboard(key) = event
            && let Some(message) = handle(key)
        {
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
        if !focus.focused || focus.quiet {
            return;
        }
        let kit = Kit::new(self.scale);
        let bounds = layout.bounds();
        match self.ring {
            Ring::Inside { corner } => {
                paint::ring_round(renderer, bounds, &kit, corner);
            }
            Ring::Around { corner } => {
                let gap = kit.px(4.0);
                // Around a square it stays square.
                let corner = if corner > 0.0 { corner + gap } else { 0.0 };
                paint::ring_round(renderer, bounds.expand(gap), &kit, corner);
            }
            Ring::Cover { height, corner } => {
                use iced::advanced::Renderer as _;
                let cover = iced::Rectangle {
                    height: height.min(bounds.height),
                    ..bounds
                };
                // The poster can draw in a shader layer of its own.
                if let Some(visible) = cover.intersection(viewport) {
                    renderer.with_layer(visible, |renderer| {
                        paint::ring_round(renderer, cover, &kit, corner);
                    });
                }
            }
            Ring::Outline(outline) => {
                outline.draw(renderer, bounds, self.scale)
            }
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

    // Share the content's layout node here too. A focused artwork tile
    // can contain a caption whose tooltip extends beyond the tile.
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
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

/// An opt-in native horizontal row whose child state follows stable identities.
/// Use the same keys as named actions, including stable keys for non-actions.
/// Keys must be unique within this row. Surviving children retain focus and
/// pointer/overlay state across reordering; removed children are dropped. The
/// owner chooses any focus fallback for a removed action via its current scene.
/// Ordinary Row callers are unchanged.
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
