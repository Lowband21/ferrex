//! Presentation of the existing keyboard bound to the current canonical editor.
use super::controls::{self, PANEL};
use crate::{
    common::messages::DomainMessage,
    domains::{
        search::keyboard::{TenFootKeyboardKey, TenFootKeyboardState},
        ui::shell_ui::search_keyboard,
    },
    infra::design_tokens::SurfaceTokens,
    state::State,
};
use iced::{
    Element, Length,
    widget::{column, container, row},
};

pub fn key_id(row: usize, column: usize) -> iced::widget::Id {
    iced::widget::Id::from(format!("tenfoot-search-key:{row}:{column}"))
}

pub fn view(state: &State) -> Element<'_, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let keyboard = &state.domains.search.state.tenfoot_keyboard;
    let surfaces = SurfaceTokens::from_sizes(sizes);
    let mut keys = column![].spacing(sizes.scale(6.0));
    for (row_index, keys_in_row) in
        TenFootKeyboardState::rows().iter().enumerate()
    {
        let mut line = row![].spacing(sizes.scale(6.0));
        for (column_index, key) in keys_in_row.iter().copied().enumerate() {
            let portion = match key {
                TenFootKeyboardKey::Space => 3,
                TenFootKeyboardKey::Backspace
                | TenFootKeyboardKey::Clear
                | TenFootKeyboardKey::Search
                | TenFootKeyboardKey::Done => 2,
                _ => 1,
            };
            line = line.push(
                container(controls::action_with_width(
                    state,
                    key_id(row_index, column_index),
                    search_keyboard::key_label(state, key),
                    Some(search_keyboard::key_message(state, key)),
                    keyboard.is_focused(key),
                    Length::Fill,
                ))
                .width(Length::FillPortion(portion)),
            );
        }
        keys = keys.push(line);
    }
    container(keys)
        .padding(sizes.scale(12.0))
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(surfaces.surface(PANEL).into()),
            ..Default::default()
        })
        .into()
}
