//! A compact production collection destination and save-receipt overlay.
//!
//! Every phase, action and line of state-dependent copy comes from the shared
//! collection-save controller (D1, D5). This view lays the controller's layer
//! out, keeps keyboard and ten-foot focus (I6) and sends completed intents.
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        collection_save::{
            CollectionSaveFocus, CollectionSaveMessage, CollectionSaveState,
            PAGE_SIZE, stale_origin_copy,
        },
        messages::UiMessage,
        theme,
        views::components::primitives::{
            ControlRole, ControlState, ControlStyle, PinnedPanel,
        },
        widgets::optional_modal_scope,
    },
    infra::design_tokens::SurfaceTokens,
    state::State,
};
use ferrex_core::api::types::collections::CollectionId;
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, action::Action, actions, dialog,
    dialog::Dialog, ends, field, item, label, menu, paint::Paint, paint::Side,
    prose, space, surface, tone,
};
use ferrex_presentation::{
    Availability,
    collection_save::{
        LayerState, SaveAction, SaveActionKind, SaveLayer, SavePhase,
    },
};
use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, input_method, layout, overlay,
        renderer,
        widget::{Id, Operation, Tree, operation, tree},
    },
    keyboard, mouse, touch,
    widget::{
        Column, Space, button, column, container, row, scrollable, text,
        text_input,
    },
};

const DISMISS: CollectionSaveFocus =
    CollectionSaveFocus::Action(SaveActionKind::Dismiss);

/// Shows the layer over the page. The page keeps its place and the keyboard
/// while the layer comes and goes.
pub fn compose<'a>(
    state: &'a State,
    page: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let layer = view_collection_save(state);
    let layer = layer.map(|layer| layer.map(DomainMessage::from));
    optional_modal_scope(page, layer, |_, _, _, _| None)
}

pub fn view_collection_save(state: &State) -> Option<Element<'_, UiMessage>> {
    let save = &state.domains.ui.state.collection_save;
    let layer = save.layer().filter(|_| save.visible)?;
    let content = if state.interface_mode.is_tenfoot() {
        couch(state, save, layer)
    } else {
        let kit = &state.domains.ui.state.size_provider.kit();
        desktop(kit, save, layer).into()
    };
    Some(Element::new(ModalScope {
        content,
        focus: save.focus.clone(),
        targets: save.focus_targets(),
        tenfoot: state.interface_mode.is_tenfoot(),
    }))
}

/// The layer on the desktop.
fn desktop<'a>(
    kit: &Kit,
    save: &'a CollectionSaveState,
    layer: &'a SaveLayer,
) -> Dialog<'a, UiMessage> {
    let title = if layer.name.is_some() {
        "Save to a new collection"
    } else {
        "Save to collection"
    };
    let mut ask = dialog(kit, title, CollectionSaveMessage::Dismiss.into())
        .note(layer.title.as_str())
        .scrolls(scroll_id())
        .width(560.0);
    if layer.busy {
        // As tall as what comes next, so that Close stays below the pointer.
        ask = ask.at_least(252.0);
    }
    // One status line (D24); an operation's names its collection.
    if let Some(status) = &layer.status {
        let words = status.short.as_str();
        ask = match layer.phase {
            _ if layer.busy => ask.waits(words),
            Some(SavePhase::Done) => ask.done(words),
            _ => ask.say(words),
        };
    }
    if !layer.destinations.is_empty() {
        ask = ask.rows(destinations(kit, layer));
    }
    if let Some(name) = &layer.name {
        let input = field::text(kit, &name.value)
            .id(focus_id(&CollectionSaveFocus::NameField))
            .placeholder("Collection name")
            .on_input(|name| {
                CollectionSaveMessage::NewCollectionNameChanged(name).into()
            })
            .problem(name.error.as_ref().map(|error| error.en.as_str()));
        ask = ask.push(field::named(kit, "Name", input));
    }
    // At most one line: a failure's reason, or a chooser's hint.
    let failed = layer.phase == Some(SavePhase::Failed)
        || layer.state == LayerState::LoadFailed;
    let note = layer.notes.first().map(|note| note.en.as_str());
    if let Some(hint) = note.filter(|_| !failed) {
        ask = ask.push(prose(kit, hint, Type::Small, Ink::Dim));
    }
    let wrong = note.filter(|_| failed).into_iter();
    let wrong = wrong.chain(save.stale_origin.then(stale_origin_copy));
    let wrong = wrong.collect::<Vec<_>>().join(" ");
    ask = ask.problem((!wrong.is_empty()).then_some(wrong));

    let turns_pages = |one: &&SaveAction| {
        let kinds = [SaveActionKind::PreviousPage, SaveActionKind::NextPage];
        kinds.contains(&one.kind)
    };
    let mut steps: Vec<_> = layer
        .actions
        .iter()
        .filter(|one| !turns_pages(one))
        .collect();
    let leads = steps.iter().any(|one| one.primary);
    if layer.phase == Some(SavePhase::Done) && !leads {
        // Nothing is left to do. What somebody may want next stands below
        // each other, in whole sentences.
        let (close, next): (Vec<_>, Vec<_>) = steps
            .into_iter()
            .partition(|one| one.kind == SaveActionKind::Dismiss);
        steps = close;
        if !next.is_empty() {
            let next = next.into_iter().map(|one| {
                let sign = match one.kind {
                    SaveActionKind::Undo => Icon::Undo2,
                    SaveActionKind::ViewCollection => Icon::ArrowRight,
                    _ => Icon::Plus,
                };
                item(kit, one.label.en.as_str())
                    .icon(sign)
                    .id(focus_id(&CollectionSaveFocus::Action(one.kind)))
                    .on_press_maybe(sends(one))
                    .into()
            });
            ask = ask.rows(Column::with_children(next));
        }
    }
    // The controller names the leading action first. Here it stands at the
    // right end.
    for one in steps.into_iter().rev() {
        ask = ask.action(step(kit, one));
    }
    // It is there before it can be pressed, and says what comes next.
    let next = match layer.state {
        LayerState::Choosing if !layer.destinations.is_empty() => Some("Save"),
        LayerState::Naming => Some("Create and save"),
        _ => None,
    };
    match next.filter(|_| !leads) {
        Some(next) => ask.action(action(kit, next).lead().disabled(true)),
        None => ask,
    }
}

/// The collections to choose from, one page at a time.
fn destinations<'a>(kit: &Kit, layer: &'a SaveLayer) -> Element<'a, UiMessage> {
    let lines = layer.destinations.iter().map(|row| {
        let id = CollectionId(row.key.0);
        item(kit, row.title.as_str())
            .selected(row.selected)
            .id(focus_id(&CollectionSaveFocus::Destination(id)))
            .on_press(CollectionSaveMessage::Choose(id).into())
            .into()
    });
    let lines = Column::with_children(lines);
    let Some(page) = layer.page.filter(|page| page.count > 1) else {
        return lines.into();
    };
    // The last page may be shorter. What turns the pages stays where it is,
    // and so does the one of the two that leads nowhere.
    let lines = surface(Paint::none(), lines)
        .width(Length::Fill)
        .at_least(kit.px(menu::LINE * PAGE_SIZE as f32));
    let turn = |kind: SaveActionKind, words: &'static str, sign: Icon| {
        let offered = layer.actions.iter().find(|one| one.kind == kind);
        action(kit, words)
            .only_icon(sign)
            .id(focus_id(&CollectionSaveFocus::Action(kind)))
            .on_press_maybe(offered.and_then(sends))
    };
    let turns = actions(
        kit,
        [
            turn(
                SaveActionKind::PreviousPage,
                "Previous destinations",
                Icon::ChevronLeft,
            ),
            turn(
                SaveActionKind::NextPage,
                "More destinations",
                Icon::ChevronRight,
            ),
        ],
    );
    let mut at = format!("Page {} of {}", page.index + 1, page.count);
    // While the chosen one is on another page, only this says where "Save"
    // would save to.
    if let Some(chosen) = &layer.destination
        && !layer.destinations.iter().any(|row| row.selected)
    {
        at = format!("{at} · Selected: {chosen}");
    }
    let at = label(kit, at).size(Type::Small).ink(Ink::Dim);
    let turns = surface(Paint::none(), ends(at, turns))
        .width(Length::Fill)
        .padding(kit.pad(space::SMALL, space::EDGE))
        .edge(Side::Top, tone::SEAM);
    Column::new().push(lines).push(turns).into()
}

/// One of the controller's actions. The dialog says what it is about, so its
/// short words are enough.
fn step<'a>(kit: &Kit, one: &'a SaveAction) -> Action<'a, UiMessage> {
    let step = action(kit, one.short.en.as_str())
        .named(one.label.en.as_str())
        .id(focus_id(&CollectionSaveFocus::Action(one.kind)))
        .on_press_maybe(sends(one));
    let step = if one.primary { step.lead() } else { step };
    match &one.availability {
        Availability::Enabled => step,
        Availability::Disabled { reason } => step.explained(reason.en.as_str()),
    }
}

/// What an action of the controller sends while it is offered.
fn sends(one: &SaveAction) -> Option<UiMessage> {
    let offered = one.availability == Availability::Enabled;
    offered.then(|| CollectionSaveMessage::Activate(one.kind).into())
}

/// The layer on the television.
fn couch<'a>(
    state: &'a State,
    save: &'a CollectionSaveState,
    layer: &'a SaveLayer,
) -> Element<'a, UiMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let surfaces = SurfaceTokens::from_sizes(sizes);
    let controls = ControlStyle::couch(sizes);
    let fonts = &sizes.font;
    let gap = sizes.spacing.sm;
    let pad = sizes.scale(10.0);
    let secondary = surfaces.secondary(theme::MediaServerTheme::TEXT_SECONDARY);
    let primary = surfaces.primary(theme::MediaServerTheme::TEXT_PRIMARY);
    let header = column![
        text("Save to collection").size(fonts.title).color(primary),
        text(layer.title.as_str())
            .size(fonts.body_lg)
            .color(primary)
    ]
    .spacing(gap);
    let mut body = column![].spacing(gap);
    // One status line (D24); an operation's names its collection.
    let choosing = layer.state == LayerState::Choosing;
    if let Some(status) = &layer.status {
        body = body.push(if choosing {
            text(status.short.as_str())
                .size(fonts.caption)
                .color(secondary)
        } else {
            text(status.short.as_str()).size(fonts.body).color(primary)
        });
    }
    if choosing && !layer.destinations.is_empty() {
        let mut destinations = column![].spacing(gap);
        for row in &layer.destinations {
            let id = CollectionId(row.key.0);
            destinations = destinations.push(control(
                controls,
                row.label.clone(),
                Some(CollectionSaveMessage::Choose(id).into()),
                CollectionSaveFocus::Destination(id),
                save,
                false,
                row.selected,
                fonts.body,
                pad,
            ));
        }
        body = body.push(destinations);
        let mut pages = row![].spacing(gap);
        let mut paged = false;
        for action in layer.actions.iter().filter(|a| {
            matches!(
                a.kind,
                SaveActionKind::PreviousPage | SaveActionKind::NextPage
            )
        }) {
            paged = true;
            pages = pages.push(control(
                controls,
                action.label.en.clone(),
                sends(action),
                CollectionSaveFocus::Action(action.kind),
                save,
                false,
                false,
                fonts.caption,
                gap,
            ));
        }
        if paged {
            body = body.push(pages);
        }
    }
    if let Some(name) = &layer.name {
        body = body
            .push(text("New collection").size(fonts.body_lg))
            .push(text("Name").size(fonts.caption))
            .push(
                container(
                    text_input("Collection name", &name.value)
                        .id(focus_id(&CollectionSaveFocus::NameField))
                        .size(fonts.body)
                        .padding(pad)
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
                .id(focus_id(&CollectionSaveFocus::NameField)),
            );
        if let Some(error) = &name.error {
            body = body.push(
                text(error.en.as_str())
                    .size(fonts.caption)
                    .color(theme::MediaServerTheme::ERROR),
            );
        }
    }
    // At most one line: a failure's reason, or a chooser's hint.
    if let Some(note) = layer.notes.first() {
        body = body.push(text(note.en.as_str()).size(fonts.caption).color(
            if layer.phase == Some(SavePhase::Failed) {
                theme::MediaServerTheme::ERROR
            } else {
                secondary
            },
        ));
    }
    if save.stale_origin {
        body = body.push(
            text(stale_origin_copy())
                .size(fonts.caption)
                .color(theme::MediaServerTheme::ERROR),
        );
    }

    // Each action occupies its own compact row: long media/collection titles
    // can wrap at user-selected font scale without crushing neighboring actions.
    let mut steps = column![].spacing(gap);
    let mut close = None;
    for action in &layer.actions {
        if matches!(
            action.kind,
            SaveActionKind::PreviousPage | SaveActionKind::NextPage
        ) {
            continue;
        }
        let button = control(
            controls,
            action.label.en.clone(),
            sends(action),
            CollectionSaveFocus::Action(action.kind),
            save,
            action.primary,
            false,
            fonts.body,
            pad,
        );
        if action.kind == SaveActionKind::Dismiss {
            close = Some(button);
            continue;
        }
        steps = steps.push(button);
        if let Availability::Disabled { reason } = &action.availability {
            steps = steps.push(
                text(reason.en.as_str())
                    .size(fonts.caption)
                    .color(secondary),
            );
        }
    }
    body = body.push(Space::new().height(gap)).push(steps);
    let close = close.unwrap_or_else(|| {
        control(
            controls,
            "Close".to_owned(),
            Some(CollectionSaveMessage::Dismiss.into()),
            DISMISS,
            save,
            false,
            false,
            fonts.body,
            pad,
        )
    });
    let dialog = container(
        PinnedPanel::new(
            scrollable(body)
                .id(scroll_id())
                .spacing(gap)
                .height(Length::Shrink),
            close,
        )
        .header(header)
        .spacing(sizes.spacing.md),
    )
    .padding(sizes.spacing.lg)
    .width(Length::Fixed(sizes.scale(570.0).min(
        (state.window_size.width - 2.0 * sizes.spacing.md).max(1.0),
    )))
    .max_height((state.window_size.height - 2.0 * sizes.spacing.md).max(1.0))
    .style(theme::resolved_modal_style(surfaces));
    container(dialog)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .padding(sizes.spacing.md)
        .style(theme::resolved_modal_backdrop(surfaces))
        .into()
}

#[allow(clippy::too_many_arguments)]
fn control<'a>(
    controls: ControlStyle,
    label: String,
    message: Option<UiMessage>,
    target: CollectionSaveFocus,
    state: &CollectionSaveState,
    primary: bool,
    selected: bool,
    font_size: f32,
    padding: f32,
) -> Element<'a, UiMessage> {
    let appearance = ControlState {
        focused: state.is_focused(&target),
        selected,
    };
    container(
        button(text(label).size(font_size).shaping(text::Shaping::Advanced))
            .on_press_maybe(message)
            .width(Length::Fill)
            .padding(padding)
            .style(controls.button(
                if primary {
                    ControlRole::Primary
                } else {
                    ControlRole::Secondary
                },
                appearance,
            )),
    )
    .id(focus_id(&target))
    .into()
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

fn tenfoot_scoped_key_message(
    key: &keyboard::Key,
    modifiers: keyboard::Modifiers,
    repeat: bool,
    editing_name: bool,
    composing: bool,
) -> Option<CollectionSaveMessage> {
    use crate::common::focus::{SpatialAction, SpatialDirection};
    use keyboard::key::Named;
    if modifiers.is_empty() && !(editing_name && composing) {
        let direction = match key {
            keyboard::Key::Named(Named::ArrowUp) => Some(SpatialDirection::Up),
            keyboard::Key::Named(Named::ArrowDown) => {
                Some(SpatialDirection::Down)
            }
            keyboard::Key::Named(Named::ArrowLeft) if !editing_name => {
                Some(SpatialDirection::Left)
            }
            keyboard::Key::Named(Named::ArrowRight) if !editing_name => {
                Some(SpatialDirection::Right)
            }
            _ => None,
        };
        if let Some(direction) = direction {
            return crate::domains::ui::collection_save::spatial_message(
                SpatialAction::Move(direction),
            );
        }
    }
    scoped_key_message(key, modifiers, repeat, editing_name, composing)
}

/// Modal input is handled before the underlying detail widgets see an event.
/// Global subscriptions are separately disabled while this panel is visible.
///
/// The state says which control has the keyboard (I6). The controls follow it,
/// and only a press of the pointer goes the other way.
struct ModalScope<'a> {
    content: Element<'a, UiMessage>,
    focus: Option<CollectionSaveFocus>,
    targets: Vec<CollectionSaveFocus>,
    tenfoot: bool,
}

pub(crate) fn focus_id(target: &CollectionSaveFocus) -> Id {
    Id::from(format!("collection-save-focus:{target:?}"))
}
fn scroll_id() -> Id {
    Id::from("collection-save-body")
}
#[derive(Debug, Default)]
struct ModalLocal {
    reveal_key: Option<(CollectionSaveFocus, Rectangle, Rectangle, Rectangle)>,
    composing: bool,
    last_move: Option<std::time::Instant>,
}
/// Which control holds the keyboard.
#[derive(Default)]
struct Holder(Option<Id>);
impl Operation for Holder {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        if state.is_focused() {
            self.0 = id.cloned();
        }
    }
}
/// Gives the keyboard to one control and takes it from all others. On the
/// television only the name is a control that can hold it.
struct Hold(Option<Id>);
impl Operation for Hold {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn focusable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        let here = id.is_some() && id == self.0.as_ref();
        match (here, state.is_focused()) {
            (true, false) => state.focus(),
            (false, true) => state.unfocus(),
            _ => {}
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
            &mut Hold(self.focus.as_ref().map(focus_id)),
        );
        if self.focus != Some(CollectionSaveFocus::NameField) {
            tree.state.downcast_mut::<ModalLocal>().composing = false;
        }
        if let Some(target) =
            self.focus.as_ref().filter(|target| **target != DISMISS)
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
        let editing_name = self.focus == Some(CollectionSaveFocus::NameField);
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
            let map_key = if self.tenfoot {
                tenfoot_scoped_key_message
            } else {
                scoped_key_message
            };
            if let Some(message) = map_key(
                key,
                *modifiers,
                *repeat,
                editing_name,
                tree.state.downcast_ref::<ModalLocal>().composing,
            ) {
                if self.tenfoot
                    && matches!(
                        key,
                        keyboard::Key::Named(
                            keyboard::key::Named::ArrowUp
                                | keyboard::key::Named::ArrowDown
                                | keyboard::key::Named::ArrowLeft
                                | keyboard::key::Named::ArrowRight
                        )
                    )
                    && let CollectionSaveMessage::MoveFocus { backward } =
                        &message
                    && !crate::common::controller_input::admit_repeat(
                        crate::common::focus::SpatialAction::Move(
                            if *backward {
                                crate::common::focus::SpatialDirection::Up
                            } else {
                                crate::common::focus::SpatialDirection::Down
                            },
                        ),
                        *repeat,
                        &mut tree.state.downcast_mut::<ModalLocal>().last_move,
                        std::time::Instant::now(),
                    )
                {
                    shell.capture_event();
                    return;
                }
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
        if matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(_))
                | Event::Touch(touch::Event::FingerPressed { .. })
        ) {
            let mut holder = Holder::default();
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout,
                renderer,
                &mut holder,
            );
            let pressed = self
                .targets
                .iter()
                .find(|target| holder.0 == Some(focus_id(target)));
            if let Some(target) = pressed {
                if self.focus.as_ref() != Some(target) {
                    let focus = CollectionSaveMessage::Focus(target.clone());
                    shell.publish(focus.into());
                }
            } else {
                // A press beside them takes the keyboard from all of them.
                self.content.as_widget_mut().operate(
                    &mut tree.children[0],
                    layout,
                    renderer,
                    &mut Hold(self.focus.as_ref().map(focus_id)),
                );
            }
        }
        if text_event || matches!(event, Event::Mouse(_) | Event::Touch(_)) {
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
        for scoped_key_message in [
            scoped_key_message
                as fn(
                    &Key,
                    Modifiers,
                    bool,
                    bool,
                    bool,
                ) -> Option<CollectionSaveMessage>,
            tenfoot_scoped_key_message,
        ] {
            for key in [
                Key::Named(Named::Space),
                Key::Named(Named::ArrowLeft),
                Key::Named(Named::ArrowRight),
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
            for key in [
                Key::Named(Named::Enter),
                Key::Named(Named::Escape),
                Key::Named(Named::ArrowUp),
                Key::Named(Named::ArrowDown),
            ] {
                assert!(
                    scoped_key_message(
                        &key,
                        Modifiers::empty(),
                        false,
                        true,
                        true
                    )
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
