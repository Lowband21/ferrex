//! Home uses the same ordered server rows in normal and fixture presentation.
use crate::{domains::ui::messages::UiMessage, state::State};
use iced::Element;
pub fn view_home_content(state: &State) -> Element<'_, UiMessage> {
    super::super::home_rows::view::content(state)
}
