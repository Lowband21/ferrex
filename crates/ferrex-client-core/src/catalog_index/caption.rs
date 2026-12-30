//! One value for the selected sort, shared by Browse clients. Keep the
//! numeric column in the index and format only the requested window.
use chrono::{DateTime, Datelike};
use ferrex_api_types::{
    api::types::filters::PARENTAL_RATINGS, query::types::SortBy,
};

/// The same decimal units as the edge scale. Keep a little more precision
/// for small values, and promote before rounding to 1000 of a smaller unit.
fn quantity(value: i64, units: &[&str]) -> String {
    let mut n = value as f64;
    let mut unit = 0;
    while n >= 999.5 && unit + 1 < units.len() {
        n /= 1000.;
        unit += 1;
    }
    let precision = if unit == 0 || n >= 100. {
        0
    } else if n >= 10. {
        1
    } else {
        2
    };
    let mut label = format!("{n:.precision$}");
    if precision > 0 {
        label.truncate(label.trim_end_matches('0').trim_end_matches('.').len());
    }
    format!("{label} {}", units[unit])
}

/// `value` is a column value of AllLibraryIndicesResponse. The host only
/// calls this when a column was present. Nulls retain their own positions.
fn sort_caption(sort: SortBy, value: Option<i64>) -> String {
    use SortBy::*;
    match (sort, value) {
        (Title | WatchProgress, _) => String::new(),
        (LastWatched, None) => "Never".into(),
        (ReleaseDate | DateAdded | CreatedAt | LastWatched, Some(day)) => day
            .checked_mul(86_400)
            .and_then(|ts| DateTime::from_timestamp(ts, 0))
            .filter(|date| (1..=9999).contains(&date.year()))
            .map_or_else(
                || "Unknown".into(),
                |date| date.format("%-d %b %Y").to_string(),
            ),
        (ContentRating, None | Some(-1)) => "Unrated".into(),
        (ContentRating, Some(0)) => "Other".into(),
        (ContentRating, Some(n)) if n > 0 => usize::try_from(n - 1)
            .ok()
            .and_then(|i| PARENTAL_RATINGS.get(i))
            .unwrap_or(&"Unrated")
            .to_string(),
        (Rating, Some(n @ 0..=10_000)) => {
            let tenths = (n + 50) / 100;
            format!("{}.{}/10", tenths / 10, tenths % 10)
        }
        (Runtime, Some(n)) if n > 0 => match (n / 60, n % 60) {
            (0, m) => format!("{m} min"),
            (h, 0) => format!("{h}h"),
            (h, m) => format!("{h}h {m}m"),
        },
        (Popularity, Some(n)) if n >= 0 => {
            let score = n as f64 / 1000.;
            if score >= 1_000_000. {
                format!("Pop. {:.1}M", score / 1_000_000.)
            } else if score >= 10_000. {
                format!("Pop. {:.1}k", score / 1000.)
            } else {
                format!("Pop. {score:.1}")
            }
        }
        (Bitrate, Some(n)) if n > 0 => quantity(
            n,
            &["bps", "kbps", "Mbps", "Gbps", "Tbps", "Pbps", "Ebps"],
        ),
        (FileSize, Some(n)) if n > 0 => {
            quantity(n, &["B", "KB", "MB", "GB", "TB", "PB", "EB"])
        }
        (Resolution, Some(n)) if n > 0 => format!("{n}p"),
        _ => "Unknown".into(),
    }
}

use super::CatalogSort;

/// A value attached to one position of a checked order. The outer absence
/// of this record means the server sent no column. A null value *inside*
/// the record is meaningful (e.g. never watched).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CatalogCardSort {
    /// Primary field of the applied order.
    pub field: CatalogSort,
    /// Scalar at this position, in the units of the index's `sort_values`.
    pub value: Option<i64>,
}

/// Optional facts already available on a card or in the library cache.
/// No detail request is needed when a field is missing.
#[derive(Clone, Debug, Default)]
pub struct CatalogCardFacts {
    /// True for a series. Its video facts describe available episodes.
    pub series: bool,
    /// Release year or first air year.
    pub year: Option<i32>,
    /// Season count available in this library.
    pub available_seasons: Option<u16>,
    /// Season count reported for the entire series.
    pub number_of_seasons: Option<u16>,
    /// Movie length in minutes.
    pub runtime_minutes: Option<u32>,
    /// Audience score in tenths of a point on a ten-point scale.
    pub rating_tenths: Option<u8>,
    /// Parental certification, such as PG-13.
    pub content_rating: Option<String>,
    /// Video height in pixels, or the best available height for a series.
    pub resolution: Option<u32>,
    /// Bytes on disk, summed over the available episodes of a series.
    pub file_size: Option<u64>,
    /// Bits per second. The highest episode rate for a series.
    pub bitrate: Option<u64>,
}

/// Display strings in priority order. Hosts measure at their native width
/// and can drop trailing facts at the middle dots, keeping the first intact.
#[derive(Clone, Debug, Default)]
pub struct CatalogCardCaption {
    /// First row, starting with the selected value if present.
    pub primary: String,
    /// Additional video details for a wide card with room for two rows.
    pub technical: Option<String>,
}

impl CatalogCardSort {
    /// Bind an index scalar to its field. A title already labels itself.
    pub fn new(sort: SortBy, value: Option<i64>) -> Option<Self> {
        let field = CatalogSort::of(sort)?;
        (field != CatalogSort::Title).then_some(Self { field, value })
    }
}

/// Project the same film or series on a poster and on a wide card. This is
/// called for visible cells. The selected field always comes from the order,
/// even when the local cache has a different revision of the same movie.
pub fn catalog_card_caption(
    sort: Option<CatalogCardSort>,
    facts: CatalogCardFacts,
    wide: bool,
) -> CatalogCardCaption {
    use SortBy::*;
    let series = facts.series;
    let selected = sort
        .filter(|s| s.field != CatalogSort::Title)
        .map(|s| (s.field.wire(), s.value));
    let certification =
        facts.content_rating.as_deref().map(str::trim).filter(|s| {
            !s.is_empty()
                && s.len() <= 16
                && !s.contains('·')
                && !s.chars().any(char::is_control)
        });
    let year = facts
        .year
        .filter(|y| (1..=9999).contains(y))
        .map(|y| y.to_string());
    let field = selected.map(|(sort, _)| sort);
    let mut primary = Vec::with_capacity(if wide { 5 } else { 2 });
    if let Some((sort, value)) = selected {
        let text = sort_caption(sort, value);
        primary.push(match sort {
            ContentRating if value == Some(0) => {
                certification.map_or(text, str::to_owned)
            }
            ReleaseDate if value.is_none() => year.clone().unwrap_or(text),
            _ if !wide => text,
            LastWatched if value.is_none() => "Never watched".into(),
            _ if text == "Unknown" => text,
            DateAdded => format!("Added {text}"),
            CreatedAt => format!("Created {text}"),
            LastWatched => format!("Watched {text}"),
            FileSize if series => format!("{text} total"),
            Resolution if series => format!("Best {text}"),
            Bitrate if series => format!("Max {text}"),
            _ => text,
        });
    }
    let show_year = field != Some(ReleaseDate)
        && (wide
            || !matches!(field, Some(DateAdded | CreatedAt | LastWatched)));
    if show_year && (wide || field.is_some() || !series) {
        primary.extend(year);
    }
    if series && (wide || field.is_none()) {
        let total = facts.number_of_seasons.filter(|&n| n > 0);
        let seasons = match (facts.available_seasons, total) {
            (Some(have), Some(total)) if have < total => {
                Some(format!("{have} of {total} seasons"))
            }
            (have, total) => total.or(have).filter(|&n| n > 0).map(|n| {
                if n == 1 {
                    "1 season".into()
                } else {
                    format!("{n} seasons")
                }
            }),
        };
        primary.push(seasons.unwrap_or_else(|| "Series".into()));
    }
    let mut technical = Vec::new();
    if wide {
        if field != Some(Runtime)
            && let Some(minutes) = facts.runtime_minutes.filter(|&n| n > 0)
        {
            primary.push(sort_caption(Runtime, Some(i64::from(minutes))));
        }
        if field != Some(ContentRating)
            && let Some(label) = certification
        {
            primary.push(label.to_owned());
        }
        if field != Some(Rating)
            && let Some(score) = facts.rating_tenths.filter(|&n| n <= 100)
        {
            primary.push(sort_caption(Rating, Some(i64::from(score) * 100)));
        }
        if field != Some(Resolution)
            && let Some(height) = facts.resolution.filter(|&n| n > 0)
        {
            technical.push(if series {
                format!("Best {height}p")
            } else {
                format!("{height}p")
            });
        }
        if field != Some(FileSize)
            && let Some(bytes) = facts
                .file_size
                .and_then(|v| i64::try_from(v).ok())
                .filter(|&n| n > 0)
        {
            let size = sort_caption(FileSize, Some(bytes));
            technical.push(if series {
                format!("{size} total")
            } else {
                size
            });
        }
        if field != Some(Bitrate)
            && let Some(rate) = facts
                .bitrate
                .and_then(|v| i64::try_from(v).ok())
                .filter(|&n| n > 0)
        {
            let rate = sort_caption(Bitrate, Some(rate));
            technical.push(if series { format!("Max {rate}") } else { rate });
        }
        if primary.is_empty() && technical.is_empty() {
            primary.push("Movie".into());
        }
        if primary.is_empty() {
            std::mem::swap(&mut technical, &mut primary);
        }
    }
    CatalogCardCaption {
        primary: primary.join(" · "),
        technical: (!technical.is_empty()).then(|| technical.join(" · ")),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CatalogCardFacts, CatalogCardSort, SortBy::*, catalog_card_caption,
        sort_caption,
    };

    #[test]
    fn the_active_sort_leads_and_each_value_is_shown_just_once() {
        let movie = CatalogCardFacts {
            year: Some(2022),
            runtime_minutes: Some(103),
            rating_tenths: Some(84),
            content_rating: Some("PG-13".into()),
            resolution: Some(1080),
            file_size: Some(5_640_000_000),
            bitrate: Some(7_310_000),
            ..Default::default()
        };
        let first = catalog_card_caption(None, movie.clone(), true);
        assert_eq!(first.primary, "2022 · 1h 43m · PG-13 · 8.4/10");
        assert_eq!(
            first.technical.as_deref(),
            Some("1080p · 5.64 GB · 7.31 Mbps")
        );
        let size = CatalogCardSort::new(FileSize, Some(6_250_000_000));
        let wide = catalog_card_caption(size, movie.clone(), true);
        assert_eq!(wide.primary, "6.25 GB · 2022 · 1h 43m · PG-13 · 8.4/10");
        assert_eq!(wide.technical.as_deref(), Some("1080p · 7.31 Mbps"));
        let poster = catalog_card_caption(size, movie.clone(), false);
        assert_eq!(poster.primary, "6.25 GB · 2022");
        assert!(poster.technical.is_none());
        let date = CatalogCardSort::new(ReleaseDate, Some(19_723));
        assert_eq!(
            catalog_card_caption(date, movie.clone(), false).primary,
            "1 Jan 2024"
        );
        let rating = CatalogCardSort::new(Rating, Some(9160));
        assert_eq!(
            catalog_card_caption(rating, movie, true).primary,
            "9.2/10 · 2022 · 1h 43m · PG-13"
        );
        let show = CatalogCardFacts {
            series: true,
            year: Some(2022),
            available_seasons: Some(2),
            number_of_seasons: Some(3),
            file_size: Some(30_000_000_000),
            resolution: Some(2160),
            bitrate: Some(12_500_000),
            ..Default::default()
        };
        let never = catalog_card_caption(
            CatalogCardSort::new(LastWatched, None),
            show.clone(),
            true,
        );
        assert_eq!(never.primary, "Never watched · 2022 · 2 of 3 seasons");
        assert_eq!(
            never.technical.as_deref(),
            Some("Best 2160p · 30 GB total · Max 12.5 Mbps")
        );
        let rate = CatalogCardSort::new(Bitrate, Some(14_000_000));
        let by_rate = catalog_card_caption(rate, show.clone(), true);
        assert_eq!(by_rate.primary, "Max 14 Mbps · 2022 · 2 of 3 seasons");
        assert_eq!(
            by_rate.technical.as_deref(),
            Some("Best 2160p · 30 GB total")
        );
        assert_eq!(
            catalog_card_caption(rate, show.clone(), false).primary,
            "14 Mbps · 2022"
        );
        let default_poster = catalog_card_caption(None, show, false);
        assert_eq!(default_poster.primary, "2 of 3 seasons");
    }

    #[test]
    fn individual_values_are_distinct_inside_a_group() {
        for (sort, raw, expected) in [
            (DateAdded, -1, "31 Dec 1969"),
            (ReleaseDate, 0, "1 Jan 1970"),
            (CreatedAt, 19_723, "1 Jan 2024"),
            (LastWatched, 19_724, "2 Jan 2024"),
            (Runtime, 58, "58 min"),
            (Runtime, 120, "2h"),
            (Runtime, 134, "2h 14m"),
            (FileSize, 730_000_000_000, "730 GB"),
            (FileSize, 5_427_000_000, "5.43 GB"),
            (Bitrate, 760_000, "760 kbps"),
            (Bitrate, 19_820_000, "19.8 Mbps"),
            (Rating, 8750, "8.8/10"),
            (Rating, 10_000, "10.0/10"),
            (Popularity, 1_135_207, "Pop. 1135.2"),
            (ContentRating, 8, "PG-13"),
            (Resolution, 804, "804p"),
        ] {
            assert_eq!(sort_caption(sort, Some(raw)), expected, "{sort:?}");
        }
        assert_eq!(sort_caption(LastWatched, None), "Never");
        assert_eq!(sort_caption(ContentRating, None), "Unrated");
        assert_eq!(sort_caption(LastWatched, Some(i64::MAX)), "Unknown");
        assert_eq!(sort_caption(Bitrate, Some(0)), "Unknown");
        assert_eq!(sort_caption(FileSize, None), "Unknown");
    }
}
