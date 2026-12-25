//! The pages of the console and how they are arranged.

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
    /// Files whose match is missing or doubtful.
    Review,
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
}

impl Tab {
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
            Page::Review,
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

/// Rights to look after a part of the server. The console opens for whoever has
/// one of them.
pub const RIGHTS: [&str; 12] = [
    "server:read_settings",
    "server:read_logs",
    "server:manage_tasks",
    "users:read",
    "users:create",
    "users:update",
    "users:delete",
    "users:manage_roles",
    "libraries:create",
    "libraries:update",
    "libraries:delete",
    "libraries:scan",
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
            Self::Review => "Review",
            Self::People => "People",
            Self::Playback => "Playback",
            Self::Metadata => "Metadata",
            Self::Network => "Network",
            Self::Backups => "Backups",
            Self::Connections => "Connections",
            Self::AllSettings => "All settings",
        }
    }

    /// Whether there is something on it. An empty page is not in the menu.
    pub fn is_ready(self) -> bool {
        self != Self::Connections
    }

    /// Its parts, if it has several. The first one opens with it.
    pub fn tabs(self) -> &'static [Tab] {
        match self {
            Self::Activity => &[Tab::Now, Tab::History, Tab::Statistics],
            Self::Libraries => &[Tab::Libraries, Tab::Scanning],
            Self::People => &[Tab::Accounts, Tab::Rules, Tab::Changes],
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
            Self::Review => "review",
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
            Self::Review => "list-checks",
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
    fn every_page_is_found_by_its_name() {
        let pages: Vec<_> = MENU.iter().flat_map(|group| group.pages).collect();
        assert_eq!(pages.len(), Page::AllSettings as usize + 1);
        for page in pages {
            assert_eq!(Page::named(page.name()), Some(*page));
        }
    }
}
