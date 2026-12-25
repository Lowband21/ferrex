//! What the app keeps, and amounts for those who want the last percent.

use super::tuned;
use crate::{
    domains::{
        settings::tuning::{CACHES, FINE},
        ui::{messages::UiMessage, settings_ui::SettingsUiMessage},
    },
    state::State,
};
use ferrex_player_kit::{Icon, Ink, Kit, action, bar, setting, statement};
use iced::{Element, widget::Column};

pub(in super::super) fn performance<'a>(
    state: &'a State,
    kit: &Kit,
) -> Element<'a, UiMessage> {
    let config = &state.runtime_config;
    let settings = &state.domains.settings;
    let row = |tuning| tuned(kit, config, tuning);
    let (word, sign) = if settings.fine_tuning {
        ("Hide the fine tuning", Icon::ChevronUp)
    } else {
        ("Show the fine tuning", Icon::ChevronDown)
    };
    let fine = action(kit, word)
        .icon(sign)
        .id("settings-fine-tuning")
        .on_press(SettingsUiMessage::FineTuning.into());
    let changed = FINE.iter().flat_map(|(_, _, all)| *all);
    let changed = changed.filter(|tuning| tuning.is_set(config)).count();
    let help: String = match changed {
        0 => "How lists move, fade and load. Nothing is changed.".into(),
        1 => "How lists move, fade and load. One amount is changed.".into(),
        n => format!("How lists move, fade and load. {n} amounts are changed."),
    };
    let mut rows = Column::new()
        .push(
            statement(kit, "Performance")
                .note("How much this device keeps ready", Ink::Dim),
        )
        .extend(CACHES.iter().map(row))
        .push(setting(kit, "Fine tuning", fine).help(help).plain());
    if settings.fine_tuning {
        for (title, note, all) in &FINE {
            rows = rows
                .push(bar(kit, *title).note(*note))
                .extend(all.iter().map(row));
        }
    }
    super::super::scrolls(state, kit, rows)
}
