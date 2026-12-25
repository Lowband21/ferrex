//! The settings: their sections on the left, and the open one beside them.
//!
//! What belongs to the person or to this app consists of the kit's rows. The
//! pages for whoever looks after the server stay as they were until the
//! console has all of them.

mod sections;
mod server_playback;
mod workspace;

use crate::{
    domains::{
        auth::permissions::StatePermissionExt,
        console,
        library::media_root_browser,
        settings::{
            SettingsSection,
            scan_intents::controls::{self as scan_controls, Message as Scan},
            workspace::{Message, broad_admin, location, track_viewport},
        },
        ui::{
            catalog,
            messages::UiMessage,
            settings_ui::SettingsUiMessage,
            views::admin::{
                scan_confirmation, view_library_management,
                view_media_root_browser,
            },
            widgets::modal_scope::optional_modal_scope,
        },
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
    keyboard::{Key, key::Named},
    widget::{Column, column},
};

const DETAILS: Seam = inspector_seam("settings.details");

/// The kit in the text size and the accent of the person who is signed in.
fn kit(state: &State) -> Kit {
    Kit::new(state.domains.ui.state.size_provider.scale(1.0))
}

fn heading() -> iced::Font {
    Kit::font(iced::font::Weight::Semibold)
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
        // It scrolls by itself.
        SettingsSection::Libraries => {
            panel(view_library_management(state)).into()
        }
        SettingsSection::Users | SettingsSection::Server => {
            scrolls(state, kit, workspace::view(state))
        }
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

    let question = workspace::confirmation(state, kit)
        .or_else(|| sections::leaving_story(state, kit))
        .or_else(|| catalog::new_library(state, kit));
    let bench = over(bench, question);
    // What the old page for libraries asks still has a scope of its own.
    let preview = scan_controls::preview(state)
        .map(|(target, preview)| (target.clone(), preview));
    let browsing = open == SettingsSection::Libraries
        && state.domains.library.state.library_form_data.is_some()
        && state.domains.library.state.media_root_browser.visible;
    let modal = scan_confirmation(state)
        .or_else(|| browsing.then(|| view_media_root_browser(state)));
    optional_modal_scope(
        bench,
        modal,
        move |key, modifiers, repeat, composing| {
            let Key::Named(key) = key else { return None };
            if repeat
                || composing
                || modifiers.control()
                || modifiers.alt()
                || modifiers.logo()
            {
                return None;
            }
            if let Some((target, preview)) = &preview {
                let message = match key {
                    Named::Escape => {
                        Scan::CancelPrepareScan(target.clone(), *preview)
                    }
                    Named::Tab => Scan::TraversePreview(
                        target.clone(),
                        *preview,
                        modifiers.shift(),
                    ),
                    _ => return None,
                };
                let message = Message::Scan(message);
                return Some(SettingsUiMessage::Workspace(message).into());
            }
            (browsing && *key == Named::Escape).then(|| {
                let close = media_root_browser::Message::Close;
                SettingsUiMessage::LibraryMediaRoot(close).into()
            })
        },
    )
}

/// The sections, of which the last ones are for whoever looks after the
/// server.
fn menu<'a>(
    state: &State,
    kit: &Kit,
    open: SettingsSection,
) -> Rail<'a, UiMessage> {
    let rights = state.permission_checker();
    let may = |section: &SettingsSection| match section {
        SettingsSection::Libraries => {
            rights.can_manage_libraries() || rights.can_scan_libraries()
        }
        SettingsSection::Users => rights.can_manage_users(),
        SettingsSection::Server => broad_admin(state),
        SettingsSection::PersonalVideos => catalog::has_page(state),
        SettingsSection::Demo => cfg!(feature = "demo") && broad_admin(state),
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
    let console = console::may_open(state).then(|| {
        let open = SettingsUiMessage::OpenConsole.into();
        self::section(Icon::SquareActivity, "Server console", open)
            .id("settings-console")
    });
    let pages = SettingsSection::SERVER.into_iter().filter(may);
    let pages = pages.map(entry);
    let server: Vec<_> = console.into_iter().chain(pages).collect();
    if server.is_empty() {
        return menu;
    }
    menu.group("Server", server)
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
        SettingsSection::Libraries => Icon::Library,
        SettingsSection::Users => Icon::Users,
        SettingsSection::Server => Icon::Server,
    }
}

/// A page that is found again where it was left.
pub(crate) fn scrolls<'a>(
    state: &State,
    kit: &Kit,
    content: impl Into<Element<'a, UiMessage>>,
) -> Element<'a, UiMessage> {
    let page = scroll(kit, content);
    panel(track_viewport(state, location(state), page)).into()
}
