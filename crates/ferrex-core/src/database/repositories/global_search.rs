//! Search-specific retrieval: no candidate cap before eligibility or grouping.
use crate::{
    api::types::search::*,
    database::{
        repositories::{
            media_references::PostgresMediaReferencesRepository,
            query::PostgresQueryRepository,
        },
        repository_ports::media_references::MediaReferencesRepository,
    },
    domain::{
        content_access::AuthorizedCorpus,
        watch::{WatchResumePolicy, WatchStatusFilter},
    },
    error::{MediaError, Result},
    query::types::{MediaTypeFilter, SearchField},
};
use ferrex_model::{EpisodeID, Media, MediaID, MovieID, SeriesID};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

#[path = "global_search_ranking.rs"]
mod ranking;
use ranking::{MatchMemo, RankedMatch, SearchRank, TextMatch, normalize};

#[cfg(test)]
fn match_tier(query: &str, text: &str) -> Option<GlobalSearchMatchTier> {
    MatchMemo::new(query, true, true)
        .get(text)
        .map(|found| found.tier)
}

fn episode_lookup(text: &str) -> Option<(i16, i16, String)> {
    let re = regex::Regex::new(r"(?i)\bs(\d{1,3})\s*e(\d{1,3})\b").ok()?;
    let capture = re.captures(text)?;
    let season = capture[1].parse().ok()?;
    let episode = capture[2].parse().ok()?;
    let rest = re.replace(text, " ").to_string();
    Some((season, episode, normalize(&rest)))
}

#[derive(Serialize, Deserialize)]
struct SearchCursor {
    fingerprint: String,
    after: (SearchRank, String, String),
}

fn fingerprint(
    request: &GlobalSearchRequest,
    corpus: &AuthorizedCorpus,
) -> Result<String> {
    let mut stable = request.clone();
    stable.text = normalize(&stable.text);
    stable.cursor = None;
    stable.filters.library_ids.sort();
    stable.filters.genres =
        stable.filters.genres.iter().map(|g| normalize(g)).collect();
    stable.filters.genres.sort();
    stable.fields.sort_by_key(|field| format!("{field:?}"));
    let bytes = serde_json::to_vec(&(
        3u8, // Ranking revision: cursors cannot cross ordering changes.
        stable,
        corpus.account_id(),
        corpus.server_id(),
        corpus.policy_revision(),
        corpus.corpus_revision(),
        corpus.library_ids(),
    ))?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

struct SearchCandidate {
    id: MediaID,
    parent: MediaID,
    title: String,
    parent_title: Option<String>,
    matched: Option<RankedMatch>,
}
fn prefer_match(current: &mut Option<RankedMatch>, next: RankedMatch) {
    if current.as_ref().is_none_or(|old| {
        next.rank
            .cmp(&old.rank)
            .then_with(|| {
                normalize(&next.evidence.label)
                    .cmp(&normalize(&old.evidence.label))
                    .then_with(|| next.evidence.label.cmp(&old.evidence.label))
            })
            .is_lt()
    }) {
        *current = Some(next);
    }
}

struct PendingGroup {
    id: String,
    media_id: MediaID,
    title: String,
    matched: Option<RankedMatch>,
    episodes: Vec<(MediaID, String, RankedMatch)>,
}
fn sort_episodes(group: &mut PendingGroup) {
    group.episodes.sort_by_cached_key(|episode| {
        (
            episode.2.rank,
            normalize(&episode.1),
            episode.0.as_uuid().to_string(),
        )
    });
}

fn group_key(group: &PendingGroup) -> (SearchRank, String, String) {
    let rank = group
        .matched
        .iter()
        .map(|m| m.rank)
        .chain(group.episodes.iter().map(|e| e.2.rank))
        .min()
        .expect("a result group contains an independent match");
    (rank, normalize(&group.title), group.id.clone())
}

pub(super) fn card(media: Media) -> GlobalSearchCard {
    let (id, library_id, title, date, subtitle, poster_iid, poster_path) =
        match &media {
            Media::Movie(m) => (
                MediaID::Movie(m.id),
                m.library_id,
                m.title.to_string(),
                m.details.release_date.clone(),
                Some("Movie".into()),
                m.details.primary_poster_iid,
                m.details.poster_path.clone(),
            ),
            Media::Series(s) => (
                MediaID::Series(s.id),
                s.library_id,
                s.title.to_string(),
                s.details.first_air_date.clone(),
                Some("Series".into()),
                s.details.primary_poster_iid,
                s.details.poster_path.clone(),
            ),
            Media::Episode(e) => (
                MediaID::Episode(e.id),
                e.library_id,
                e.details.name.clone(),
                e.details.air_date.clone(),
                Some(format!(
                    "S{:02}E{:02}",
                    e.season_number.value(),
                    e.episode_number.value()
                )),
                e.details.primary_still_iid,
                e.details.still_path.clone(),
            ),
            Media::Season(_) => {
                unreachable!("seasons do not form global search results")
            }
        };
    GlobalSearchCard {
        id: crate::api::types::discovery::discovery_media_stable_id(&id),
        media_id: id,
        library_id,
        title,
        subtitle,
        year: date
            .as_deref()
            .and_then(crate::api::types::discovery::release_year_from_date),
        poster_iid,
        poster_path,
        media,
    }
}

impl PostgresQueryRepository {
    async fn matching_global_search_groups(
        &self,
        request: &GlobalSearchRequest,
        corpus: &AuthorizedCorpus,
    ) -> Result<Vec<PendingGroup>> {
        if request.text.chars().count() > 256 {
            return Err(MediaError::InvalidMedia(
                "Search text must be at most 256 characters".into(),
            ));
        }
        let requested: Vec<_> = request
            .filters
            .library_ids
            .iter()
            .copied()
            .map(ferrex_model::LibraryId)
            .collect();
        let libraries: Vec<Uuid> = corpus
            .intersect_libraries(&requested)
            .iter()
            .map(|id| id.0)
            .collect();
        if libraries.is_empty()
            || normalize(&request.text).is_empty()
            || matches!(
                request.filters.media_type,
                Some(MediaTypeFilter::Season)
            )
        {
            return Ok(Vec::new());
        }
        let fields = &request.fields;
        let includes = |field| {
            fields.is_empty()
                || fields.contains(&SearchField::All)
                || fields.contains(&field)
        };
        let include_title = includes(SearchField::Title);
        let include_cast = includes(SearchField::Cast);
        let include_crew = includes(SearchField::Crew);
        let include_overview = fields.contains(&SearchField::Overview);
        let include_genre = fields.contains(&SearchField::Genre);
        let lookup = episode_lookup(&request.text);
        let mut matcher = MatchMemo::new(&request.text, request.fuzzy, false);
        let mut title_matcher =
            MatchMemo::new(&request.text, request.fuzzy, true);
        let mut series_matcher = MatchMemo::new(
            lookup
                .as_ref()
                .map(|(_, _, text)| text.as_str())
                .unwrap_or_default(),
            request.fuzzy,
            true,
        );
        let year_min = request
            .filters
            .year_range
            .as_ref()
            .map(|r| i32::from(r.min));
        let year_max = request
            .filters
            .year_range
            .as_ref()
            .map(|r| i32::from(r.max));
        let rating_min = request
            .filters
            .rating_range
            .as_ref()
            .map(|r| r.min as f32 / 10.0);
        let rating_max = request
            .filters
            .rating_range
            .as_ref()
            .map(|r| r.max as f32 / 10.0);
        let resolution_min = request
            .filters
            .resolution_range
            .as_ref()
            .map(|r| i32::from(r.min));
        let resolution_max = request
            .filters
            .resolution_range
            .as_ref()
            .map(|r| i32::from(r.max));
        let kind = request.filters.media_type.map(|kind| match kind {
            MediaTypeFilter::Movie => "movie",
            MediaTypeFilter::Series => "series",
            MediaTypeFilter::Episode => "episode",
            MediaTypeFilter::Season => "season",
        });
        let mut tx = self.pool.begin().await?;
        sqlx::query!(
            "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY"
        )
        .execute(&mut *tx)
        .await?;
        // Exhaustive lightweight text retrieval makes all-token and word-typo
        // matching complete even for long titles. No coarse gate or candidate cap.
        let rows = sqlx::query!(r#"
            WITH visible AS (
                SELECT mr.id,mr.library_id,'movie'::text kind,NULL::uuid series_id,mr.title::text title,NULL::text series_title,NULL::smallint season_number,NULL::smallint episode_number,
                    CASE WHEN $10 THEN mm.overview END overview,EXTRACT(YEAR FROM mm.release_date)::int AS year,mm.vote_average AS rating,(mf.technical_metadata->>'height')::int resolution,
                    CASE WHEN $11 THEN ARRAY(SELECT name FROM movie_genres WHERE movie_id=mr.id) ELSE ARRAY[]::text[] END genres,
                    (cardinality($3::text[])=0 OR EXISTS(SELECT 1 FROM movie_genres WHERE movie_id=mr.id AND name=ANY($3))) genre_ok,
                    CASE WHEN $12 THEN NULLIF(mm.original_title,mr.title::text) END original_title
                FROM movie_references mr JOIN ferrex.browse_video_files mf ON mf.id=mr.file_id AND mf.library_id=mr.library_id LEFT JOIN movie_metadata mm ON mm.movie_id=mr.id AND mm.library_id=mr.library_id
                WHERE mr.library_id=ANY($1) AND mf.is_available AND mf.tombstoned_at IS NULL
                UNION ALL
                SELECT s.id,s.library_id,'series',NULL::uuid,s.title::text,NULL::text,NULL::smallint,NULL::smallint,
                    CASE WHEN $10 THEN sm.overview END,EXTRACT(YEAR FROM sm.first_air_date)::int,sm.vote_average,
                    CASE WHEN $8::int IS NOT NULL THEN (SELECT MAX((mf.technical_metadata->>'height')::int) FROM episode_references er JOIN ferrex.browse_video_files mf ON mf.id=er.file_id AND mf.library_id=s.library_id WHERE er.series_id=s.id AND mf.is_available AND mf.tombstoned_at IS NULL) END,
                    CASE WHEN $11 THEN ARRAY(SELECT name FROM series_genres WHERE series_id=s.id) ELSE ARRAY[]::text[] END,
                    (cardinality($3::text[])=0 OR EXISTS(SELECT 1 FROM series_genres WHERE series_id=s.id AND name=ANY($3))), CASE WHEN $12 THEN NULLIF(sm.original_name,s.title::text) END
                FROM series s LEFT JOIN series_metadata sm ON sm.series_id=s.id
                WHERE s.library_id=ANY($1) AND EXISTS(SELECT 1 FROM episode_references er JOIN media_files mf ON mf.id=er.file_id AND mf.library_id=s.library_id WHERE er.series_id=s.id AND mf.is_available AND mf.tombstoned_at IS NULL)
                UNION ALL
                SELECT er.id,s.library_id,'episode',s.id,COALESCE(em.name,''),s.title::text,er.season_number,er.episode_number,
                    CASE WHEN $10 THEN em.overview END,EXTRACT(YEAR FROM em.air_date)::int,em.vote_average,(mf.technical_metadata->>'height')::int,
                    CASE WHEN $11 THEN ARRAY(SELECT name FROM series_genres WHERE series_id=s.id) ELSE ARRAY[]::text[] END,
                    (cardinality($3::text[])=0 OR EXISTS(SELECT 1 FROM series_genres WHERE series_id=s.id AND name=ANY($3))), NULL::text
                FROM episode_references er JOIN series s ON s.id=er.series_id JOIN ferrex.browse_video_files mf ON mf.id=er.file_id AND mf.library_id=s.library_id LEFT JOIN episode_metadata em ON em.episode_id=er.id
                WHERE s.library_id=ANY($1) AND mf.is_available AND mf.tombstoned_at IS NULL
            )
            SELECT id AS "id!",kind AS "kind!",series_id,title AS "title!",series_title,season_number,episode_number,overview,genres AS "genres!",original_title
            FROM visible WHERE ($2::text IS NULL OR kind=$2) AND genre_ok AND ($4::int IS NULL OR year BETWEEN $4 AND $5) AND ($6::real IS NULL OR rating BETWEEN $6 AND $7) AND ($8::int IS NULL OR resolution BETWEEN $8 AND $9)
        "#,&libraries,kind,&request.filters.genres,year_min,year_max,rating_min,rating_max,resolution_min,resolution_max,include_overview,include_genre,include_title).fetch_all(&mut *tx).await?;
        // Fetch catalog aliases once, rather than a correlated subquery per work.
        // Batch/library joins exclude stale metadata and unauthorized libraries.
        let mut alternatives: HashMap<MediaID, Vec<String>> = HashMap::new();
        if include_title {
            let aliases = sqlx::query!(r#"
                SELECT a.movie_id AS "movie_id!",a.title::text AS "title!" FROM movie_alternative_titles a
                JOIN movie_references m ON m.id=a.movie_id AND m.library_id=a.library_id AND m.batch_id=a.batch_id
                WHERE m.library_id=ANY($1)
                UNION ALL
                SELECT movie_id,title FROM ferrex.profile_film_aliases WHERE library_id=ANY($1)
            "#, &libraries).fetch_all(&mut *tx).await?;
            for alias in aliases {
                alternatives
                    .entry(MediaID::Movie(MovieID(alias.movie_id)))
                    .or_default()
                    .push(alias.title);
            }
            for alias in sqlx::query!(
                r#"SELECT series_id AS "series_id!",title AS "title!" FROM ferrex.profile_series_aliases
                    WHERE library_id=ANY($1)"#, &libraries
            ).fetch_all(&mut *tx).await? {
                alternatives.entry(MediaID::Series(SeriesID(alias.series_id)))
                    .or_default().push(alias.title);
            }
        }
        let mut credit_matches = HashMap::new();
        if include_cast || include_crew {
            // Match each authorized credited person once, then traverse only
            // relationships for matching people. Per-work credit arrays are avoided.
            let people=sqlx::query!(r#"
                WITH credited AS (
                    SELECT c.person_id FROM movie_cast c JOIN movie_references m ON m.id=c.movie_id JOIN media_files f ON f.id=m.file_id AND f.library_id=m.library_id WHERE $2 AND m.library_id=ANY($1) AND f.is_available AND f.tombstoned_at IS NULL
                    UNION SELECT c.person_id FROM movie_crew c JOIN movie_references m ON m.id=c.movie_id JOIN media_files f ON f.id=m.file_id AND f.library_id=m.library_id WHERE $3 AND m.library_id=ANY($1) AND f.is_available AND f.tombstoned_at IS NULL
                    UNION SELECT c.person_id FROM series_cast c JOIN series s ON s.id=c.series_id WHERE $2 AND s.library_id=ANY($1) AND EXISTS(SELECT 1 FROM episode_references e JOIN media_files f ON f.id=e.file_id AND f.library_id=s.library_id WHERE e.series_id=s.id AND f.is_available AND f.tombstoned_at IS NULL)
                    UNION SELECT c.person_id FROM series_crew c JOIN series s ON s.id=c.series_id WHERE $3 AND s.library_id=ANY($1) AND EXISTS(SELECT 1 FROM episode_references e JOIN media_files f ON f.id=e.file_id AND f.library_id=s.library_id WHERE e.series_id=s.id AND f.is_available AND f.tombstoned_at IS NULL)
                    UNION SELECT c.person_id FROM episode_cast c JOIN episode_references e ON e.id=c.episode_id JOIN series s ON s.id=e.series_id JOIN media_files f ON f.id=e.file_id AND f.library_id=s.library_id WHERE $2 AND s.library_id=ANY($1) AND f.is_available AND f.tombstoned_at IS NULL
                    UNION SELECT c.person_id FROM episode_crew c JOIN episode_references e ON e.id=c.episode_id JOIN series s ON s.id=e.series_id JOIN media_files f ON f.id=e.file_id AND f.library_id=s.library_id WHERE $3 AND s.library_id=ANY($1) AND f.is_available AND f.tombstoned_at IS NULL
                ) SELECT p.id,p.name FROM persons p JOIN credited c ON c.person_id=p.id
            "#,&libraries,include_cast,include_crew).fetch_all(&mut *tx).await?;
            let mut matched_people = HashMap::new();
            for person in people {
                if let Some(found) = matcher.get(&person.name) {
                    matched_people.insert(person.id, (person.name, found));
                }
            }
            if !matched_people.is_empty() {
                let ids: Vec<_> = matched_people.keys().copied().collect();
                let links=sqlx::query!(r#"
                    SELECT c.movie_id AS "id!",'movie'::text AS "kind!",false AS "crew!",c.person_id AS "person_id!" FROM movie_cast c JOIN movie_references m ON m.id=c.movie_id WHERE $3 AND c.person_id=ANY($2) AND m.library_id=ANY($1)
                    UNION ALL SELECT c.movie_id,'movie',true,c.person_id FROM movie_crew c JOIN movie_references m ON m.id=c.movie_id WHERE $4 AND c.person_id=ANY($2) AND m.library_id=ANY($1)
                    UNION ALL SELECT c.series_id,'series',false,c.person_id FROM series_cast c JOIN series s ON s.id=c.series_id WHERE $3 AND c.person_id=ANY($2) AND s.library_id=ANY($1)
                    UNION ALL SELECT c.series_id,'series',true,c.person_id FROM series_crew c JOIN series s ON s.id=c.series_id WHERE $4 AND c.person_id=ANY($2) AND s.library_id=ANY($1)
                    UNION ALL SELECT c.episode_id,'episode',false,c.person_id FROM episode_cast c JOIN episode_references e ON e.id=c.episode_id JOIN series s ON s.id=e.series_id WHERE $3 AND c.person_id=ANY($2) AND s.library_id=ANY($1)
                    UNION ALL SELECT c.episode_id,'episode',true,c.person_id FROM episode_crew c JOIN episode_references e ON e.id=c.episode_id JOIN series s ON s.id=e.series_id WHERE $4 AND c.person_id=ANY($2) AND s.library_id=ANY($1)
                "#,&libraries,&ids,include_cast,include_crew).fetch_all(&mut *tx).await?;
                for link in links {
                    let id = match link.kind.as_str() {
                        "movie" => MediaID::Movie(MovieID(link.id)),
                        "series" => MediaID::Series(SeriesID(link.id)),
                        _ => MediaID::Episode(EpisodeID(link.id)),
                    };
                    {
                        let matched = credit_matches.entry(id).or_insert(None);
                        let (name, found) = &matched_people[&link.person_id];
                        prefer_match(
                            matched,
                            found.evidence(
                                if link.crew {
                                    SearchField::Crew
                                } else {
                                    SearchField::Cast
                                },
                                format!(
                                    "{}: {name}",
                                    if link.crew { "Crew" } else { "Cast" }
                                ),
                            ),
                        );
                    }
                }
            }
        }
        let mut candidates = Vec::new();
        for row in rows {
            let id = match row.kind.as_str() {
                "movie" => MediaID::Movie(MovieID(row.id)),
                "series" => MediaID::Series(SeriesID(row.id)),
                _ => MediaID::Episode(EpisodeID(row.id)),
            };
            let mut matched = credit_matches.remove(&id).flatten();
            if include_title {
                if lookup.as_ref().is_some_and(|(season, episode, rest)| {
                    row.kind == "episode"
                        && row.season_number == Some(*season)
                        && row.episode_number == Some(*episode)
                        && (rest.is_empty()
                            || row.series_title.as_deref().is_some_and(
                                |title| series_matcher.get(title).is_some(),
                            )
                            || row.series_id.is_some_and(|id| {
                                alternatives
                                    .get(&MediaID::Series(SeriesID(id)))
                                    .is_some_and(|names| {
                                        names.iter().any(|name| {
                                            series_matcher.get(name).is_some()
                                        })
                                    })
                            }))
                }) {
                    prefer_match(
                        &mut matched,
                        TextMatch::exact().evidence(
                            SearchField::Title,
                            "Episode number match".into(),
                        ),
                    );
                } else if let Some(found) = if row.kind == "episode" {
                    title_matcher.get(&row.title)
                } else {
                    title_matcher.score(&row.title)
                } {
                    prefer_match(
                        &mut matched,
                        found
                            .evidence(SearchField::Title, "Title match".into()),
                    );
                }
                if let Some(original) = row.original_title.as_deref()
                    && original != row.title
                    && let Some(found) = title_matcher.score(original)
                {
                    prefer_match(
                        &mut matched,
                        found.title_variant(2).evidence(
                            SearchField::Title,
                            format!("Original title: {original}"),
                        ),
                    );
                }
                if let Some(aliases) = alternatives.get(&id) {
                    for alias in aliases {
                        if alias != &row.title
                            && let Some(found) = title_matcher.score(alias)
                        {
                            prefer_match(
                                &mut matched,
                                found.title_variant(4).evidence(
                                    SearchField::Title,
                                    format!("Alternate title: {alias}"),
                                ),
                            );
                        }
                    }
                }
            }
            if include_overview {
                if let Some(found) =
                    row.overview.as_deref().and_then(|text| matcher.get(text))
                {
                    prefer_match(
                        &mut matched,
                        found.evidence(
                            SearchField::Overview,
                            "Overview match".into(),
                        ),
                    );
                }
            }
            if include_genre {
                for genre in row.genres {
                    if let Some(found) = matcher.get(&genre) {
                        prefer_match(
                            &mut matched,
                            found.evidence(
                                SearchField::Genre,
                                format!("Genre: {genre}"),
                            ),
                        );
                    }
                }
            }
            if matched.is_none() {
                continue;
            }
            candidates.push(SearchCandidate {
                id,
                parent: row
                    .series_id
                    .map(|id| MediaID::Series(SeriesID(id)))
                    .unwrap_or(id),
                title: row.title,
                parent_title: row.series_title,
                matched,
            });
        }
        if let Some(filter) = &request.filters.watch_status {
            let movie_ids: Vec<_> = candidates
                .iter()
                .filter_map(|candidate| {
                    if let MediaID::Movie(id) = candidate.id {
                        Some(id.0)
                    } else {
                        None
                    }
                })
                .collect();
            let series_ids: Vec<_> = candidates
                .iter()
                .filter_map(|candidate| {
                    if let MediaID::Series(id) = candidate.id {
                        Some(id.0)
                    } else {
                        None
                    }
                })
                .collect();
            let episode_ids: Vec<_> = candidates
                .iter()
                .filter_map(|candidate| {
                    if let MediaID::Episode(id) = candidate.id {
                        Some(id.0)
                    } else {
                        None
                    }
                })
                .collect();
            let user = corpus.account_id();
            let completion = WatchResumePolicy::from_env().completion_threshold;
            let watched=sqlx::query!(r#"
                WITH works AS (
                    SELECT unnest($1::uuid[]) id,'movie'::text kind,ARRAY[unnest($1::uuid[])] watch_ids
                    UNION ALL SELECT s.id,'series',ARRAY(SELECT e.id FROM episode_references e JOIN media_files f ON f.id=e.file_id AND f.library_id=s.library_id WHERE e.series_id=s.id AND f.is_available AND f.tombstoned_at IS NULL) FROM series s WHERE s.id=ANY($2)
                    UNION ALL SELECT unnest($3::uuid[]),'episode',ARRAY[unnest($3::uuid[])]
                ) SELECT v.id AS "id!",v.kind AS "kind!",COALESCE(w.started,false) AS "started!",COALESCE(w.in_progress,false) AS "in_progress!",COALESCE(w.completed_count,0)=cardinality(v.watch_ids) AS "completed!",w.last_watched
                FROM works v LEFT JOIN LATERAL (
                    SELECT BOOL_OR(COALESCE(p.position>0,false) OR c.media_uuid IS NOT NULL) started,BOOL_OR(c.media_uuid IS NULL AND p.position>0 AND p.duration>0 AND (p.ending_file_id IS NOT NULL OR p.position/NULLIF(p.duration,0)<$5)) in_progress,
                        COUNT(*) FILTER(WHERE c.media_uuid IS NOT NULL OR (p.ending_file_id IS NULL AND p.duration>0 AND p.position/NULLIF(p.duration,0)>=$5)) completed_count,MAX(GREATEST(p.last_watched,c.completed_at))::bigint last_watched
                    FROM unnest(v.watch_ids) watched_id LEFT JOIN user_watch_progress p ON p.user_id=$4 AND p.media_uuid=watched_id AND ferrex.watch_source_current(p.ending_file_id,p.ending_source_revision) LEFT JOIN ferrex.completed_watch_titles c ON c.user_id=$4 AND c.media_uuid=watched_id
                ) w ON TRUE
            "#,&movie_ids,&series_ids,&episode_ids,user,completion).fetch_all(&mut *tx).await?;
            let global_ready =
                super::global_watch_projection::is_ready_on(&mut tx, user)
                    .await?;
            let global = if global_ready {
                let ids = candidates
                    .iter()
                    .map(|candidate| candidate.id)
                    .collect::<Vec<_>>();
                super::global_watch_projection::read_on(&mut tx, corpus, &ids)
                    .await?
            } else {
                HashMap::new()
            };
            let mut passing_ids = HashSet::new();
            for row in watched {
                let id = match row.kind.as_str() {
                    "movie" => MediaID::Movie(MovieID(row.id)),
                    "series" => MediaID::Series(SeriesID(row.id)),
                    _ => MediaID::Episode(EpisodeID(row.id)),
                };
                let facts = global.get(&id);
                let passes = if global_ready {
                    match filter {
                        WatchStatusFilter::Unwatched => {
                            !facts.is_some_and(|f| f.any_watched)
                                && !row.in_progress
                        }
                        WatchStatusFilter::InProgress => row.in_progress,
                        WatchStatusFilter::Completed => {
                            facts.is_some_and(|f| f.watched)
                        }
                        WatchStatusFilter::RecentlyWatched { days } => facts
                            .and_then(|f| f.last_completed_at)
                            .is_some_and(|time| {
                                time >= chrono::Utc::now().timestamp_millis()
                                    - i64::from(*days) * 86_400_000
                            }),
                    }
                } else {
                    match filter {
                        WatchStatusFilter::Unwatched => !row.started,
                        WatchStatusFilter::InProgress => row.in_progress,
                        WatchStatusFilter::Completed => row.completed,
                        WatchStatusFilter::RecentlyWatched { days } => {
                            row.last_watched.is_some_and(|time| {
                                time >= chrono::Utc::now().timestamp_millis()
                                    - i64::from(*days) * 86_400_000
                            })
                        }
                    }
                };
                if passes {
                    let id = match row.kind.as_str() {
                        "movie" => MediaID::Movie(MovieID(row.id)),
                        "series" => MediaID::Series(SeriesID(row.id)),
                        _ => MediaID::Episode(EpisodeID(row.id)),
                    };
                    passing_ids.insert(id);
                }
            }
            candidates.retain(|candidate| passing_ids.contains(&candidate.id));
        }
        tx.commit().await?;
        let mut groups: HashMap<MediaID, PendingGroup> = HashMap::new();
        for candidate in candidates {
            let matched =
                candidate.matched.expect("retained matching candidate");
            let group = groups.entry(candidate.parent).or_insert_with(|| {
                PendingGroup {
                    id: crate::api::types::discovery::discovery_media_stable_id(
                        &candidate.parent,
                    ),
                    media_id: candidate.parent,
                    title: candidate
                        .parent_title
                        .unwrap_or_else(|| candidate.title.clone()),
                    matched: None,
                    episodes: Vec::new(),
                }
            });
            if matches!(candidate.id, MediaID::Episode(_)) {
                group
                    .episodes
                    .push((candidate.id, candidate.title, matched));
            } else {
                group.matched = Some(matched);
            }
        }
        // Filter parent identities only after independent matches have formed
        // groups. Counts, media-ID windows and cursors all consume this set.
        let mut groups: Vec<_> = groups
            .into_values()
            .filter(|group| match request.group_type {
                None => true,
                Some(GlobalSearchGroupType::Movie) => {
                    matches!(group.media_id, MediaID::Movie(_))
                }
                Some(GlobalSearchGroupType::Series) => {
                    matches!(group.media_id, MediaID::Series(_))
                }
            })
            .collect();
        groups.sort_by_cached_key(group_key);
        Ok(groups)
    }
    pub(super) async fn execute_global_search_media_ids(
        &self,
        request: &GlobalSearchRequest,
        corpus: &AuthorizedCorpus,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<MediaID>> {
        let mut groups =
            self.matching_global_search_groups(request, corpus).await?;
        for group in &mut groups {
            sort_episodes(group);
        }
        Ok(groups
            .into_iter()
            .flat_map(|group| {
                group
                    .matched
                    .map(|_| group.media_id)
                    .into_iter()
                    .chain(group.episodes.into_iter().map(|episode| episode.0))
            })
            .skip(offset)
            .take(limit.min(GLOBAL_SEARCH_MAX_PAGE_SIZE))
            .collect())
    }

    pub(super) async fn execute_global_search(
        &self,
        request: &GlobalSearchRequest,
        corpus: &AuthorizedCorpus,
    ) -> Result<GlobalSearchResponse> {
        if request.text.chars().count() > 256 {
            return Err(MediaError::InvalidMedia(
                "Search text must be at most 256 characters".into(),
            ));
        }
        let page_size = if request.page_size == 0 {
            GLOBAL_SEARCH_DEFAULT_PAGE_SIZE
        } else {
            request.page_size.min(GLOBAL_SEARCH_MAX_PAGE_SIZE)
        };
        let fingerprint = fingerprint(request, corpus)?;
        let after = request
            .cursor
            .as_deref()
            .map(|encoded| {
                if encoded.len() > 4096 {
                    return Err(MediaError::InvalidMedia(
                        "Invalid search cursor".into(),
                    ));
                }
                let bytes = hex::decode(encoded).map_err(|_| {
                    MediaError::InvalidMedia("Invalid search cursor".into())
                })?;
                let cursor: SearchCursor = serde_json::from_slice(&bytes)
                    .map_err(|_| {
                        MediaError::InvalidMedia("Invalid search cursor".into())
                    })?;
                if cursor.fingerprint != fingerprint {
                    return Err(MediaError::Conflict(
                        "Search scope changed; restart the search".into(),
                    ));
                }
                Ok(cursor.after)
            })
            .transpose()?;
        let mut groups =
            self.matching_global_search_groups(request, corpus).await?;
        let references =
            PostgresMediaReferencesRepository::new(self.pool.clone());
        let total_groups = groups.len();
        if let Some(after) = after {
            groups.retain(|group| group_key(group) > after);
        }
        let has_more = groups.len() > page_size;
        groups.truncate(page_size);
        for group in &mut groups {
            sort_episodes(group);
        }
        let next_cursor = if has_more {
            groups
                .last()
                .map(|group| {
                    serde_json::to_vec(&SearchCursor {
                        fingerprint: fingerprint.clone(),
                        after: group_key(group),
                    })
                    .map(hex::encode)
                })
                .transpose()?
        } else {
            None
        };
        // Hydrate only this group page, using bounded bulk repository calls.
        // Matches, group rank, cursor and counts are already fixed above.
        let mut movie_ids = Vec::new();
        let mut series_ids = Vec::new();
        let mut episode_ids = Vec::new();
        for group in &groups {
            match group.media_id {
                MediaID::Movie(id) => movie_ids.push(id),
                MediaID::Series(id) => series_ids.push(id),
                _ => unreachable!("top-level search group"),
            }
            episode_ids.extend(group.episodes.iter().take(8).filter_map(
                |episode| {
                    if let MediaID::Episode(id) = episode.0 {
                        Some(id)
                    } else {
                        None
                    }
                },
            ));
        }
        let movie_refs: Vec<_> = movie_ids.iter().collect();
        let series_refs: Vec<_> = series_ids.iter().collect();
        let episode_refs: Vec<_> = episode_ids.iter().collect();
        let (movies, series, episodes) = tokio::try_join!(
            references.get_movie_references_bulk(&movie_refs),
            references.get_series_bulk(&series_refs),
            references.get_episode_references_bulk(&episode_refs)
        )?;
        let mut cards: HashMap<_, _> = movies
            .into_iter()
            .map(|media| card(Media::Movie(Box::new(media))))
            .chain(
                series
                    .into_iter()
                    .map(|media| card(Media::Series(Box::new(media)))),
            )
            .chain(
                episodes
                    .into_iter()
                    .map(|media| card(Media::Episode(Box::new(media)))),
            )
            .map(|card| (card.media_id, card))
            .collect();
        let requested_libraries: Vec<_> = request
            .filters
            .library_ids
            .iter()
            .copied()
            .map(ferrex_model::LibraryId)
            .collect();
        let eligible_libraries =
            corpus.intersect_libraries(&requested_libraries);
        if cards
            .values()
            .any(|card| !eligible_libraries.contains(&card.library_id))
        {
            return Err(MediaError::Conflict("Search authority changed during card hydration; restart the search".into()));
        }
        let mut rendered = Vec::with_capacity(groups.len());
        for mut group in groups {
            let total_matching_episodes = group.episodes.len();
            group.episodes.truncate(8);
            let mut episodes = Vec::with_capacity(group.episodes.len());
            for (id, _, matched) in group.episodes {
                episodes.push(GlobalSearchEpisode {
                    card: cards.remove(&id).ok_or_else(|| {
                        MediaError::Conflict(
                            "Search availability changed; restart the search"
                                .into(),
                        )
                    })?,
                    matched: matched.evidence,
                });
            }
            rendered.push(GlobalSearchGroup {
                id: group.id,
                card: cards.remove(&group.media_id).ok_or_else(|| {
                    MediaError::Conflict(
                        "Search availability changed; restart the search"
                            .into(),
                    )
                })?,
                primary_match: group.matched.map(|matched| matched.evidence),
                episodes,
                total_matching_episodes,
            });
        }

        Ok(GlobalSearchResponse {
            groups: rendered,
            total_groups,
            next_cursor,
            policy_revision: corpus.policy_revision(),
            group_type: request.group_type,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_token_is_required_and_tiers_are_ordered() {
        assert_eq!(
            match_tier("Alien", "Alien"),
            Some(GlobalSearchMatchTier::Exact)
        );
        assert_eq!(
            match_tier("alien", "Aliens"),
            Some(GlobalSearchMatchTier::Prefix)
        );
        assert_eq!(match_tier("star wars", "Star Trek"), None);
        assert_eq!(
            match_tier("rings lor", "Lord of the Rings"),
            Some(GlobalSearchMatchTier::FullToken)
        );
        assert_eq!(match_tier("night night", "Night Watch"), None);
        assert_eq!(
            match_tier("lord rings", "The Lord of the Rings"),
            Some(GlobalSearchMatchTier::FullToken)
        );
        assert_eq!(
            match_tier("lotr", "Lord of the Rings"),
            Some(GlobalSearchMatchTier::StrongFuzzy)
        );
        assert_eq!(
            match_tier("Arrival", "Arrival"),
            Some(GlobalSearchMatchTier::Exact)
        );
        assert_eq!(
            match_tier("Arival", "Arrival"),
            Some(GlobalSearchMatchTier::StrongFuzzy)
        );
        assert_eq!(
            match_tier("Star Wars", "Star Wars: A New Hope"),
            Some(GlobalSearchMatchTier::Prefix)
        );
    }
    #[test]
    fn numeric_identifiers_and_years_are_not_fuzzy_or_prefix_padding() {
        assert_eq!(
            match_tier("Archive Film 010000", "Archive Film 010001"),
            None
        );
        assert_eq!(
            match_tier("Archive Film 010000", "Archive Film 0100000"),
            None
        );
        assert_eq!(match_tier("Blade Runner 2049", "Blade Runner 2048"), None);
        assert_eq!(
            match_tier("lotr", "The Lord of the Rings"),
            Some(GlobalSearchMatchTier::StrongFuzzy)
        );
    }
    #[test]
    fn accents_are_optional_but_non_latin_marks_keep_their_meaning() {
        let exact = GlobalSearchMatchTier::Exact;
        assert_eq!(
            MatchMemo::new("amelie", false, true)
                .get("Amélie")
                .map(|m| m.tier),
            Some(exact)
        );
        assert_eq!(
            MatchMemo::new("ame\u{301}lie", false, true)
                .get("Amélie")
                .map(|m| m.tier),
            Some(exact)
        );
        assert_eq!(
            MatchMemo::new("istanbul", false, true)
                .get("İstanbul")
                .map(|m| m.tier),
            Some(exact)
        );
        assert!(
            MatchMemo::new("カラス", false, true)
                .get("ガラス")
                .is_none()
        );
        assert!(MatchMemo::new("маи", false, true).get("май").is_none());
        assert_eq!(fold_search_accents("किताब"), "किताब");
        assert_eq!(fold_search_accents("カ\u{3099}ラス"), "ガラス");
    }
    #[test]
    fn episode_lookup_retains_series_qualifier() {
        assert_eq!(episode_lookup("Dark S01E02"), Some((1, 2, "dark".into())));
        assert_eq!(episode_lookup("S2E3"), Some((2, 3, String::new())));
    }
}
