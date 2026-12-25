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
    fn every_page_is_found_by_its_name() {
        let pages: Vec<_> = MENU.iter().flat_map(|group| group.pages).collect();
        assert_eq!(pages.len(), Page::AllSettings as usize + 1);
        for page in pages {
            assert_eq!(Page::named(page.name()), Some(*page));
        }
    }
}
