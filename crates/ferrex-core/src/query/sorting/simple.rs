use crate::{
    query::types::{SortBy, SortOrder},
    types::media::Media,
};
use chrono::{DateTime, NaiveDate, Utc};
use std::cmp::Ordering;

/// Compare two media items using the provided sort field and order.
/// Returns `None` when the comparison cannot be evaluated (e.g. user-context fields).
pub fn compare_media(
    a: &Media,
    b: &Media,
    sort_by: SortBy,
    sort_order: SortOrder,
) -> Option<Ordering> {
    let ord = match sort_by {
        SortBy::Title => {
            let a_title = get_title(a).to_lowercase();
            let b_title = get_title(b).to_lowercase();
            Some(a_title.cmp(&b_title))
        }
        SortBy::DateAdded => Some(get_date_added(a).cmp(&get_date_added(b))),
        SortBy::CreatedAt => Some(get_created_at(a).cmp(&get_created_at(b))),
        SortBy::ReleaseDate => {
            return Some(compare_optional_ordered(
                get_release_date(a),
                get_release_date(b),
                sort_order,
            ));
        }
        SortBy::Rating => {
            return Some(compare_optional_ordered(
                get_rating(a),
                get_rating(b),
                sort_order,
            ));
        }
        SortBy::Runtime => {
            return Some(compare_optional_ordered(
                get_runtime(a),
                get_runtime(b),
                sort_order,
            ));
        }
        SortBy::Popularity => {
            return Some(compare_optional_ordered(
                get_popularity(a),
                get_popularity(b),
                sort_order,
            ));
        }
        SortBy::Bitrate => {
            return Some(compare_optional_ordered(
                get_bitrate(a),
                get_bitrate(b),
                sort_order,
            ));
        }
        SortBy::FileSize => {
            return Some(compare_optional_ordered(
                get_file_size(a),
                get_file_size(b),
                sort_order,
            ));
        }
        SortBy::ContentRating => {
            return Some(compare_parental_ratings(a, b, sort_order));
        }
        SortBy::Resolution => {
            return Some(compare_optional_ordered(
                get_resolution(a),
                get_resolution(b),
                sort_order,
            ));
        }
        SortBy::LastWatched | SortBy::WatchProgress => None,
    }?;

    Some(if sort_order == SortOrder::Descending {
        ord.reverse()
    } else {
        ord
    })
}

/// Sort media slice in-place using provided field/order.
/// Items that cannot be compared by the requested field are left in their relative order.
pub fn sort_media_slice(
    items: &mut [Media],
    sort_by: SortBy,
    sort_order: SortOrder,
) {
    items.sort_by(|a, b| {
        compare_media(a, b, sort_by, sort_order).unwrap_or_else(|| {
            compare_media(a, b, SortBy::Title, SortOrder::Ascending)
                .unwrap_or(Ordering::Equal)
        })
    });
}

fn get_title(media: &Media) -> &str {
    match media {
        Media::Movie(m) => m.title.as_str(),
        Media::Series(s) => s.title.as_str(),
        Media::Season(_) => "",
        Media::Episode(_) => "",
    }
}

fn get_date_added(media: &Media) -> DateTime<Utc> {
    match media {
        Media::Movie(m) => m.file.discovered_at,
        Media::Series(s) => s.discovered_at,
        Media::Season(s) => s.discovered_at,
        Media::Episode(e) => e.discovered_at,
    }
}

fn get_created_at(media: &Media) -> DateTime<Utc> {
    match media {
        Media::Movie(m) => m.file.created_at,
        Media::Series(s) => s.created_at,
        Media::Season(s) => s.created_at,
        Media::Episode(e) => e.created_at,
    }
}

fn get_file_size(media: &Media) -> Option<u64> {
    match media {
        Media::Movie(m) => Some(m.file.size),
        Media::Episode(e) => Some(e.file.size),
        _ => None,
    }
}

fn get_release_date(media: &Media) -> Option<NaiveDate> {
    fn parse(date: &Option<String>) -> Option<NaiveDate> {
        date.as_deref()
            .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
    }

    match media {
        Media::Movie(m) => parse(&m.details.release_date),
        Media::Series(s) => parse(&s.details.first_air_date),
        _ => None,
    }
}

fn get_rating(media: &Media) -> Option<f32> {
    match media {
        Media::Movie(m) => m.details.vote_average,
        Media::Series(s) => s.details.vote_average,
        _ => None,
    }
}

fn get_runtime(media: &Media) -> Option<u32> {
    match media {
        Media::Movie(m) => m.details.runtime,
        _ => None,
    }
}

fn get_popularity(media: &Media) -> Option<f32> {
    match media {
        Media::Movie(m) => m.details.popularity,
        Media::Series(s) => s.details.popularity,
        _ => None,
    }
}

fn get_bitrate(media: &Media) -> Option<u64> {
    match media {
        Media::Movie(m) => m
            .file
            .media_file_metadata
            .as_ref()
            .and_then(|meta| meta.bitrate),
        Media::Episode(e) => e
            .file
            .media_file_metadata
            .as_ref()
            .and_then(|meta| meta.bitrate),
        _ => None,
    }
}

fn get_resolution(media: &Media) -> Option<u32> {
    match media {
        Media::Movie(m) => m
            .file
            .media_file_metadata
            .as_ref()
            .and_then(|meta| meta.height),
        Media::Episode(e) => e
            .file
            .media_file_metadata
            .as_ref()
            .and_then(|meta| meta.height),
        _ => None,
    }
}

fn parental_key(label: Option<&str>, order: SortOrder) -> (u8, usize) {
    use crate::api::types::filters::PARENTAL_RATINGS;
    let label = label.unwrap_or_default().trim();
    if let Some(rank) = PARENTAL_RATINGS
        .iter()
        .position(|s| s.eq_ignore_ascii_case(label))
    {
        return (
            0,
            match order {
                SortOrder::Ascending => rank,
                SortOrder::Descending => PARENTAL_RATINGS.len() - rank,
            },
        );
    }
    if ["", "NR", "NOT RATED", "UNRATED"]
        .iter()
        .any(|s| s.eq_ignore_ascii_case(label))
    {
        (2, 0)
    } else {
        (1, 0)
    }
}

pub(crate) fn compare_parental_ratings(
    a: &Media,
    b: &Media,
    order: SortOrder,
) -> Ordering {
    let key = |media: &Media| {
        parental_key(
            match media {
                Media::Movie(m) => m.details.content_rating.as_deref(),
                Media::Series(s) => s.details.content_rating.as_deref(),
                _ => None,
            },
            order,
        )
    };
    key(a).cmp(&key(b))
}

/// Reverse known values only: missing metadata stays last in either direction.
pub(crate) fn compare_optional_ordered<T: PartialOrd>(
    a: Option<T>,
    b: Option<T>,
    order: SortOrder,
) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => {
            let ordering = a.partial_cmp(&b).unwrap_or(Ordering::Equal);
            if order == SortOrder::Descending {
                ordering.reverse()
            } else {
                ordering
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_metadata_stays_last_when_reversing_sort() {
        for (order, expected) in [
            (
                SortOrder::Ascending,
                vec![Some(720), Some(1080), Some(2160), None],
            ),
            (
                SortOrder::Descending,
                vec![Some(2160), Some(1080), Some(720), None],
            ),
        ] {
            let mut values = vec![Some(1080), None, Some(2160), Some(720)];
            values.sort_by(|a, b| compare_optional_ordered(*a, *b, order));
            assert_eq!(values, expected);
        }
    }

    #[test]
    fn parental_order_reverses_known_classifications_only() {
        let mut ratings = [
            None,
            Some("TV-MA"),
            Some("12A"),
            Some("NC-17"),
            Some(" pg "),
            Some("TV-14"),
        ];
        ratings.sort_by_key(|label| parental_key(*label, SortOrder::Ascending));
        assert_eq!(
            ratings,
            [
                Some(" pg "),
                Some("TV-14"),
                Some("TV-MA"),
                Some("NC-17"),
                Some("12A"),
                None
            ]
        );
        ratings
            .sort_by_key(|label| parental_key(*label, SortOrder::Descending));
        assert_eq!(
            ratings,
            [
                Some("NC-17"),
                Some("TV-MA"),
                Some("TV-14"),
                Some(" pg "),
                Some("12A"),
                None
            ]
        );
        assert_eq!(
            parental_key(Some("NR"), SortOrder::Ascending),
            parental_key(None, SortOrder::Ascending)
        );
    }
}
