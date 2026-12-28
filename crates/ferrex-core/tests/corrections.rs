#![cfg(all(feature = "database", feature = "scan-runtime"))]
//! Films and series get the title that somebody chose, take it back, and go to
//! another library with everything that is about them.

use chrono::Utc;
use ferrex_core::{
    database::{
        repositories::{
            library::PostgresLibraryRepository,
            match_decisions::MatchDecisions,
            match_verdicts::{
                ChosenTitle, KeptVerdict, MatchVerdicts, Place, Verdict,
            },
            media::PostgresMediaRepository,
            media_problems::MediaProblems,
            media_references::PostgresMediaReferencesRepository,
            trailers::Trailers,
        },
        repository_ports::{
            library::LibraryRepository,
            media_references::{
                ANOTHER_LIBRARY_HAS_IT, FoundSeason, FoundSeries, IS_A_TRAILER,
                MediaReferencesRepository,
            },
        },
    },
    domain::scan::{
        actors::provider::{
            choice::How,
            decision::{Candidate, Decision, Grade, MatchLog, Reason},
            evidence::{Said, Subject},
        },
        orchestration::{
            FolderDeltaRepository,
            missing::MissingMediaRepository,
            problem::{FileStamp, Ignored, IgnoredFile, MediaProblemLog},
        },
        trailers::FoundTrailer,
    },
    error::{MediaError, Result},
    traits::prelude::MediaIDLike,
    types::{
        details::{
            EnhancedMovieDetails, EnhancedSeriesDetails, EpisodeDetails,
            ExternalIds, SeasonDetails,
        },
        files::MediaFile,
        ids::{EpisodeID, LibraryId, MovieID, SeasonID, SeriesID},
        image::MediaImages,
        library::Library,
        media::{EpisodeReference, MovieReference, SeasonReference, Series},
        titles::{MovieTitle, SeriesTitle},
        urls::{EpisodeURL, MovieURL, SeasonURL, SeriesURL, UrlLike},
    },
};
use ferrex_model::MediaID;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{path::Path, slice, time::Duration};
use uuid::Uuid;

#[path = "fixtures/lock_order.rs"]
mod lock_order;
use lock_order::beside;

const WRONG: u64 = 621191;
const RIGHT: u64 = 14784;
const FILE: &str = "/films/The Fall/The Fall.mkv";
/// The same on another disk.
const COPY: &str = "/more/The Fall/The Fall.mkv";

struct Shelf {
    pool: PgPool,
    library: LibraryId,
    titles: PostgresMediaReferencesRepository,
    matches: MatchDecisions,
    verdicts: MatchVerdicts,
    poster: Uuid,
    /// Two people who watch.
    ann: Uuid,
    ben: Uuid,
}

async fn add_library(pool: &PgPool, kind: &str, folder: &str) -> LibraryId {
    let library = LibraryId::new();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,$3,ARRAY[$4])")
        .bind(library.to_uuid())
        .bind(format!("shelf-{library}"))
        .bind(kind)
        .bind(folder)
        .execute(pool)
        .await
        .unwrap();
    library
}

impl Shelf {
    async fn of(pool: PgPool, kind: &str, folder: &str) -> Self {
        let library = add_library(&pool, kind, folder).await;
        let mut people = Vec::new();
        for name in ["ann", "ben"] {
            let id = Uuid::now_v7();
            sqlx::query(
                "INSERT INTO users(id,username,display_name) VALUES($1,$2,$2)",
            )
            .bind(id)
            .bind(name)
            .execute(&pool)
            .await
            .unwrap();
            people.push(id);
        }
        let poster = Uuid::now_v7();
        sqlx::query("INSERT INTO tmdb_image_variants(id,tmdb_path,media_id,image_variant,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'/poster.jpg',uuidv7(),'poster','movie',300,450,9,100)")
            .bind(poster)
            .execute(&pool)
            .await
            .unwrap();
        Self {
            library,
            titles: PostgresMediaReferencesRepository::new(pool.clone()),
            matches: MatchDecisions::new(pool.clone()),
            verdicts: MatchVerdicts::new(pool.clone()),
            poster,
            ann: people[0],
            ben: people[1],
            pool,
        }
    }

    async fn films(pool: PgPool) -> Self {
        Self::of(pool, "movies", "/films").await
    }

    /// Another library for the same people.
    async fn other(&self, kind: &str, folder: &str) -> Self {
        let pool = self.pool.clone();
        Self {
            library: add_library(&pool, kind, folder).await,
            titles: PostgresMediaReferencesRepository::new(pool.clone()),
            matches: MatchDecisions::new(pool.clone()),
            verdicts: MatchVerdicts::new(pool.clone()),
            pool,
            ..*self
        }
    }

    /// Somebody says which folders the library has.
    async fn have(&self, folders: &[&str]) {
        let libraries = PostgresLibraryRepository::new(self.pool.clone());
        let was = libraries.get_library(self.library).await.unwrap().unwrap();
        let library = Library {
            paths: folders.iter().map(Into::into).collect(),
            ..was.clone()
        };
        libraries.update_library(&was, library).await.unwrap();
    }

    /// Everything that can be played in the library, by its number at TMDB.
    async fn catalog(&self) -> Vec<String> {
        sqlx::query_scalar(
            r#"
            SELECT concat_ws(' ', film.tmdb_id, file.file_path)
            FROM movie_references film
            JOIN media_files file
              ON file.media_id = film.id AND file.library_id = film.library_id
            JOIN media_files own
              ON own.id = film.file_id AND own.media_id = film.id
             AND own.is_available
            WHERE film.library_id = $1 AND file.is_available
              AND file.media_type = 'movie'
            UNION ALL
            SELECT concat_ws(' ', episode.tmdb_series_id,
                             episode.season_number, episode.episode_number,
                             file.file_path)
            FROM series
            JOIN episode_references episode ON episode.series_id = series.id
            JOIN media_files own
              ON own.id = episode.file_id AND own.is_available
            JOIN episode_file_memberships member
              ON member.episode_id = episode.id
            JOIN media_files file
              ON file.id = member.file_id
             AND file.library_id = series.library_id
            WHERE series.library_id = $1 AND file.is_available
              AND file.media_type = 'episode'
            ORDER BY 1
            "#,
        )
        .bind(self.library.to_uuid())
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    /// Somebody has watched every file once.
    async fn play(&self, who: Uuid) {
        self.run("INSERT INTO playback_history(user_id,library_id,media_file_id,title_id,title,plays,converted) SELECT $1,file.library_id,file.id,COALESCE(episode.series_id,file.media_id),'The Fall','original',false FROM media_files file LEFT JOIN episode_references episode ON episode.id=file.media_id", &[who]).await;
    }

    /// Every file has subtitles with one line.
    async fn add_subtitles(&self) {
        for sql in [
            "INSERT INTO transcript_processing_status(library_id,media_id,media_type,media_file_id) SELECT library_id,media_id,media_type,id FROM media_files",
            "INSERT INTO transcript_sources(library_id,media_id,media_type,media_file_id,source_kind,source_key,source_content_hash) SELECT library_id,media_id,media_type,id,'manual','1',repeat('0',64) FROM media_files",
            "INSERT INTO transcript_segments(transcript_source_id,library_id,media_id,media_type,media_file_id,cue_index,start_ms,end_ms,cue_text,segment_hash) SELECT id,library_id,media_id,media_type,media_file_id,0,0,1000,'Once upon a time',repeat('0',64) FROM transcript_sources",
        ] {
            self.run(sql, &[]).await;
        }
    }

    /// Gives the library another disk.
    async fn add_disk(&self) {
        let add = "UPDATE libraries SET paths=paths||'{/more}' WHERE id=$1";
        self.run(add, &[self.library.to_uuid()]).await;
    }

    async fn run(&self, sql: &str, ids: &[Uuid]) {
        let mut query = sqlx::query(sql);
        for id in ids {
            query = query.bind(id);
        }
        query.execute(&self.pool).await.unwrap();
    }

    fn file(&self, media_id: MediaID, path: &str) -> MediaFile {
        let path = Path::new(path);
        MediaFile {
            id: Uuid::now_v7(),
            media_id,
            path: path.into(),
            filename: path.file_name().unwrap().to_string_lossy().into(),
            size: 1,
            discovered_at: Utc::now(),
            created_at: Utc::now(),
            media_file_metadata: None,
            library_id: self.library,
        }
    }

    /// Stores a film file as a scan does.
    async fn store(&self, path: &str, tmdb_id: u64) -> Result<Uuid> {
        let id = MovieID::new();
        let film = MovieReference {
            id,
            library_id: self.library,
            batch_id: None,
            tmdb_id,
            title: MovieTitle::new(format!("Film {tmdb_id}")).unwrap(),
            details: film_details(tmdb_id, self.poster),
            endpoint: MovieURL::from_string("/stream".into()),
            file: self.file(MediaID::Movie(id), path),
            theme_color: None,
        };
        Ok(self.titles.store_movie_reference(&film).await?.to_uuid())
    }

    /// A scan was not sure about it.
    async fn doubt(&self, subject: Subject, path: &str, chosen: u64) {
        let there = place(self, subject, path);
        let now = self.verdicts.title_now(&there).await.unwrap();
        let decision = Decision {
            library_id: self.library,
            subject,
            path: path.into(),
            media_id: now.map(|title| title.id),
            said: Said::default(),
            candidates: vec![Candidate {
                tmdb_id: chosen,
                title: "The Fall".into(),
                ..Candidate::default()
            }],
            chosen: now.map(|_| chosen),
            how: now.map_or(How::Tie, |_| How::TitleOnly),
            grade: now.map_or(Grade::Unmatched, |_| Grade::Doubtful),
            reasons: vec![
                now.map_or(Reason::SeveralFit, |_| Reason::TitleOnly),
            ],
            measured: true,
            compared: true,
        };
        self.matches.keep(&decision).await.unwrap();
    }

    async fn choose(&self, subject: Subject, path: &str, tmdb_id: u64) {
        self.say(Verdict::Choose, subject, path, tmdb_id).await;
    }

    /// Somebody says that a film has the right title.
    async fn confirm(&self, path: &str, tmdb_id: u64) {
        self.say(Verdict::Confirm, Subject::Film, path, tmdb_id)
            .await;
    }

    async fn say(
        &self,
        verdict: Verdict,
        subject: Subject,
        path: &str,
        tmdb_id: u64,
    ) {
        let title = ChosenTitle {
            tmdb_id,
            name: format!("Film {tmdb_id}"),
            year: Some(2006),
        };
        self.verdicts
            .choose(self.library, subject, path, verdict, &title, self.ann)
            .await
            .unwrap();
    }

    async fn chosen(&self, path: &str) -> Option<u64> {
        let film = Subject::Film;
        self.matches.chosen(self.library, film, path).await.unwrap()
    }

    /// The files and folders that wait for somebody.
    async fn waiting(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT path FROM review_open ORDER BY path")
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    /// Begins to take back what somebody decided. Returns that, with all that
    /// it counts for.
    async fn go_back(
        &self,
        subject: Subject,
        path: &str,
    ) -> (KeptVerdict, Vec<Place>) {
        let (said, all) = self.said(subject, path).await;
        self.verdicts.go_back(&said, &all).await.unwrap();
        (said, all)
    }

    /// What somebody decided, and everything that it counts for.
    async fn said(
        &self,
        subject: Subject,
        path: &str,
    ) -> (KeptVerdict, Vec<Place>) {
        let there = place(self, subject, path);
        let said = self.verdicts.about(&there).await.unwrap().unwrap();
        let all = self.verdicts.counts_for(&said).await.unwrap();
        (said, all)
    }

    /// Notes that a scan knows what is in a folder.
    async fn scanned(&self, folder: &str) {
        sqlx::query("INSERT INTO scan_cursors(library_id,path_hash,folder_path_norm,listing_hash) VALUES($1,hashtext($2),$2,'known')")
            .bind(self.library.to_uuid())
            .bind(folder)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    /// Takes back what somebody chose for a film, as the server does. Returns
    /// what a scan has to look at then.
    async fn take_back(&self, path: &str) -> Vec<String> {
        let (said, all) = self.go_back(Subject::Film, path).await;
        for one in &all {
            if self.verdicts.is_behind(one).await.unwrap() {
                let title = self.chosen(&one.path).await.unwrap();
                self.store(&one.path, title).await.unwrap();
            }
        }
        let again = self.verdicts.forget(&said, &all).await.unwrap();
        again.into_iter().map(|place| place.path).collect()
    }

    async fn begin(&self, who: Uuid, film: Uuid, position: i32) {
        let sql = format!(
            "INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,0,{position},7200,{position},1)"
        );
        self.run(&sql, &[who, film]).await;
    }

    async fn finish(&self, who: Uuid, film: Uuid, tmdb_id: u64) {
        self.run("INSERT INTO user_completed_media(user_id,media_uuid,media_type,completed_at) VALUES($1,$2,0,7)", &[who, film]).await;
        self.saw(who, json!({"Movie": film}), &format!("movie:{tmdb_id}"))
            .await;
    }

    /// An entry in the ledger.
    async fn saw(&self, who: Uuid, media: Value, key: &str) {
        sqlx::query("WITH event AS (INSERT INTO watch_events(owner_id,event_id,canonical_media_key,media_id,kind,count_contribution,status_contribution) VALUES($1,uuidv7(),'v1:tmdb:'||$2,$3,'baseline',1,true) RETURNING event_id) INSERT INTO user_global_watch_state(owner_id,canonical_media_key,is_watched,completion_count,latest_status_event_id) SELECT $1,'v1:tmdb:'||$2,true,1,event_id FROM event")
            .bind(who)
            .bind(key)
            .bind(media)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    async fn collect(&self, title: &str, kind: &str, media: &[Uuid]) -> Uuid {
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id) VALUES($1,$2,$2,'user',$3)")
            .bind(id)
            .bind(title)
            .bind(self.ann)
            .execute(&self.pool)
            .await
            .unwrap();
        for (position, one) in media.iter().enumerate() {
            sqlx::query("INSERT INTO collection_manual_memberships(collection_id,item_key,media_type,media_id,position_key) VALUES($1,$2||':'||$3,$2::text::media_type,$3,$4)")
                .bind(id)
                .bind(kind)
                .bind(one)
                .bind(position as i32)
                .execute(&self.pool)
                .await
                .unwrap();
        }
        id
    }

    async fn members(&self, collection: Uuid) -> Vec<Uuid> {
        let entries: Vec<(String, Uuid)> = sqlx::query_as("SELECT item_key,media_id FROM collection_manual_memberships WHERE collection_id=$1 ORDER BY position_key")
            .bind(collection)
            .fetch_all(&self.pool)
            .await
            .unwrap();
        for (key, id) in &entries {
            assert!(key.ends_with(&format!(":{id}")), "{key} is about {id}");
        }
        entries.into_iter().map(|(_, id)| id).collect()
    }

    /// How far somebody is, or nothing if they are not in the middle of it.
    async fn position(&self, who: Uuid, film: Uuid) -> Option<f32> {
        let positions: Vec<(f32, f32)> = sqlx::query_as("SELECT p.position,r.position FROM user_watch_progress p JOIN user_resume_movies r USING(user_id,media_uuid) WHERE user_id=$1 AND media_uuid=$2")
            .bind(who)
            .bind(film)
            .fetch_all(&self.pool)
            .await
            .unwrap();
        let (position, resume) = *positions.first()?;
        assert_eq!(position, resume);
        Some(position)
    }

    /// Everything that somebody has seen, by its key in the ledger.
    async fn seen(&self, who: Uuid) -> Vec<(String, i64)> {
        sqlx::query_as("SELECT canonical_media_key,completion_count FROM user_global_watch_state WHERE owner_id=$1 AND is_watched ORDER BY 1")
            .bind(who)
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    /// Everything that a change of a title may touch.
    async fn everything(&self) -> Value {
        sqlx::query_scalar(
            r#"
            SELECT jsonb_build_object(
                'films', (
                    SELECT jsonb_agg(jsonb_build_array(
                        film.id, film.tmdb_id, film.title, about.title,
                        file.file_path
                    ) ORDER BY film.id)
                    FROM movie_references film
                    JOIN movie_metadata about ON about.movie_id = film.id
                    JOIN media_files file ON file.id = film.file_id
                ),
                'series', (
                    SELECT jsonb_agg(jsonb_build_array(
                        series.id, series.tmdb_id, series.title, about.name
                    ) ORDER BY series.id)
                    FROM series
                    JOIN series_metadata about ON about.series_id = series.id
                ),
                'episodes', (
                    SELECT jsonb_agg(jsonb_build_array(
                        episode.series_id, episode.tmdb_series_id,
                        season.season_number, episode.episode_number,
                        season.tmdb_series_id, about.name, file.file_path
                    ) ORDER BY episode.series_id, season.season_number,
                               episode.episode_number, file.file_path)
                    FROM episode_references episode
                    JOIN season_references season
                      ON season.id = episode.season_id
                     AND season.series_id = episode.series_id
                    JOIN episode_metadata about ON about.episode_id = episode.id
                    JOIN episode_file_memberships member
                      ON member.episode_id = episode.id
                    JOIN media_files file ON file.id = member.file_id
                ),
                'progress', (
                    SELECT jsonb_agg(to_jsonb(seen)
                           ORDER BY user_id, media_uuid)
                    FROM user_watch_progress seen
                ),
                'completed', (
                    SELECT jsonb_agg(to_jsonb(seen)
                           ORDER BY user_id, media_uuid)
                    FROM user_completed_media seen
                ),
                'resume', (
                    SELECT jsonb_agg(to_jsonb(seen)
                           ORDER BY user_id, media_uuid)
                    FROM user_resume_movies seen
                ),
                'state', (
                    SELECT jsonb_agg(to_jsonb(seen) ORDER BY user_id,
                           tmdb_series_id, season_number, episode_number)
                    FROM user_episode_state seen
                ),
                'ledger', (
                    SELECT jsonb_agg(jsonb_build_array(
                        owner_id, canonical_media_key, media_id, kind,
                        count_contribution
                    ) ORDER BY event_order)
                    FROM watch_events
                ),
                'seen', (
                    SELECT jsonb_agg(jsonb_build_array(
                        owner_id, canonical_media_key, completion_count
                    ) ORDER BY owner_id, canonical_media_key)
                    FROM user_global_watch_state
                    WHERE is_watched
                ),
                'collections', (
                    SELECT jsonb_agg(jsonb_build_array(
                        collection_id, item_key, media_id, position_key
                    ) ORDER BY collection_id, position_key)
                    FROM collection_manual_memberships
                ),
                'history', (
                    SELECT jsonb_agg(jsonb_build_array(
                        id, title_id, library_id
                    ) ORDER BY id)
                    FROM playback_history
                ),
                'decisions', (
                    SELECT jsonb_agg(to_jsonb(decision) - 'file_id'
                           ORDER BY id)
                    FROM match_decisions decision
                ),
                'verdicts', (SELECT count(*) FROM match_verdicts),
                'subtitles', (SELECT count(*) FROM transcript_segments)
            )
            "#,
        )
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

fn place(shelf: &Shelf, subject: Subject, path: &str) -> Place {
    Place {
        id: Uuid::nil(),
        library_id: shelf.library,
        path: path.into(),
        subject: Some(subject),
    }
}

fn film_details(id: u64, poster: Uuid) -> EnhancedMovieDetails {
    EnhancedMovieDetails {
        original_language: None,
        metadata_coverage: Vec::new(),
        id,
        title: format!("Film {id}"),
        original_title: None,
        overview: None,
        release_date: None,
        runtime: None,
        vote_average: None,
        vote_count: None,
        popularity: None,
        content_rating: None,
        content_ratings: Vec::new(),
        release_dates: Vec::new(),
        genres: Vec::new(),
        spoken_languages: Vec::new(),
        production_companies: Vec::new(),
        production_countries: Vec::new(),
        homepage: None,
        status: None,
        tagline: None,
        budget: None,
        revenue: None,
        poster_path: None,
        backdrop_path: None,
        logo_path: None,
        primary_poster_iid: Some(poster),
        primary_backdrop_iid: None,
        images: MediaImages::default(),
        cast: Vec::new(),
        crew: Vec::new(),
        videos: Vec::new(),
        keywords: Vec::new(),
        external_ids: ExternalIds::default(),
        alternative_titles: Vec::new(),
        translations: Vec::new(),
        collection: None,
        recommendations: Vec::new(),
        similar: Vec::new(),
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_film_gets_the_right_title_and_keeps_everything_else(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    let film = shelf.store(FILE, WRONG).await.unwrap();
    shelf.doubt(Subject::Film, FILE, WRONG).await;
    shelf.begin(shelf.ann, film, 3000).await;
    shelf.finish(shelf.ben, film, WRONG).await;
    let favourites = shelf.collect("favourites", "movie", &[film]).await;
    let before = shelf.everything().await;

    shelf.choose(Subject::Film, FILE, RIGHT).await;
    // A scan that began before does not bring the old title back.
    assert!(shelf.store(FILE, WRONG).await.is_err());
    assert_eq!(shelf.store(FILE, RIGHT).await.unwrap(), film);
    let after = shelf.everything().await;
    assert_eq!(
        after["films"],
        json!([[film, RIGHT, "Film 14784", "Film 14784", FILE]])
    );
    assert_eq!(shelf.position(shelf.ann, film).await, Some(3000.0));
    let key = format!("v1:tmdb:movie:{RIGHT}");
    assert_eq!(shelf.seen(shelf.ben).await, [(key, 1)]);
    assert_eq!(shelf.members(favourites).await, [film]);

    // Another scan changes nothing.
    assert_eq!(shelf.store(FILE, RIGHT).await.unwrap(), film);
    assert_eq!(shelf.everything().await, after);

    shelf.take_back(FILE).await;
    assert_eq!(shelf.everything().await, before);
    assert_eq!(shelf.chosen(FILE).await, None);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_film_joins_the_same_one_and_the_further_position_counts(
    pool: PgPool,
) {
    let shelf = Shelf::films(pool).await;
    let (ann, ben) = (shelf.ann, shelf.ben);
    let good = "/films/The Fall (2006)/film.mkv";
    let right = shelf.store(good, RIGHT).await.unwrap();
    let wrong = shelf.store(FILE, WRONG).await.unwrap();
    shelf.doubt(Subject::Film, FILE, WRONG).await;
    shelf.begin(ann, wrong, 3000).await;
    shelf.begin(ann, right, 1000).await;
    shelf.finish(ben, wrong, WRONG).await;
    shelf.begin(ben, right, 2000).await;
    let one = shelf.collect("one", "movie", &[wrong]).await;
    let both = shelf.collect("both", "movie", &[wrong, right]).await;
    shelf.play(ann).await;
    let before = shelf.everything().await;

    shelf.choose(Subject::Film, FILE, RIGHT).await;
    assert_eq!(shelf.store(FILE, RIGHT).await.unwrap(), right);
    let after = shelf.everything().await;
    assert_eq!(after["films"].as_array().unwrap().len(), 1);
    assert_eq!(shelf.position(ann, right).await, Some(3000.0));
    assert_eq!(shelf.position(ben, right).await, None);
    assert_eq!(after["completed"].as_array().unwrap().len(), 1);
    assert_eq!(after["completed"][0]["media_uuid"], json!(right));
    let key = format!("v1:tmdb:movie:{RIGHT}");
    assert_eq!(shelf.seen(ben).await, [(key, 1)]);
    assert_eq!(shelf.members(one).await, [right]);
    assert_eq!(shelf.members(both).await, [right]);
    let history = after["history"].as_array().unwrap();
    assert!(history.iter().all(|entry| entry[1] == json!(right)));

    shelf.take_back(FILE).await;
    assert_eq!(shelf.everything().await, before);
}

/// What is in a live collection is for its owner to say. The film that is gone
/// leaves a gap there, until the owner pins the right one.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_live_collection_waits_for_its_owner(pool: PgPool) {
    use ferrex_core::{
        api::types::{
            collections::CollectionId,
            live_collections::{
                AcceptLivePolicyRequest, LiveCollectionPolicy,
                LiveCollectionVersion, LiveOverlayAction,
                UpdateLiveOverlayRequest,
            },
            semantic_discovery::{DiscoveryPipelineOptions, DiscoveryRequest},
        },
        database::{
            repositories::{
                collections::PostgresCollectionRepository,
                content_access::PostgresContentAccessRepository,
                live_collections::LiveCollectionRepository,
            },
            repository_ports::{
                collections::{CollectionReadMode, CollectionRepository},
                content_access::ContentAccessRepository,
            },
        },
    };
    let shelf = Shelf::films(pool.clone()).await;
    let good = "/films/The Fall (2006)/film.mkv";
    let right = shelf.store(good, RIGHT).await.unwrap();
    let wrong = shelf.store(FILE, WRONG).await.unwrap();
    shelf.doubt(Subject::Film, FILE, WRONG).await;
    let id = CollectionId(shelf.collect("fables", "movie", &[wrong]).await);
    let access = PostgresContentAccessRepository::new(pool.clone());
    let ann = access.resolve_corpus(shelf.ann).await.unwrap();
    let live = LiveCollectionRepository::new(pool.clone());
    let wish = DiscoveryRequest {
        request_id: Uuid::now_v7(),
        pipeline: DiscoveryPipelineOptions::default(),
        prompt: "Stories that somebody tells a child".into(),
        library_ids: Vec::new(),
        filters: Default::default(),
        reference_media_ids: Vec::new(),
        pinned_media_ids: Vec::new(),
        target_count: 3,
        use_watch_history: false,
        language: None,
    };
    let accept = AcceptLivePolicyRequest {
        request_id: Uuid::now_v7(),
        expected: LiveCollectionVersion::default(),
        expected_collection_revision: 0,
        policy: LiveCollectionPolicy {
            discovery: wish,
            refresh_interval_minutes: 60,
            automatic: false,
        },
    };
    live.accept_policy(&ann, id, accept).await.unwrap();
    // What the owner sees in it. They can open it in the editor as well.
    let collections = PostgresCollectionRepository::new(pool);
    let shown = async || -> Vec<Uuid> {
        collections
            .collection_editable_snapshot(shelf.ann, id)
            .await
            .unwrap();
        let mine = collections.authorized(&ann).unwrap();
        let mode = CollectionReadMode::Normal;
        let all = mine.list_collection_items(id, Default::default(), mode);
        let items = all.await.unwrap().items;
        items.iter().map(|item| *item.media_id.as_uuid()).collect()
    };
    assert_eq!(shown().await, [wrong]);
    let before = shelf.everything().await;

    shelf.choose(Subject::Film, FILE, RIGHT).await;
    assert_eq!(shelf.store(FILE, RIGHT).await.unwrap(), right);
    assert!(shown().await.is_empty());
    shelf.take_back(FILE).await;
    assert_eq!(shelf.everything().await, before);
    assert_eq!(shown().await, [wrong]);

    shelf.choose(Subject::Film, FILE, RIGHT).await;
    shelf.store(FILE, RIGHT).await.unwrap();
    let state = live.state(shelf.ann, id).await.unwrap();
    let pin = UpdateLiveOverlayRequest {
        request_id: Uuid::now_v7(),
        expected: state.version,
        expected_collection_revision: None,
        media_id: MediaID::Movie(MovieID(right)),
        action: LiveOverlayAction::Pin,
    };
    let done = live.update_overlay(&ann, id, pin).await.unwrap();
    assert_eq!(done.removed, [MediaID::Movie(MovieID(wrong))]);
    assert_eq!(shown().await, [right]);
    assert_eq!(shelf.members(id.0).await, [right]);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn what_was_watched_meanwhile_stays(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    let (ann, ben) = (shelf.ann, shelf.ben);
    let good = "/films/The Fall (2006)/film.mkv";
    let right = shelf.store(good, RIGHT).await.unwrap();
    let wrong = shelf.store(FILE, WRONG).await.unwrap();
    shelf.begin(ann, wrong, 3000).await;
    shelf.begin(ben, wrong, 500).await;
    shelf.choose(Subject::Film, FILE, RIGHT).await;
    shelf.store(FILE, RIGHT).await.unwrap();

    let on = "UPDATE user_watch_progress SET position=6000 WHERE user_id=$1";
    shelf.run(on, &[ann]).await;
    shelf.take_back(FILE).await;
    // Nobody knows with which file it went on.
    assert_eq!(shelf.position(ann, right).await, Some(6000.0));
    assert_eq!(shelf.position(ann, wrong).await, Some(3000.0));
    assert_eq!(shelf.position(ben, right).await, None);
    assert_eq!(shelf.position(ben, wrong).await, Some(500.0));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_film_with_another_file_stays(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    let old = shelf.store("/films/Other/film.mkv", WRONG).await.unwrap();
    assert_eq!(shelf.store(FILE, WRONG).await.unwrap(), old);
    shelf.doubt(Subject::Film, FILE, WRONG).await;
    shelf.begin(shelf.ann, old, 3000).await;
    shelf.finish(shelf.ben, old, WRONG).await;
    let favourites = shelf.collect("favourites", "movie", &[old]).await;
    let before = shelf.everything().await;

    shelf.choose(Subject::Film, FILE, RIGHT).await;
    let new = shelf.store(FILE, RIGHT).await.unwrap();
    assert_ne!(new, old);
    assert_eq!(shelf.members(favourites).await, [old]);
    let films = shelf.everything().await["films"].clone();
    let films: Vec<_> = films.as_array().unwrap().iter().collect();
    assert_eq!(films.len(), 2);
    let file_of = |id: Uuid| {
        let film = films.iter().find(|film| film[0] == json!(id)).unwrap();
        film[4].as_str().unwrap().to_owned()
    };
    assert_eq!(file_of(old), "/films/Other/film.mkv");
    assert_eq!(file_of(new), FILE);
    // It is not known which of the two was watched.
    for film in [old, new] {
        assert_eq!(shelf.position(shelf.ann, film).await, Some(3000.0));
    }
    let keys = [RIGHT, WRONG].map(|id| (format!("v1:tmdb:movie:{id}"), 1));
    assert_eq!(shelf.seen(shelf.ben).await, keys);

    shelf.take_back(FILE).await;
    assert_eq!(shelf.everything().await, before);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_file_that_nothing_fitted_leaves_the_library_again(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    shelf.doubt(Subject::Film, FILE, RIGHT).await;
    let before = shelf.everything().await;

    shelf.choose(Subject::Film, FILE, WRONG).await;
    let film = shelf.store(FILE, WRONG).await.unwrap();
    shelf.begin(shelf.ann, film, 3000).await;
    // Somebody sees that it is yet another one.
    shelf.choose(Subject::Film, FILE, RIGHT).await;
    assert_eq!(shelf.store(FILE, RIGHT).await.unwrap(), film);
    assert_eq!(shelf.position(shelf.ann, film).await, Some(3000.0));

    shelf.take_back(FILE).await;
    let after = shelf.everything().await;
    for what in ["films", "decisions", "verdicts"] {
        assert_eq!(after[what], before[what], "{what}");
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_title_counts_for_every_version_of_the_film(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    let small = "/films/Classics/Dune.1984.720p.mkv";
    let large = "/films/Classics/Dune.1984.2160p.mkv";
    let other = "/films/Classics/Dune.2021.mkv";
    let film = shelf.store(small, WRONG).await.unwrap();
    for path in [large, other] {
        assert_eq!(shelf.store(path, WRONG).await.unwrap(), film);
    }
    shelf.choose(Subject::Film, small, 841).await;
    assert_eq!(shelf.chosen(large).await, Some(841));
    assert_eq!(shelf.chosen(other).await, None);
    assert_eq!(shelf.chosen("/films/Dune.1984.mkv").await, None);

    let dune = shelf.store(small, 841).await.unwrap();
    assert_ne!(dune, film, "the other film keeps its id");
    let files: Vec<(String, Uuid)> =
        sqlx::query_as("SELECT file_path,media_id FROM media_files")
            .fetch_all(&shelf.pool)
            .await
            .unwrap();
    for (path, media) in files {
        let expected = if path == other { film } else { dune };
        assert_eq!(media, expected, "{path}");
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn nobody_has_to_decide_about_every_version(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    let small = "/films/Classics/Dune.1984.720p.mkv";
    let large = "/films/Classics/Dune.1984.2160p.mkv";
    let other = "/films/Classics/Dune.2021.mkv";
    for path in [small, large, other] {
        shelf.store(path, WRONG).await.unwrap();
        shelf.doubt(Subject::Film, path, WRONG).await;
    }
    shelf
        .run("UPDATE media_files SET fingerprint_mtime_ms=7", &[])
        .await;
    assert_eq!(shelf.waiting().await, [large, small, other]);
    let before = shelf.everything().await["decisions"].clone();

    shelf.choose(Subject::Film, small, 841).await;
    assert_eq!(shelf.waiting().await, [other]);
    // The next scan finds out the rest.
    let again: Vec<String> = sqlx::query_scalar(
        "SELECT file_path FROM media_files WHERE fingerprint_mtime_ms IS NULL ORDER BY 1",
    )
    .fetch_all(&shelf.pool)
    .await
    .unwrap();
    assert_eq!(again, [large, small]);
    shelf.store(small, 841).await.unwrap();

    shelf.take_back(small).await;
    assert_eq!(shelf.waiting().await, [large, small, other]);
    assert_eq!(shelf.everything().await["decisions"], before);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn another_title_for_one_version_is_only_for_that_one(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    let small = "/films/Classics/Dune.1984.720p.mkv";
    let large = "/films/Classics/Dune.1984.1080p.mkv";
    let huge = "/films/Classics/Dune.1984.2160p.mkv";
    let film = shelf.store(small, WRONG).await.unwrap();
    for path in [small, huge, large] {
        assert_eq!(shelf.store(path, WRONG).await.unwrap(), film);
        shelf.doubt(Subject::Film, path, WRONG).await;
    }
    shelf.begin(shelf.ann, film, 3000).await;
    shelf.finish(shelf.ben, film, WRONG).await;
    // That counts for all of them.
    shelf.confirm(small, WRONG).await;
    assert!(shelf.waiting().await.is_empty());
    let before = shelf.everything().await;

    let behind = async || -> Vec<String> {
        let ago = "UPDATE match_verdicts SET decided_at='2020-01-01'";
        shelf.run(ago, &[]).await;
        let behind = shelf.verdicts.behind().await.unwrap();
        behind.into_iter().map(|place| place.path).collect()
    };
    shelf.choose(Subject::Film, large, RIGHT).await;
    assert_eq!(behind().await, [large]);
    let titles = [(small, WRONG), (large, RIGHT), (huge, WRONG)];
    // However often scans store them, both films stay as they are.
    for (path, tmdb_id) in titles.iter().chain(titles.iter().rev()) {
        assert_eq!(shelf.chosen(path).await, Some(*tmdb_id), "{path}");
        let stored = shelf.store(path, *tmdb_id).await.unwrap();
        assert_eq!(stored == film, *tmdb_id == WRONG, "{path}");
    }
    let films = shelf.everything().await["films"].clone();
    assert_eq!(films.as_array().unwrap().len(), 2);
    assert!(behind().await.is_empty());

    shelf.take_back(large).await;
    assert_eq!(shelf.everything().await, before);

    // It keeps its title when nobody vouches for the others any more.
    shelf.choose(Subject::Film, large, RIGHT).await;
    shelf.store(large, RIGHT).await.unwrap();
    shelf.take_back(small).await;
    for (path, chosen) in [(small, None), (large, Some(RIGHT)), (huge, None)] {
        assert_eq!(shelf.chosen(path).await, chosen, "{path}");
    }
    assert_eq!(shelf.waiting().await, [huge, small]);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn versions_can_be_taken_back_in_any_order(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    let small = "/films/Classics/Dune.1984.720p.mkv";
    let large = "/films/Classics/Dune.1984.2160p.mkv";
    let film = shelf.store(small, WRONG).await.unwrap();
    for path in [small, large] {
        assert_eq!(shelf.store(path, WRONG).await.unwrap(), film);
        shelf.doubt(Subject::Film, path, WRONG).await;
    }
    shelf.begin(shelf.ann, film, 3000).await;
    shelf.finish(shelf.ben, film, WRONG).await;
    let before = shelf.everything().await;

    // The first title counts for both, and the second one only for its file.
    let choose = async || {
        for (path, tmdb_id) in [(small, 841), (large, RIGHT)] {
            shelf.choose(Subject::Film, path, tmdb_id).await;
            shelf.store(path, tmdb_id).await.unwrap();
        }
    };
    for order in [[large, small], [small, large]] {
        choose().await;
        for path in order {
            assert!(shelf.take_back(path).await.is_empty());
        }
        // The next scan changes nothing.
        for path in [small, large] {
            assert_eq!(shelf.store(path, WRONG).await.unwrap(), film);
        }
        let after = shelf.everything().await;
        let same = ["films", "progress", "completed", "decisions", "verdicts"];
        for what in same {
            assert_eq!(after[what], before[what], "{what} after {order:?}");
        }
        let key = format!("v1:tmdb:movie:{WRONG}");
        assert_eq!(shelf.seen(shelf.ben).await, [(key, 1)]);
        assert_eq!(shelf.waiting().await, [large, small]);
    }

    // Meanwhile somebody chooses yet another title for the film.
    choose().await;
    shelf.take_back(small).await;
    shelf.choose(Subject::Film, small, 7).await;
    shelf.store(small, 7).await.unwrap();
    assert_eq!(shelf.take_back(large).await, [large]);
    assert_eq!(shelf.chosen(large).await, Some(7));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn nothing_is_settled_by_a_decision_that_is_gone(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    let small = "/films/Classics/Dune.1984.720p.mkv";
    let large = "/films/Classics/Dune.1984.2160p.mkv";
    for path in [small, large] {
        shelf.store(path, WRONG).await.unwrap();
        shelf.doubt(Subject::Film, path, WRONG).await;
    }
    for (path, tmdb_id) in [(small, 841), (large, RIGHT)] {
        shelf.choose(Subject::Film, path, tmdb_id).await;
        shelf.store(path, tmdb_id).await.unwrap();
    }
    // Nobody can tell any more which version of the film this was.
    let renamed = "/films/Classics/The Fall.mkv";
    let media = PostgresMediaRepository::new(shelf.pool.clone());
    let fingerprint = Default::default();
    media
        .move_media_by_path_impl(shelf.library, large, renamed, &fingerprint)
        .await
        .unwrap();
    for path in [small, renamed] {
        shelf.take_back(path).await;
    }
    let kept = shelf.matches.about(shelf.library, renamed).await.unwrap();
    assert_eq!(kept, None, "the server decides anew");
}

/// Prints how long a decision takes if all films are in one folder.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "measures"]
async fn a_film_beside_2000_others(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    let path = "/films/Dune.1984.1080p.BluRay.x264-GRP.mkv";
    shelf.store(path, WRONG).await.unwrap();
    shelf.doubt(Subject::Film, path, WRONG).await;
    shelf.run("INSERT INTO media_files(library_id,media_id,media_type,file_path,filename,file_size) SELECT id,uuidv7(),'movie','/films/Film.No.'||n||'.2001.1080p.BluRay.x264-GRP.mkv',n,1 FROM libraries,generate_series(1,2000) AS n", &[]).await;
    let began = std::time::Instant::now();
    shelf.choose(Subject::Film, path, RIGHT).await;
    let chosen = began.elapsed();
    shelf.store(path, RIGHT).await.unwrap();
    let began = std::time::Instant::now();
    shelf.take_back(path).await;
    let taken_back = began.elapsed();
    println!("choosing took {chosen:?}, and taking it back {taken_back:?}");
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_version_without_a_title_does_not_hold_the_film_back(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    let small = "/films/Classics/Dune.1984.720p.mkv";
    let large = "/films/Classics/Dune.1984.2160p.mkv";
    let film = shelf.store(small, WRONG).await.unwrap();
    for path in [small, large] {
        shelf.doubt(Subject::Film, path, WRONG).await;
    }
    shelf.collect("favourites", "movie", &[film]).await;
    let before = shelf.everything().await;

    shelf.choose(Subject::Film, small, 841).await;
    for path in [small, large] {
        assert_eq!(shelf.store(path, 841).await.unwrap(), film);
    }
    // The film has its old id again, which others go by.
    shelf.take_back(small).await;
    assert_eq!(shelf.everything().await, before);
    assert_eq!(shelf.waiting().await, [large, small]);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_film_on_two_disks_changes_and_comes_back_on_both(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    shelf.add_disk().await;
    let film = shelf.store(FILE, WRONG).await.unwrap();
    let other = shelf.store(COPY, 7).await.unwrap();
    shelf.doubt(Subject::Film, FILE, WRONG).await;
    shelf.doubt(Subject::Film, COPY, 7).await;
    shelf.begin(shelf.ann, film, 3000).await;
    shelf.finish(shelf.ben, other, 7).await;
    shelf.collect("favourites", "movie", &[other]).await;
    let before = shelf.everything().await;

    shelf.choose(Subject::Film, FILE, RIGHT).await;
    assert!(shelf.waiting().await.is_empty());
    for path in [FILE, COPY] {
        assert_eq!(shelf.store(path, RIGHT).await.unwrap(), film);
    }

    // Each had a title of its own.
    shelf.take_back(COPY).await;
    assert_eq!(shelf.everything().await, before);
    assert_eq!(shelf.waiting().await, [FILE, COPY]);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_decision_comes_back_where_its_file_is_now(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    let media = PostgresMediaRepository::new(shelf.pool.clone());
    shelf.add_disk().await;
    for path in [FILE, COPY] {
        shelf.store(path, WRONG).await.unwrap();
        shelf.doubt(Subject::Film, path, WRONG).await;
    }
    shelf.choose(Subject::Film, FILE, RIGHT).await;
    shelf.store(FILE, RIGHT).await.unwrap();
    let about = async || -> String {
        sqlx::query_scalar("SELECT path FROM match_verdicts")
            .fetch_one(&shelf.pool)
            .await
            .unwrap()
    };
    shelf.doubt(Subject::Film, COPY, RIGHT).await;
    assert_eq!(about().await, FILE, "it is still there");
    let gone = vec![FILE.to_owned()];
    media
        .mark_unavailable_by_paths(shelf.library, gone, "deleted")
        .await
        .unwrap();
    shelf.doubt(Subject::Film, COPY, RIGHT).await;
    assert_eq!(about().await, COPY);

    let renamed = "/more/The Fall (2006)/The Fall (2006).mkv";
    let fingerprint = Default::default();
    media
        .move_media_by_path_impl(shelf.library, COPY, renamed, &fingerprint)
        .await
        .unwrap();
    shelf.doubt(Subject::Film, renamed, RIGHT).await;
    shelf.take_back(renamed).await;
    assert_eq!(shelf.waiting().await, [renamed]);
    let kept = shelf.matches.about(shelf.library, renamed).await.unwrap();
    assert_eq!(kept.unwrap().decision.chosen, Some(WRONG));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn all_that_changes_together_has_the_same_scope(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    shelf.add_disk().await;
    let scope = async |path: &str| {
        let place = place(&shelf, Subject::Film, path);
        shelf.verdicts.scope(&place).await.unwrap()
    };
    let dune = scope("/films/Classics/Dune.1984.720p.mkv").await;
    for path in [
        "/films/Classics/Dune.1984.2160p.mkv",
        "/more/Classics/Dune.1984.720p.mkv",
    ] {
        assert_eq!(scope(path).await, dune);
    }
    for path in ["/films/Classics/Dune.2021.mkv", "/films/Dune.1984.720p.mkv"] {
        assert_ne!(scope(path).await, dune);
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_scan_and_a_decision_never_wait_for_each_other(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    // What a scan needs after the files that it gives another title.
    let later = ["catalog_index_state", "match_verdicts", "scan_cursors"];
    let file = |path: &str| format!("media_files WHERE file_path='{path}'");
    let small = "/films/Classics/Dune.1984.720p.mkv";
    let large = "/films/Classics/Dune.1984.2160p.mkv";
    let late = "/films/Classics/Dune.1984.1080p.mkv";
    shelf.scanned("/films/Classics").await;
    shelf.store(small, WRONG).await.unwrap();
    for path in [small, large] {
        shelf.doubt(Subject::Film, path, WRONG).await;
    }

    let choose = shelf.choose(Subject::Film, small, 841);
    beside(&shelf.pool, &file(small), &later, choose).await;
    let known: Vec<String> =
        sqlx::query_scalar("SELECT listing_hash FROM scan_cursors")
            .fetch_all(&shelf.pool)
            .await
            .unwrap();
    assert_eq!(known, [""], "the next scan looks at the folder");

    // One of them had no title, and nobody knew the other one until now.
    for path in [large, late] {
        shelf.store(path, 841).await.unwrap();
    }
    let (said, all) = shelf.said(Subject::Film, small).await;
    let go_back = shelf.verdicts.go_back(&said, &all);
    beside(&shelf.pool, &file(small), &later, go_back)
        .await
        .unwrap();
    shelf.store(late, WRONG).await.unwrap();
    let forget = shelf.verdicts.forget(&said, &all);
    let again = beside(&shelf.pool, &file(late), &later, forget)
        .await
        .unwrap();
    let again: Vec<_> = again.into_iter().map(|place| place.path).collect();
    assert_eq!(again, [late]);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_verdict_follows_its_file(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    shelf.store(FILE, WRONG).await.unwrap();
    shelf.choose(Subject::Film, FILE, RIGHT).await;
    let moved = "/films/The Fall (2006)/The Fall (2006).mkv";
    let media = PostgresMediaRepository::new(shelf.pool.clone());
    let fingerprint = Default::default();
    media
        .move_media_by_path_impl(shelf.library, FILE, moved, &fingerprint)
        .await
        .unwrap();
    assert_eq!(shelf.chosen(FILE).await, None);
    assert_eq!(shelf.chosen(moved).await, Some(RIGHT));

    // The disk is mounted somewhere else.
    shelf
        .run("UPDATE libraries SET paths=ARRAY['/mnt/films']", &[])
        .await;
    let mounted = moved.replace("/films", "/mnt/films");
    assert_eq!(shelf.chosen(&mounted).await, Some(RIGHT));

    // It gets another name there before the next scan.
    let renamed = "/mnt/films/The Fall/The Fall.mkv";
    media
        .move_media_by_path_impl(shelf.library, moved, renamed, &fingerprint)
        .await
        .unwrap();
    assert_eq!(shelf.chosen(renamed).await, Some(RIGHT));
    media
        .move_media_by_path_impl(shelf.library, renamed, &mounted, &fingerprint)
        .await
        .unwrap();

    // A scan has found it there, and then the library gets a folder further
    // up.
    shelf.doubt(Subject::Film, &mounted, RIGHT).await;
    shelf
        .run("UPDATE libraries SET paths=ARRAY['/mnt']", &[])
        .await;
    assert_eq!(shelf.chosen(&mounted).await, Some(RIGHT));
    shelf.choose(Subject::Film, &mounted, WRONG).await;
    assert_eq!(shelf.chosen(&mounted).await, Some(WRONG));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_title_that_somebody_else_ignored_keeps_its_author(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    shelf.store(FILE, WRONG).await.unwrap();
    shelf.confirm(FILE, WRONG).await;
    let said = async || shelf.said(Subject::Film, FILE).await.0;
    let by_ann = said().await;
    assert_eq!(by_ann.by, Some(shelf.ann));
    let ignore = async || {
        let (library, ben) = (shelf.library, shelf.ben);
        let ignored = shelf.verdicts.ignore(library, FILE, None, ben);
        ignored.await.unwrap();
    };

    // Ben does it twice, and takes it back.
    ignore().await;
    ignore().await;
    let by_ben = said().await;
    assert_eq!(by_ben.verdict, Verdict::Ignore);
    assert_eq!(by_ben.by, Some(shelf.ben));
    shelf.verdicts.forget(&by_ben, &[]).await.unwrap();
    assert_eq!(said().await, by_ann);

    // The file changes.
    ignore().await;
    let problems = MediaProblems::new(shelf.pool.clone());
    let changed = vec![FILE.to_owned()];
    problems.notice_again(shelf.library, changed).await.unwrap();
    assert_eq!(said().await, by_ann);

    // Ann has no account any more.
    ignore().await;
    shelf
        .run("DELETE FROM users WHERE id=$1", &[shelf.ann])
        .await;
    shelf.verdicts.forget(&said().await, &[]).await.unwrap();
    let by_nobody = KeptVerdict { by: None, ..by_ann };
    assert_eq!(said().await, by_nobody);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_ignored_title_is_not_a_choice(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    shelf.store(FILE, WRONG).await.unwrap();
    shelf.doubt(Subject::Film, FILE, WRONG).await;
    let ignored = shelf.verdicts.ignore(shelf.library, FILE, None, shelf.ann);
    ignored.await.unwrap();
    let (said, all) = shelf.said(Subject::Film, FILE).await;
    assert_eq!(said.was, Some(WRONG));
    assert!(all.is_empty());
    assert_eq!(shelf.chosen(FILE).await, None);

    // It is another film later, and nothing brings the old one back.
    shelf.store(FILE, RIGHT).await.unwrap();
    let ago = "UPDATE match_verdicts SET decided_at='2020-01-01'";
    shelf.run(ago, &[]).await;
    let there = place(&shelf, Subject::Film, FILE);
    assert!(!shelf.verdicts.is_behind(&there).await.unwrap());
    assert!(shelf.verdicts.behind().await.unwrap().is_empty());
    assert!(shelf.verdicts.half_undone().await.unwrap().is_empty());
    let again = shelf.verdicts.forget(&said, &all).await.unwrap();
    assert!(again.is_empty());
    let now = shelf.verdicts.title_now(&there).await.unwrap();
    assert_eq!(now.unwrap().tmdb_id, RIGHT);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_ignored_choice_counts_again_as_it_was(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    shelf.doubt(Subject::Film, FILE, RIGHT).await;
    shelf.choose(Subject::Film, FILE, RIGHT).await;
    shelf.store(FILE, RIGHT).await.unwrap();
    let row = async || -> Value {
        sqlx::query_scalar("SELECT to_jsonb(said) FROM match_verdicts said")
            .fetch_one(&shelf.pool)
            .await
            .unwrap()
    };
    let ignore_and_undo = async || {
        let ignored =
            shelf.verdicts.ignore(shelf.library, FILE, None, shelf.ben);
        ignored.await.unwrap();
        shelf.verdicts.note_titles().await.unwrap();
        let (said, all) = shelf.said(Subject::Film, FILE).await;
        assert_eq!(said.verdict, Verdict::Ignore);
        assert_eq!(said.was, None, "it had no title before the choice");
        let again = shelf.verdicts.forget(&said, &all).await.unwrap();
        assert!(again.is_empty());
    };
    let before = row().await;
    ignore_and_undo().await;
    assert_eq!(row().await, before);

    // After a lost database nobody knows how it was before the choice.
    let lose = "UPDATE match_verdicts SET before=NULL";
    shelf.run(lose, &[]).await;
    let before = row().await;
    ignore_and_undo().await;
    assert_eq!(row().await, before);
    assert_eq!(shelf.take_back(FILE).await, [FILE], "a scan finds it out");
}

const PROMO: &str = "/films/The Fall/Promo.mkv";

/// What a scan says about a trailer.
fn trailer(path: &str) -> FoundTrailer {
    let folder = Path::new(path).parent().unwrap();
    FoundTrailer {
        path: path.into(),
        stamp: FileStamp {
            size: 1,
            modified: 5,
        },
        beside: Some(folder.to_str().unwrap().into()),
        film: None,
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_film_lets_its_trailer_go_and_plays_its_other_file(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    let trailers = Trailers::new(shelf.pool.clone());
    let film = shelf.store(FILE, RIGHT).await.unwrap();
    // The last file that a scan stores is the one that plays.
    assert_eq!(shelf.store(PROMO, RIGHT).await.unwrap(), film);
    let plays = async || -> String {
        sqlx::query_scalar("SELECT file_path FROM movie_references film JOIN media_files file ON file.id=film.file_id")
            .fetch_one(&shelf.pool)
            .await
            .unwrap()
    };
    assert_eq!(plays().await, PROMO);
    shelf.doubt(Subject::Film, PROMO, RIGHT).await;
    assert_eq!(shelf.waiting().await, [PROMO]);

    let found = [trailer(PROMO)];
    let folder = "/films/The Fall";
    let were = trailers.keep(shelf.library, folder, &found).await.unwrap();
    assert_eq!(were, [MediaID::Movie(MovieID(film))]);
    assert_eq!(plays().await, FILE);
    let only = [format!("{RIGHT} {FILE}")];
    assert_eq!(shelf.catalog().await, only);
    assert!(shelf.waiting().await.is_empty());
    let were = trailers.keep(shelf.library, folder, &found).await.unwrap();
    assert!(were.is_empty());

    // Whatever had begun before makes no film of it any more.
    let late = shelf.store(PROMO, RIGHT).await.unwrap_err();
    assert!(
        matches!(&late, MediaError::Conflict(why) if why == IS_A_TRAILER),
        "{late}"
    );
    shelf.doubt(Subject::Film, PROMO, RIGHT).await;
    assert!(shelf.waiting().await.is_empty());
    assert_eq!(shelf.catalog().await, only);

    // It is gone when a scan does not find it any more.
    let were = trailers.keep(shelf.library, folder, &[]).await.unwrap();
    assert!(were.is_empty());
    let files: i64 = sqlx::query_scalar("SELECT count(*) FROM media_files")
        .fetch_one(&shelf.pool)
        .await
        .unwrap();
    assert_eq!(files, 1);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_episode_that_was_a_trailer_leaves_its_series(pool: PgPool) {
    let shelf = Shelf::of(pool, "tvshows", "/series").await;
    let trailers = Trailers::new(shelf.pool.clone());
    shelf.store_series(FOLDER, UK, &[(1, 1), (1, 2)]).await;
    let catalog = shelf.catalog().await;
    let [first, second] = catalog.as_slice() else {
        panic!("{catalog:?}")
    };
    let (_, path) = second.split_once(" /").unwrap();
    let path = format!("/{path}");
    let folder = Path::new(&path).parent().unwrap().to_str().unwrap();
    let found = [trailer(&path)];
    let were = trailers.keep(shelf.library, folder, &found).await.unwrap();
    assert!(matches!(were[..], [MediaID::Episode(_)]), "{were:?}");
    assert_eq!(shelf.catalog().await, slice::from_ref(first));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_trailer_can_be_a_film_again(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    let trailers = Trailers::new(shelf.pool.clone());
    shelf.store(FILE, RIGHT).await.unwrap();
    shelf.doubt(Subject::Film, PROMO, RIGHT).await;
    shelf.choose(Subject::Film, PROMO, RIGHT).await;
    shelf.store(PROMO, RIGHT).await.unwrap();
    let row = async || -> Value {
        sqlx::query_scalar("SELECT to_jsonb(said) FROM match_verdicts said")
            .fetch_one(&shelf.pool)
            .await
            .unwrap()
    };
    let before = row().await;

    let ben = Some(shelf.ben);
    let call = shelf.verdicts.call_trailer(shelf.library, PROMO, None, ben);
    call.await.unwrap();
    let folder = "/films/The Fall";
    let mut found = trailer(PROMO);
    found.film = Some(RIGHT);
    let found = [found];
    trailers.add(shelf.library, folder, &found).await.unwrap();
    assert_eq!(shelf.catalog().await, [format!("{RIGHT} {FILE}")]);
    let (said, all) = shelf.said(Subject::Film, PROMO).await;
    let title = said.title.as_ref().map(|(_, title)| title.tmdb_id);
    assert_eq!((said.verdict, title), (Verdict::Trailer, Some(RIGHT)));
    // The next scan hears of it, however the file looks then.
    let known = trailers.known(shelf.library, folder).await.unwrap();
    let other = FileStamp {
        size: 2,
        modified: 6,
    };
    let known = &known.trailers[PROMO];
    assert!(known.is(other) && known.film == Some(RIGHT), "{known:?}");
    // Nobody brings its title back, as for a film that somebody chose.
    let ago = "UPDATE match_verdicts SET decided_at='2020-01-01'";
    shelf.run(ago, &[]).await;
    let there = place(&shelf, Subject::Film, PROMO);
    assert!(!shelf.verdicts.is_behind(&there).await.unwrap());
    assert!(shelf.verdicts.behind().await.unwrap().is_empty());

    // What somebody chose before counts again, and a scan looks for the file.
    let again = shelf.verdicts.forget(&said, &all).await.unwrap();
    let again: Vec<_> = again.into_iter().map(|place| place.path).collect();
    assert_eq!(again, [PROMO]);
    assert_eq!(row().await, before);
    let known = trailers.known(shelf.library, folder).await.unwrap();
    assert!(known.trailers.is_empty());
    assert!(known.films.contains(PROMO));
    shelf.store(PROMO, RIGHT).await.unwrap();
    assert_eq!(shelf.catalog().await.len(), 2);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_trailer_keeps_its_film_when_a_new_title_does_not_work_out(
    pool: PgPool,
) {
    let shelf = Shelf::films(pool).await;
    let trailers = Trailers::new(shelf.pool.clone());
    let ben = Some(shelf.ben);
    let call = async |path, film: Option<&ChosenTitle>| {
        let verdicts = &shelf.verdicts;
        let done = verdicts.call_trailer(shelf.library, path, film, ben);
        done.await.unwrap();
        shelf.said(Subject::Film, path).await
    };
    shelf.store(PROMO, RIGHT).await.unwrap();
    let (said, all) = call(PROMO, None).await;
    let film = said.title.as_ref().map(|(_, film)| film).unwrap();
    assert_eq!(film.tmdb_id, RIGHT);
    let found = [trailer(PROMO)];
    let folder = "/films/The Fall";
    trailers.add(shelf.library, folder, &found).await.unwrap();
    // The file is gone until a scan finds it.
    shelf.verdicts.forget(&said, &all).await.unwrap();
    let (again, _) = call(PROMO, Some(film)).await;
    assert_eq!((&again.title, again.was), (&said.title, None));

    // What no film fitted can still become one.
    let unknown = "/films/Clip.mkv";
    let (said, _) = call(unknown, None).await;
    assert_eq!(said.title, None);
    let there = shelf.verdicts.place(said.id).await.unwrap().unwrap();
    assert_eq!(there.subject, Some(Subject::Film));
    assert_eq!(there, said.place());
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_trailer_by_its_length_is_one_as_long_as_the_file_is_the_same(
    pool: PgPool,
) {
    let shelf = Shelf::films(pool).await;
    let trailers = Trailers::new(shelf.pool.clone());
    // Any other film may be directly in the folder of a library.
    let path = "/films/The Fall Trailer.mkv";
    let mut found = trailer(path);
    (found.beside, found.film) = (None, Some(RIGHT));
    let found = [found];
    trailers
        .add(shelf.library, "/films/", &found)
        .await
        .unwrap();
    let known = trailers.known(shelf.library, "/films").await.unwrap();
    let is = |size, modified| {
        let known = &known.trailers[path];
        known.is(FileStamp { size, modified })
    };
    assert!(is(1, 5) && !is(2, 5) && !is(1, 6));
    let elsewhere = trailers.known(shelf.library, "/films/The Fall").await;
    assert!(elsewhere.unwrap().trailers.is_empty());
    // Another library has the file by now, and keeps it.
    let other = shelf.other("movies", "/more").await;
    let were = trailers.add(other.library, "/films", &found).await.unwrap();
    assert!(were.is_empty());
    let known = trailers.known(other.library, "/films").await.unwrap();
    assert!(known.trailers.is_empty());
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_scan_knows_which_ignored_files_have_a_title(pool: PgPool) {
    let shelf = Shelf::of(pool, "tvshows", "/series").await;
    let problems = MediaProblems::new(shelf.pool.clone());
    let titled = async || {
        let mut titled = Vec::new();
        for folder in ["/series", "/series/The Office/Season 1"] {
            let ignored = problems.ignored_in_folder(shelf.library, folder);
            let ignored = ignored.await.unwrap().into_iter();
            let ignored = ignored.filter(|(_, one)| one.has_title);
            titled.extend(ignored.map(|(path, _)| path));
        }
        titled.sort_unstable();
        titled
    };
    let episode = "/series/The Office/Season 1/S01E01.mkv";
    let (chosen, unknown) = ("/series/Chosen", "/series/Unknown");
    shelf.store_series(FOLDER, UK, &[(1, 1)]).await;
    shelf.choose(Subject::Series, chosen, US).await;
    for path in [FOLDER, episode, chosen, unknown] {
        let ignored =
            shelf.verdicts.ignore(shelf.library, path, None, shelf.ann);
        ignored.await.unwrap();
    }
    let expected = [chosen, FOLDER, episode];
    assert_eq!(titled().await, expected);

    // Nobody noted that at first.
    shelf.run("UPDATE match_verdicts SET was=NULL", &[]).await;
    assert_eq!(titled().await, [chosen]);
    shelf.verdicts.note_titles().await.unwrap();
    assert_eq!(titled().await, expected);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_file_waits_only_while_it_is_there(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    let media = PostgresMediaRepository::new(shelf.pool.clone());
    shelf.store(FILE, WRONG).await.unwrap();
    shelf.doubt(Subject::Film, FILE, WRONG).await;
    assert_eq!(shelf.waiting().await, [FILE]);
    // A program has put another file in its place.
    let gone = vec![FILE.to_owned()];
    media
        .mark_unavailable_by_paths(shelf.library, gone, "replaced")
        .await
        .unwrap();
    assert!(shelf.waiting().await.is_empty());
    let fingerprint = Default::default();
    media
        .mark_available_with_fingerprint_impl(shelf.library, FILE, &fingerprint)
        .await
        .unwrap();
    assert_eq!(shelf.waiting().await, [FILE]);
}

/// The same about other titles, or in another library.
fn instead(all: &Value, others: &[(Uuid, Uuid)]) -> Value {
    let mut all = all.to_string();
    for (one, other) in others {
        all = all.replace(&one.to_string(), &other.to_string());
    }
    all.parse().unwrap()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_film_goes_to_another_library_with_all_that_is_about_it(
    pool: PgPool,
) {
    let shelf = Shelf::films(pool.clone()).await;
    let other = shelf.other("movies", "/other").await;
    let film = shelf.store(FILE, RIGHT).await.unwrap();
    shelf.begin(shelf.ann, film, 3000).await;
    shelf.finish(shelf.ben, film, RIGHT).await;
    shelf.collect("favourites", "movie", &[film]).await;
    shelf.play(shelf.ann).await;
    shelf.add_subtitles().await;
    let before = shelf.everything().await;
    shelf.doubt(Subject::Film, FILE, RIGHT).await;

    shelf.have(&["/empty"]).await;
    other.have(&["/other", "/films"]).await;
    let there = other.store(FILE, RIGHT).await.unwrap();
    let moved = [
        (film, there),
        (shelf.library.to_uuid(), other.library.to_uuid()),
    ];
    assert_eq!(other.everything().await, instead(&before, &moved));
    assert_eq!(other.catalog().await, [format!("{RIGHT} {FILE}")]);
    assert!(shelf.catalog().await.is_empty());

    // On the way back it was in neither of them for a while.
    other.have(&["/other"]).await;
    let gone = vec![FILE.to_owned()];
    PostgresMediaRepository::new(pool)
        .mark_unavailable_by_paths(other.library, gone, "missing")
        .await
        .unwrap();
    shelf.have(&["/empty", "/films"]).await;
    let back = shelf.store(FILE, RIGHT).await.unwrap();
    let back = instead(&before, &[(film, back)]);
    assert_eq!(shelf.everything().await, back);
    assert_eq!(shelf.catalog().await, [format!("{RIGHT} {FILE}")]);
    assert!(other.catalog().await.is_empty());
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_version_of_a_film_goes_to_another_library(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    let (ann, ben) = (shelf.ann, shelf.ben);
    shelf.add_disk().await;
    let other = shelf.other("movies", "/other").await;
    let film = shelf.store(FILE, RIGHT).await.unwrap();
    assert_eq!(shelf.store(COPY, RIGHT).await.unwrap(), film);
    shelf.begin(ann, film, 3000).await;
    shelf.finish(ben, film, RIGHT).await;
    let favourites = shelf.collect("favourites", "movie", &[film]).await;
    shelf.play(ann).await;
    let once = [(format!("v1:tmdb:movie:{RIGHT}"), 1)];

    shelf.have(&["/films"]).await;
    other.have(&["/other", "/more"]).await;
    let there = other.store(COPY, RIGHT).await.unwrap();
    assert_ne!(there, film);
    assert_eq!(shelf.catalog().await, [format!("{RIGHT} {FILE}")]);
    assert_eq!(other.catalog().await, [format!("{RIGHT} {COPY}")]);
    // Nobody knows which of the two they watched.
    for film in [film, there] {
        assert_eq!(shelf.position(ann, film).await, Some(3000.0));
    }
    let all = shelf.everything().await;
    assert_eq!(all["completed"].as_array().unwrap().len(), 2);
    assert_eq!(shelf.seen(ben).await, once);
    assert_eq!(shelf.members(favourites).await, [film]);
    let title_of = |all: &Value| -> Vec<Value> {
        let history = all["history"].as_array().unwrap().iter();
        history.map(|entry| entry[1].clone()).collect()
    };
    assert_eq!(title_of(&all), [json!(film), json!(film)]);

    // The other one follows.
    shelf.have(&["/empty"]).await;
    other.have(&["/other", "/more", "/films"]).await;
    assert_eq!(other.store(FILE, RIGHT).await.unwrap(), there);
    assert!(shelf.catalog().await.is_empty());
    let both = [FILE, COPY].map(|file| format!("{RIGHT} {file}"));
    assert_eq!(other.catalog().await, both);
    assert_eq!(shelf.position(ann, film).await, None);
    assert_eq!(shelf.position(ann, there).await, Some(3000.0));
    let all = shelf.everything().await;
    assert_eq!(all["films"].as_array().unwrap().len(), 1);
    assert_eq!(all["completed"].as_array().unwrap().len(), 1);
    assert_eq!(shelf.seen(ben).await, once);
    assert_eq!(shelf.members(favourites).await, [there]);
    assert_eq!(title_of(&all), [json!(there), json!(there)]);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_film_from_another_library_joins_the_one_that_is_there(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    let (ann, ben) = (shelf.ann, shelf.ben);
    let other = shelf.other("movies", "/other").await;
    let own = "/other/The Fall (2006)/film.mkv";
    let there = other.store(own, RIGHT).await.unwrap();
    let film = shelf.store(FILE, RIGHT).await.unwrap();
    shelf.begin(ann, film, 3000).await;
    shelf.begin(ann, there, 1000).await;
    let both = shelf.collect("both", "movie", &[film, there]).await;
    // The scan of this library had found another title.
    let dune = "/films/Dune/Dune.mkv";
    let wrong = shelf.store(dune, 841).await.unwrap();
    shelf.finish(ben, wrong, 841).await;

    shelf.have(&["/empty"]).await;
    other.have(&["/other", "/films"]).await;
    assert_eq!(other.store(FILE, RIGHT).await.unwrap(), there);
    let dunes = other.store(dune, 438631).await.unwrap();
    let all = [
        format!("{RIGHT} {FILE}"),
        format!("{RIGHT} {own}"),
        format!("438631 {dune}"),
    ];
    assert_eq!(other.catalog().await, all);
    assert!(shelf.catalog().await.is_empty());
    assert_eq!(shelf.position(ann, there).await, Some(3000.0));
    assert_eq!(shelf.members(both).await, [there]);
    let now = ("v1:tmdb:movie:438631".to_owned(), 1);
    assert_eq!(shelf.seen(ben).await, [now]);
    let all = shelf.everything().await;
    assert_eq!(all["films"].as_array().unwrap().len(), 2);
    assert_eq!(all["completed"][0]["media_uuid"], json!(dunes));
}

/// The older interface lets two libraries have the same folder. Each scan
/// would take its films away from the other one.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_film_stays_in_the_library_that_still_has_its_folder(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    let other = shelf.other("movies", "/films/The Fall").await;
    shelf.store(FILE, RIGHT).await.unwrap();
    let before = shelf.everything().await;
    let refused = async |library: &Shelf| {
        let why = library.store(FILE, RIGHT).await.unwrap_err();
        let expected = MediaError::Conflict(ANOTHER_LIBRARY_HAS_IT.into());
        assert_eq!(why.to_string(), expected.to_string());
    };
    refused(&other).await;
    assert_eq!(shelf.everything().await, before);

    // An old job of the first one can come late.
    shelf.have(&["/empty"]).await;
    other.store(FILE, RIGHT).await.unwrap();
    refused(&shelf).await;
    assert_eq!(other.catalog().await, [format!("{RIGHT} {FILE}")]);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_folder_in_a_library_of_the_wrong_kind_can_go_to_the_right_one(
    pool: PgPool,
) {
    let shows = Shelf::of(pool, "tvshows", "/shows").await;
    let films = shows.other("movies", "/other").await;
    let folder = "/shows/The Fall";
    let series = shows.store_series(folder, US, &[(1, 1), (1, 2)]).await;
    let first = "/shows/The Fall/Season 1/S01E01.mkv";
    let second = "/shows/The Fall/Season 1/S01E02.mkv";

    shows.have(&["/empty"]).await;
    films.have(&["/other", "/shows"]).await;
    films.store(first, RIGHT).await.unwrap();
    assert_eq!(films.catalog().await, [format!("{RIGHT} {first}")]);
    assert_eq!(shows.catalog().await, [format!("{US} 1 2 {second}")]);

    films.have(&["/other"]).await;
    shows.have(&["/empty", "/shows"]).await;
    let back = shows.store_series(folder, US, &[(1, 1)]).await;
    assert_eq!(back, series);
    assert!(films.catalog().await.is_empty());
    let both = [(1, first), (2, second)];
    let both = both.map(|(number, file)| format!("{US} 1 {number} {file}"));
    assert_eq!(shows.catalog().await, both);
    let all = shows.everything().await;
    assert_eq!(all["films"], Value::Null);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn what_somebody_decided_goes_along_with_the_folder(pool: PgPool) {
    let shelf = Shelf::films(pool.clone()).await;
    let other = shelf.other("movies", "/other").await;
    let shows = shelf.other("tvshows", "/shows").await;
    let quiet = "/films/Quiet Water/Quiet Water.mkv";
    let stays = "/films/Dune/Dune.mkv";
    let own = "/other/Dune/Dune.mkv";
    let film = shelf.store(FILE, WRONG).await.unwrap();
    shelf.begin(shelf.ann, film, 3000).await;
    shelf.choose(Subject::Film, FILE, RIGHT).await;
    shelf.store(FILE, RIGHT).await.unwrap();
    shelf.choose(Subject::Film, stays, 841).await;
    let ben = shelf.ben;
    shelf
        .verdicts
        .ignore(shelf.library, quiet, None, ben)
        .await
        .unwrap();
    // The other library has something at the same place already.
    other.choose(Subject::Film, own, 438631).await;
    let ignored = async |library: LibraryId| -> Vec<String> {
        sqlx::query_scalar("SELECT path FROM match_verdicts WHERE library_id=$1 AND verdict='ignore'")
            .bind(library.to_uuid())
            .fetch_all(&pool)
            .await
            .unwrap()
    };

    // A series is no film, whatever its folder.
    shelf.have(&["/empty"]).await;
    shows.have(&["/shows", "/films"]).await;
    assert_eq!(shows.chosen(FILE).await, None);
    shows.have(&["/shows"]).await;

    other.have(&["/other", "/films"]).await;
    assert_eq!(other.chosen(FILE).await, Some(RIGHT));
    assert_eq!(ignored(other.library).await, [quiet]);
    assert!(ignored(shelf.library).await.is_empty());
    assert_eq!(other.chosen(own).await, Some(438631));

    // It is still known what the title was before.
    other.store(FILE, RIGHT).await.unwrap();
    assert!(other.store(FILE, WRONG).await.is_err());
    other.take_back(FILE).await;
    let was = [format!("{WRONG} {FILE}")];
    assert_eq!(other.catalog().await, was);
    assert_eq!(other.chosen(FILE).await, None);
    let now: Uuid = sqlx::query_scalar("SELECT id FROM movie_references")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(shelf.position(shelf.ann, now).await, Some(3000.0));

    // The library that had them first gets everything back.
    other.choose(Subject::Film, FILE, RIGHT).await;
    other.have(&["/other"]).await;
    shelf.have(&["/empty", "/films"]).await;
    assert_eq!(shelf.chosen(FILE).await, Some(RIGHT));
    assert_eq!(shelf.chosen(stays).await, Some(841));
    assert_eq!(ignored(shelf.library).await, [quiet]);
    assert_eq!(other.chosen(own).await, Some(438631));
}

/// The same can be on several disks of a library, and a decision about one of
/// them counts for all.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_new_library_gets_what_was_decided_about_its_folders(pool: PgPool) {
    let films = Shelf::films(pool.clone()).await;
    let shows = films.other("tvshows", "/series").await;
    let libraries = PostgresLibraryRepository::new(pool);
    for (shelf, subject, own, name) in [
        (&films, Subject::Film, "/films", "The Fall/The Fall.mkv"),
        (&shows, Subject::Series, "/series", "The Office"),
    ] {
        let disks = [own, "/more", "/third"];
        shelf.have(&disks).await;
        let paths = disks.map(|disk| format!("{disk}/{name}"));
        for path in &paths {
            if subject == Subject::Film {
                shelf.store(path, US).await.unwrap();
            } else {
                shelf.store_series(path, US, &[(1, 1)]).await;
            }
        }
        let [first, second, third] = &paths;
        shelf.choose(subject, first, US).await;
        // Nobody said anything about the second one itself, and it goes first.
        for (goes, path, stay) in [
            ("/more", second, &[own, "/third"][..]),
            (own, first, &["/third"][..]),
        ] {
            shelf.have(stay).await;
            let like = libraries.get_library(shelf.library).await.unwrap();
            let new = Library {
                id: LibraryId::new(),
                name: format!("{subject:?} {goes}"),
                paths: vec![goes.into()],
                ..like.unwrap()
            };
            let new = libraries.create_library(new).await.unwrap();
            for (library, path) in [(new, path), (shelf.library, third)] {
                let chosen = shelf.matches.chosen(library, subject, path);
                assert_eq!(chosen.await.unwrap(), Some(US), "{path}");
            }
        }
    }
}

/// Nobody knows how the file on the other disk looked when somebody ignored
/// this one.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_copy_of_an_ignored_film_is_ignored_elsewhere(pool: PgPool) {
    let shelf = Shelf::films(pool.clone()).await;
    let other = shelf.other("movies", "/other").await;
    shelf.add_disk().await;
    for path in [FILE, COPY] {
        shelf.store(path, RIGHT).await.unwrap();
    }
    let stamp = FileStamp {
        size: 5,
        modified: 7,
    };
    shelf
        .verdicts
        .ignore(shelf.library, FILE, Some(stamp), shelf.ann)
        .await
        .unwrap();

    shelf.have(&["/films"]).await;
    other.have(&["/other", "/more"]).await;
    let problems = MediaProblems::new(pool);
    for (shelf, path, stamp) in
        [(&shelf, FILE, Some(stamp)), (&other, COPY, None)]
    {
        let folder = path.rsplit_once('/').unwrap().0;
        let ignored = problems.ignored_in_folder(shelf.library, folder);
        let has_title = true;
        let expected = [(path.into(), IgnoredFile { stamp, has_title })];
        assert_eq!(ignored.await.unwrap(), Ignored::from(expected));
    }
}

/// They come there one after the other, with the title that somebody chose.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn every_version_gets_its_title_back_in_another_library(pool: PgPool) {
    let shelf = Shelf::films(pool).await;
    let other = shelf.other("movies", "/other").await;
    let small = "/films/Classics/Dune.1984.720p.mkv";
    let versions = ["/films/Classics/Dune.1984.2160p.mkv", small];
    for path in versions {
        shelf.store(path, WRONG).await.unwrap();
    }
    shelf.choose(Subject::Film, small, 841).await;
    for path in versions {
        shelf.store(path, 841).await.unwrap();
    }

    shelf.have(&["/empty"]).await;
    other.have(&["/other", "/films"]).await;
    for path in versions {
        other.store(path, 841).await.unwrap();
    }
    let both = |id: u64| versions.map(|path| format!("{id} {path}"));
    assert_eq!(other.catalog().await, both(841));
    other.take_back(small).await;
    assert_eq!(other.catalog().await, both(WRONG));
}

/// Nobody said anything about it, and its name alone can mean another one by
/// now.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_title_that_was_only_kept_is_known_elsewhere(pool: PgPool) {
    let films = Shelf::films(pool).await;
    let shows = films.other("tvshows", "/series").await;
    films.store(FILE, WRONG).await.unwrap();
    shows.store_series(FOLDER, US, &[(1, 1)]).await;
    let before = async |shelf: &Shelf, path: &str| {
        shelf.matches.before(shelf.library, path).await.unwrap()
    };
    for (shelf, kind, own, path, copy, tmdb_id) in [
        (&films, "movies", "/films", FILE, COPY, WRONG),
        (&shows, "tvshows", "/series", FOLDER, "/more/The Office", US),
    ] {
        // While the library has both folders, these can be two titles.
        shelf.have(&[own, "/more"]).await;
        assert_eq!(before(shelf, copy).await, None, "{kind}");
        shelf.have(&["/more"]).await;
        assert_eq!(before(shelf, copy).await, Some(tmdb_id), "{kind}");
        let other = shelf.other(kind, own).await;
        assert_eq!(before(&other, path).await, Some(tmdb_id), "{kind}");
    }

    // It was on two disks, with a title each.
    let another = "/third/The Fall/The Fall.mkv";
    films.store(another, RIGHT).await.unwrap();
    assert_eq!(before(&films, COPY).await, None);
}

/// Nothing in it has to have changed since the library had it before.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_folder_that_comes_back_is_read_again(pool: PgPool) {
    let shelf = Shelf::films(pool.clone()).await;
    // The name of another folder can begin like that of this one.
    shelf.have(&["/films", "/films 2"]).await;
    for folder in ["/films", "/films/The Fall", "/films 2/The Fall"] {
        shelf.scanned(folder).await;
    }
    shelf.have(&["/films 2"]).await;
    shelf.have(&["/films 2", "/films"]).await;
    let known: Vec<String> =
        sqlx::query_scalar("SELECT folder_path_norm FROM scan_cursors")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(known, ["/films 2/The Fall"]);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn two_scans_that_share_out_films_never_wait_for_each_other(
    pool: PgPool,
) {
    let shelf = Shelf::films(pool.clone()).await;
    let other = shelf.other("movies", "/other").await;
    shelf.store(FILE, RIGHT).await.unwrap();
    shelf.have(&["/empty"]).await;
    other.have(&["/other", "/films"]).await;
    let file = format!("media_files WHERE file_path='{FILE}'");
    let later = ["catalog_index_state", "movie_references", "users"];
    let media = PostgresMediaRepository::new(pool.clone());
    let empty = ["/empty".to_owned()];
    let miss = media.miss_outside(shelf.library, &empty, &empty);
    let missed = beside(&pool, &file, &later, miss).await;
    assert_eq!(missed.unwrap(), 1);
    let now = Utc::now() + Duration::from_secs(60);
    let gone = media.list_missing_before(now, None, 9, true).await.unwrap();
    let leave = media.tombstone_missing(&gone, now, "missing");
    let left = beside(&pool, &file, &later, leave).await;
    assert_eq!(left.unwrap().len(), 1);
    let store = other.store(FILE, RIGHT);
    beside(&pool, &file, &later, store).await.unwrap();
}

/// They are taken some at a time, so that nobody waits long for the catalog.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_folder_with_many_films_is_missed_as_a_whole(pool: PgPool) {
    let shelf = Shelf::films(pool.clone()).await;
    shelf.run("INSERT INTO media_files(library_id,media_id,media_type,file_path,filename,file_size) SELECT id,uuidv7(),'movie','/gone/'||n,n,1 FROM libraries,generate_series(1,600) AS n", &[]).await;
    let media = PostgresMediaRepository::new(pool);
    let folders = ["/films".to_owned()];
    let missed = media.miss_outside(shelf.library, &folders, &folders).await;
    assert_eq!(missed.unwrap(), 600);
}

const FOLDER: &str = "/series/The Office";

/// The seasons that a series has at TMDB, with so many episodes each.
fn seasons(tmdb_id: u64, all: &[(u16, u16)]) -> Vec<FoundSeason> {
    let season = |&(number, count): &(u16, u16)| FoundSeason {
        details: SeasonDetails {
            id: tmdb_id * 100 + u64::from(number),
            season_number: number,
            name: format!("Season {number} of {tmdb_id}"),
            ..SeasonDetails::default()
        },
        episodes: (1..=count)
            .map(|episode| EpisodeDetails {
                id: tmdb_id * 10_000 + u64::from(number * 100 + episode),
                season_number: number,
                episode_number: episode,
                name: format!("{tmdb_id} S{number}E{episode}"),
                ..EpisodeDetails::default()
            })
            .collect(),
    };
    all.iter().map(season).collect()
}

impl Shelf {
    fn series(&self, tmdb_id: u64) -> Series {
        let name = format!("Series {tmdb_id}");
        Series {
            id: SeriesID::new(),
            library_id: self.library,
            tmdb_id,
            title: SeriesTitle::new(name.clone()).unwrap(),
            details: EnhancedSeriesDetails {
                episode_run_time: Vec::new(),
                original_language: None,
                metadata_coverage: Vec::new(),
                id: tmdb_id,
                name,
                original_name: None,
                overview: None,
                first_air_date: None,
                last_air_date: None,
                number_of_seasons: None,
                number_of_episodes: None,
                available_seasons: None,
                available_episodes: None,
                vote_average: None,
                vote_count: None,
                popularity: None,
                content_rating: None,
                content_ratings: Vec::new(),
                release_dates: Vec::new(),
                genres: Vec::new(),
                networks: Vec::new(),
                origin_countries: Vec::new(),
                spoken_languages: Vec::new(),
                production_companies: Vec::new(),
                production_countries: Vec::new(),
                homepage: None,
                status: None,
                tagline: None,
                in_production: None,
                poster_path: None,
                backdrop_path: None,
                logo_path: None,
                primary_poster_iid: Some(self.poster),
                primary_backdrop_iid: None,
                images: MediaImages::default(),
                cast: Vec::new(),
                crew: Vec::new(),
                videos: Vec::new(),
                keywords: Vec::new(),
                external_ids: ExternalIds::default(),
                alternative_titles: Vec::new(),
                translations: Vec::new(),
                episode_groups: Vec::new(),
                recommendations: Vec::new(),
                similar: Vec::new(),
            },
            endpoint: SeriesURL::from_string("/series".into()),
            discovered_at: Utc::now(),
            created_at: Utc::now(),
            theme_color: None,
        }
    }

    /// Stores the folder of a series with these files as a scan does.
    async fn store_series(
        &self,
        folder: &str,
        tmdb_id: u64,
        files: &[(u16, u16)],
    ) -> Uuid {
        let series = self.series(tmdb_id);
        let id = self.titles.store_series_reference(&series).await.unwrap();
        let id = id.to_uuid();
        for &(season, number) in files {
            let series = (id, tmdb_id);
            self.store_episodes(folder, series, season, &[number]).await;
        }
        sqlx::query("INSERT INTO series_scan_state(library_id,series_root_path,status,series_id) VALUES($1,$2,'resolved',$3) ON CONFLICT(library_id,series_root_path) DO UPDATE SET series_id=EXCLUDED.series_id")
            .bind(self.library.to_uuid())
            .bind(folder)
            .bind(id)
            .execute(&self.pool)
            .await
            .unwrap();
        id
    }

    /// Stores a file of a series with all the episodes that are in it.
    async fn store_episodes(
        &self,
        folder: &str,
        (series, tmdb_id): (Uuid, u64),
        season: u16,
        numbers: &[u16],
    ) {
        let titles = &self.titles;
        let (first, last) = (numbers[0], numbers[numbers.len() - 1]);
        let found = seasons(tmdb_id, &[(season, last)]).remove(0);
        let reference = SeasonReference {
            id: SeasonID::new(),
            library_id: self.library,
            season_number: season.into(),
            series_id: SeriesID(series),
            tmdb_series_id: tmdb_id,
            details: found.details,
            endpoint: SeasonURL::from_string("/season".into()),
            discovered_at: Utc::now(),
            created_at: Utc::now(),
            theme_color: None,
        };
        let season_id =
            titles.store_season_reference(&reference).await.unwrap();
        let name: String = numbers
            .iter()
            .map(|number| format!("E{number:02}"))
            .collect();
        let path = format!("{folder}/Season {season}/S{season:02}{name}.mkv");
        let source = json!({
            "address": {
                "kind": "numbered", "season": season, "first": first,
                "last": last,
            },
            "order": "tmdb-aired",
            "sidecar": null,
        });
        let file = self.file(MediaID::Episode(EpisodeID::new()), &path);
        let episode = |&number: &u16| EpisodeReference {
            id: EpisodeID::new(),
            library_id: self.library,
            episode_number: number.into(),
            season_number: season.into(),
            season_id: SeasonID(season_id.to_uuid()),
            series_id: SeriesID(series),
            tmdb_series_id: tmdb_id,
            details: found.episodes[usize::from(number) - 1].clone(),
            endpoint: EpisodeURL::from_string("/episode".into()),
            file: file.clone(),
            discovered_at: Utc::now(),
            created_at: Utc::now(),
        };
        let episodes: Vec<_> = numbers.iter().map(episode).collect();
        titles
            .store_episode_bundle(&episodes, Some(&source), None)
            .await
            .unwrap();
    }

    async fn retitle(&self, tmdb_id: u64, all: &[(u16, u16)]) -> Uuid {
        self.retitle_folder(FOLDER, tmdb_id, all).await
    }

    async fn retitle_folder(
        &self,
        folder: &str,
        tmdb_id: u64,
        all: &[(u16, u16)],
    ) -> Uuid {
        let (series, seasons) = (self.series(tmdb_id), seasons(tmdb_id, all));
        let found = FoundSeries {
            folder,
            series: &series,
            seasons: &seasons,
        };
        self.titles.retitle_series(&found).await.unwrap().to_uuid()
    }

    async fn watch_episode(
        &self,
        who: Uuid,
        series: u64,
        (season, number): (u16, u16),
        position: i32,
        completed: bool,
    ) {
        let sql = format!(
            "INSERT INTO user_episode_state(user_id,tmdb_series_id,season_number,episode_number,position,duration,last_watched,is_completed) VALUES($1,{series},{season},{number},{position},1800,{position},{completed})"
        );
        self.run(&sql, &[who]).await;
    }

    /// Season, episode, position and whether it was seen to the end.
    async fn states(
        &self,
        who: Uuid,
        series: u64,
    ) -> Vec<(i16, i16, f32, bool)> {
        sqlx::query_as("SELECT season_number,episode_number,s.position,s.is_completed FROM user_episode_state s JOIN user_resume_episodes r USING(user_id,tmdb_series_id,season_number,episode_number,position,is_completed) WHERE user_id=$1 AND tmdb_series_id=$2 ORDER BY 1,2")
            .bind(who)
            .bind(series as i64)
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    async fn episode(
        &self,
        series: Uuid,
        (season, number): (u16, u16),
    ) -> Uuid {
        sqlx::query_scalar("SELECT id FROM episode_references WHERE series_id=$1 AND season_number=$2 AND episode_number=$3")
            .bind(series)
            .bind(season as i16)
            .bind(number as i16)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn season(&self, series: Uuid, number: i16) -> Uuid {
        sqlx::query_scalar("SELECT id FROM season_references WHERE series_id=$1 AND season_number=$2")
            .bind(series)
            .bind(number)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// A series, its seasons and its episodes.
    async fn parts(&self, series: Uuid) -> Vec<Uuid> {
        sqlx::query_scalar("SELECT id FROM (SELECT id,-1 AS season,-1 AS number FROM series WHERE id=$1 UNION ALL SELECT id,season_number,-1 FROM season_references WHERE series_id=$1 UNION ALL SELECT id,season_number,episode_number FROM episode_references WHERE series_id=$1) part ORDER BY season,number")
            .bind(series)
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    /// Somebody is in the middle of an episode. This says which one it is in
    /// the library, and at TMDB.
    async fn begin_episode(
        &self,
        who: Uuid,
        series: Uuid,
        (season, number): (u16, u16),
    ) -> Uuid {
        let episode = self.episode(series, (season, number)).await;
        self.run("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,3,600,1800,600,1)", &[who, episode]).await;
        self.run("INSERT INTO user_episode_state(user_id,tmdb_series_id,season_number,episode_number,position,duration,last_watched,is_completed,last_media_uuid) SELECT $1,tmdb_series_id,season_number,episode_number,600,1800,600,false,id FROM episode_references WHERE id=$2", &[who, episode]).await;
        episode
    }

    /// Somebody has seen an episode to the end.
    async fn finish_episode(
        &self,
        who: Uuid,
        series: Uuid,
        (season, number): (u16, u16),
    ) -> Uuid {
        let episode = self.episode(series, (season, number)).await;
        self.run("INSERT INTO user_completed_media(user_id,media_uuid,media_type,completed_at) VALUES($1,$2,3,7)", &[who, episode]).await;
        self.run("INSERT INTO user_episode_state(user_id,tmdb_series_id,season_number,episode_number,position,duration,last_watched,is_completed,last_media_uuid) SELECT $1,tmdb_series_id,season_number,episode_number,1800,1800,700,true,id FROM episode_references WHERE id=$2", &[who, episode]).await;
        let key = format!("episode:{US}:{season}:{number}");
        self.saw(who, json!({"Episode": episode}), &key).await;
        episode
    }
}

const US: u64 = 2316;
const UK: u64 = 2996;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_series_changes_with_all_its_episodes(pool: PgPool) {
    let shelf = Shelf::of(pool, "tvshows", "/series").await;
    let ann = shelf.ann;
    let files = [(1, 1), (1, 2), (3, 1)];
    let series = shelf.store_series(FOLDER, US, &files).await;
    shelf.doubt(Subject::Series, FOLDER, US).await;
    shelf.watch_episode(ann, US, (1, 1), 1700, true).await;
    shelf.watch_episode(ann, US, (1, 2), 600, false).await;
    shelf.watch_episode(ann, US, (3, 1), 300, false).await;
    let first = shelf.episode(series, (1, 1)).await;
    let key = format!("episode:{US}:1:1");
    shelf.saw(ann, json!({"Episode": first}), &key).await;
    let shows = shelf.collect("shows", "series", &[series]).await;
    let before = shelf.everything().await;

    // The other one has only two seasons, so that a file is left over.
    shelf.choose(Subject::Series, FOLDER, UK).await;
    let now = shelf.retitle(UK, &[(1, 6), (2, 6)]).await;
    assert_eq!(now, series);
    let after = shelf.everything().await;
    assert_eq!(after["series"][0][1], json!(UK));
    let names: Vec<_> = after["episodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|episode| episode[5].as_str().unwrap())
        .collect();
    assert_eq!(names, ["2996 S1E1", "2996 S1E2"]);
    assert_eq!(shelf.episode(series, (1, 1)).await, first);
    assert_eq!(
        shelf.states(ann, UK).await,
        [(1, 1, 1700.0, true), (1, 2, 600.0, false)]
    );
    assert_eq!(shelf.states(ann, US).await, [(3, 1, 300.0, false)]);
    let key = format!("v1:tmdb:episode:{UK}:1:1");
    assert_eq!(shelf.seen(ann).await, [(key, 1)]);
    assert_eq!(shelf.members(shows).await, [series]);

    let (said, all) = shelf.go_back(Subject::Series, FOLDER).await;
    let us = [(1, 6), (3, 25)];
    assert_eq!(shelf.retitle(US, &us).await, series);
    shelf.verdicts.forget(&said, &all).await.unwrap();
    // The next scan finds the file that was left over.
    shelf.store_series(FOLDER, US, &files[2..]).await;
    assert_eq!(shelf.everything().await, before);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_folder_joins_the_series_that_is_there(pool: PgPool) {
    let shelf = Shelf::of(pool, "tvshows", "/series").await;
    let ann = shelf.ann;
    let there = "/series/The Office (UK)";
    let right = shelf.store_series(there, UK, &[(1, 1)]).await;
    let files = [(1, 1), (1, 2)];
    let wrong = shelf.store_series(FOLDER, US, &files).await;
    shelf.doubt(Subject::Series, FOLDER, US).await;
    shelf.watch_episode(ann, US, (1, 1), 900, false).await;
    shelf.watch_episode(ann, UK, (1, 1), 100, false).await;
    shelf.watch_episode(ann, US, (1, 2), 200, false).await;
    let shows = shelf.collect("shows", "series", &[wrong]).await;
    let second = shelf.episode(wrong, (1, 2)).await;
    let before = shelf.everything().await;

    shelf.choose(Subject::Series, FOLDER, UK).await;
    assert_eq!(shelf.retitle(UK, &[(1, 6)]).await, right);
    let after = shelf.everything().await;
    assert_eq!(after["series"].as_array().unwrap().len(), 1);
    let episodes = after["episodes"].as_array().unwrap();
    assert_eq!(episodes.len(), 3, "the first episode has two files");
    assert_eq!(shelf.episode(right, (1, 2)).await, second);
    assert_eq!(
        shelf.states(ann, UK).await,
        [(1, 1, 900.0, false), (1, 2, 200.0, false)]
    );
    assert!(shelf.states(ann, US).await.is_empty());
    assert_eq!(shelf.members(shows).await, [right]);

    let (said, all) = shelf.go_back(Subject::Series, FOLDER).await;
    assert_eq!(shelf.retitle(US, &[(1, 6)]).await, wrong);
    shelf.verdicts.forget(&said, &all).await.unwrap();
    assert_eq!(shelf.everything().await, before);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn seasons_and_episodes_in_collections_join_as_well(pool: PgPool) {
    let shelf = Shelf::of(pool, "tvshows", "/series").await;
    let there = "/series/The Office (UK)";
    let right = shelf.store_series(there, UK, &[(1, 1)]).await;
    let files = [(1, 1), (1, 2), (2, 1)];
    let wrong = shelf.store_series(FOLDER, US, &files).await;
    shelf.doubt(Subject::Series, FOLDER, US).await;
    // The other series has the first episode and the first season as well.
    let pilot = shelf.episode(right, (1, 1)).await;
    let uk = shelf.season(right, 1).await;
    let first = shelf.episode(wrong, (1, 1)).await;
    let second = shelf.episode(wrong, (1, 2)).await;
    let us = [shelf.season(wrong, 1).await, shelf.season(wrong, 2).await];
    let one = shelf.collect("one", "episode", &[first, second]).await;
    let both = shelf.collect("both", "episode", &[first, pilot]).await;
    let seasons = shelf.collect("seasons", "season", &us).await;
    let known = [us[0], us[1], uk];
    let all = shelf.collect("all seasons", "season", &known).await;

    shelf.choose(Subject::Series, FOLDER, UK).await;
    shelf.retitle(UK, &[(1, 6), (2, 6)]).await;
    let next = shelf.season(right, 2).await;
    assert_eq!(shelf.members(one).await, [pilot, second]);
    assert_eq!(shelf.members(both).await, [pilot]);
    assert_eq!(shelf.members(seasons).await, [uk, next]);
    assert_eq!(shelf.members(all).await, [next, uk]);

    // What was gone comes back with another id.
    let (said, places) = shelf.go_back(Subject::Series, FOLDER).await;
    assert_eq!(shelf.retitle(US, &[(1, 6), (2, 22)]).await, wrong);
    shelf.verdicts.forget(&said, &places).await.unwrap();
    let first = shelf.episode(wrong, (1, 1)).await;
    let us = [shelf.season(wrong, 1).await, shelf.season(wrong, 2).await];
    assert_eq!(shelf.members(one).await, [first, second]);
    assert_eq!(shelf.members(both).await, [first, pilot]);
    assert_eq!(shelf.members(seasons).await, us);
    assert_eq!(shelf.members(all).await, [us[0], us[1], uk]);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_series_on_two_disks_changes_and_comes_back_on_both(pool: PgPool) {
    let shelf = Shelf::of(pool, "tvshows", "/series").await;
    shelf.add_disk().await;
    let ann = shelf.ann;
    let more = "/more/The Office";
    let series = shelf.store_series(FOLDER, US, &[(1, 1)]).await;
    assert_eq!(shelf.store_series(more, US, &[(1, 2)]).await, series);
    for folder in [FOLDER, more] {
        shelf.doubt(Subject::Series, folder, US).await;
    }
    shelf.watch_episode(ann, US, (1, 1), 1700, true).await;
    shelf.watch_episode(ann, US, (1, 2), 600, false).await;
    let first = shelf.episode(series, (1, 1)).await;
    let key = format!("episode:{US}:1:1");
    shelf.saw(ann, json!({"Episode": first}), &key).await;
    let shows = shelf.collect("shows", "series", &[series]).await;
    let before = shelf.everything().await;

    let seasons = [(1, 6)];
    shelf.choose(Subject::Series, FOLDER, UK).await;
    assert!(shelf.waiting().await.is_empty());
    let right = shelf.retitle(UK, &seasons).await;
    assert_ne!(right, series, "the other folder still has it");
    assert_eq!(shelf.retitle_folder(more, UK, &seasons).await, right);
    let after = shelf.everything().await;
    assert_eq!(after["series"].as_array().unwrap().len(), 1);
    assert_eq!(shelf.members(shows).await, [right]);

    // What changed last goes back first.
    let (said, all) = shelf.go_back(Subject::Series, more).await;
    let folders: Vec<_> = all.iter().map(|one| one.path.as_str()).collect();
    assert_eq!(folders, [more, FOLDER]);
    for folder in folders {
        let now = shelf.retitle_folder(folder, US, &seasons).await;
        assert_eq!(now, series);
    }
    shelf.verdicts.forget(&said, &all).await.unwrap();
    assert_eq!(shelf.everything().await, before);
    assert_eq!(shelf.waiting().await, [more, FOLDER]);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_folder_that_nothing_fitted_leaves_the_library_again(pool: PgPool) {
    let shelf = Shelf::of(pool, "tvshows", "/series").await;
    shelf.doubt(Subject::Series, FOLDER, UK).await;
    let before = shelf.everything().await;

    shelf.choose(Subject::Series, FOLDER, UK).await;
    shelf.store_series(FOLDER, UK, &[(1, 1), (1, 2)]).await;
    let (said, all) = shelf.go_back(Subject::Series, FOLDER).await;
    assert_eq!(said.was, None);
    shelf.verdicts.forget(&said, &all).await.unwrap();
    assert_eq!(shelf.everything().await, before);
    let (status, series): (String, Option<Uuid>) =
        sqlx::query_as("SELECT status::text,series_id FROM series_scan_state")
            .fetch_one(&shelf.pool)
            .await
            .unwrap();
    assert_eq!((status.as_str(), series), ("failed", None));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_decision_about_a_series_takes_its_folder_last(pool: PgPool) {
    let shelf = Shelf::of(pool, "tvshows", "/series").await;
    shelf.add_disk().await;
    let more = "/more/The Office";
    shelf.store_series(FOLDER, US, &[(1, 1)]).await;
    shelf.choose(Subject::Series, FOLDER, UK).await;
    // Nobody knew that it is on this disk as well.
    shelf.store_series(more, US, &[(1, 2)]).await;
    for folder in [FOLDER, more] {
        shelf.scanned(folder).await;
    }

    // Without a file of its own, a decision is all that they both take first.
    let (verdict, folders) = ("match_verdicts", ["scan_cursors"]);
    let choose = shelf.choose(Subject::Series, FOLDER, 7);
    beside(&shelf.pool, verdict, &folders, choose).await;
    let (said, all) = shelf.said(Subject::Series, FOLDER).await;
    let go_back = shelf.verdicts.go_back(&said, &all);
    beside(&shelf.pool, verdict, &folders, go_back)
        .await
        .unwrap();
    let forget = shelf.verdicts.forget(&said, &all);
    beside(&shelf.pool, verdict, &folders, forget)
        .await
        .unwrap();
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn the_seasons_of_a_folder_are_found_among_many_episodes(pool: PgPool) {
    let shelf = Shelf::of(pool, "tvshows", "/series").await;
    let files = [(1, 1), (3, 1), (3, 2)];
    let series = shelf.store_series(FOLDER, US, &files).await;
    let other = shelf.store_series("/series/Other", UK, &[(2, 1)]).await;
    // Another version of these is played, so that the folder has only copies.
    shelf.run("UPDATE episode_references SET file_id=(SELECT file_id FROM episode_references WHERE series_id=$2) WHERE series_id=$1 AND season_number=3", &[series, other]).await;
    shelf.run("WITH files AS (INSERT INTO media_files(library_id,media_id,media_type,file_path,filename,file_size) SELECT library_id,uuidv7(),'episode','/series/Other/'||n,n,1 FROM series,generate_series(1,20000) AS n WHERE id=$1 RETURNING id,filename) INSERT INTO episode_references(series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) SELECT season.series_id,season.id,files.id,2,1+files.filename::integer,season.tmdb_series_id FROM files,season_references season WHERE season.series_id=$1", &[other]).await;
    shelf.run("INSERT INTO media_files(library_id,media_id,media_type,file_path,filename,file_size) SELECT library_id,uuidv7(),'episode','/series/The Office/'||n,n,1 FROM series,generate_series(1,2000) AS n WHERE id=$1", &[series]).await;
    shelf
        .run("ANALYZE media_files,episode_references", &[])
        .await;
    let seasons = shelf.titles.seasons_in_folder(shelf.library, FOLDER);
    let seasons = tokio::time::timeout(Duration::from_secs(5), seasons).await;
    assert_eq!(seasons.expect("it takes no time").unwrap(), [1, 3]);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_series_goes_to_another_library_with_all_that_is_about_it(
    pool: PgPool,
) {
    let shelf = Shelf::of(pool, "tvshows", "/series").await;
    let other = shelf.other("tvshows", "/other").await;
    let ann = shelf.ann;
    let store = async |shelf: &Shelf| {
        let files = [(1, 1), (1, 2), (3, 1)];
        let series = shelf.store_series(FOLDER, US, &files).await;
        // One file has two episodes.
        shelf.store_episodes(FOLDER, (series, US), 2, &[1, 2]).await;
        series
    };
    let series = store(&shelf).await;
    let first = shelf.finish_episode(ann, series, (1, 1)).await;
    let last = shelf.begin_episode(ann, series, (2, 2)).await;
    let seasons =
        [shelf.season(series, 1).await, shelf.season(series, 2).await];
    shelf.collect("shows", "series", &[series]).await;
    shelf.collect("seasons", "season", &seasons).await;
    shelf.collect("episodes", "episode", &[first, last]).await;
    shelf.play(ann).await;
    shelf.add_subtitles().await;
    shelf.choose(Subject::Series, FOLDER, US).await;
    let before = shelf.everything().await;
    let parts = shelf.parts(series).await;
    shelf.doubt(Subject::Series, FOLDER, US).await;
    let since = "UPDATE series SET discovered_at='2020-01-01'";
    shelf.run(since, &[]).await;

    // There and back.
    for (from, to, folders, is_back) in [
        (&shelf, &other, ["/other", "/series"], false),
        (&other, &shelf, ["/empty", "/series"], true),
    ] {
        from.have(&["/nothing"]).await;
        if is_back {
            // It was in neither of them for a while.
            shelf.run("UPDATE media_files SET is_available=false,tombstoned_at=now()", &[]).await;
        }
        to.have(&folders).await;
        let chosen = to.matches.chosen(to.library, Subject::Series, FOLDER);
        assert_eq!(chosen.await.unwrap(), Some(US));
        let series = store(to).await;
        let now = to.parts(series).await;
        assert_eq!(now.len(), parts.len());
        let mut moved: Vec<_> = parts.iter().copied().zip(now).collect();
        moved.push((shelf.library.to_uuid(), to.library.to_uuid()));
        assert_eq!(to.everything().await, instead(&before, &moved));
        assert_eq!(to.catalog().await.len(), 5);
        assert!(from.catalog().await.is_empty());
        // What the other one knew of the folder names a series that is gone.
        let known: Vec<Uuid> =
            sqlx::query_scalar("SELECT library_id FROM series_scan_state")
                .fetch_all(&shelf.pool)
                .await
                .unwrap();
        assert_eq!(known, [to.library.to_uuid()]);
        // It is not new there.
        let is_old: bool =
            sqlx::query_scalar("SELECT discovered_at='2020-01-01' FROM series")
                .fetch_one(&shelf.pool)
                .await
                .unwrap();
        assert!(is_old);
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn one_of_two_folders_of_a_series_goes_to_another_library(pool: PgPool) {
    let shelf = Shelf::of(pool, "tvshows", "/series").await;
    shelf.add_disk().await;
    let other = shelf.other("tvshows", "/other").await;
    let ann = shelf.ann;
    let more = "/more/The Office";
    let store_more = async |shelf: &Shelf| {
        let series = shelf.store_series(more, US, &[(2, 1)]).await;
        shelf.store_episodes(more, (series, US), 1, &[1, 2]).await;
        series
    };
    let series = shelf.store_series(FOLDER, US, &[(1, 1)]).await;
    assert_eq!(store_more(&shelf).await, series);
    shelf.choose(Subject::Series, more, US).await;
    let pilot = shelf.finish_episode(ann, series, (1, 1)).await;
    shelf.begin_episode(ann, series, (1, 2)).await;
    let next = shelf.episode(series, (2, 1)).await;
    let first = shelf.season(series, 1).await;
    let second = shelf.season(series, 2).await;
    let shows = shelf.collect("shows", "series", &[series]).await;
    let seasons = shelf.collect("seasons", "season", &[first, second]).await;
    let episodes = shelf.collect("episodes", "episode", &[pilot, next]).await;
    shelf.play(ann).await;
    let once = [(format!("v1:tmdb:episode:{US}:1:1"), 1)];

    shelf.have(&["/series"]).await;
    other.have(&["/other", "/more"]).await;
    // Somebody had chosen the title for both folders.
    for (shelf, folder) in [(&shelf, FOLDER), (&other, more)] {
        let series = Subject::Series;
        let chosen = shelf.matches.chosen(shelf.library, series, folder);
        assert_eq!(chosen.await.unwrap(), Some(US));
    }
    let there = store_more(&other).await;
    let stays = format!("{US} 1 1 {FOLDER}/Season 1/S01E01.mkv");
    assert_eq!(shelf.catalog().await, [stays]);
    let both = format!("{more}/Season 1/S01E01E02.mkv");
    let went = [
        format!("{US} 1 1 {both}"),
        format!("{US} 1 2 {both}"),
        format!("{US} 2 1 {more}/Season 2/S02E01.mkv"),
    ];
    assert_eq!(other.catalog().await, went);
    // The first episode is in both of them, and it was seen once.
    let all = shelf.everything().await;
    let ids = |all: &Value, what: &str, key: &str| -> Vec<Uuid> {
        let rows = all[what].as_array().into_iter().flatten();
        let id = |row: &Value| row[key].as_str().unwrap().parse().unwrap();
        rows.map(id).collect()
    };
    let there_too = other.episode(there, (1, 1)).await;
    let mut seen = ids(&all, "completed", "media_uuid");
    seen.sort();
    let mut expected = [pilot, there_too];
    expected.sort();
    assert_eq!(seen, expected);
    assert_eq!(shelf.seen(ann).await, once);
    let begun = other.episode(there, (1, 2)).await;
    assert_eq!(ids(&all, "progress", "media_uuid"), [begun]);
    // This is what goes on when somebody presses play.
    assert_eq!(ids(&all, "state", "last_media_uuid"), [pilot, begun]);
    assert_eq!(shelf.members(shows).await, [series]);
    let second = other.season(there, 2).await;
    assert_eq!(shelf.members(seasons).await, [first, second]);
    let next = other.episode(there, (2, 1)).await;
    assert_eq!(shelf.members(episodes).await, [pilot, next]);

    // The other folder follows.
    shelf.have(&["/empty"]).await;
    other.have(&["/other", "/more", "/series"]).await;
    let joins = other.store_series(FOLDER, US, &[(1, 1)]).await;
    assert_eq!(joins, there);
    assert!(shelf.catalog().await.is_empty());
    assert_eq!(other.catalog().await.len(), 4);
    let all = shelf.everything().await;
    assert_eq!(all["series"].as_array().unwrap().len(), 1);
    assert_eq!(ids(&all, "completed", "media_uuid"), [there_too]);
    let played = [there_too, begun];
    assert_eq!(ids(&all, "state", "last_media_uuid"), played);
    assert_eq!(shelf.seen(ann).await, once);
    assert_eq!(shelf.members(shows).await, [there]);
    let first = other.season(there, 1).await;
    assert_eq!(shelf.members(seasons).await, [first, second]);
    assert_eq!(shelf.members(episodes).await, [there_too, next]);
    let history = all["history"].as_array().unwrap();
    assert!(history.iter().all(|entry| {
        entry[1] == json!(there) && entry[2] == json!(other.library)
    }));
}

/// The last files can take an hour to get there, and some never do.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_series_goes_before_its_last_file(pool: PgPool) {
    let shelf = Shelf::of(pool, "tvshows", "/series").await;
    let other = shelf.other("tvshows", "/other").await;
    let files = [(1, 1), (1, 2), (1, 3)];
    let series = shelf.store_series(FOLDER, US, &files).await;
    let shows = shelf.collect("shows", "series", &[series]).await;
    shelf.play(shelf.ann).await;

    shelf.have(&["/empty"]).await;
    other.have(&["/other", "/series"]).await;
    let there = other.store_series(FOLDER, US, &files[..1]).await;
    assert_eq!(shelf.members(shows).await, [series]);
    shelf
        .run("UPDATE media_files SET missing_since=now()", &[])
        .await;
    other.store_series(FOLDER, US, &files[1..2]).await;
    assert_eq!(shelf.members(shows).await, [there]);
    let all = shelf.everything().await;
    let history = all["history"].as_array().unwrap();
    assert!(history.iter().all(|entry| entry[1] == json!(there)));
    // It can still be played.
    let last = format!("{US} 1 3 {FOLDER}/Season 1/S01E03.mkv");
    assert_eq!(shelf.catalog().await, [last]);
}

/// A third library can have the old one as well, and what people watched counts
/// for all of them.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_folder_can_be_another_series_in_its_new_library(pool: PgPool) {
    let shelf = Shelf::of(pool, "tvshows", "/series").await;
    let other = shelf.other("tvshows", "/other").await;
    let third = shelf.other("tvshows", "/third").await;
    shelf.store_series(FOLDER, US, &[(1, 1)]).await;
    third.store_series("/third/The Office", US, &[(1, 1)]).await;
    let ann = shelf.ann;
    shelf.watch_episode(ann, US, (1, 1), 600, false).await;

    shelf.have(&["/empty"]).await;
    other.have(&["/other", "/series"]).await;
    other.store_series(FOLDER, UK, &[(1, 1)]).await;
    for series in [US, UK] {
        let seen = [(1, 1, 600.0, false)];
        assert_eq!(shelf.states(ann, series).await, seen, "{series}");
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn what_is_outside_of_all_folders_is_missed_and_forgotten(pool: PgPool) {
    let shelf = Shelf::of(pool.clone(), "tvshows", "/series").await;
    // The name of a folder can begin like that of another one.
    let folders = ["/more/", "/series/The Off"];
    shelf.have(&folders).await;
    let more = "/more/The Office";
    for folder in [FOLDER, more] {
        shelf.store_series(folder, US, &[(1, 1)]).await;
        shelf.scanned(folder).await;
        shelf.doubt(Subject::Series, folder, US).await;
        sqlx::query("INSERT INTO media_problems(library_id,path,code,kind,message,source,finding) VALUES($1,$2,'folder_unreadable','unreadable','','',true)")
            .bind(shelf.library.to_uuid())
            .bind(folder)
            .execute(&pool)
            .await
            .unwrap();
    }

    let left = async |sql: &str| -> Vec<String> {
        sqlx::query_scalar(sql).fetch_all(&pool).await.unwrap()
    };
    let folders = folders.map(String::from);
    let media = PostgresMediaRepository::new(pool.clone());
    let miss = async |roots: &[String]| {
        let missed = media.miss_outside(shelf.library, roots, &folders).await;
        missed.unwrap()
    };
    let cursors = "SELECT folder_path_norm FROM scan_cursors ORDER BY 1";
    let problems =
        "SELECT path FROM media_problems WHERE resolved_at IS NULL ORDER BY 1";
    let states = "SELECT series_root_path FROM series_scan_state ORDER BY 1";
    let decisions = "SELECT path FROM match_decisions ORDER BY 1";
    let all = [cursors, problems, states, decisions];

    // Somebody has given the library another folder since the scan looked.
    assert_eq!(miss(&folders[..1]).await, 0);
    for sql in all {
        assert_eq!(left(sql).await, [more, FOLDER], "{sql}");
    }

    for missed in [1, 0] {
        assert_eq!(miss(&folders).await, missed);
    }
    let missing =
        "SELECT file_path FROM media_files WHERE missing_since IS NOT NULL";
    let gone = format!("{FOLDER}/Season 1/S01E01.mkv");
    assert_eq!(left(missing).await, [gone.as_str()]);
    for sql in [cursors, problems] {
        assert_eq!(left(sql).await, [more], "{sql}");
    }
    // For a while they can still be played, and a series that comes back is as
    // it was.
    assert_eq!(shelf.catalog().await.len(), 2);
    for sql in [states, decisions] {
        assert_eq!(left(sql).await, [more, FOLDER], "{sql}");
    }

    let gone = media.mark_unavailable_by_paths(shelf.library, vec![gone], "");
    assert_eq!(gone.await.unwrap(), 1);
    assert_eq!(miss(&folders).await, 0);
    for sql in all {
        assert_eq!(left(sql).await, [more], "{sql}");
    }
}

/// Two disks can have the same titles.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_title_leaves_with_its_last_file(pool: PgPool) {
    let films = Shelf::films(pool.clone()).await;
    let shows = films.other("tvshows", "/series").await;
    let more = "/more/The Office";
    let media = PostgresMediaRepository::new(pool);
    let episode = |folder: &str| format!("{folder}/Season 1/S01E01.mkv");
    // A folder job takes files out by itself if nobody waits for them.
    let leave = async |way: &str, library: LibraryId, file: &str| {
        let count = match way {
            "file" => {
                let files = vec![file.to_owned()];
                media.mark_unavailable_by_paths(library, files, way).await
            }
            "folder" => {
                let folder = Path::new(file).parent().unwrap();
                let folders = vec![folder.to_string_lossy().into_owned()];
                media
                    .mark_unavailable_by_prefixes(library, folders, way)
                    .await
            }
            _ => {
                media.mark_missing(library, &[file.into()]).await.unwrap();
                let now = Utc::now() + Duration::from_secs(60);
                let gone = media.list_missing_before(now, None, 9, true);
                let gone = gone.await.unwrap();
                let gone = media.tombstone_missing(&gone, now, way).await;
                gone.map(|gone| gone.len() as u64)
            }
        };
        assert_eq!(count.unwrap(), 1, "{way}");
    };

    for way in ["file", "folder", "wait"] {
        for (film, folder) in [(COPY, more), (FILE, FOLDER)] {
            films.store(film, RIGHT).await.unwrap();
            shows.store_series(folder, US, &[(1, 1)]).await;
        }
        // This is the disk that was read last.
        leave(way, films.library, FILE).await;
        leave(way, shows.library, &episode(FOLDER)).await;
        assert_eq!(films.catalog().await, [format!("{RIGHT} {COPY}")], "{way}");
        let other = [format!("{US} 1 1 {}", episode(more))];
        assert_eq!(shows.catalog().await, other, "{way}");
        leave(way, films.library, COPY).await;
        leave(way, shows.library, &episode(more)).await;
        assert!(films.catalog().await.is_empty(), "{way}");
        assert!(shows.catalog().await.is_empty(), "{way}");
    }
}
