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

pub(crate) fn normalize(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Every query token must match. A loose first token must never pad the results.
pub(crate) fn match_tier(
    query: &str,
    text: &str,
) -> Option<GlobalSearchMatchTier> {
    PreparedMatcher::new(query).score(text, true)
}

struct QueryToken {
    text: String,
    length: usize,
    edits: usize,
    digits: usize,
    word_matches: HashMap<String, bool>,
}
struct PreparedMatcher {
    query: String,
    tokens: Vec<QueryToken>,
    numeric_end: bool,
}
impl PreparedMatcher {
    fn new(query: &str) -> Self {
        let query = normalize(query);
        let tokens: Vec<_> = query
            .split_whitespace()
            .map(|text| {
                let length = text.chars().count();
                QueryToken {
                    text: text.to_owned(),
                    length,
                    edits: if length >= 8 { 2 } else { 1 },
                    digits: text
                        .chars()
                        .filter(|character| character.is_ascii_digit())
                        .count(),
                    word_matches: HashMap::new(),
                }
            })
            .collect();
        let numeric_end = tokens
            .last()
            .is_some_and(|token| token.digits == token.length);
        Self {
            query,
            tokens,
            numeric_end,
        }
    }
    fn score(
        &mut self,
        raw: &str,
        fuzzy: bool,
    ) -> Option<GlobalSearchMatchTier> {
        let text = normalize(raw);
        if self.query.is_empty() || text.is_empty() {
            return None;
        }
        if text == self.query {
            return Some(GlobalSearchMatchTier::Exact);
        }
        if text.starts_with(&self.query)
            && (!self.numeric_end || text[self.query.len()..].starts_with(' '))
        {
            return Some(GlobalSearchMatchTier::Prefix);
        }
        let words: Vec<_> = text.split_whitespace().collect();
        if self
            .tokens
            .iter()
            .all(|token| words.iter().any(|word| *word == token.text))
        {
            return Some(GlobalSearchMatchTier::FullToken);
        }
        if !fuzzy {
            return None;
        }
        if self.tokens.len() == 1 && self.query.len() >= 3 {
            let initials =
                || words.iter().filter_map(|word| word.chars().next());
            let has_article = words
                .first()
                .is_some_and(|word| matches!(*word, "the" | "a" | "an"));
            if initials().eq(self.query.chars())
                || (has_article && initials().skip(1).eq(self.query.chars()))
            {
                return Some(GlobalSearchMatchTier::StrongFuzzy);
            }
        }
        if self.tokens.iter_mut().all(|token| {
            words.iter().any(|word| {
                if *word == token.text {
                    return true;
                }
                if token.length < 4 || token.digits > 0 {
                    return false;
                }
                let length = word.chars().count();
                let digits = word
                    .chars()
                    .filter(|character| character.is_ascii_digit())
                    .count();
                // Length/digit-count differences are lower bounds on edit distance.
                // They reject numeric identifiers without computing a full matrix.
                if token.length.abs_diff(length) > token.edits
                    || token.digits.abs_diff(digits) > token.edits
                {
                    return false;
                }
                if let Some(matches) = token.word_matches.get(*word) {
                    return *matches;
                }
                let matches = edit_distance(&token.text, word) <= token.edits;
                token.word_matches.insert((*word).to_owned(), matches);
                matches
            })
        }) {
            return Some(GlobalSearchMatchTier::StrongFuzzy);
        }
        None
    }
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<_> = b.chars().collect();
    let mut previous: Vec<_> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut current = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            current[j + 1] = (current[j] + 1)
                .min(previous[j + 1] + 1)
                .min(previous[j] + usize::from(ca != *cb));
        }
        previous = current;
    }
    previous[b.len()]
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
    after: (GlobalSearchMatchTier, String, String),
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
        stable,
        corpus.account_id(),
        corpus.server_id(),
        corpus.policy_revision(),
        corpus.corpus_revision(),
        corpus.library_ids(),
    ))?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

struct MatchMemo {
    query: PreparedMatcher,
    fuzzy: bool,
    matches: HashMap<String, Option<GlobalSearchMatchTier>>,
}
impl MatchMemo {
    fn new(query: &str, fuzzy: bool) -> Self {
        Self {
            query: PreparedMatcher::new(query),
            fuzzy,
            matches: HashMap::new(),
        }
    }
    fn get(&mut self, text: &str) -> Option<GlobalSearchMatchTier> {
        if let Some(tier) = self.matches.get(text) {
            return *tier;
        }
        let tier = self.query.score(text, self.fuzzy);
        self.matches.insert(text.to_owned(), tier);
        tier
    }
}
struct SearchCandidate {
    id: MediaID,
    parent: MediaID,
    title: String,
    parent_title: Option<String>,
    matched: Option<GlobalSearchMatch>,
}
fn prefer_match(
    current: &mut Option<GlobalSearchMatch>,
    next: GlobalSearchMatch,
) {
    let key = |matched: &GlobalSearchMatch| {
        (
            matched.tier,
            match matched.field {
                SearchField::Title => 0,
                SearchField::Cast => 1,
                SearchField::Crew => 2,
                SearchField::Overview => 3,
                _ => 4,
            },
            normalize(&matched.label),
            matched.label.clone(),
        )
    };
    if current.as_ref().is_none_or(|old| key(&next) < key(old)) {
        *current = Some(next);
    }
}

struct PendingGroup {
    id: String,
    media_id: MediaID,
    title: String,
    matched: Option<GlobalSearchMatch>,
    episodes: Vec<(MediaID, String, GlobalSearchMatch)>,
}
fn sort_episodes(group: &mut PendingGroup) {
    group.episodes.sort_by_cached_key(|episode| {
        (
            episode.2.tier,
            normalize(&episode.1),
            episode.0.as_uuid().to_string(),
        )
    });
}

fn group_key(group: &PendingGroup) -> (GlobalSearchMatchTier, String, String) {
    let tier = group
        .matched
        .iter()
        .map(|m| m.tier)
        .chain(group.episodes.iter().map(|e| e.2.tier))
        .min()
        .unwrap_or(GlobalSearchMatchTier::StrongFuzzy);
    (tier, normalize(&group.title), group.id.clone())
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
        let mut matcher = MatchMemo::new(&request.text, request.fuzzy);
        let mut series_matcher = MatchMemo::new(
            lookup
                .as_ref()
                .map(|(_, _, text)| text.as_str())
                .unwrap_or_default(),
            request.fuzzy,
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
                    (cardinality($3::text[])=0 OR EXISTS(SELECT 1 FROM movie_genres WHERE movie_id=mr.id AND name=ANY($3))) genre_ok
                FROM movie_references mr JOIN media_files mf ON mf.id=mr.file_id AND mf.library_id=mr.library_id LEFT JOIN movie_metadata mm ON mm.movie_id=mr.id AND mm.library_id=mr.library_id
                WHERE mr.library_id=ANY($1) AND mf.is_available AND mf.tombstoned_at IS NULL
                UNION ALL
                SELECT s.id,s.library_id,'series',NULL::uuid,s.title::text,NULL::text,NULL::smallint,NULL::smallint,
                    CASE WHEN $10 THEN sm.overview END,EXTRACT(YEAR FROM sm.first_air_date)::int,sm.vote_average,
                    CASE WHEN $8::int IS NOT NULL THEN (SELECT MAX((mf.technical_metadata->>'height')::int) FROM episode_references er JOIN media_files mf ON mf.id=er.file_id AND mf.library_id=s.library_id WHERE er.series_id=s.id AND mf.is_available AND mf.tombstoned_at IS NULL) END,
                    CASE WHEN $11 THEN ARRAY(SELECT name FROM series_genres WHERE series_id=s.id) ELSE ARRAY[]::text[] END,
                    (cardinality($3::text[])=0 OR EXISTS(SELECT 1 FROM series_genres WHERE series_id=s.id AND name=ANY($3)))
                FROM series s LEFT JOIN series_metadata sm ON sm.series_id=s.id
                WHERE s.library_id=ANY($1) AND EXISTS(SELECT 1 FROM episode_references er JOIN media_files mf ON mf.id=er.file_id AND mf.library_id=s.library_id WHERE er.series_id=s.id AND mf.is_available AND mf.tombstoned_at IS NULL)
                UNION ALL
                SELECT er.id,s.library_id,'episode',s.id,COALESCE(em.name,''),s.title::text,er.season_number,er.episode_number,
                    CASE WHEN $10 THEN em.overview END,EXTRACT(YEAR FROM em.air_date)::int,em.vote_average,(mf.technical_metadata->>'height')::int,
                    CASE WHEN $11 THEN ARRAY(SELECT name FROM series_genres WHERE series_id=s.id) ELSE ARRAY[]::text[] END,
                    (cardinality($3::text[])=0 OR EXISTS(SELECT 1 FROM series_genres WHERE series_id=s.id AND name=ANY($3)))
                FROM episode_references er JOIN series s ON s.id=er.series_id JOIN media_files mf ON mf.id=er.file_id AND mf.library_id=s.library_id LEFT JOIN episode_metadata em ON em.episode_id=er.id
                WHERE s.library_id=ANY($1) AND mf.is_available AND mf.tombstoned_at IS NULL
            )
            SELECT id AS "id!",kind AS "kind!",series_id,title AS "title!",series_title,season_number,episode_number,overview,genres AS "genres!"
            FROM visible WHERE ($2::text IS NULL OR kind=$2) AND genre_ok AND ($4::int IS NULL OR year BETWEEN $4 AND $5) AND ($6::real IS NULL OR rating BETWEEN $6 AND $7) AND ($8::int IS NULL OR resolution BETWEEN $8 AND $9)
        "#,&libraries,kind,&request.filters.genres,year_min,year_max,rating_min,rating_max,resolution_min,resolution_max,include_overview,include_genre).fetch_all(&mut *tx).await?;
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
                if let Some(tier) = matcher.get(&person.name) {
                    matched_people.insert(person.id, (person.name, tier));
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
                        let (name, tier) = &matched_people[&link.person_id];
                        prefer_match(
                            matched,
                            GlobalSearchMatch {
                                tier: *tier,
                                field: if link.crew {
                                    SearchField::Crew
                                } else {
                                    SearchField::Cast
                                },
                                label: format!(
                                    "{}: {name}",
                                    if link.crew { "Crew" } else { "Cast" }
                                ),
                            },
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
                            ))
                }) {
                    prefer_match(
                        &mut matched,
                        GlobalSearchMatch {
                            tier: GlobalSearchMatchTier::Exact,
                            field: SearchField::Title,
                            label: "Episode number match".into(),
                        },
                    );
                } else if let Some(tier) = matcher.get(&row.title) {
                    prefer_match(
                        &mut matched,
                        GlobalSearchMatch {
                            tier,
                            field: SearchField::Title,
                            label: "Title match".into(),
                        },
                    );
                }
            }
            if include_overview {
                if let Some(tier) =
                    row.overview.as_deref().and_then(|text| matcher.get(text))
                {
                    prefer_match(
                        &mut matched,
                        GlobalSearchMatch {
                            tier,
                            field: SearchField::Overview,
                            label: "Overview match".into(),
                        },
                    );
                }
            }
            if include_genre {
                for genre in row.genres {
                    if let Some(tier) = matcher.get(&genre) {
                        prefer_match(
                            &mut matched,
                            GlobalSearchMatch {
                                tier,
                                field: SearchField::Genre,
                                label: format!("Genre: {genre}"),
                            },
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
                    SELECT BOOL_OR(COALESCE(p.position>0,false) OR c.media_uuid IS NOT NULL) started,BOOL_OR(c.media_uuid IS NULL AND p.position>0 AND p.duration>0 AND p.position/NULLIF(p.duration,0)<$5) in_progress,
                        COUNT(*) FILTER(WHERE c.media_uuid IS NOT NULL OR (p.duration>0 AND p.position/NULLIF(p.duration,0)>=$5)) completed_count,MAX(GREATEST(p.last_watched,c.completed_at))::bigint last_watched
                    FROM unnest(v.watch_ids) watched_id LEFT JOIN user_watch_progress p ON p.user_id=$4 AND p.media_uuid=watched_id LEFT JOIN user_completed_media c ON c.user_id=$4 AND c.media_uuid=watched_id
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
                    matched,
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
                primary_match: group.matched,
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
    fn episode_lookup_retains_series_qualifier() {
        assert_eq!(episode_lookup("Dark S01E02"), Some((1, 2, "dark".into())));
        assert_eq!(episode_lookup("S2E3"), Some((2, 3, String::new())));
    }
}
