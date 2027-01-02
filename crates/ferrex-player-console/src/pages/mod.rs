//! What each page shows.

mod activity;
mod backups;
mod broadcast;
mod changes;
mod connections;
mod found;
mod jobs;
mod libraries;
pub(crate) mod log;
mod overview;
mod people;
mod playback;
mod review;
mod settings;
mod sources;

use crate::window::{self, Window};
use ferrex_console::{
    Facts, Mood,
    desk::{Message, Tab},
    page::Page,
};
use ferrex_player_kit::{
    Icon, Ink, Kit, Room, Seam, action::Action, cell, empty, facts, loading,
    panel, tabs,
};
use iced::{Element, widget::column};

/// Below this height, in units, the work scrolls with everything above it.
/// What stands still would leave hardly any room for it.
const LOW: f32 = 420.0;

/// What a page hands to the workbench around it.
pub(crate) struct Parts<'a, M> {
    /// The work in the middle.
    pub main: Element<'a, M>,
    /// A list to choose from, on its left.
    pub list: Option<(Seam, Element<'a, M>)>,
    /// The details of what is chosen, on its right.
    pub inspector: Option<(Seam, Element<'a, M>)>,
}

impl<'a, M: Clone + 'static> Parts<'a, M> {
    fn new(main: impl Into<Element<'a, M>>) -> Self {
        Self {
            main: main.into(),
            list: None,
            inspector: None,
        }
    }

    fn list(self, seam: Seam, list: impl Into<Element<'a, M>>) -> Self {
        Self {
            list: Some((seam, list.into())),
            ..self
        }
    }

    fn inspector(self, seam: Seam, details: Option<Element<'a, M>>) -> Self {
        Self {
            inspector: details.map(|details| (seam, details)),
            ..self
        }
    }

    fn map<N: 'a>(self, turn: impl Fn(M) -> N + Copy + 'a) -> Parts<'a, N> {
        let pane =
            |(seam, content): (Seam, Element<'a, M>)| (seam, content.map(turn));
        Parts {
            main: self.main.map(turn),
            list: self.list.map(pane),
            inspector: self.inspector.map(pane),
        }
    }

    /// Nothing is known yet.
    fn waiting(desk: &Window, kit: &Kit) -> Self {
        // The strip at the top says why it takes so long.
        let words = match desk.console.lost_since() {
            Some(_) => "This fills in as soon as the server is back.",
            None => "",
        };
        Self::new(panel(loading(kit, "Asking the server", words)))
    }
}

/// What is open, with a name for it.
pub(crate) fn view<'a>(
    desk: &'a Window,
    kit: &Kit,
    room: Room,
) -> (&'static str, Parts<'a, window::Message>) {
    let page = desk.page();
    let (name, parts) = if !desk.search.trim().is_empty() {
        ("found", found::view(desk, kit))
    } else if desk.console.is_denied(page) {
        let title = "Your account may not see this";
        let words = desk.help_with(page);
        (
            page.name(),
            Parts::new(panel(empty(kit, Icon::Lock, title, words))),
        )
    } else if page == Page::Overview {
        return (page.name(), overview::view(desk, kit));
    } else if page == Page::Review {
        return (page.name(), review::view(desk, kit, room));
    } else if page == Page::Sources {
        (page.name(), sources::view(desk, kit, room))
    } else {
        (page.name(), with_tabs(page, desk, kit))
    };
    (name, parts.map(window::Message::Desk))
}

/// Pages with several parts have them named along the top.
fn with_tabs<'a>(
    page: Page,
    desk: &'a Window,
    kit: &Kit,
) -> Parts<'a, Message> {
    let parts = of(page, desk, kit);
    let tabs: Vec<_> = desk.console.access.tabs(page).collect();
    if tabs.len() < 2 {
        return parts;
    }
    let tabs = tabs.into_iter().map(|tab| {
        let cell = cell(kit, tab.title())
            .selected(desk.tab == tab)
            .on_press(Message::Tab(tab));
        match desk.warns(tab) {
            true => cell.icon(Icon::TriangleAlert).ink(Ink::Attention),
            false => cell,
        }
    });
    let main = panel(column![self::tabs(kit, tabs), parts.main]).into();
    Parts { main, ..parts }
}

fn of<'a>(page: Page, desk: &'a Window, kit: &Kit) -> Parts<'a, Message> {
    match page {
        Page::Activity => activity::view(desk, kit),
        Page::Jobs => jobs::view(desk, kit),
        Page::Log => log::view(desk, kit),
        Page::Playback => playback::view(desk, kit),
        Page::PlaybackMarkers => review::playback_markers(desk, kit),
        Page::Backups => backups::view(desk, kit),
        Page::Connections => connections::view(desk, kit),
        Page::People if desk.tab == Tab::Accounts => people::view(desk, kit),
        Page::People if desk.tab == Tab::Changes => changes::view(desk, kit),
        Page::Libraries if desk.tab == Tab::Broadcast => {
            broadcast::view(desk, kit)
        }
        Page::Libraries if desk.tab == Tab::Libraries => {
            libraries::view(desk, kit)
        }
        Page::AllSettings => settings::all(desk, kit),
        page => settings::page(desk, kit, page),
    }
}

/// The actions that somebody is offered, unless there are none.
fn offered<'a>(
    all: impl IntoIterator<Item = Option<Action<'a, Message>>>,
) -> Option<Vec<Action<'a, Message>>> {
    let all: Vec<_> = all.into_iter().flatten().collect();
    (!all.is_empty()).then_some(all)
}

/// The sign of a page in the menu.
pub(crate) fn sign(page: Page) -> Icon {
    match page {
        Page::Overview => Icon::House,
        Page::Activity => Icon::Activity,
        Page::Jobs => Icon::Clock,
        Page::Log => Icon::AlignLeft,
        Page::Libraries => Icon::Library,
        Page::Sources => Icon::Cloud,
        Page::Review => Icon::ListChecks,
        Page::PlaybackMarkers => Icon::Film,
        Page::People => Icon::Users,
        Page::Playback => Icon::SquarePlay,
        Page::Metadata => Icon::Tag,
        Page::Network => Icon::Globe,
        Page::Backups => Icon::Archive,
        Page::Connections => Icon::Plug,
        Page::AllSettings => Icon::SlidersVertical,
    }
}

/// The colour for words about something that is so.
fn ink(mood: Mood) -> Ink {
    match mood {
        Mood::Quiet => Ink::Dim,
        Mood::Busy => Ink::Live,
        Mood::Wrong => Ink::Attention,
    }
}

/// Names and values below each other.
fn known<'a>(kit: &Kit, facts: Facts) -> Element<'a, Message> {
    let known = facts.into_iter();
    self::facts(kit, known.map(|(name, value)| (name, value.into())))
}

/// The sign of a device, by its name in the shared core.
pub(crate) fn device(name: Option<&str>, platform: Option<&str>) -> Icon {
    match ferrex_console::activity::sign(name, platform) {
        "tv" => Icon::Tv,
        "smartphone" => Icon::Smartphone,
        "tablet" => Icon::Tablet,
        _ => Icon::Monitor,
    }
}
