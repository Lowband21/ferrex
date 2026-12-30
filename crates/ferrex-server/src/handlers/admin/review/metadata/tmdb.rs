//! Reviewer-directed metadata. Only a title, provider identifier and verified
//! numeric coordinates leave the server. No automatic filename upload.
use super::*;
use ferrex_core::{
    domain::scan::actors::provider::{
        choice::{Catalog, Found},
        evidence::{Subject, Title},
    },
    infra::media::providers::{
        TmdbApiProvider, tmdb_api_provider::CatalogEpisode,
    },
};
use std::collections::{BTreeSet, HashSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Profile {
    #[serde(default)]
    libraries: Vec<Uuid>,
}

impl Profile {
    pub(super) fn enabled(&self, library: Uuid) -> bool {
        self.libraries.len() <= 128 && self.libraries.contains(&library)
    }
}

fn text(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()
        && name.len() <= 256
        && !name.chars().any(char::is_control))
    .then(|| name.to_owned())
}

pub(super) fn normalized(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// A numeric title is still a title. IDs always carry their namespace so
/// the same number cannot resolve to a movie instead of a show.
#[derive(Debug, PartialEq)]
enum Query<'a> {
    Id(u64),
    Name(&'a str, Option<u16>),
}

fn parse(query: &str, film: bool) -> Option<Query<'_>> {
    let query = query.trim();
    text(query)?;
    if let Some((kind @ ("movie" | "tv"), id)) = query.split_once('/') {
        if kind != (if film { "movie" } else { "tv" })
            || !id.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        return id
            .parse()
            .ok()
            .filter(|v| *v > 0 && *v <= i32::MAX as u64)
            .map(Query::Id);
    }
    // Some real titles begin with punctuation or contain slashes. Reserve
    // movie/ and tv/ for typed identifiers, while still rejecting file paths,
    // URLs and common pasted filenames before any provider call.
    if query.contains('\\')
        || query.contains(":/")
        || query.starts_with('/')
        || query
            .split('/')
            .any(|s| matches!(s.trim(), "." | ".." | "~"))
        || query.rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "mkv"
                    | "mov"
                    | "avi"
                    | "mp4"
                    | "m4v"
                    | "webm"
                    | "ts"
                    | "m2ts"
                    | "nfo"
                    | "srt"
                    | "ass"
                    | "json"
            )
        })
    {
        return None;
    }
    if let Some((title, year)) =
        query.strip_suffix(')').and_then(|v| v.rsplit_once(" ("))
        && year.len() == 4
        && let Ok(value @ 1800..=2199) = year.parse::<u16>()
    {
        text(title)?;
        return Some(Query::Name(title.trim(), Some(value)));
    }
    Some(Query::Name(query, None))
}

pub(super) fn exact(
    found: Found,
    name: &str,
    year: Option<u16>,
) -> Option<u64> {
    found.unique_title(name, year)
}

type Lookup<T> = std::result::Result<T, TmdbIssue>;

pub(super) fn failure(
    error: ferrex_core::infra::media::providers::ProviderError,
) -> TmdbIssue {
    use ferrex_core::infra::media::providers::ProviderError;
    match error {
        ProviderError::InvalidApiKey => TmdbIssue::Credentials,
        ProviderError::RateLimited => TmdbIssue::Throttled,
        ProviderError::NotFound => TmdbIssue::NotFound,
        _ => TmdbIssue::Unavailable,
    }
}

/// Never use a release name as a remote search by default. The operator
/// types a title. A second explicit request can list orders for a TV ID.
pub(super) async fn choices(
    provider: &TmdbApiProvider,
    items: &[ReviewInput],
    query: &str,
) -> Lookup<Vec<TmdbChoice>> {
    let seed = items
        .first()
        .and_then(|item| item.release.as_ref())
        .ok_or(TmdbIssue::Selection)?;
    let film = seed.episode.is_none();
    if items.len() > 100
        || (film && items.len() != 1)
        || items.iter().any(|item| {
            item.family != LibraryFamily::MixedVideo
                || item.release.as_ref().is_none_or(|tags| {
                    tags.episode.is_none() != film
                        || tags.series_key != seed.series_key
                        || !film
                            && tags.series.as_deref().map(normalized)
                                != seed.series.as_deref().map(normalized)
                })
        })
    {
        return Err(TmdbIssue::Selection);
    }
    let mut seen = HashSet::new();
    match parse(query, film).ok_or(TmdbIssue::Query)? {
        Query::Id(id) if !film => {
            let orders = provider.review_orders(id).await.map_err(failure)?;
            Ok(orders
                .into_iter()
                .filter_map(|(group, label, count)| {
                    if group.len() != 24
                        || !group.bytes().all(|b| b.is_ascii_hexdigit())
                        || !seen.insert(group.clone())
                    {
                        return None;
                    }
                    let mut label = text(&label)?;
                    if let Some(n) = count {
                        label.push_str(&format!(" · {n} episodes"));
                    }
                    Some(TmdbChoice {
                        label,
                        query: format!("tv/{id}"),
                        group: Some(group),
                    })
                })
                .take(20)
                .collect())
        }
        Query::Id(_) => Err(TmdbIssue::Selection),
        Query::Name(name, year) => {
            let subject = if film { Subject::Film } else { Subject::Series };
            let found = provider
                .search(subject, name, year, None)
                .await
                .map_err(failure)?;
            Ok(found
                .titles
                .into_iter()
                .filter_map(|title| {
                    if title.tmdb_id == 0
                        || title.tmdb_id > i32::MAX as u64
                        || year.is_some_and(|y| title.year != Some(y))
                    {
                        return None;
                    }
                    let mut label = text(&title.name)
                        .or_else(|| text(&title.original_name))?;
                    if let Some(y) = title.year {
                        label.push_str(&format!(" ({y})"));
                    }
                    let query = format!(
                        "{}/{}",
                        if film { "movie" } else { "tv" },
                        title.tmdb_id
                    );
                    if !seen.insert(query.clone()) {
                        return None;
                    }
                    if let Some(original) = text(&title.original_name)
                        && normalized(&original) != normalized(&title.name)
                        && !title.name.trim().is_empty()
                    {
                        label.push_str(&format!(" · {original}"));
                    }
                    label.push_str(&format!(" · {query}"));
                    Some(TmdbChoice {
                        label,
                        query,
                        group: None,
                    })
                })
                .take(20)
                .collect())
        }
    }
}

fn address(tags: &AnimeTags, grouped: bool) -> Option<(u16, u16)> {
    let n = tags.episode.as_deref()?;
    if !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let episode = n.parse::<u16>().ok().filter(|n| *n > 0)?;
    // A bare absolute number carries a synthetic season 1 in the local
    // presentation. It does not prove a season 1 address at the provider.
    if !grouped
        && tags.season == Some(1)
        && tags.absolute.as_deref().and_then(|a| a.parse::<u16>().ok())
            == Some(episode)
    {
        return None;
    }
    Some((tags.season?, episode))
}

pub(super) fn correction(
    tags: &AnimeTags,
    title: &Title,
    entry: Option<&CatalogEpisode>,
) -> Option<LocalCorrection> {
    let name = text(&title.name)?;
    let alias = text(&title.original_name).filter(|alias| alias != &name);
    let id = title.tmdb_id;
    if id == 0 {
        return None;
    }
    let mut fields = LocalCorrection {
        alias,
        ..Default::default()
    };
    use ferrex_core::api::types::catalog::ReleaseMatch;
    let matched = if let Some(episode) = entry {
        if episode.id == 0
            || episode.episode_number == 0
            || tags.episode.is_none()
        {
            return None;
        }
        let series = format!("tmdb:{id}");
        if tags.series_key.as_deref().is_some_and(|key| key != series) {
            return None;
        }
        fields.collection = Some(name);
        fields.series_key = Some(series);
        fields.title = text(&episode.name);
        fields.released = episode.air_date;
        fields.volume = Some(episode.season_number);
        fields.number = Some(episode.episode_number.to_string());
        ReleaseMatch::TmdbEpisode {
            series: id,
            id: episode.id,
            season: episode.season_number,
            number: episode.episode_number,
        }
    } else {
        if tags.episode.is_some() || tags.series_key.is_some() {
            return None;
        }
        fields.title = Some(name);
        ReleaseMatch::TmdbMovie { id }
    };
    // Preserve existing cut equivalence, external matches and hand-assigned
    // keys. Remapping an identified episode is a separate correction.
    if tags
        .episode_key
        .as_deref()
        .is_some_and(|old| old != matched.reference())
        || tags.catalog_match.is_some_and(|prior| prior != matched)
    {
        return None;
    }
    fields.catalog_match = Some(matched);
    fields.valid(LibraryFamily::MixedVideo).then_some(fields)
}

#[cfg(test)]
async fn lookup(
    provider: &TmdbApiProvider,
    items: &[ReviewInput],
    query: &str,
    group: Option<&str>,
) -> Lookup<Vec<SuggestedCorrection>> {
    lookup_with_art(provider, items, query, group, None).await
}

pub(super) async fn lookup_with_art(
    provider: &TmdbApiProvider,
    items: &[ReviewInput],
    query: &str,
    group: Option<&str>,
    pictures: Option<(&images::Pictures, LibraryId)>,
) -> Lookup<Vec<SuggestedCorrection>> {
    let seed = items
        .first()
        .and_then(|item| item.release.as_ref())
        .ok_or(TmdbIssue::Selection)?;
    let film = seed.episode.is_none();
    let subject = if film { Subject::Film } else { Subject::Series };
    if items.len() > 100 || (film && (items.len() != 1 || group.is_some())) {
        return Err(TmdbIssue::Selection);
    }
    if group.is_some_and(|id| {
        id.len() != 24 || !id.bytes().all(|b| b.is_ascii_hexdigit())
    }) {
        return Err(TmdbIssue::Selection);
    }
    let mut seasons = BTreeSet::new();
    let mut positions = HashSet::new();
    let mut batch = vec![];
    for item in items {
        if item.family != LibraryFamily::MixedVideo {
            return Err(TmdbIssue::Selection);
        }
        let tags = item.release.as_ref().ok_or(TmdbIssue::Selection)?;
        if tags.episode.is_none() != film
            || tags.series_key != seed.series_key
            || (!film
                && normalized(
                    tags.series.as_deref().ok_or(TmdbIssue::Selection)?,
                ) != normalized(
                    seed.series.as_deref().ok_or(TmdbIssue::Selection)?,
                ))
        {
            return Err(TmdbIssue::Selection);
        }
        let location = if film {
            None
        } else {
            let Some(position) = address(tags, group.is_some()) else {
                continue;
            };
            // Several cuts at the same position need individual review.
            if !positions.insert(position) {
                return Err(TmdbIssue::Selection);
            }
            seasons.insert(position.0);
            Some(position)
        };
        batch.push((item, tags, location));
    }
    if batch.is_empty() {
        return Err(TmdbIssue::Order);
    }
    if seasons.len() > 4 {
        return Err(TmdbIssue::Selection);
    }
    let id = match parse(query, film).ok_or(TmdbIssue::Query)? {
        Query::Id(id) => id,
        Query::Name(name, year) => {
            let found = provider
                .search(subject, name, year, None)
                .await
                .map_err(failure)?;
            exact(found, name, year).ok_or(TmdbIssue::Title)?
        }
    };
    let (about, film_overview, description) =
        provider.review_video(subject, id).await.map_err(failure)?;
    let title = about.title;
    if title.tmdb_id != id {
        return Err(TmdbIssue::Identity);
    }
    let mut aired = HashMap::new();
    let alternate = if let Some(group) = group {
        Some(
            provider
                .get_alternate_episode_index(id, group)
                .await
                .map_err(failure)?,
        )
    } else {
        for season in seasons {
            for ep in
                provider.review_season(id, season).await.map_err(failure)?
            {
                if aired.insert((season, ep.episode_number), ep).is_some() {
                    return Err(TmdbIssue::Identity);
                }
            }
        }
        None
    };
    let index = alternate.as_deref().unwrap_or(&aired);
    let mut matched = vec![];
    let mut targets = HashSet::new();
    for (item, tags, location) in batch {
        let episode = location.and_then(|p| index.get(&p));
        if !film && episode.is_none() {
            continue;
        }
        if let Some(mut fields) = correction(tags, &title, episode) {
            if !targets.insert(fields.catalog_match.map(|m| m.reference())) {
                return Err(TmdbIssue::Identity);
            }
            fields.catalog_details = Some(description.clone());
            if item.pinned {
                fields.title = None;
            }
            if tags.synopsis.is_none() {
                let synopsis = if film {
                    film_overview.as_deref()
                } else {
                    episode.and_then(|entry| entry.overview.as_deref())
                };
                fields.synopsis = synopsis.and_then(AnimeTags::synopsis_text);
            }
            matched.push(SuggestedCorrection {
                id: item.target.id,
                fields,
            });
        }
    }
    if matched.is_empty() {
        return Err(TmdbIssue::Identity);
    }
    if let Some((images, library)) = pictures {
        let pair = images.lookup(library, film, &title).await;
        for item in &mut matched {
            if let Some(data) = item.fields.catalog_details.as_mut() {
                pair.apply(data);
            }
        }
    }
    Ok(matched)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, http::Uri};
    use ferrex_core::infra::media::providers::tmdb_api_provider::MetadataChoice;
    use serde_json::json;
    use std::sync::{Arc, Mutex};
    const GROUP: &str = "0123456789abcdef01234567";

    #[tokio::test]
    async fn catalog_review_tmdb_errors_do_not_become_misses_or_repeat_calls() {
        use axum::http::StatusCode;
        let calls = Arc::new(Mutex::new(0));
        let seen = calls.clone();
        let routes = Router::new().fallback(move |uri: Uri| {
            *seen.lock().unwrap() += 1;
            async move {
                let code = match uri.path() {
                    "/tv/72" => StatusCode::TOO_MANY_REQUESTS,
                    "/tv/73" => StatusCode::UNAUTHORIZED,
                    "/tv/74" => StatusCode::NOT_FOUND,
                    _ => StatusCode::BAD_GATEWAY,
                };
                (code, Json(json!({"status_message":"REDACT-ME"})))
            }
        });
        let socket =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let provider = TmdbApiProvider::new();
        provider.ask_at(&format!("http://{}", socket.local_addr().unwrap()));
        provider.choose(MetadataChoice {
            api_key: Some("fixture-placeholder".into()),
            ..Default::default()
        });
        let listening =
            tokio::spawn(async move { axum::serve(socket, routes).await });
        for (query, issue) in [
            ("movie/73", TmdbIssue::Query),
            ("tv/72", TmdbIssue::Throttled),
            ("tv/74", TmdbIssue::NotFound),
            ("tv/75", TmdbIssue::Unavailable),
            ("tv/73", TmdbIssue::Credentials),
            ("tv/73", TmdbIssue::Credentials),
        ] {
            let outcome = lookup(&provider, &[local(1)], query, None).await;
            assert_eq!(outcome, Err(issue));
            assert!(!serde_json::to_string(&issue).unwrap().contains("REDACT"));
        }
        assert_eq!(*calls.lock().unwrap(), 4);
        listening.abort();
    }

    #[test]
    fn catalog_review_tmdb_requires_unambiguous_evidence() {
        assert_eq!(parse("1917", true), Some(Query::Name("1917", None)));
        assert_eq!(
            parse("Harbor (2017)", false),
            Some(Query::Name("Harbor", Some(2017)))
        );
        assert_eq!(parse("movie/88", true), Some(Query::Id(88)));
        for q in ["Summer/Winter", ".Signal//Echo", "22/7"] {
            assert_eq!(parse(q, false), Some(Query::Name(q, None)));
        }
        for q in [
            "movie/7",
            "tv/0",
            "/disk/a",
            r"C:\Share\Movie",
            "tv/9?alt",
            "tv/2/3",
            "https://example.com",
            "C:/Share/Title",
            "./hidden",
            "../series",
            "~/shows",
            "local/../shows",
            "Show/Title.MKV",
            "Show.nfo",
        ] {
            assert_eq!(parse(q, false), None);
        }
        let choices = |more| Found {
            more,
            titles: [(3, 2002), (4, 2006)]
                .map(|(id, year)| Title {
                    tmdb_id: id,
                    year: Some(year),
                    name: "Quiet harbor".into(),
                    ..Default::default()
                })
                .to_vec(),
        };
        assert_eq!(exact(choices(false), "quiet harbor", None), None);
        assert_eq!(
            exact(choices(false), "Quiet   Harbor", Some(2006)),
            Some(4)
        );
        assert_eq!(exact(choices(true), "Quiet Harbor", Some(2006)), None);
        let mut tags = AnimeTags {
            season: Some(1),
            ..Default::default()
        };
        for n in ["12.5", "12–13", "SP 1", "", "65536"] {
            tags.episode = Some(n.into());
            assert_eq!(address(&tags, true), None);
        }
        let film = Title {
            tmdb_id: 812,
            name: "Embers".into(),
            ..Default::default()
        };
        let matched = correction(&AnimeTags::default(), &film, None).unwrap();
        assert_eq!(
            matched.catalog_match.unwrap().reference(),
            "tmdb:movie:812"
        );
        assert!(matched.episode_key.is_none());
    }

    fn local(n: u16) -> ReviewInput {
        ReviewInput {
            target: ReviewVersion {
                id: Uuid::new_v4(),
                revision: 1,
            },
            family: LibraryFamily::MixedVideo,
            root: "/private".into(),
            relative: format!("personal-name-{n}.mkv"),
            bytes: 100,
            music: None,
            anime: None,
            release: Some(AnimeTags {
                episode: Some(n.to_string()),
                season: Some(2),
                series: Some("Harbor".into()),
                ..Default::default()
            }),
            duration_ms: 1_200_000,
            modified_ns: 0,
            file_key: None,
            pinned: false,
        }
    }

    #[tokio::test]
    async fn catalog_review_tmdb_groups_and_seasons_use_only_catalog_queries() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = calls.clone();
        let routes=Router::new().fallback(move |address:Uri|{
            let log=seen.clone();
            async move {
                log.lock().unwrap().push(address.to_string());
                let episodes=json!([
                    {"order":0,"id":801,"season_number":2,"episode_number":1,"name":"Dock","overview":"A  boat returns."},
                    {"order":1,"id":802,"season_number":2,"episode_number":2,"name":"Night"}
                ]);
                Json(match address.path(){
                    "/tv/91"=>json!({"id":91,"name":"Harbor","original_name":"Port"}),
                    "/tv/91/season/2"=>json!({"season_number":2,"episodes":episodes}),
                    "/search/tv"=>json!({"page":1,"total_results":2,"total_pages":1,"results":[
                        {"id":91,"name":"Harbor","original_name":"Port","first_air_date":"2022-01-01",
                          "poster_path":null,"adult":false,"overview":"","genre_ids":[],"origin_country":["JP"],
                          "original_language":"ja","popularity":1.0,"backdrop_path":null,"vote_average":1.0,"vote_count":1},
                        {"id":82,"name":"Harbor","original_name":"Roadstead","first_air_date":"1998-01-01",
                          "poster_path":null,"adult":false,"overview":"","genre_ids":[],"origin_country":["JP"],
                          "original_language":"ja","popularity":1.0,"backdrop_path":null,"vote_average":1.0,"vote_count":1}
                    ]}),
                    "/tv/91/episode_groups"=>json!({"results":[
                       {"id":GROUP,"name":"Disc order","episode_count":2},
                       {"id":GROUP,"name":"Duplicate"},
                       {"id":"wrong/group","name":"Invalid"}
                    ]}),
                    "/tv/episode_group/0123456789abcdef01234567"=>json!({
                        "id":GROUP,"groups":[{"order":0,"episodes":episodes}]
                    }),
                    "/movie/92"=>json!({"id":92,"title":"Moon","original_title":"Lune","overview":"A satellite."}),
                    _=>json!({})
                })
            }
        });
        let socket =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let provider = TmdbApiProvider::new();
        provider.ask_at(&format!("http://{}", socket.local_addr().unwrap()));
        provider.choose(MetadataChoice {
            api_key: Some("test-credential-for-local-fixtures".into()),
            ..Default::default()
        });
        let listening =
            tokio::spawn(async move { axum::serve(socket, routes).await });
        let mut inputs = [local(1), local(2)];
        let hits = lookup(&provider, &inputs, "tv/91", None).await.unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(calls.lock().unwrap().len(), 2);
        assert_eq!(hits[0].fields.title.as_deref(), Some("Dock"));
        assert_eq!(hits[0].fields.synopsis.as_deref(), Some("A boat returns."));
        assert!(hits[1].fields.synopsis.is_none());
        assert_eq!(
            hits[1].fields.catalog_match.unwrap().reference(),
            "tmdb:episode:802"
        );
        assert!(hits[1].fields.episode_key.is_none());
        for value in &mut inputs {
            let tags = value.release.as_mut().unwrap();
            tags.season = Some(1);
            tags.absolute = tags.episode.clone();
        }
        assert_eq!(
            lookup(&provider, &inputs, "tv/91", None).await,
            Err(TmdbIssue::Order)
        );
        assert_eq!(calls.lock().unwrap().len(), 2);
        let shows = choices(&provider, &inputs, "Harbor").await.unwrap();
        assert_eq!(shows.len(), 2);
        assert_eq!(shows[0].query, "tv/91");
        assert!(
            shows[0].label.contains("2022") && shows[1].label.contains("1998")
        );
        let orders =
            choices(&provider, &inputs, &shows[0].query).await.unwrap();
        assert_eq!(
            orders,
            vec![TmdbChoice {
                query: "tv/91".into(),
                group: Some(GROUP.into()),
                label: "Disc order · 2 episodes".into()
            }]
        );
        let mapped = lookup(&provider, &inputs, "tv/91", Some(GROUP))
            .await
            .unwrap();
        assert_eq!(mapped, hits);
        inputs[1].release.as_mut().unwrap().episode_key =
            Some("manual:other".into());
        assert_eq!(
            lookup(&provider, &inputs, "tv/91", Some(GROUP))
                .await
                .unwrap()
                .len(),
            1
        );
        inputs[0].release = Some(AnimeTags::default());
        assert_eq!(
            lookup(&provider, &inputs, "tv/91", None).await,
            Err(TmdbIssue::Selection)
        );
        let film = lookup(&provider, &inputs[..1], "movie/92", None)
            .await
            .unwrap();
        assert_eq!(film[0].fields.title.as_deref(), Some("Moon"));
        assert_eq!(film[0].fields.synopsis.as_deref(), Some("A satellite."));
        inputs[0].release.as_mut().unwrap().synopsis = Some("My edit".into());
        let local = lookup(&provider, &inputs[..1], "movie/92", None)
            .await
            .unwrap();
        assert!(local[0].fields.synopsis.is_none());
        listening.abort();
        let _ = listening.await;
        for uri in calls.lock().unwrap().iter() {
            assert!(!uri.contains("personal-name") && !uri.contains("private"));
        }
    }
}
