//! Compare release summaries locally before spending the detail request
//! budget. A skipped, duplicate or truncated result cannot make an edition
//! unique. Only a full response can supply track IDs or influence a match.
use super::*;

// One search request, even for a release with many pressings.
pub(super) const PAGE: usize = 25;

fn track_count(row: &Value) -> Option<usize> {
    let total = usize::try_from(row["track-count"].as_u64()?).ok()?;
    let media = row["media"].as_array()?;
    let described = media.iter().try_fold(0usize, |sum, disc| {
        let on_disc = usize::try_from(disc["track-count"].as_u64()?).ok()?;
        sum.checked_add(on_disc)
    })?;
    // A partial or inconsistent summary carries no negative evidence.
    (total != 0 && total == described).then_some(total)
}

pub(super) fn choose(
    result: &Value,
    title: &str,
    local: usize,
) -> Reply<(Vec<Uuid>, bool)> {
    let broken = || Failure::Failed(Status::Parse, Some(200), None);
    let rows = result["releases"].as_array().ok_or_else(broken)?;
    let reported = result["count"].as_u64().ok_or_else(broken)?;
    let mut choices = Vec::new();
    for row in rows.iter().take(PAGE) {
        let id = uuid(&row["id"])
            .filter(|id| !id.is_nil())
            .ok_or_else(broken)?;
        let count = track_count(row);
        let other = count.is_some_and(|n| n != local);
        let title_matches = row["title"]
            .as_str()
            .is_some_and(|value| compare::same(value, title));
        let rank = (
            other,
            count.is_none(),
            !title_matches,
            count.map_or(0, |n| n.abs_diff(local)),
        );
        choices.push((rank, id));
    }
    // Preserve provider order for ties. If no edition looks possible,
    // retain the closest one so Review can explain the discrepancy.
    choices.sort_by_key(|(rank, _)| *rank);
    let mut ids = Vec::new();
    for ((other, ..), id) in choices {
        if ids.len() == LIMIT || (other && !ids.is_empty()) {
            break;
        }
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let complete = reported == ids.len() as u64
        && rows.len() == ids.len()
        && result["offset"].as_u64() == Some(0);
    Ok((ids, complete))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn musicbrainz_prefers_the_right_track_count_but_keeps_search_ambiguity() {
        let edition = |index: u128, tracks: u64| {
            json!({"id":Uuid::from_u128(index),
            "title":"Lakes","track-count":tracks,"media":[{"track-count":tracks}]})
        };
        let mut rows = (1..=8).map(|i| edition(i, 12)).collect::<Vec<_>>();
        rows.push(edition(9, 9));
        let result = |rows: &[Value]| json!({"count":rows.len(),"offset":0,"releases":rows});
        assert_eq!(
            choose(&result(&rows), "Lakes", 9),
            Ok((vec![Uuid::from_u128(9)], false))
        );
        let (ids, complete) = choose(&result(&rows), "Lakes", 12).unwrap();
        assert_eq!(ids.len(), LIMIT);
        assert!(!complete);
        let mut extra = edition(10, 10);
        extra["media"][0]["track-count"] = json!(7);
        rows.push(extra);
        assert_eq!(
            choose(&result(&rows), "Lakes", 9),
            Ok((vec![Uuid::from_u128(9), Uuid::from_u128(10)], false))
        );
        assert_eq!(
            choose(&result(&rows[..8]), "Lakes", 9),
            Ok((vec![Uuid::from_u128(1)], false))
        );
        let first = edition(12, 9);
        assert_eq!(
            choose(&result(&[first.clone()]), "Lakes", 9),
            Ok((vec![Uuid::from_u128(12)], true))
        );
        assert_eq!(
            choose(&result(&[first.clone(), first]), "Lakes", 9),
            Ok((vec![Uuid::from_u128(12)], false))
        );
    }
}
