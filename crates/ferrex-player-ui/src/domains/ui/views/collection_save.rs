//! A compact production collection destination and save-receipt overlay.
//!
//! Collection operations and their uncertain outcomes belong to the domain
//! model. This view only presents the current receipt and explicit actions.
use crate::{
    domains::ui::{
        collection_save::{
            CollectionSaveFocus, CollectionSaveMessage, CollectionSaveOutcome,
            CollectionSavePhase, CollectionSaveState,
        },
        messages::UiMessage,
        theme,
    },
    infra::design_tokens::SurfaceTokens,
    state::State,
};
use iced::{
    Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, input_method, layout, overlay,
        renderer,
        widget::{Id, Operation, Tree, operation, tree},
    },
    keyboard, mouse,
    widget::{
        Space, button, column, container, row, scrollable, text, text_input,
    },
};

pub fn view_collection_save(state: &State) -> Option<Element<'_, UiMessage>> {
    let save = &state.domains.ui.state.collection_save;
    if !save.visible {
        return None;
    }
    let sizes = &state.domains.ui.state.size_provider;
    let surfaces = SurfaceTokens::from_sizes(sizes);
    let fonts = &sizes.font;
    let gap = sizes.spacing.sm;
    let mut body = column![
        text("Save to collection")
            .size(fonts.title)
            .color(surfaces.primary(theme::MediaServerTheme::TEXT_PRIMARY)),
        text(save.title.as_str())
            .size(fonts.body_lg)
            .color(surfaces.primary(theme::MediaServerTheme::TEXT_PRIMARY)),
    ]
    .spacing(gap);

    if let Some(destination) = save
        .selected_title()
        .filter(|_| save.phase != CollectionSavePhase::NewCollection)
    {
        body = body.push(
            text(format!("Destination: {destination}"))
                .size(fonts.body)
                .color(
                    surfaces.secondary(theme::MediaServerTheme::TEXT_SECONDARY),
                ),
        );
    }

    if save.phase == CollectionSavePhase::Choosing {
        if save.destinations.is_empty() {
            body = body.push(
                text("No collections to save to yet. Create one below.")
                    .size(fonts.body)
                    .color(
                        surfaces
                            .secondary(theme::MediaServerTheme::TEXT_SECONDARY),
                    ),
            );
        } else {
            body = body.push(
                text("Choose a destination").size(fonts.caption).color(
                    surfaces.secondary(theme::MediaServerTheme::TEXT_SECONDARY),
                ),
            );
            let mut destinations = column![].spacing(gap);
            for destination in save.visible_destinations() {
                let id = destination.identity.id;
                let selected = save.selected == Some(id);
                let mut label = if selected {
                    format!("Selected · {}", destination.title)
                } else {
                    destination.title.clone()
                };
                if save.destination_needs_check(id) {
                    label.push_str(" · Needs membership check");
                }
                destinations = destinations.push(action(
                    surfaces,
                    label,
                    CollectionSaveMessage::Choose(id),
                    CollectionSaveFocus::Destination(id),
                    save,
                    false,
                    fonts.body,
                    sizes.scale(10.0),
                ));
            }
            body = body.push(destinations);
            if save.can_previous_page() || save.can_next_page() {
                let mut pages = row![].spacing(gap);
                if save.can_previous_page() {
                    pages = pages.push(action(
                        surfaces,
                        "Previous destinations",
                        CollectionSaveMessage::PreviousPage,
                        CollectionSaveFocus::PreviousPage,
                        save,
                        false,
                        fonts.caption,
                        gap,
                    ));
                }
                if save.can_next_page() {
                    pages = pages.push(action(
                        surfaces,
                        "More destinations",
                        CollectionSaveMessage::NextPage,
                        CollectionSaveFocus::NextPage,
                        save,
                        false,
                        fonts.caption,
                        gap,
                    ));
                }
                body = body.push(pages);
            }
        }
    }

    if save.phase == CollectionSavePhase::NewCollection {
        body = body
            .push(text("New collection").size(fonts.body_lg))
            .push(text("Name").size(fonts.caption))
            .push(
                container(
                    text_input("Collection name", &save.new_collection_name)
                        .id(name_input_id())
                        .size(fonts.body)
                        .padding(sizes.scale(10.0))
                        .style(theme::resolved_input_style(
                            surfaces,
                            theme::TextInput::style(),
                        ))
                        .on_input(|value| {
                            CollectionSaveMessage::NewCollectionNameChanged(
                                value,
                            )
                            .into()
                        }),
                )
                .id(focus_id(&CollectionSaveFocus::NewCollectionName)),
            )
            .push(
                text("Private · Movies and series. You can rename it later.")
                    .size(fonts.caption)
                    .color(
                        surfaces
                            .secondary(theme::MediaServerTheme::TEXT_SECONDARY),
                    ),
            );
    }
    if matches!(
        save.phase,
        CollectionSavePhase::Creating | CollectionSavePhase::CreationUncertain
    ) {
        body = body.push(
            text(format!(
                "New collection: {}",
                save.new_collection_name.trim()
            ))
            .size(fonts.body)
            .color(surfaces.primary(theme::MediaServerTheme::TEXT_PRIMARY)),
        );
    }
    if save.created_collection == save.selected
        && save.created_collection.is_some()
    {
        body = body.push(
            text("Collection created. Saving the title is a separate step.")
                .size(fonts.caption)
                .color(
                    surfaces.secondary(theme::MediaServerTheme::TEXT_SECONDARY),
                ),
        );
    }

    if let Some(copy) = status_copy(save) {
        body =
            body.push(text(copy).size(fonts.body).color(
                surfaces.primary(theme::MediaServerTheme::TEXT_PRIMARY),
            ));
    }
    if let Some(error) = &save.error {
        body = body.push(
            text(error.as_str())
                .size(fonts.caption)
                .color(theme::MediaServerTheme::ERROR),
        );
    }
    if save.is_busy() {
        body = body.push(
            text(if save.phase == CollectionSavePhase::Loading { "You can close this panel and return to the title." } else { "You can close this panel. An in-progress change may still finish." })
                .size(fonts.caption)
                .color(surfaces.secondary(theme::MediaServerTheme::TEXT_SECONDARY)),
        );
    }

    // Each action occupies its own compact row: long media/collection titles
    // can wrap at user-selected font scale without crushing neighboring actions.
    let mut actions = column![].spacing(gap);
    if save.phase == CollectionSavePhase::NewCollection {
        if save.can_create_and_save() {
            actions = actions.push(action(
                surfaces,
                "Create collection and save",
                CollectionSaveMessage::CreateAndSave,
                CollectionSaveFocus::CreateAndSave,
                save,
                true,
                fonts.body,
                sizes.scale(10.0),
            ));
        }
        actions = actions.push(action(
            surfaces,
            "Back to collections",
            CollectionSaveMessage::CancelNewCollection,
            CollectionSaveFocus::CancelNewCollection,
            save,
            false,
            fonts.body,
            sizes.scale(10.0),
        ));
    }
    if save.can_continue_creation() {
        actions = actions.push(action(
            surfaces,
            "Continue creating this collection",
            CollectionSaveMessage::ContinueCreation,
            CollectionSaveFocus::ContinueCreation,
            save,
            true,
            fonts.body,
            sizes.scale(10.0),
        ));
        actions = actions.push(text("This continues the original creation request. It will not create another collection.")
            .size(fonts.caption).color(surfaces.secondary(theme::MediaServerTheme::TEXT_SECONDARY)));
    }
    if save.can_save() {
        let destination =
            save.selected_title().unwrap_or("selected collection");
        actions = actions.push(action(
            surfaces,
            format!("Save {} → {destination}", save.title),
            CollectionSaveMessage::Submit,
            CollectionSaveFocus::Submit,
            save,
            true,
            fonts.body,
            sizes.scale(10.0),
        ));
    }
    if save.can_new_collection() {
        actions = actions.push(action(
            surfaces,
            "New collection",
            CollectionSaveMessage::NewCollection,
            CollectionSaveFocus::NewCollection,
            save,
            save.destinations.is_empty(),
            fonts.body,
            sizes.scale(10.0),
        ));
    }
    if save.can_retry() {
        actions = actions.push(action(
            surfaces,
            if save.can_check_membership() {
                "Check membership"
            } else {
                "Retry loading collections"
            },
            CollectionSaveMessage::Retry,
            CollectionSaveFocus::Retry,
            save,
            false,
            fonts.body,
            sizes.scale(10.0),
        ));
    }
    if save.can_undo() {
        actions = actions.push(action(
            surfaces,
            format!("Undo saving {}", save.title),
            CollectionSaveMessage::Undo,
            CollectionSaveFocus::Undo,
            save,
            false,
            fonts.body,
            sizes.scale(10.0),
        ));
        if save.created_collection == save.selected {
            actions = actions.push(
                text("Undo removes this title. The new collection remains.")
                    .size(fonts.caption)
                    .color(
                        surfaces
                            .secondary(theme::MediaServerTheme::TEXT_SECONDARY),
                    ),
            );
        }
    }
    if save.can_view_collection() {
        actions = actions.push(action(
            surfaces,
            format!("View {}", save.selected_title().unwrap_or("collection")),
            CollectionSaveMessage::ViewCollection,
            CollectionSaveFocus::ViewCollection,
            save,
            false,
            fonts.body,
            sizes.scale(10.0),
        ));
    }
    if save.can_change_destination() {
        actions = actions.push(action(
            surfaces,
            "Choose another collection",
            CollectionSaveMessage::ChangeDestination,
            CollectionSaveFocus::ChangeDestination,
            save,
            false,
            fonts.body,
            sizes.scale(10.0),
        ));
        if save.can_undo() {
            actions = actions.push(
                text("Choosing another collection ends Undo for this save.")
                    .size(fonts.caption)
                    .color(
                        surfaces
                            .secondary(theme::MediaServerTheme::TEXT_SECONDARY),
                    ),
            );
        }
    }
    body = body.push(Space::new().height(gap)).push(actions);
    let close = action(
        surfaces,
        "Close",
        CollectionSaveMessage::Dismiss,
        CollectionSaveFocus::Dismiss,
        save,
        false,
        fonts.body,
        sizes.scale(10.0),
    );
    let dialog = container(Element::new(PinnedFooter {
        children: vec![
            scrollable(body)
                .id(scroll_id())
                .spacing(gap)
                .height(Length::Shrink)
                .into(),
            close,
        ],
        gap: sizes.spacing.md,
    }))
    .id("collection-save-dialog")
    .padding(sizes.spacing.lg)
    .width(Length::Fixed(sizes.scale(570.0).min(
        (state.window_size.width - 2.0 * sizes.spacing.md).max(1.0),
    )))
    .max_height((state.window_size.height - 2.0 * sizes.spacing.md).max(1.0))
    .style(theme::resolved_modal_style(surfaces));
    let surface = container(dialog)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .padding(sizes.spacing.md)
        .style(theme::resolved_modal_backdrop(surfaces));
    Some(Element::new(ModalScope {
        content: surface.into(),
        focus: save.focus.clone(),
    }))
}

fn action<'a>(
    surfaces: SurfaceTokens,
    label: impl Into<String>,
    message: CollectionSaveMessage,
    target: CollectionSaveFocus,
    state: &CollectionSaveState,
    primary: bool,
    font_size: f32,
    padding: f32,
) -> Element<'a, UiMessage> {
    let focused = state.is_focused(&target);
    container(
        button(text(label.into()).size(font_size))
            .on_press(message.into())
            .width(Length::Fill)
            .padding(padding)
            .style(move |theme, status| {
                let mut style = if primary {
                    theme::resolved_button_style(
                        surfaces,
                        theme::Button::Primary,
                    )(theme, status)
                } else {
                    theme::resolved_button_style(
                        surfaces,
                        theme::Button::Secondary,
                    )(theme, status)
                };
                if focused {
                    style.border.color =
                        surfaces.focus(theme::MediaServerTheme::TEXT_PRIMARY);
                    style.border.width = 3.0;
                }
                style
            }),
    )
    .id(focus_id(&target))
    .into()
}

fn status_copy(state: &CollectionSaveState) -> Option<&'static str> {
    use CollectionSaveOutcome as Outcome;
    use CollectionSavePhase as Phase;
    match state.phase {
        Phase::Idle | Phase::Choosing | Phase::NewCollection => None,
        Phase::Creating => {
            Some("Creating the collection before saving this title…")
        }
        Phase::CreationUncertain => Some(
            "Creation is not confirmed. Continue the same request to check or finish it before saving this title.",
        ),
        Phase::Loading => Some("Loading writable collections…"),
        Phase::Saving => Some("Saving this title…"),
        Phase::Reconciling => Some("Checking collection membership…"),
        Phase::Undoing => Some("Removing the item added by this save…"),
        Phase::Error => Some(if state.can_check_membership() {
            "Membership is not confirmed. Check again before retrying a change."
        } else {
            "This request could not be completed."
        }),
        Phase::Outcome => match state.outcome.as_ref() {
            Some(Outcome::Added) => Some("Saved to this collection."),
            Some(Outcome::AlreadyPresent) => {
                Some("Already in this collection. Nothing was added.")
            }
            Some(Outcome::Unavailable) => {
                Some("This title could not be added because it is unavailable.")
            }
            Some(Outcome::PresentAfterUncertain) => {
                Some("This title is in the collection.")
            }
            Some(Outcome::AbsentAfterUncertain) => Some(if state.can_save() {
                "Not in this collection. You can explicitly save it again."
            } else {
                "This title is not in the collection."
            }),
            Some(Outcome::Removed) => {
                Some("This title is no longer in this collection.")
            }
            None => None,
        },
    }
}

/// Lay out the measured footer first, then give only the remaining height to
/// the shrink-sized scrolling body. A plain shrink Column lets its first child
/// consume the entire maximum height before it measures Close.
struct PinnedFooter<'a> {
    children: Vec<Element<'a, UiMessage>>,
    gap: f32,
}
impl Widget<UiMessage, Theme, Renderer> for PinnedFooter<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }
    fn children(&self) -> Vec<Tree> {
        self.children
            .iter()
            .map(|child| Tree::new(child.as_widget()))
            .collect()
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let footer = self.children[1].as_widget_mut().layout(
            &mut tree.children[1],
            renderer,
            &limits.loose(),
        );
        let gap = self
            .gap
            .min((limits.max().height - footer.size().height).max(0.0));
        let available =
            (limits.max().height - footer.size().height - gap).max(0.0);
        let body = self.children[0].as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            &limits.loose().max_height(available),
        );
        let height = body.size().height + gap + footer.size().height;
        let size = limits.resolve(
            Length::Fill,
            Length::Shrink,
            Size::new(body.size().width.max(footer.size().width), height),
        );
        let footer_y = body.size().height + gap;
        layout::Node::with_children(
            size,
            vec![body, footer.move_to(Point::new(0.0, footer_y))],
        )
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.traverse(&mut |operation| {
            for ((child, state), layout) in self
                .children
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                child
                    .as_widget_mut()
                    .operate(state, layout, renderer, operation);
            }
        });
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, UiMessage>,
        viewport: &Rectangle,
    ) {
        for ((child, state), layout) in self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            child.as_widget_mut().update(
                state, event, layout, cursor, renderer, clipboard, shell,
                viewport,
            );
            if shell.is_event_captured() {
                break;
            }
        }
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
        for ((child, state), layout) in self
            .children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
        {
            child
                .as_widget()
                .draw(state, renderer, theme, style, layout, cursor, viewport);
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
        self.children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((child, state), layout)| {
                child.as_widget().mouse_interaction(
                    state, layout, cursor, viewport, renderer,
                )
            })
            .max()
            .unwrap_or_default()
    }
    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'a, UiMessage, Theme, Renderer>> {
        overlay::from_children(
            &mut self.children,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

fn key_message(
    key: &keyboard::Key,
    modifiers: keyboard::Modifiers,
    repeat: bool,
) -> Option<CollectionSaveMessage> {
    use keyboard::key::Named;
    if modifiers.control() || modifiers.alt() || modifiers.logo() {
        return None;
    }
    match key {
        keyboard::Key::Named(Named::Tab) => {
            Some(CollectionSaveMessage::MoveFocus {
                backward: modifiers.shift(),
            })
        }
        keyboard::Key::Named(Named::Enter | Named::Space) if !repeat => {
            Some(CollectionSaveMessage::ActivateFocused)
        }
        keyboard::Key::Character(value) if value == " " && !repeat => {
            Some(CollectionSaveMessage::ActivateFocused)
        }
        keyboard::Key::Named(Named::Escape) if !repeat => {
            Some(CollectionSaveMessage::Dismiss)
        }
        _ => None,
    }
}

fn scoped_key_message(
    key: &keyboard::Key,
    modifiers: keyboard::Modifiers,
    repeat: bool,
    editing_name: bool,
    composing: bool,
) -> Option<CollectionSaveMessage> {
    use keyboard::key::Named;
    if editing_name {
        if composing && !matches!(key, keyboard::Key::Named(Named::Tab)) {
            return None;
        }
        // Spaces, cursor movement, editing shortcuts and composed text belong
        // to the text input, never to button activation or browse shortcuts.
        if !matches!(
            key,
            keyboard::Key::Named(Named::Tab | Named::Enter | Named::Escape)
        ) {
            return None;
        }
    }
    key_message(key, modifiers, repeat)
}

/// Modal input is handled before the underlying detail widgets see an event.
/// Global subscriptions are separately disabled while this panel is visible.
struct ModalScope<'a> {
    content: Element<'a, UiMessage>,
    focus: Option<CollectionSaveFocus>,
}

fn focus_id(target: &CollectionSaveFocus) -> Id {
    Id::from(format!("collection-save-focus:{target:?}"))
}
fn scroll_id() -> Id {
    Id::from("collection-save-body")
}
fn name_input_id() -> Id {
    Id::from("collection-save-new-name")
}
#[derive(Debug, Default)]
struct ModalLocal {
    reveal_key: Option<(CollectionSaveFocus, Rectangle, Rectangle, Rectangle)>,
    composing: bool,
}
struct NameFocus {
    desired: Option<bool>,
    focused: bool,
}
impl Operation for NameFocus {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        if id != Some(&name_input_id()) {
            return;
        }
        if let Some(desired) = self.desired {
            if desired && !state.is_focused() {
                state.focus();
            }
            if !desired && state.is_focused() {
                state.unfocus();
            }
        }
        self.focused = state.is_focused();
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

impl Widget<UiMessage, Theme, Renderer> for ModalScope<'_> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }
    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<ModalLocal>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(ModalLocal::default())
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
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            Layout::new(&node),
            renderer,
            &mut NameFocus {
                desired: Some(
                    self.focus == Some(CollectionSaveFocus::NewCollectionName),
                ),
                focused: false,
            },
        );
        if self.focus != Some(CollectionSaveFocus::NewCollectionName) {
            tree.state.downcast_mut::<ModalLocal>().composing = false;
        }
        if let Some(target) = self
            .focus
            .as_ref()
            .filter(|target| **target != CollectionSaveFocus::Dismiss)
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
                let local = tree.state.downcast_mut::<ModalLocal>();
                if local.reveal_key.as_ref() != Some(&key) {
                    // Measure the actual wrapped control and scroll viewport;
                    // no assumed row height or font-scale approximation.
                    let margin = 8.0;
                    let top = (control.y - content.y).max(0.0);
                    let maximum = (content.height - viewport.height).max(0.0);
                    let previous = translation.y.max(0.0).min(maximum);
                    let offset =
                        if control.height > viewport.height - 2.0 * margin {
                            (top - margin).max(0.0)
                        } else if top < previous + margin {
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
            tree.state.downcast_mut::<ModalLocal>().reveal_key = None;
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
        shell: &mut Shell<'_, UiMessage>,
        viewport: &Rectangle,
    ) {
        let editing_name =
            self.focus == Some(CollectionSaveFocus::NewCollectionName);
        if let Event::InputMethod(event) = event {
            tree.state.downcast_mut::<ModalLocal>().composing = editing_name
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
        {
            if let Some(message) = scoped_key_message(
                key,
                *modifiers,
                *repeat,
                editing_name,
                tree.state.downcast_ref::<ModalLocal>().composing,
            ) {
                shell.publish(message.into());
                shell.capture_event();
                return;
            }
        }
        let text_event =
            matches!(event, Event::Keyboard(_) | Event::InputMethod(_));
        if text_event && !editing_name {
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
            let mut focus = NameFocus {
                desired: None,
                focused: false,
            };
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout,
                renderer,
                &mut focus,
            );
            if focus.focused && !editing_name {
                shell.publish(
                    CollectionSaveMessage::FocusNewCollectionName.into(),
                );
            }
            shell.capture_event();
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
    ) -> Option<overlay::Element<'a, UiMessage, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keyboard::{Key, Modifiers, key::Named};

    #[test]
    fn editable_name_keeps_space_shortcuts_and_ime_commit_out_of_button_activation()
     {
        for key in [
            Key::Named(Named::Space),
            Key::Character(" ".into()),
            Key::Character("p".into()),
        ] {
            assert!(
                scoped_key_message(
                    &key,
                    Modifiers::empty(),
                    false,
                    true,
                    false
                )
                .is_none()
            );
        }
        assert!(
            scoped_key_message(
                &Key::Character("a".into()),
                Modifiers::CTRL,
                false,
                true,
                false
            )
            .is_none()
        );
        for key in [Key::Named(Named::Enter), Key::Named(Named::Escape)] {
            assert!(
                scoped_key_message(&key, Modifiers::empty(), false, true, true)
                    .is_none(),
                "composition must see its completion/cancel key"
            );
        }
        assert!(matches!(
            scoped_key_message(
                &Key::Named(Named::Enter),
                Modifiers::empty(),
                false,
                true,
                false
            ),
            Some(CollectionSaveMessage::ActivateFocused)
        ));
        assert!(matches!(
            scoped_key_message(
                &Key::Named(Named::Tab),
                Modifiers::SHIFT,
                false,
                true,
                true
            ),
            Some(CollectionSaveMessage::MoveFocus { backward: true })
        ));
    }

    #[test]
    fn keyboard_activation_ignores_repeat_and_modified_shortcuts() {
        for key in [
            Key::Named(Named::Enter),
            Key::Named(Named::Space),
            Key::Character(" ".into()),
        ] {
            assert!(matches!(
                key_message(&key, Modifiers::empty(), false),
                Some(CollectionSaveMessage::ActivateFocused)
            ));
            assert!(key_message(&key, Modifiers::empty(), true).is_none());
            for modifier in [Modifiers::CTRL, Modifiers::ALT, Modifiers::LOGO] {
                assert!(key_message(&key, modifier, false).is_none());
            }
        }
    }

    #[test]
    fn keyboard_backwards_traversal_and_escape_are_distinct() {
        assert!(matches!(
            key_message(&Key::Named(Named::Tab), Modifiers::SHIFT, false),
            Some(CollectionSaveMessage::MoveFocus { backward: true })
        ));
        assert!(matches!(
            key_message(&Key::Named(Named::Tab), Modifiers::empty(), false),
            Some(CollectionSaveMessage::MoveFocus { backward: false })
        ));
        assert!(matches!(
            key_message(&Key::Named(Named::Escape), Modifiers::empty(), false),
            Some(CollectionSaveMessage::Dismiss)
        ));
        assert!(
            key_message(&Key::Named(Named::Escape), Modifiers::empty(), true)
                .is_none()
        );
        assert!(
            key_message(&Key::Character("p".into()), Modifiers::empty(), false)
                .is_none()
        );
    }
}
