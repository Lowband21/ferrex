//! What a library can be sorted by, and how each order is called.
use crate::domains::ui::{SortBy, SortOrder};

/// Display labels for sort options
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortOption {
    pub value: SortBy,
    pub label: &'static str,
}

impl SortOption {
    pub const OPTIONS: &'static [SortOption] = &[
        SortOption {
            value: SortBy::DateAdded,
            label: "Date Added",
        },
        SortOption {
            value: SortBy::CreatedAt,
            label: "File Created",
        },
        SortOption {
            value: SortBy::Title,
            label: "Title",
        },
        SortOption {
            value: SortBy::ReleaseDate,
            label: "Release Year",
        },
        SortOption {
            value: SortBy::Rating,
            label: "Rating",
        },
        SortOption {
            value: SortBy::Runtime,
            label: "Runtime",
        },
        SortOption {
            value: SortBy::FileSize,
            label: "File Size",
        },
        SortOption {
            value: SortBy::Resolution,
            label: "Resolution",
        },
        SortOption {
            value: SortBy::LastWatched,
            label: "Last Watched",
        },
        SortOption {
            value: SortBy::Popularity,
            label: "Popularity",
        },
        SortOption {
            value: SortBy::Bitrate,
            label: "Bitrate",
        },
        SortOption {
            value: SortBy::ContentRating,
            label: "Parental Rating",
        },
    ];
}

pub(crate) fn sort_summary_label(sort_by: SortBy, order: SortOrder) -> String {
    let sort_label = SortOption::OPTIONS
        .iter()
        .find(|opt| opt.value == sort_by)
        .map(|opt| opt.label)
        .unwrap_or("Custom");

    let order_suffix = match order {
        SortOrder::Ascending => "↑",
        SortOrder::Descending => "↓",
    };

    format!(
        "{} · {} {}",
        sort_label,
        direction_label(sort_by, order),
        order_suffix
    )
}

pub(crate) fn opposite_order(order: SortOrder) -> SortOrder {
    match order {
        SortOrder::Ascending => SortOrder::Descending,
        SortOrder::Descending => SortOrder::Ascending,
    }
}

pub(crate) fn direction_label(field: SortBy, order: SortOrder) -> &'static str {
    let (ascending, descending) = match field {
        SortBy::Title => ("A–Z", "Z–A"),
        SortBy::ContentRating => {
            ("Least restrictive first", "Most restrictive first")
        }
        SortBy::DateAdded => ("Least recently added", "Most recently added"),
        SortBy::CreatedAt => ("Oldest files first", "Newest files first"),
        SortBy::ReleaseDate => ("Oldest first", "Newest first"),
        SortBy::LastWatched => {
            ("Least recently watched", "Most recently watched")
        }
        SortBy::WatchProgress => ("Least watched first", "Most watched first"),
        SortBy::Rating => ("Lowest rated first", "Highest rated first"),
        SortBy::Runtime => ("Shortest first", "Longest first"),
        SortBy::Popularity => ("Least popular first", "Most popular first"),
        SortBy::Bitrate => ("Lowest bitrate first", "Highest bitrate first"),
        SortBy::FileSize => ("Smallest first", "Largest first"),
        SortBy::Resolution => {
            ("Lowest resolution first", "Highest resolution first")
        }
    };
    if order == SortOrder::Ascending {
        ascending
    } else {
        descending
    }
}

pub(crate) fn direction_summary(field: SortBy, order: SortOrder) -> String {
    format!(
        "{} {}",
        direction_label(field, order),
        if order == SortOrder::Ascending {
            "↑"
        } else {
            "↓"
        }
    )
}
