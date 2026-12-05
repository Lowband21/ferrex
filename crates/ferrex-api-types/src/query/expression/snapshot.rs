use super::*;
use serde_json::Value;
fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}
fn text(v: &Value) -> Option<QueryValue> {
    v.as_str()
        .filter(|v| !v.trim().is_empty())
        .map(|v| QueryValue::Text(v.into()))
}
fn integer(v: &Value) -> Option<QueryValue> {
    v.as_i64().map(QueryValue::Integer)
}
fn number(v: &Value) -> Option<QueryValue> {
    v.as_f64().filter(|v| v.is_finite()).map(QueryValue::Number)
}
fn date_value(v: &Value) -> Option<QueryValue> {
    v.as_str()
        .filter(|v| date(v))
        .map(|v| QueryValue::Date(v.into()))
}
/// Project a server-persisted EnhancedMovieDetails/EnhancedSeriesDetails/
/// EpisodeDetails snapshot. Never accepts model-authored evidence as metadata.
/// Scalars with no value remain unknown even when the fetch succeeded.
pub fn metadata_from_snapshot(
    kind: &str,
    payload: &Value,
) -> Result<QueryMetadata, QueryValidationError> {
    let scope = match kind {
        "movie" => CreditScope::Movie,
        "series" => CreditScope::SeriesAggregate,
        "episode" => CreditScope::Episode,
        _ => return Err(invalid("Unsupported snapshot kind")),
    };
    if !payload.is_object() {
        return Err(invalid("Metadata snapshot must be an object"));
    }
    let mut m = QueryMetadata::default();
    m.known(QueryField::MediaKind, vec![QueryValue::Text(kind.into())]);
    let now = chrono::Utc::now().timestamp();
    let coverage: BTreeSet<_> = list(payload, "metadata_coverage")
        .iter()
        .filter(|c| {
            c["fetched_at"].as_i64().is_some_and(|fetched| {
                fetched <= now && fetched >= now - 30 * 24 * 60 * 60
            })
        })
        .filter_map(|c| Some((c["field"].as_str()?, c["scope"].as_str()?)))
        .collect();
    let scope_name = match scope {
        CreditScope::Movie => "movie",
        CreditScope::SeriesAggregate => "series_aggregate",
        _ => "episode",
    };
    let covered = |field: &str| coverage.contains(&(field, kind));
    // Base endpoint fields may be labelled with the work's scope; accepting an
    // observed scalar proves its exact value, but never fills absent data.
    let mut scalar =
        |field,
         key: &str,
         coverage_field: &str,
         convert: fn(&Value) -> Option<QueryValue>| {
            if let Some(value) = convert(&payload[key]) {
                m.fields.insert(
                    field,
                    KnownValues {
                        values: vec![value],
                        complete: covered(coverage_field),
                    },
                );
            }
        };
    scalar(
        QueryField::Title,
        if kind == "movie" { "title" } else { "name" },
        "title",
        text,
    );
    scalar(QueryField::Description, "overview", "overview", text);
    scalar(
        QueryField::ReleaseDate,
        "release_date",
        "release_date",
        date_value,
    );
    scalar(
        QueryField::FirstAirDate,
        "first_air_date",
        "series_dates",
        date_value,
    );
    scalar(
        QueryField::LastAirDate,
        "last_air_date",
        "series_dates",
        date_value,
    );
    scalar(QueryField::RuntimeMinutes, "runtime", "runtime", integer);
    scalar(QueryField::Rating, "vote_average", "ratings", number);
    scalar(
        QueryField::OriginalLanguage,
        "original_language",
        "original_language",
        text,
    );
    scalar(QueryField::SeriesStatus, "status", "status", text);
    scalar(
        QueryField::InProduction,
        "in_production",
        "in_production",
        |v| v.as_bool().map(QueryValue::Boolean),
    );
    if kind == "episode" {
        if let Some(v) = date_value(&payload["air_date"]) {
            m.fields.insert(
                QueryField::FirstAirDate,
                KnownValues {
                    values: vec![v],
                    complete: covered("episode_dates"),
                },
            );
        }
    }
    let date_field = if kind == "movie" {
        QueryField::ReleaseDate
    } else {
        QueryField::FirstAirDate
    };
    if let Some(KnownValues { values, complete }) = m.fields.get(&date_field) {
        if let Some(QueryValue::Date(value)) = values.first() {
            if let Ok(year) = value[..4].parse() {
                m.fields.insert(
                    QueryField::ReleaseYear,
                    KnownValues {
                        values: vec![QueryValue::Integer(year)],
                        complete: *complete,
                    },
                );
            }
        }
    }
    for (field, key, member, coverage_field, convert) in [
        (
            QueryField::Genre,
            "genres",
            "name",
            "genres",
            text as fn(&Value) -> Option<QueryValue>,
        ),
        (
            QueryField::ProductionCompanyId,
            "production_companies",
            "id",
            "companies",
            integer,
        ),
        (QueryField::KeywordId, "keywords", "id", "keywords", integer),
        (QueryField::Keyword, "keywords", "name", "keywords", text),
        (QueryField::NetworkId, "networks", "id", "networks", integer),
        (
            QueryField::SpokenLanguage,
            "spoken_languages",
            "iso_639_1",
            "languages",
            text,
        ),
        (
            QueryField::ProductionCountry,
            "production_countries",
            "iso_3166_1",
            "countries",
            text,
        ),
    ] {
        let entries = list(payload, key);
        let values: Vec<_> =
            entries.iter().filter_map(|v| convert(&v[member])).collect();
        let complete = covered(coverage_field) && entries.len() == values.len();
        m.fields.insert(field, KnownValues { values, complete });
    }
    let origin = list(payload, "origin_countries");
    let values: Vec<_> = origin.iter().filter_map(text).collect();
    let complete = covered("origin_countries") && values.len() == origin.len();
    m.fields
        .insert(QueryField::OriginCountry, KnownValues { values, complete });
    if kind == "series" {
        let entries = list(payload, "episode_run_time");
        let values: Vec<_> = entries.iter().filter_map(integer).collect();
        let complete = covered("episode_run_time")
            && !values.is_empty()
            && values.len() == entries.len();
        m.fields.insert(
            QueryField::RuntimeMinutes,
            KnownValues { values, complete },
        );
    }
    let collection = integer(&payload["collection"]["id"]);
    m.fields.insert(
        QueryField::CollectionId,
        KnownValues {
            values: collection.into_iter().collect(),
            complete: covered("collection"),
        },
    );
    // Country-prefixed and plain certification tokens are both searchable;
    // scope is retained in facts through the country-prefixed value.
    let mut certifications = vec![];
    if let Some(v) = text(&payload["content_rating"]) {
        certifications.push(v);
    }
    for c in list(payload, "content_ratings") {
        if let Some(v) = c["rating"].as_str().filter(|v| !v.trim().is_empty()) {
            certifications.push(QueryValue::Text(v.into()));
            if let Some(country) = c["iso_3166_1"].as_str() {
                certifications.push(QueryValue::Text(format!("{country}:{v}")));
            }
        }
    }
    for country in list(payload, "release_dates") {
        for entry in list(country, "release_dates") {
            if let Some(v) = entry["certification"]
                .as_str()
                .filter(|v| !v.trim().is_empty())
            {
                certifications.push(QueryValue::Text(v.into()));
                if let Some(country) = country["iso_3166_1"].as_str() {
                    certifications
                        .push(QueryValue::Text(format!("{country}:{v}")));
                }
            }
        }
    }
    m.fields.insert(
        QueryField::Certification,
        KnownValues {
            values: certifications,
            complete: covered("certification") || covered("content_ratings"),
        },
    );
    for (key, kind, scope) in [
        ("cast", CreditKind::Cast, scope),
        ("crew", CreditKind::Crew, scope),
        ("guest_stars", CreditKind::Cast, CreditScope::GuestStar),
    ] {
        let rows = list(payload, key);
        let mut complete = if scope == CreditScope::GuestStar {
            coverage.contains(&("guest_stars", "episode_guest"))
        } else {
            coverage.contains(&(key, scope_name))
        };
        for row in rows {
            let Some(person_id) = row["id"].as_i64().filter(|id| *id > 0)
            else {
                complete = false;
                continue;
            };
            let string = |key: &str| row[key].as_str().map(str::to_owned);
            let job = string("job");
            let department = string("department");
            if kind == CreditKind::Crew
                && (job.is_none() || department.is_none())
            {
                complete = false;
            }
            m.credits.push(QueryCredit {
                person_id,
                order: row["order"].as_u64().and_then(|v| v.try_into().ok()),
                episode_count: row["episode_count"]
                    .as_u64()
                    .and_then(|v| v.try_into().ok()),
                total_episode_count: row["total_episode_count"]
                    .as_u64()
                    .and_then(|v| v.try_into().ok()),
                name: string("name")
                    .unwrap_or_else(|| format!("TMDB person {person_id}")),
                kind,
                job,
                department,
                character: string("character"),
                scope,
                credit_id: string("credit_id"),
                episode_id: None,
            });
        }
        if complete {
            m.complete_credit_scopes
                .insert(CreditCoverage { kind, scope });
        }
    }
    Ok(m)
}
/// Add verified episode witnesses to their series without claiming that local
/// episodes exhaust the series' original broadcast run.
pub fn append_episode_credits(
    series: &mut QueryMetadata,
    episode_id: uuid::Uuid,
    episode: &QueryMetadata,
) {
    series
        .credits
        .extend(episode.credits.iter().cloned().map(|mut c| {
            c.episode_id = Some(episode_id);
            c
        }));
}
