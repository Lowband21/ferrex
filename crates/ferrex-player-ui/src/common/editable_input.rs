//! Programmatic edits use the same retained, grapheme-indexed selection as
//! hardware input. This adapter deliberately owns no second draft or cursor.
pub use ferrex_player_search::keyboard::QueryEdit;
use iced::advanced::{
    Clipboard, Layout, Shell, Widget, layout, overlay, renderer, text,
    widget::{Id, Operation, Tree, operation, tree},
};
use iced::widget::{TextInput, text_input};
use iced::{Element, Event, Length, Rectangle, Size, Vector, mouse};

pub fn editable<
    'a,
    Message: Clone + 'a,
    Theme: text_input::Catalog + 'a,
    Renderer: text::Renderer + 'a,
>(
    input: TextInput<'a, Message, Theme, Renderer>,
    value: &str,
    id: Id,
) -> Element<'a, Message, Theme, Renderer> {
    Element::new(Editable {
        input,
        value: text_input::Value::new(value),
        id,
    })
}
struct Editable<
    'a,
    Message,
    Theme: text_input::Catalog,
    Renderer: text::Renderer,
> {
    input: TextInput<'a, Message, Theme, Renderer>,
    value: text_input::Value,
    id: Id,
}
struct Buffer {
    value: text_input::Value,
    cursor: text_input::cursor::State,
    changed: Option<usize>,
}
impl Buffer {
    fn edit(&mut self, command: &QueryEdit) {
        use text_input::cursor::State::{Index, Selection};
        let (mut start, end) = match self.cursor {
            Index(i) => (i, i),
            Selection { start, end } => (start.min(end), start.max(end)),
        };
        match command {
            QueryEdit::Insert(text) => {
                self.value.remove_many(start, end);
                let insert = text_input::Value::new(text);
                let count = insert.len();
                self.value.insert_many(start, insert);
                start += count;
            }
            QueryEdit::Backspace => {
                if start == end {
                    start = start.saturating_sub(1);
                }
                self.value.remove_many(start, end);
            }
            QueryEdit::Clear => {
                self.value = text_input::Value::new("");
                start = 0;
            }
        }
        self.changed = Some(start);
    }
}

#[derive(Debug, Clone)]
pub struct EditOutcome {
    pub previous: String,
    pub value: String,
}

pub fn edit(target: Id, command: QueryEdit) -> impl Operation<EditOutcome> {
    Edit {
        target,
        command,
        output: None,
    }
}
struct Edit {
    target: Id,
    command: QueryEdit,
    output: Option<EditOutcome>,
}
impl Operation<EditOutcome> for Edit {
    fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation<EditOutcome>)) {
        f(self);
    }
    fn custom(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        state: &mut dyn std::any::Any,
    ) {
        if id == Some(&self.target)
            && let Some(buffer) = state.downcast_mut::<Buffer>()
        {
            let previous = buffer.value.to_string();
            buffer.edit(&self.command);
            self.output = Some(EditOutcome {
                previous,
                value: buffer.value.to_string(),
            });
        }
    }
    fn finish(&self) -> operation::Outcome<EditOutcome> {
        self.output
            .clone()
            .map_or(operation::Outcome::None, operation::Outcome::Some)
    }
}

impl<Message: Clone, Theme: text_input::Catalog, Renderer: text::Renderer>
    Widget<Message, Theme, Renderer>
    for Editable<'_, Message, Theme, Renderer>
{
    fn tag(&self) -> tree::Tag {
        self.input.tag()
    }
    fn state(&self) -> tree::State {
        self.input.state()
    }
    fn children(&self) -> Vec<Tree> {
        self.input.children()
    }
    fn diff(&self, tree: &mut Tree) {
        self.input.diff(tree);
    }
    fn size(&self) -> Size<Length> {
        Widget::size(&self.input)
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        Widget::layout(&mut self.input, tree, renderer, limits)
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree
            .state
            .downcast_mut::<text_input::State<Renderer::Paragraph>>();
        let mut buffer = Buffer {
            value: self.value.clone(),
            cursor: state.cursor().state(&self.value),
            changed: None,
        };
        operation.custom(Some(&self.id), layout.bounds(), &mut buffer);
        if let Some(cursor) = buffer.changed {
            state.move_cursor_to(cursor);
        }
        self.input.operate(tree, layout, renderer, operation);
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.input.update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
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
        Widget::draw(
            &self.input,
            tree,
            renderer,
            theme,
            style,
            layout,
            cursor,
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
        self.input
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.input
            .overlay(tree, layout, renderer, viewport, translation)
    }
}
