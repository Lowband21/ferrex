//! One pass over the filtered order. Derive the broader cursor groups from
//! the card scalars without formatting every card or reading the catalog twice.
use crate::{
    api::types::{
        catalog_indices::CatalogSortGroup, filters::PARENTAL_RATINGS,
    },
    query::types::SortBy,
};
use chrono::{DateTime, Datelike};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Initial(char),
    Month(i32, u32),
    Year(i64),
    HalfStar(i64),
    Minutes(i64),
    Band(&'static str),
}

impl Unit {
    fn of(sort: SortBy, raw: Option<i64>) -> Self {
        use SortBy::*;
        let missing = Self::Band(match sort {
            LastWatched => "Never",
            ContentRating => "Unrated",
            _ => "Unknown",
        });
        let Some(value) = raw else { return missing };
        let band = |edges: &[(i64, &'static str)], last| {
            Self::Band(
                edges
                    .iter()
                    .find(|(limit, _)| value < *limit)
                    .map_or(last, |(_, label)| *label),
            )
        };
        match sort {
            Title => match u32::try_from(value).ok().and_then(char::from_u32) {
                Some(c) if c.is_alphabetic() => Self::Initial(c),
                Some(c) if c.is_numeric() => Self::Band("0–9"),
                _ => Self::Band("#"),
            },
            // The prepared order is global. A UTC calendar keeps membership
            // stable between devices, even at a local daylight-saving boundary.
            DateAdded | CreatedAt | LastWatched => {
                DateTime::from_timestamp_millis(value)
                    .filter(|d| (1..=9999).contains(&d.year()))
                    .map_or(missing, |d| Self::Month(d.year(), d.month0()))
            }
            ReleaseDate => DateTime::from_timestamp_millis(value)
                .filter(|d| (1..=9999).contains(&d.year()))
                .map_or(missing, |d| Self::Year(i64::from(d.year()))),
            Rating if (0..=10_000).contains(&value) => {
                Self::HalfStar(value / 500)
            }
            Runtime if value > 0 => Self::Minutes((value / 15 * 15).min(240)),
            Popularity if value >= 0 => band(
                &[
                    (5_000, "<5"),
                    (10_000, "5–10"),
                    (20_000, "10–20"),
                    (50_000, "20–50"),
                    (100_000, "50–100"),
                    (250_000, "100–250"),
                    (500_000, "250–500"),
                    (1_000_000, "500–1k"),
                ],
                "1k+",
            ),
            Bitrate if value > 0 => band(
                &[
                    (1_000_000, "<1 Mbps"),
                    (2_000_000, "1–2 Mbps"),
                    (5_000_000, "2–5 Mbps"),
                    (10_000_000, "5–10 Mbps"),
                    (20_000_000, "10–20 Mbps"),
                    (40_000_000, "20–40 Mbps"),
                    (80_000_000, "40–80 Mbps"),
                ],
                "80+ Mbps",
            ),
            FileSize if value > 0 => band(
                &[
                    (500_000_000, "<500 MB"),
                    (1_000_000_000, "0.5–1 GB"),
                    (2_000_000_000, "1–2 GB"),
                    (5_000_000_000, "2–5 GB"),
                    (10_000_000_000, "5–10 GB"),
                    (20_000_000_000, "10–20 GB"),
                    (50_000_000_000, "20–50 GB"),
                    (100_000_000_000, "50–100 GB"),
                ],
                "100+ GB",
            ),
            Resolution if value > 0 => band(
                &[
                    (480, "<480p"),
                    (720, "480p+"),
                    (1080, "720p+"),
                    (1440, "1080p+"),
                    (2160, "1440p+"),
                    (4320, "2160p+"),
                ],
                "4320p+",
            ),
            // The SQL order has two trailing buckets after the known
            // certifications, in both directions.
            ContentRating if value == 0 => Self::Band("Other"),
            ContentRating if value > 0 => PARENTAL_RATINGS
                .get((value - 1) as usize)
                .map_or(missing, |label| Self::Band(label)),
            _ => missing,
        }
    }

    fn label(self) -> String {
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep",
            "Oct", "Nov", "Dec",
        ];
        match self {
            Self::Initial(c) => c.to_uppercase().collect(),
            Self::Month(year, month) => {
                format!("{} {year}", MONTHS[month as usize])
            }
            Self::Year(year) => year.to_string(),
            Self::HalfStar(20) => "10".into(),
            Self::HalfStar(n) => {
                format!("{:.1}–{:.1}", n as f32 * 0.5, (n + 1) as f32 * 0.5)
            }
            Self::Minutes(240) => "240+ min".into(),
            Self::Minutes(n) => format!("{n}–{} min", n + 14),
            Self::Band(label) => label.into(),
        }
    }
}

pub(super) fn runs(
    sort: SortBy,
    values: impl Iterator<Item = Option<i64>>,
) -> Vec<CatalogSortGroup> {
    let mut prior = None;
    let mut groups = Vec::new();
    for (position, raw) in values.enumerate() {
        let unit = Unit::of(sort, raw);
        if prior != Some(unit) {
            groups.push(CatalogSortGroup {
                start: position as u32,
                label: unit.label(),
            });
            prior = Some(unit);
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use SortBy::*;

    #[test]
    fn filtered_descending_runs_keep_their_first_member_and_skip_gaps() {
        let groups = runs(
            ReleaseDate,
            [
                Some(1_767_225_600_000),
                Some(1_767_312_000_000),
                Some(1_262_304_000_000),
                None,
                None,
            ]
            .into_iter(),
        );
        assert_eq!(
            groups
                .iter()
                .map(|g| (g.start, g.label.as_str()))
                .collect::<Vec<_>>(),
            [(0, "2026"), (2, "2010"), (3, "Unknown")]
        );
        let grouped = runs(Title, "!!42аб".chars().map(|c| Some(c as i64)));
        assert_eq!(
            grouped
                .iter()
                .map(|g| (g.start, g.label.as_str()))
                .collect::<Vec<_>>(),
            [(0, "#"), (2, "0–9"), (4, "А"), (5, "Б")]
        );
        assert!(runs(Title, std::iter::empty()).is_empty());
        assert_eq!(
            runs(Title, std::iter::repeat_n(Some(97), 100_000)).len(),
            1
        );
    }

    #[test]
    fn scalar_boundaries_use_the_index_units() {
        for (sort, raw, expected) in [
            (DateAdded, 1_704_067_199_999, "Dec 2023"),
            (CreatedAt, 1_704_067_200_000, "Jan 2024"),
            (LastWatched, 1_704_067_200_000, "Jan 2024"),
            (Rating, 7_852, "7.5–8.0"),
            (Rating, 10_000, "10"),
            (Runtime, 89, "75–89 min"),
            (Runtime, 90, "90–104 min"),
            (Popularity, 1_234_567, "1k+"),
            (Bitrate, 5_000_000, "5–10 Mbps"),
            (FileSize, 9_999_999_999, "5–10 GB"),
            (FileSize, 10_000_000_000, "10–20 GB"),
            (ContentRating, 8, "PG-13"),
            (ContentRating, 0, "Other"),
            (ContentRating, -1, "Unrated"),
            (Resolution, 2160, "2160p+"),
        ] {
            assert_eq!(Unit::of(sort, Some(raw)).label(), expected, "{sort:?}");
        }
        assert_eq!(Unit::of(LastWatched, None).label(), "Never");
        assert_eq!(Unit::of(Runtime, None).label(), "Unknown");
    }
}
