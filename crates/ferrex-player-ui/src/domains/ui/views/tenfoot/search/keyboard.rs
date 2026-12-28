//! Presentation of the existing keyboard bound to the current canonical editor.
use super::controls;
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
    let keyboard = &state.domains.search.state.tenfoot_keyboard;
    render(state, key_id, |key| {
        (
            search_keyboard::key_label(state, key),
            search_keyboard::key_message(state, key),
            keyboard.is_focused(key),
        )
    })
}

/// Let each surface keep its own query and lifetime while reusing the TV
/// keyboard layout. Guide keystrokes must never reach global search.
pub(in crate::domains::ui::views::tenfoot) fn render(
    state: &State,
    id: impl Fn(usize, usize) -> iced::widget::Id,
    control: impl Fn(TenFootKeyboardKey) -> (String, DomainMessage, bool),
) -> Element<'_, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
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
            let (label, message, selected) = control(key);
            line = line.push(
                container(controls::action_with_width(
                    state,
                    id(row_index, column_index),
                    label,
                    Some(message),
                    selected,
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
            background: Some(
                surfaces.surface(ferrex_player_kit::tone::raised()).into(),
            ),
            ..Default::default()
        })
        .into()
}
