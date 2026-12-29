//! The name of the account, and the way out.

use super::{account, awaited};
use crate::{
    domains::{
        settings::workspace::{Message, field_id},
        ui::{messages::UiMessage, settings_ui::SettingsUiMessage},
    },
    state::State,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Source, above, action, changes, field, label, setting,
    statement,
};
use iced::{Element, widget::Column};

pub(in super::super) fn profile<'a>(
    state: &'a State,
    kit: &Kit,
) -> Element<'a, UiMessage> {
    let workspace = &state.domains.settings.workspace;
    let known = &workspace.loaded.data;
    let Some(username) = known["username"].as_str() else {
        let words = ["Your name is on its way.", "Your profile is missing"];
        return awaited(kit, workspace, Icon::User, words);
    };
    let saved = known["display_name"].as_str().unwrap_or_default();
    let draft = workspace.name.as_deref().unwrap_or(saved);
    let differs = draft.trim() != saved;

    let name = field::text(kit, draft)
        .placeholder("A name that others know")
        .id(field_id("display_name"))
        .on_input(|name| account(Message::Name(name)))
        .on_submit(account(Message::SaveName))
        .problem(draft.trim().is_empty().then_some("Enter a name."));
    let name = setting(kit, "Name", name)
        .help("Others see it on what you share and when you watch together.");
    let name = if differs {
        name.source(Source::Pending)
    } else {
        name.plain()
    };
    let login = setting(kit, "User name", label(kit, username).strong())
        .help("You sign in with it. It stays as it is.")
        .plain();
    let out = action(kit, "Log out")
        .icon(Icon::LogOut)
        .id("settings-log-out")
        .on_press(SettingsUiMessage::Logout.into());
    let title = if saved.is_empty() { username } else { saved };
    let rows = Column::new()
        .push(
            statement(kit, title)
                .note("Your profile", Ink::Dim)
                .trail(out),
        )
        .push(name)
        .push(login)
        .push(ferrex_player_kit::credits::metadata(kit.px(1.0)));
    let page = super::super::scrolls(state, kit, rows);

    let bar = differs.then(|| {
        let saving = workspace.is_changing();
        let ready = !draft.trim().is_empty() && !saving;
        changes(
            kit,
            "Your name is not saved yet",
            "Others see the new one at once.",
            account(Message::Discard),
            ready.then(|| account(Message::SaveName)),
        )
        .busy(saving)
        .into()
    });
    above(page, bar)
}
