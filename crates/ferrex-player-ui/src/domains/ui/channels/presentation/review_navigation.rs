//! A review begins with its primary action, even when the application
//! header has keyboard shortcuts. Once focus exists, keep every enabled
//! target (header included) in native reading order in both directions.
use super::{ChannelsMessage, UiMessage};
use crate::domains::ui::widgets::keyboard_action::NativeAction;
use iced::{
    Rectangle,
    advanced::widget::{Id, Operation, operation},
};

#[derive(Default)]
struct ReviewTab {
    backwards: bool,
    actions: Vec<Id>,
    first: Option<Id>,
    current: Option<usize>,
}

impl Operation for ReviewTab {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self)
    }

    fn focusable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        widget: &mut dyn operation::Focusable,
    ) {
        if let Some(id) = id {
            if widget.is_focused() {
                self.current = Some(self.actions.len());
            }
            self.actions.push(id.clone());
        }
    }

    fn custom(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        widget: &mut dyn std::any::Any,
    ) {
        if matches!(
            widget
                .downcast_ref::<NativeAction<UiMessage>>()
                .map(|action| &action.message),
            Some(UiMessage::Channels(ChannelsMessage::Save))
        ) {
            self.first = id.cloned();
        }
    }

    fn finish(&self) -> operation::Outcome<()> {
        let count = self.actions.len();
        if count == 0 {
            return operation::Outcome::None;
        }
        let target = match self.current {
            Some(i) if self.backwards => &self.actions[(i + count - 1) % count],
            Some(i) => &self.actions[(i + 1) % count],
            None if self.backwards => &self.actions[count - 1],
            None => self.first.as_ref().unwrap_or(&self.actions[0]),
        };
        operation::Outcome::Chain(Box::new(operation::focusable::focus(
            target.clone(),
        )))
    }
}

pub(crate) fn review_tab(backwards: bool) -> Box<dyn Operation<()>> {
    Box::new(ReviewTab {
        backwards,
        ..Default::default()
    })
}
