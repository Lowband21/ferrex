//! The pages of the console and how they are arranged.

use crate::{
    backup, connections, day, health, jobs, libraries, log, machine, origins,
    people, review, shares, viewing,
};
use ferrex_api_types::api::routes::v1::admin::{
    CHANGES, playback::ACTIVITY, playback_markers,
};
use ferrex_settings::wire::SETTINGS;

/// One page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Page {
    /// Is all well, who is watching, what needs someone.
    #[default]
    Overview,
    /// Streams, and what was watched.
    Activity,
    /// What ran, runs and failed.
    Jobs,
    /// What the server wrote down.
    Log,
    /// Folders, scanning and access.
    Libraries,
    /// What providers and friends have, what is taken from them, and what
    /// friends may use here.
    Sources,
    /// Files whose match is missing or doubtful.
    Review,
    /// Chapter checks, analysis and playback timing for films and series.
    PlaybackMarkers,
    /// Accounts, roles, devices and changes.
    People,
    /// Conversion hardware and limits.
    Playback,
    /// Where titles and artwork come from.
    Metadata,
    /// Addresses, certificates and remote access.
    Network,
    /// Copies of what cannot be found out again.
    Backups,
    /// Other programs and messages to people.
    Connections,
    /// Every setting there is.
    AllSettings,
}

/// A part of a page that has several.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tab {
    /// Who is watching.
    #[default]
    Now,
    /// What was watched.
    History,
    /// What it adds up to.
    Statistics,
    /// Everybody with an account.
    Accounts,
    /// How people sign in.
    Rules,
    /// What people changed on the server.
    Changes,
    /// Every library.
    Libraries,
    /// How folders are looked after.
    Scanning,
    /// Broadcast sources and recording limits.
    Broadcast,
    /// What a source brings. The list of all of them stands beside it.
    Sources,
    /// What it offers.
    Catalogue,
    /// What is taken from it by itself.
    Taking,
    /// Who may watch from it.
    Viewers,
    /// What a friend's server watched from here.
    Shared,
    /// What it may use here.
    Given,
    /// Programs that bring films and series.
    Programs,
    /// Where messages go.
    Messages,
    /// Keys that other programs use here.
    Keys,
}

impl Tab {
    /// Whether it is about one source.
    pub fn is_of_a_source(self) -> bool {
        let all = [Self::Sources, Self::Catalogue, Self::Taking];
        all.contains(&self) || self == Self::Viewers
    }

    /// Whether it is about one share.
    pub fn is_of_a_share(self) -> bool {
        matches!(self, Self::Shared | Self::Given)
    }

    /// What to call it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Now => "Now",
            Self::History => "History",
            Self::Statistics => "Statistics",
            Self::Accounts => "Accounts",
            Self::Rules => "Sign-in rules",
            Self::Changes => "Changes",
            Self::Libraries => "Libraries",
            Self::Scanning => "Folders and scanning",
            Self::Broadcast => "Live TV",
            Self::Sources => "What it brings",
            Self::Catalogue => "Catalogue",
            Self::Taking => "Rules",
            Self::Viewers => "Who may watch",
            Self::Shared => "Watched",
            Self::Given => "What is shared",
            Self::Programs => "Programs",
            Self::Messages => "Messages",
            Self::Keys => "Keys",
        }
    }

    /// Where the server tells what is on it.
    pub fn reads(self) -> &'static str {
        match self {
            Self::Now => ACTIVITY,
            Self::History => viewing::HISTORY,
            Self::Statistics => viewing::STATISTICS,
            Self::Accounts => people::PEOPLE,
            Self::Rules | Self::Scanning => SETTINGS,
            Self::Changes => CHANGES,
            Self::Libraries => libraries::LIBRARIES,
            Self::Broadcast => crate::broadcast::SETUP,
            Self::Sources | Self::Viewers => origins::ORIGINS,
            Self::Catalogue => origins::OFFERS,
            Self::Taking => origins::RULES,
            Self::Shared | Self::Given => shares::SHARES,
            Self::Programs | Self::Messages | Self::Keys => {
                connections::CONNECTIONS
            }
        }
    }
}

/// A part of the overview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tile {
    /// Everyone who is watching.
    Watching,
    /// What needs someone.
    Needed,
    /// What the machine is doing.
    Machine,
    /// Films that are being converted.
    Conversion,
    /// How full the disks are.
    Storage,
    /// Every library in one line.
    Libraries,
    /// What the server did since yesterday.
    Day,
}

impl Tile {
    /// All of them.
    pub const ALL: [Self; 7] = [
        Self::Watching,
        Self::Needed,
        Self::Machine,
        Self::Conversion,
        Self::Storage,
        Self::Libraries,
        Self::Day,
    ];

    /// Where the server tells what is on it.
    pub fn reads(self) -> &'static str {
        match self {
            Self::Watching | Self::Conversion => ACTIVITY,
            Self::Needed => health::HEALTH,
            Self::Machine => machine::MACHINE,
            Self::Storage | Self::Libraries => libraries::LIBRARIES,
            Self::Day => day::DAY,
        }
    }
}

/// Pages that belong together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Group {
    /// The heading above them.
    pub title: &'static str,
    /// The pages.
    pub pages: &'static [Page],
}

/// The whole menu.
pub const MENU: [Group; 3] = [
    Group {
        title: "Watch over",
        pages: &[Page::Overview, Page::Activity, Page::Jobs, Page::Log],
    },
    Group {
        title: "Manage",
        pages: &[
            Page::Libraries,
            Page::Sources,
            Page::Review,
            Page::PlaybackMarkers,
            Page::People,
            Page::Playback,
            Page::Metadata,
        ],
    },
    Group {
        title: "Server",
        pages: &[
            Page::Network,
            Page::Backups,
            Page::Connections,
            Page::AllSettings,
        ],
    },
];

impl Page {
    /// What the menu calls it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Activity => "Activity",
            Self::Jobs => "Jobs",
            Self::Log => "Log",
            Self::Libraries => "Libraries",
            Self::Sources => "Sources",
            Self::Review => "Review",
            Self::PlaybackMarkers => "Playback markers",
            Self::People => "People",
            Self::Playback => "Playback",
            Self::Metadata => "Metadata",
            Self::Network => "Network",
            Self::Backups => "Backups",
            Self::Connections => "Connections",
            Self::AllSettings => "All settings",
        }
    }

    /// Where the server tells what is on it. It opens for whoever may see
    /// some of that.
    pub fn reads(self) -> &'static [&'static str] {
        match self {
            Self::Overview => &[
                health::HEALTH,
                machine::MACHINE,
                ACTIVITY,
                libraries::LIBRARIES,
                day::DAY,
            ],
            Self::Activity => {
                &[ACTIVITY, viewing::HISTORY, viewing::STATISTICS]
            }
            Self::Jobs => &[jobs::JOBS],
            Self::Log => &[log::LOG],
            Self::Libraries => {
                &[libraries::LIBRARIES, SETTINGS, crate::broadcast::SETUP]
            }
            Self::Sources => &[
                origins::ORIGINS,
                origins::OFFERS,
                origins::RULES,
                shares::SHARES,
            ],
            Self::Review => &[review::REVIEW],
            Self::PlaybackMarkers => &[playback_markers::LIBRARY],
            Self::People => &[people::PEOPLE, SETTINGS, CHANGES],
            Self::Backups => &[backup::BACKUPS],
            Self::Connections => &[connections::CONNECTIONS],
            Self::Playback
            | Self::Metadata
            | Self::Network
            | Self::AllSettings => &[SETTINGS],
        }
    }

    /// Its parts, if it has several. The first one opens with it.
    pub fn tabs(self) -> &'static [Tab] {
        match self {
            Self::Activity => &[Tab::Now, Tab::History, Tab::Statistics],
            Self::Libraries => &[Tab::Libraries, Tab::Scanning, Tab::Broadcast],
            Self::Sources => &[
                Tab::Sources,
                Tab::Catalogue,
                Tab::Taking,
                Tab::Viewers,
                Tab::Shared,
                Tab::Given,
            ],
            Self::People => &[Tab::Accounts, Tab::Rules, Tab::Changes],
            Self::Connections => &[Tab::Programs, Tab::Messages, Tab::Keys],
            _ => &[],
        }
    }

    /// The sections of settings that it is about.
    pub fn sections(self) -> &'static [&'static str] {
        match self {
            Self::Libraries => &["folders", "scanning"],
            Self::People => &["sign_in", "history"],
            Self::Playback => &["conversion"],
            Self::Metadata => &["metadata", "subtitles", "discovery"],
            Self::Network => &["network", "remote"],
            Self::Backups => &["backup"],
            _ => &[],
        }
    }

    /// Where the settings of a section are, unless only among all settings.
    pub fn with(section: &str) -> Option<(Self, Tab)> {
        let mut pages = MENU.iter().flat_map(|group| group.pages);
        let page = pages.find(|page| page.sections().contains(&section))?;
        let tab = match page {
            Self::Libraries => Tab::Scanning,
            Self::People => Tab::Rules,
            _ => Tab::default(),
        };
        Some((*page, tab))
    }

    /// Its name in the browser's address and in what a device remembers.
    pub fn name(self) -> &'static str {
        match self {
            Self::AllSettings => "settings",
            Self::Overview => "overview",
            Self::Activity => "activity",
            Self::Jobs => "jobs",
            Self::Log => "log",
            Self::Libraries => "libraries",
            Self::Sources => "sources",
            Self::Review => "review",
            Self::PlaybackMarkers => "playback-markers",
            Self::People => "people",
            Self::Playback => "playback",
            Self::Metadata => "metadata",
            Self::Network => "network",
            Self::Backups => "backups",
            Self::Connections => "connections",
        }
    }

    /// The page with this name.
    pub fn named(name: &str) -> Option<Self> {
        let mut all = MENU.iter().flat_map(|group| group.pages);
        all.find(|page| page.name() == name).copied()
    }

    /// Its sign in the Lucide set, which both kinds of console draw from.
    pub fn icon(self) -> &'static str {
        match self {
            Self::Overview => "house",
            Self::Activity => "activity",
            Self::Jobs => "clock",
            Self::Log => "text",
            Self::Libraries => "library",
            Self::Sources => "cloud",
            Self::Review => "list-checks",
            Self::PlaybackMarkers => "film",
            Self::People => "users",
            Self::Playback => "square-play",
            Self::Metadata => "tag",
            Self::Network => "globe",
            Self::Backups => "archive",
            Self::Connections => "plug",
            Self::AllSettings => "sliders-vertical",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_settings::catalog::network;

    /// The phone apps say "set the server's web address under Network".
    #[test]
    fn the_web_address_is_where_the_phone_apps_send_people() {
        let address = network::ADDRESS.setting();
        let (page, _) = Page::with(network::SECTION.id).unwrap();
        assert_eq!((page.title(), address.title), ("Network", "Web address"));
    }

    #[test]
    fn every_section_of_settings_has_one_page() {
        let known = ferrex_settings::catalog::SECTIONS;
        let pages = MENU.iter().flat_map(|group| group.pages);
        let mut shown: Vec<_> =
            pages.flat_map(|page| page.sections()).collect();
        for section in &shown {
            assert!(known.iter().any(|one| one.id == **section), "{section}");
        }
        let count = shown.len();
        shown.sort_unstable();
        shown.dedup();
        assert_eq!(shown.len(), count, "a section is on two pages");
    }

    #[test]
    fn whoever_may_see_a_part_of_a_page_can_open_it() {
        for page in MENU.iter().flat_map(|group| group.pages) {
            for tab in page.tabs() {
                assert!(page.reads().contains(&tab.reads()), "{tab:?}");
            }
        }
        for tile in Tile::ALL {
            let known = Page::Overview.reads();
            assert!(known.contains(&tile.reads()), "{tile:?}");
        }
    }

    #[test]
    fn every_page_is_found_by_its_name() {
        let pages: Vec<_> = MENU.iter().flat_map(|group| group.pages).collect();
        assert_eq!(pages.len(), Page::AllSettings as usize + 1);
        for page in pages {
            assert_eq!(Page::named(page.name()), Some(*page));
        }
    }
}
