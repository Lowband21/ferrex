//! The settings: their sections on the left, and the open one beside them.
//!
//! They belong to the person or to this app. What belongs to the server is in
//! its console.

mod sections;
#[cfg(test)]
mod tests;

use crate::{
    domains::{
        auth::permissions::StatePermissionExt,
        console,
        settings::{
            SettingsSection,
            workspace::{Message, scroll_id},
        },
        ui::{catalog, messages::UiMessage, settings_ui::SettingsUiMessage},
    },
    state::State,
};
use ferrex_player_kit::{
    Icon, Kit, Room, Seam, attention, over, panel, rail, scroll, section,
    workbench,
    workbench::{Rail, inspector_seam},
};
use iced::{
    Element,
    widget::{Column, column},
};

const DETAILS: Seam = inspector_seam("settings.details");

/// The kit in the text size and the accent of the person who is signed in.
fn kit(state: &State) -> Kit {
    Kit::new(state.domains.ui.state.size_provider.scale(1.0))
}

/// Draws the settings.
#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn view(state: &State) -> Element<'_, UiMessage> {
    let kit = &kit(state);
    let open = state.domains.settings.current_section;
    let page = match open {
        SettingsSection::Profile => sections::profile(state, kit),
        SettingsSection::Security => sections::sign_in(state, kit),
        SettingsSection::Devices => sections::devices(state, kit),
        SettingsSection::Connection => sections::connection(state, kit),
        SettingsSection::Playback => sections::playback(state, kit),
        SettingsSection::PersonalVideos => catalog::page(state, kit),
        SettingsSection::Theme => sections::appearance(state, kit),
        SettingsSection::Display => sections::posters(state, kit),
        SettingsSection::Performance => sections::performance(state, kit),
        #[cfg(feature = "demo")]
        SettingsSection::Demo => sections::demo(state, kit),
        #[cfg(not(feature = "demo"))]
        SettingsSection::Demo => iced::widget::Space::new().into(),
    };
    let error = state.domains.settings.preferences.error.as_deref();
    let error = error.map(|error| {
        attention(kit, "This device did not keep the change", error)
    });
    // The notice has its place without an error too, so that the page keeps
    // the keyboard and how far it was scrolled.
    let page = column![Column::new().push(error), page];
    let room = Room::new(kit, state.window_size);
    let panes = &state.domains.settings.panes;
    let moved = |change| SettingsUiMessage::Pane(change).into();
    let bench = workbench(kit, room, panes, moved, format!("{open:?}"), page)
        .rail(menu(state, kit, open));
    let details = match open {
        SettingsSection::Devices => {
            let close = SettingsUiMessage::Workspace(Message::Choose(None));
            sections::details(state, kit).map(|all| (all, close.into()))
        }
        SettingsSection::PersonalVideos => catalog::details(state, kit),
        _ => None,
    };
    let bench = match details {
        Some((details, close)) => bench.inspector(DETAILS, details, close),
        None => bench,
    };

    let question = sections::question(state, kit)
        .or_else(|| sections::leaving_story(state, kit))
        .or_else(|| catalog::new_library(state, kit));
    over(bench, question)
}

/// The sections, and the way to the console for whoever looks after the
/// server.
fn menu<'a>(
    state: &State,
    kit: &Kit,
    open: SettingsSection,
) -> Rail<'a, UiMessage> {
    let rights = state.permission_checker();
    let may = |section: &SettingsSection| match section {
        SettingsSection::PersonalVideos => catalog::has_page(state),
        // The server lets nobody else change it.
        SettingsSection::Demo => cfg!(feature = "demo") && rights.is_admin(),
        _ => true,
    };
    let entry = |section: SettingsSection| {
        let go = SettingsUiMessage::NavigateToSection(section).into();
        self::section(sign(section), section.label(), go)
            .selected(section == open)
            .id(format!("settings-section-{section:?}"))
    };
    let mut menu = rail(kit);
    for (name, sections) in SettingsSection::GROUPS {
        let sections = sections.iter().copied().filter(may);
        menu = menu.group(name, sections.map(entry));
    }
    if !console::may_open(state) {
        return menu;
    }
    let console = SettingsUiMessage::OpenConsole(None).into();
    let console = section(Icon::SquareActivity, "Server console", console)
        .id("settings-console");
    menu.group("Server", [console])
}

fn sign(section: SettingsSection) -> Icon {
    match section {
        SettingsSection::Profile => Icon::User,
        SettingsSection::Security => Icon::KeyRound,
        SettingsSection::Devices => Icon::MonitorSmartphone,
        SettingsSection::Connection => Icon::Plug,
        SettingsSection::Playback => Icon::SquarePlay,
        SettingsSection::PersonalVideos => Icon::Video,
        SettingsSection::Theme => Icon::Palette,
        SettingsSection::Display => Icon::LayoutGrid,
        SettingsSection::Performance => Icon::Gauge,
        SettingsSection::Demo => Icon::Sparkles,
    }
}

/// A page that scrolls. It has a name of its own, so that it begins at its top
/// and not where another one was left.
pub(crate) fn scrolls<'a>(
    state: &State,
    kit: &Kit,
    content: impl Into<Element<'a, UiMessage>>,
) -> Element<'a, UiMessage> {
    panel(scroll(kit, content).id(scroll_id(state))).into()
}
