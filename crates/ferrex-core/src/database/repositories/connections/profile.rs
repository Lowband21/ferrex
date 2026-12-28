use super::{Profile, Result};
use crate::infra::media::providers::{
    TmdbApiProvider, tmdb_api_provider::PersonDetails,
};
use chrono::{NaiveDate, Utc};
use sqlx::PgPool;

pub(super) async fn fill(
    pool: &PgPool,
    profile: &mut Profile,
    metadata: Option<&TmdbApiProvider>,
) -> Result<()> {
    let local = sqlx::query_file_as!(
        PersonDetails,
        "src/database/repositories/connections/profile.sql",
        profile.id
    )
    .fetch_optional(pool)
    .await?
    .unwrap_or_default();

    let full = profile.about.is_none();
    let fetch = full
        && [&local.biography, &local.birthday, &local.place_of_birth]
            .iter()
            .any(|value| value.as_deref().is_none_or(|v| v.trim().is_empty()));
    let metadata = match metadata {
        Some(provider) => provider.person_details(profile.id, fetch).await,
        None => None,
    };
    let local_or_provider = |field: fn(&PersonDetails) -> &Option<String>,
                             max: usize| {
        std::iter::once(&local)
            .chain(metadata.as_deref())
            .filter_map(|row| field(row).as_deref())
            .map(str::trim)
            .find(|s| !s.is_empty())
            .map(|s| {
                s.chars()
                    .filter(|c| !c.is_control() || *c == '\n')
                    .take(max)
                    .collect::<String>()
            })
    };
    profile.department = local_or_provider(|p| &p.known_for_department, 128);
    profile.birthplace = local_or_provider(|p| &p.place_of_birth, 320);
    if full {
        profile.biography = local_or_provider(|p| &p.biography, 16_384);
    }
    dates(
        profile,
        local_or_provider(|p| &p.birthday, 32).as_deref(),
        local_or_provider(|p| &p.deathday, 32).as_deref(),
        Utc::now().date_naive(),
    );
    Ok(())
}

fn dates(
    profile: &mut Profile,
    born: Option<&str>,
    died: Option<&str>,
    today: NaiveDate,
) {
    let parse = |s: &str| {
        NaiveDate::parse_from_str(s, "%Y-%m-%d")
            .ok()
            .filter(|date| *date <= today)
    };
    let birth = born.and_then(parse);
    let death = died
        .and_then(parse)
        .filter(|d| birth.is_none_or(|b| b <= *d));
    let display = |date: NaiveDate| date.format("%B %-d, %Y").to_string();
    profile.born = birth.map(display);
    profile.died = death.map(display);
    // An invalid date of death cannot justify displaying a present-day age.
    let end = if died.is_none() { Some(today) } else { death };
    profile.age = birth
        .zip(end)
        .and_then(|(from, to)| to.years_since(from))
        .filter(|years| *years <= 125);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn age_uses_completed_years_and_stops_at_death() {
        let mut person = Profile::default();
        let today = NaiveDate::from_ymd_opt(2026, 7, 21).unwrap();
        dates(&mut person, Some("1981-07-22"), None, today);
        assert_eq!(person.age, Some(44));
        dates(&mut person, Some("1981-07-21"), None, today);
        assert_eq!(person.age, Some(45));
        dates(&mut person, Some("1981-07-22"), Some("2020-07-21"), today);
        assert_eq!(person.age, Some(38));
        assert_eq!(person.died.as_deref(), Some("July 21, 2020"));
        dates(&mut person, Some("2000-02-29"), Some("2024-02-29"), today);
        assert_eq!(person.age, Some(24));
        for (start, end) in [
            (Some("2028-01-01"), None),
            (Some("1976"), None),
            (None, Some("2020-01-02")),
            (Some("1993-02-01"), Some("unknown")),
            (Some("1992-01-01"), Some("1980-01-01")),
            (Some("1875-01-01"), None),
        ] {
            dates(&mut person, start, end, today);
            assert_eq!(person.age, None);
        }
    }
}
