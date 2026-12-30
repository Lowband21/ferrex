use super::*;
use axum::{Json, Router, http::Uri};
use ferrex_core::{
    database::repositories::catalog::{CatalogFeatures, CatalogSource},
    domain::scan::{
        actors::folder::ScannerFileFilterPolicy,
        catalog::{EpisodeNumber, MediaTools},
        orchestration::catalog::CatalogScanner,
    },
    infra::media::providers::tmdb_api_provider::MetadataChoice,
};
use serde_json::json;
use std::{fs, process::Command, sync::Mutex as StdMutex};

type Calls = Arc<StdMutex<Vec<String>>>;
async fn service() -> (
    Arc<TmdbApiProvider>,
    Calls,
    tokio::task::JoinHandle<std::io::Result<()>>,
) {
    let log = Calls::default();
    let calls = log.clone();
    let routes=Router::new().fallback(move |uri:Uri|{
        let log=calls.clone();
        async move{
            let who=url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
                .find(|(k,_)|k=="query").map(|(_,v)|v.into_owned()).unwrap_or_default();
            // Do not retain a full provider URL or a credential.
            log.lock().unwrap().push(format!("{} {who}",uri.path()).trim().to_string());
            let candidate=|id:u64|json!({"id":id,"name":who,"original_name":"Port","first_air_date":"2021-01-01",
                "poster_path":null,"adult":false,"overview":"","genre_ids":[],"origin_country":["JP"],
                "original_language":"ja","popularity":1.0,"backdrop_path":null,"vote_average":1.0,"vote_count":1});
            Json(match uri.path(){
                "/search/tv" if who=="Incomplete"=>json!({"page":1,"total_results":2,"total_pages":1,"results":[candidate(91)]}),
                "/search/tv" if who=="Truncated"=>json!({"page":1,"total_results":1,"total_pages":0,"results":[candidate(91)]}),
                "/search/tv" if who=="Later"=>json!({"page":2,"total_results":1,"total_pages":1,"results":[candidate(91)]}),
                "/search/tv" if who=="Harbor"=>json!({"page":1,"total_results":1,"total_pages":1,"results":[candidate(91)]}),
                "/search/tv"=>json!({"page":1,"total_results":2,"total_pages":1,"results":[candidate(91),candidate(93)]}),
                "/tv/91"=>json!({"id":91,"name":"Harbor","original_name":"Port","first_air_date":"2021-01-01",
                    "overview":"Stories from a fishing town.","poster_path":"/aaa.jpg","backdrop_path":"/bbb.jpg","production_companies":[{"name":"North"}],
                    "genres":[{"name":"Animation"}],"credits":{"cast":[{"name":"Show Lead"}]},
                    "alternative_titles":{"results":[{"title":"Harbour"}]}}),
                "/tv/91/season/2"=>json!({"season_number":2,"episodes":[
                    {"id":801,"season_number":2,"episode_number":1,"name":"Arrival","overview":"At the quay."},
                    {"id":802,"season_number":2,"episode_number":2,"name":"Night"},
                    {"id":804,"season_number":2,"episode_number":4,"name":"Elsewhere"}
                ]}),
                "/tv/91/season/3"=>json!({"season_number":3,"episodes":[
                    {"id":901,"season_number":3,"episode_number":1,"name":"One"},
                    {"id":901,"season_number":3,"episode_number":2,"name":"Two"}
                ]}),
                "/movie/92"=>json!({"id":92,"title":"Moon","original_title":"Lune","release_date":"2020-03-17","overview":"A satellite.","poster_path":"/../escape.jpg","backdrop_path":"https://outside.invalid/foreign.jpg",
                    "credits":{"cast":[{"name":"Movie Lead"}],"crew":[{"job":"Director","name":"Director One"}]},
                    "genres":[{"name":"Fantasy"}]}),
                _=>json!({})
            })
        }
    });
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider = Arc::new(TmdbApiProvider::new());
    provider.ask_at(&format!("http://{}", socket.local_addr().unwrap()));
    provider.choose(MetadataChoice {
        api_key: Some("local-catalog-fixture".into()),
        ..Default::default()
    });
    let listening =
        tokio::spawn(async move { axum::serve(socket, routes).await });
    (provider, log, listening)
}

#[cfg(target_os = "linux")]
fn bitmap(width: u32) -> Vec<u8> {
    let mut data = std::io::Cursor::new(Vec::new());
    ::image::DynamicImage::new_rgb8(width, 48)
        .write_to(&mut data, ::image::ImageFormat::Png)
        .unwrap();
    data.into_inner()
}

#[cfg(target_os = "linux")]
async fn assets(
    repo: PostgresCatalogRepository,
) -> (
    images::Pictures,
    Calls,
    tokio::task::JoinHandle<std::io::Result<()>>,
) {
    let log = Calls::default();
    let calls = log.clone();
    let routes = Router::new().fallback(move |uri: Uri| {
        let log = calls.clone();
        async move {
            assert!(uri.query().is_none());
            log.lock().unwrap().push(uri.path().to_owned());
            bitmap(if uri.path().starts_with("/w500/") {
                36
            } else {
                96
            })
        }
    });
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let pictures = images::Pictures::test(
        repo,
        &format!("http://{}", socket.local_addr().unwrap()),
    );
    let listening =
        tokio::spawn(async move { axum::serve(socket, routes).await });
    (pictures, log, listening)
}

fn enabled(provider: &Arc<TmdbApiProvider>) -> Arc<dyn AnimeDirectory> {
    Arc::new(Directory {
        provider: provider.clone(),
        repo: None,
        images: None,
        pace: Arc::default(),
    })
}

#[tokio::test]
async fn catalog_review_automatic_refuses_ambiguous_titles_wrong_editions_and_cached_old_answers()
 {
    let lib = LibraryId(Uuid::new_v4());
    let (provider, log, server) = service().await;
    let directory = enabled(&provider);
    for option in [
        AnimeLookup::Local,
        AnimeLookup::Review,
        AnimeLookup::ReviewArtwork,
    ] {
        assert!(directory.begin(lib, option, 1).is_none());
    }
    let mut pass = directory.begin(lib, AnimeLookup::Automatic, 1).unwrap();
    let mut query = AnimeQuery {
        other_names: vec![],
        episode_name: None,
        name: "Twins".into(),
        year: None,
        tmdb: None,
        episode: Some(EpisodeNumber {
            season: 2,
            number: 1,
            tmdb: None,
        }),
    };
    assert!(pass.identify(&query).await.is_err());
    assert!(pass.identify(&query).await.is_err());
    assert_eq!(log.lock().unwrap().len(), 1);
    for name in ["Incomplete", "Truncated", "Later"] {
        let mut partial = query.clone();
        partial.name = name.into();
        assert_eq!(pass.identify(&partial).await, Err(TmdbIssue::Title));
    }
    assert_eq!(log.lock().unwrap().len(), 4);
    query.tmdb = Some(91);
    assert!(pass.identify(&query).await.is_err());
    query.name = "Harbor".into();
    query.year = Some(2019);
    assert!(pass.identify(&query).await.is_err());
    query.year = Some(2021);
    query.episode.as_mut().unwrap().season = 3;
    assert!(pass.identify(&query).await.is_err());
    query.episode.as_mut().unwrap().season = 2;
    query.episode.as_mut().unwrap().tmdb = Some(9000);
    assert!(pass.identify(&query).await.is_err());
    let calls = log.lock().unwrap().len();
    query.episode.as_mut().unwrap().tmdb = Some(801);
    query.episode_name = Some("Night".into());
    assert_eq!(pass.identify(&query).await, Err(TmdbIssue::Identity));
    query.episode_name = Some("Arrival".into());
    query.other_names = vec!["Different Show".into()];
    assert_eq!(pass.identify(&query).await, Err(TmdbIssue::Identity));
    query.other_names = vec!["Port".into()];
    assert_eq!(
        pass.identify(&query).await.unwrap().title.as_deref(),
        Some("Arrival")
    );
    assert_eq!(log.lock().unwrap().len(), calls);
    provider.choose(MetadataChoice::default());
    assert!(pass.identify(&query).await.is_err());
    let mut unconfigured = directory
        .begin(lib, AnimeLookup::AutomaticArtwork, 1)
        .unwrap();
    assert_eq!(
        unconfigured.identify(&query).await,
        Err(TmdbIssue::Credentials)
    );
    server.abort();
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone)]
struct Stalled(Arc<tokio::sync::Notify>);

#[cfg(target_os = "linux")]
impl AnimeDirectory for Stalled {
    fn begin(
        &self,
        _: LibraryId,
        _: AnimeLookup,
        _: i64,
    ) -> Option<Box<dyn AnimePass>> {
        Some(Box::new(self.clone()))
    }
}

#[cfg(target_os = "linux")]
#[async_trait::async_trait]
impl AnimePass for Stalled {
    async fn identify(&mut self, _: &AnimeQuery) -> Lookup<LocalCorrection> {
        self.0.notify_one();
        std::future::pending().await
    }
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone)]
struct Edited {
    provider: Arc<dyn AnimeDirectory>,
    path: std::path::PathBuf,
    library: LibraryId,
}

#[cfg(target_os = "linux")]
impl AnimeDirectory for Edited {
    fn begin(
        &self,
        library: LibraryId,
        _: AnimeLookup,
        _: i64,
    ) -> Option<Box<dyn AnimePass>> {
        assert_eq!(library, self.library);
        Some(Box::new(self.clone()))
    }
}

#[cfg(target_os = "linux")]
#[async_trait::async_trait]
impl AnimePass for Edited {
    async fn identify(
        &mut self,
        query: &AnimeQuery,
    ) -> Lookup<LocalCorrection> {
        if query.tmdb != Some(92) {
            return Err(TmdbIssue::Query);
        }
        let mut pass = self
            .provider
            .begin(self.library, AnimeLookup::Automatic, 1)
            .unwrap();
        let answer = pass.identify(query).await.unwrap();
        fs::write(
            &self.path,
            r#"<movie><title>New Edition</title><year>2025</year></movie>"#,
        )
        .unwrap();
        Ok(answer)
    }
}

#[cfg(target_os = "linux")]
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "runs a local TMDB fixture, ffmpeg and the ordinary mixed scanner"]
async fn catalog_review_automatic_scan_admits_only_verified_files(
    pool: sqlx::PgPool,
) -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let folder = temp.path().canonicalize()?;
    let lib = LibraryId(Uuid::new_v4());
    sqlx::query(
        "INSERT INTO libraries(id,name,library_type,paths)
        VALUES($1,'Releases','mixed_video',ARRAY[$2])",
    )
    .bind(lib.0)
    .bind(folder.to_str().unwrap())
    .execute(&pool)
    .await?;
    let source = CatalogSource {
        id: lib,
        family: LibraryFamily::MixedVideo,
        roots: vec![folder.clone()],
        watch: false,
    };
    let first = folder.join("[Local group] Harbor S02E01 [1080p].mkv");
    assert!(
        Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-nostdin",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=64x36:r=4:d=2",
                "-c:v",
                "mpeg4"
            ])
            .arg(&first)
            .status()?
            .success()
    );
    let others = [
        "Harbor S02E02",
        "Harbor S02E03",
        "Harbor S02E04",
        "Twins S02E01",
        "Later - 013",
        "News S00E02",
        "Archive S01E01-E02",
        "Loose Movie",
        "Moon (2020)",
    ];
    for stem in others {
        fs::copy(&first, folder.join(format!("{stem}.mkv")))?;
    }
    fs::write(
        folder.join("Moon (2020).nfo"),
        r#"<movie><title>Moon</title><year>2020</year><genre>Local genre</genre><uniqueid type="tmdb">92</uniqueid></movie>"#,
    )?;
    fs::write(
        folder.join("Harbor S02E04.nfo"),
        r#"<episodedetails><uniqueid type="tmdb">999</uniqueid></episodedetails>"#,
    )?;
    fs::write(folder.join("Harbor S02E02-poster.png"), bitmap(40))?;
    let repo = PostgresCatalogRepository::new(pool.clone()).with_features(
        CatalogFeatures {
            anime: true,
            ..Default::default()
        },
    );
    let (provider, log, server) = service().await;
    let (images, requests, cdn) = assets(repo.clone()).await;
    let directory = Arc::new(Directory {
        provider: provider.clone(),
        repo: Some(repo.clone()),
        images: Some(images),
        pace: Arc::default(),
    });
    let scanner = CatalogScanner::new(
        repo.clone(),
        ScannerFileFilterPolicy::default(),
        MediaTools::default(),
        Duration::ZERO,
    );
    let online = scanner.clone().with_anime_directory(directory.clone());
    let local = online.full(&source).await?;
    assert!(
        log.lock().unwrap().is_empty() && requests.lock().unwrap().is_empty()
    );
    assert_eq!((local.published, local.awaiting_review), (0, 10));
    let ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT item_id FROM catalog_anime_proposals")
            .fetch_all(&pool)
            .await?;
    sqlx::query(
        "UPDATE libraries SET anime_lookup='review_artwork' WHERE id=$1",
    )
    .bind(lib.0)
    .execute(&pool)
    .await?;
    assert_eq!(online.full(&source).await?.awaiting_review, 10);
    assert!(
        log.lock().unwrap().is_empty() && requests.lock().unwrap().is_empty()
    );
    sqlx::query(
        "UPDATE libraries SET anime_lookup='automatic_artwork' WHERE id=$1",
    )
    .bind(lib.0)
    .execute(&pool)
    .await?;
    let path = folder.join("Moon (2020).nfo");
    let original = fs::read(&path)?;
    let interrupted = scanner.clone().with_anime_directory(Arc::new(Edited {
        provider: enabled(&provider),
        path: path.clone(),
        library: lib,
    }));
    let changed = interrupted.full(&source).await?;
    assert_eq!((changed.published, changed.awaiting_review), (0, 10));
    let held: Uuid = sqlx::query_scalar(
        "SELECT item_id FROM catalog_anime_proposals
        WHERE evidence->>'title'='New Edition'",
    )
    .fetch_one(&pool)
    .await?;
    assert!(ids.contains(&held));
    fs::write(path, original)?;
    log.lock().unwrap().clear();
    let report = online.full(&source).await?;
    assert_eq!(
        (report.published, report.awaiting_review),
        (3, 7),
        "{:?}",
        log.lock().unwrap()
    );
    let holds:Vec<(String,String)>=sqlx::query_as("SELECT a.relative_path,p.lookup_issue#>>'{}'
        FROM catalog_anime_proposals p JOIN catalog_assets a ON a.id=p.asset_id ORDER BY 1")
        .fetch_all(&pool).await?;
    assert_eq!(holds.len(), 7);
    for (file, reason) in &holds {
        let want = match file.as_str() {
            "Harbor S02E03.mkv" => "order",
            "Harbor S02E04.mkv" => "identity",
            "Twins S02E01.mkv" => "title",
            _ => "query",
        };
        assert_eq!(reason, want, "{file}");
    }
    let mut calls = log.lock().unwrap().clone();
    calls.sort();
    assert_eq!(
        calls,
        [
            "/movie/92",
            "/search/tv Harbor",
            "/search/tv Twins",
            "/tv/91",
            "/tv/91/season/2"
        ]
    );
    let known:Vec<(Uuid,String,Option<String>)>=sqlx::query_as(
        "SELECT r.item_id,i.title,n.notes#>>'{anime,synopsis}'
           FROM catalog_review_sources r JOIN catalog_items i ON i.id=r.item_id
           JOIN catalog_media_notes n ON n.item_id=i.id
          WHERE r.approved_evidence IS NOT NULL AND r.correction->'catalog_match' IS NOT NULL
            AND (n.notes#>>'{anime,episode_key}') IS NULL ORDER BY i.title"
    ).fetch_all(&pool).await?;
    assert!(known.iter().all(|(id, _, _)| ids.contains(id)));
    assert_eq!(
        known.iter().map(|r| r.1.as_str()).collect::<Vec<_>>(),
        ["Arrival", "Moon", "Night"]
    );
    assert_eq!(known[0].2.as_deref(), Some("At the quay."));
    let details = async |title: &str| {
        sqlx::query_scalar::<_,Value>(
        "SELECT n.notes->'anime' FROM catalog_media_notes n JOIN catalog_items i ON i.id=n.item_id WHERE i.title=$1
         AND i.kind IN ('tv.series','tv.episode','film.movie')"
    ).bind(title).fetch_one(&pool).await.unwrap()
    };
    let episode = details("Arrival").await;
    let series = details("Harbor").await;
    let movie = details("Moon").await;
    assert_ne!(episode["cast"][0], "Show Lead");
    assert_eq!(episode["studios"][0], "North");
    assert_eq!(series["genres"][0], "Animation");
    assert_eq!(series["cast"][0], "Show Lead");
    assert_eq!(series["synopsis"], "Stories from a fishing town.");
    assert!(
        series["aliases"]
            .as_array()
            .unwrap()
            .contains(&json!("Harbour"))
    );
    assert_eq!(movie["genres"], json!(["Local genre"]));
    assert_eq!(movie["cast"][0], "Movie Lead");
    assert_eq!(movie["directors"][0], "Director One");
    let artwork:Vec<(String,String,String,i32)>=sqlx::query_as(
        "SELECT i.title,a.slot,a.provenance,a.width FROM catalog_artwork a
         JOIN catalog_items i ON i.id=a.item_id WHERE i.kind IN ('tv.episode','film.movie','tv.series')
         ORDER BY i.title,a.slot"
    ).fetch_all(&pool).await?;
    assert_eq!(
        artwork,
        vec![
            (
                "Arrival".into(),
                "backdrop".into(),
                "tmdb:catalog".into(),
                96
            ),
            ("Arrival".into(), "cover".into(), "tmdb:catalog".into(), 36),
            ("Harbor".into(), "cover".into(), "local:member".into(), 40),
            ("Night".into(), "backdrop".into(), "tmdb:catalog".into(), 96),
            (
                "Night".into(),
                "cover".into(),
                "Harbor S02E02-poster.png".into(),
                40
            ),
        ]
    );
    // A new catalog pass must reuse the saved pictures. A film with
    // invalid paths cannot add an image request or block title matching.
    let revision: i64 = sqlx::query_scalar(
        "SELECT generation FROM catalog_scans WHERE library_id=$1",
    )
    .bind(lib.0)
    .fetch_one(&pool)
    .await?;
    let mut pass = directory
        .begin(lib, AnimeLookup::AutomaticArtwork, revision)
        .unwrap();
    let query = AnimeQuery {
        other_names: vec![],
        episode_name: None,
        name: "Harbor".into(),
        year: None,
        tmdb: Some(91),
        episode: Some(EpisodeNumber {
            season: 2,
            number: 1,
            tmdb: None,
        }),
    };
    let again = pass
        .identify(&query)
        .await
        .unwrap()
        .catalog_details
        .unwrap();
    assert!(again.cover.is_some() && again.backdrop.is_some());
    let mut paths = requests.lock().unwrap().clone();
    paths.sort();
    assert_eq!(paths, ["/w500/aaa.jpg", "/w780/bbb.jpg"]);
    // An enrollment change between catalog calls must block season
    // requests even though we still have the title in the walk cache.
    let mut newer = query.clone();
    newer.episode.as_mut().unwrap().season = 3;
    let before = log.lock().unwrap().len();
    sqlx::query("UPDATE libraries SET anime_lookup='review' WHERE id=$1")
        .bind(lib.0)
        .execute(&pool)
        .await?;
    assert!(!repo.provider_request_allowed(lib, None, true).await?);
    assert_eq!(pass.identify(&newer).await, Err(TmdbIssue::Selection));
    sqlx::query(
        "UPDATE catalog_scans SET generation=generation+1 WHERE library_id=$1",
    )
    .bind(lib.0)
    .execute(&pool)
    .await?;
    sqlx::query(
        "UPDATE libraries SET anime_lookup='automatic_artwork' WHERE id=$1",
    )
    .bind(lib.0)
    .execute(&pool)
    .await?;
    assert!(repo.provider_request_allowed(lib, None, true).await?);
    assert_eq!(pass.identify(&newer).await, Err(TmdbIssue::Selection));
    assert_eq!(log.lock().unwrap().len(), before);
    cdn.abort();
    // Provenance belongs to this exact reviewed overlay. A preview alone
    // cannot remove a scan decision from the audit list.
    use ferrex_core::{
        api::types::catalog::{LocalRevision, ReviewLocal, ReviewLocalRequest},
        database::{
            repositories::content_access::PostgresContentAccessRepository,
            repository_ports::content_access::ContentAccessRepository,
        },
    };
    let reviewer = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,'review','Review')")
        .bind(reviewer).execute(&pool).await?;
    let access = PostgresContentAccessRepository::new(pool.clone());
    let corpus = access.resolve_corpus(reviewer).await?;
    let browse = |action| ReviewLocalRequest {
        library: lib.0,
        action,
    };
    let automatic = |name: &str| {
        browse(ReviewLocal::Automatic {
            query: name.into(),
            after: None,
        })
    };
    let edited = browse(ReviewLocal::Find {
        query: String::new(),
        after: None,
        edited: true,
    });
    let page = repo.review_local(&corpus, &automatic("")).await?;
    assert!(page.automatic_filter);
    assert_eq!(page.entries.len(), 3);
    assert!(page.entries.iter().all(|r| r.undo
        && !r.awaiting_review
        && r.verified_with_id == Some(r.filename.starts_with("Moon"))));
    assert!(
        repo.review_local(&corpus, &edited)
            .await?
            .entries
            .is_empty()
    );
    let only = repo
        .review_local(&corpus, &automatic("Moon"))
        .await?
        .entries;
    assert_eq!(only.len(), 1);
    let change = |commit| {
        browse(ReviewLocal::Revise {
            targets: vec![only[0].target.clone()],
            revision: LocalRevision::Change(Box::new(LocalCorrection {
                title: Some("Moon – Theatrical".into()),
                ..Default::default()
            })),
            commit,
        })
    };
    let preview = repo.review_local(&corpus, &change(false)).await?;
    assert_eq!(preview.entries[0].verified_with_id, Some(true));
    assert!(
        preview.entries[0]
            .proposed
            .as_deref()
            .is_some_and(|s| s.contains("Theatrical"))
    );
    let corrected = repo.review_local(&corpus, &change(true)).await?;
    assert_eq!(corrected.entries[0].verified_with_id, None);
    assert_eq!(
        repo.review_local(&corpus, &automatic(""))
            .await?
            .entries
            .len(),
        2
    );
    let human = repo.review_local(&corpus, &edited).await?;
    assert_eq!(human.entries.len(), 1);
    assert_eq!(human.entries[0].target.id, only[0].target.id);
    let links: i64 =
        sqlx::query_scalar("SELECT count(*) FROM reviewed_watch_links")
            .fetch_one(&pool)
            .await?;
    assert_eq!(links, 0);
    log.lock().unwrap().clear();
    let event = first.with_extension("ferrex.json");
    let settled = online
        .changed(&source, std::slice::from_ref(&event))
        .await?;
    assert_eq!(settled.published, 0);
    assert!(log.lock().unwrap().is_empty());
    let id_only = first.with_extension("nfo");
    fs::write(
        &id_only,
        r#"<episodedetails><uniqueid type="tmdb">999</uniqueid></episodedetails>"#,
    )?;
    let conflict = online
        .changed(&source, std::slice::from_ref(&id_only))
        .await?;
    assert_eq!(conflict.awaiting_review, 1);
    let changed = browse(ReviewLocal::Awaiting {
        query: "S02E01".into(),
        after: None,
    });
    let waiting = repo.review_local(&corpus, &changed).await?;
    let earlier = waiting
        .entries
        .iter()
        .find(|e| e.filename.contains("Harbor"))
        .unwrap();
    assert!(
        earlier.current.contains("Arrival") && earlier.current.contains("801")
    );
    assert!(earlier.scanned.contains("NFO episode tmdb 999"));
    let proposed = browse(ReviewLocal::Revise {
        targets: vec![earlier.target.clone()],
        revision: LocalRevision::Publish,
        commit: false,
    });
    let preview = repo.review_local(&corpus, &proposed).await?;
    let next = preview.entries[0].proposed.as_ref().unwrap();
    assert!(
        next.contains("NFO episode tmdb 999")
            && !next.contains("801")
            && !next.contains("Arrival")
    );
    assert_eq!(
        repo.review_local(&corpus, &automatic(""))
            .await?
            .entries
            .len(),
        1
    );
    fs::remove_file(&id_only)?;
    let reverted = online.changed(&source, &[id_only]).await?;
    assert_eq!(reverted.awaiting_review, 0);
    assert_eq!(
        repo.review_local(&corpus, &automatic(""))
            .await?
            .entries
            .len(),
        2
    );
    assert!(repo.review_local(&corpus, &proposed).await.is_err());
    fs::write(
        first.with_extension("ferrex.json"),
        r#"{"episode":"5","season":2}"#,
    )?;
    let pending = online.changed(&source, &[event]).await?;
    assert_eq!(pending.awaiting_review, 1);
    assert!(log.lock().unwrap().is_empty());
    // Stop even while lookup is pending, without finishing the inventory
    // as though everything after this file had been removed.
    use ferrex_core::domain::scan::orchestration::catalog::{
        ScanState, WalkControl,
    };
    let control = WalkControl::default();
    let entered = Arc::new(tokio::sync::Notify::new());
    let suspended = scanner
        .clone()
        .with_anime_directory(Arc::new(Stalled(entered.clone())));
    let stopped = tokio::time::timeout(Duration::from_secs(10), async {
        let (result, ()) =
            tokio::join!(suspended.controlled(&source, &control), async {
                entered.notified().await;
                assert!(control.change(ScanState::Stopped));
            });
        result
    })
    .await?;
    assert!(
        matches!(stopped,Err(MediaError::Conflict(reason)) if reason=="catalog_scan_stopped")
    );
    let (incomplete, available): (bool, i64) = sqlx::query_as(
        "SELECT completed_at IS NULL,
       (SELECT count(*) FROM catalog_assets WHERE library_id=$1 AND available)
       FROM catalog_scans WHERE library_id=$1",
    )
    .bind(lib.0)
    .fetch_one(&pool)
    .await?;
    assert_eq!((incomplete, available), (true, 10));
    // A catalog outage cannot unpublish or move a prior release.
    server.abort();
    let offline = scanner.full(&source).await?;
    assert_eq!(offline.published, 0);
    let stable:Vec<Uuid>=sqlx::query_scalar("SELECT item_id FROM catalog_review_sources WHERE approved_evidence IS NOT NULL ORDER BY item_id")
        .fetch_all(&pool).await?;
    assert_eq!(stable.len(), 3);
    assert!(stable.iter().all(|id| known.iter().any(|v| &v.0 == id)));

    // Neither an old preview nor a page-wide selection may accept a release
    // whose sidecar has since become unreadable.
    use ferrex_core::api::types::catalog::RepairReason;
    let repairs = |q: &str, after| {
        browse(ReviewLocal::Repairs {
            query: q.into(),
            after,
        })
    };
    let awaiting_harbor = browse(ReviewLocal::Awaiting {
        query: "Harbor S02E01".into(),
        after: None,
    });
    let old = repo.review_local(&corpus, &awaiting_harbor).await?;
    assert_eq!(old.entries.len(), 1);
    assert!(!old.has_repairs);
    let commit = browse(ReviewLocal::Revise {
        targets: vec![old.entries[0].target.clone()],
        revision: LocalRevision::Publish,
        commit: true,
    });
    // Hide even a replacement proposal while its file is absent. A
    // temporarily disconnected path must not erase the old approval.
    let parked = first.with_extension("saved");
    fs::rename(&first, &parked)?;
    scanner.full(&source).await?;
    assert!(
        repo.review_local(&corpus, &awaiting_harbor)
            .await?
            .entries
            .is_empty()
    );
    assert!(repo.review_local(&corpus, &commit).await.is_err());
    fs::rename(&parked, &first)?;
    scanner.full(&source).await?;
    let returned = repo.review_local(&corpus, &awaiting_harbor).await?;
    assert_eq!(returned.entries[0].target.id, old.entries[0].target.id);
    let broken = folder.join("Unreadable.mkv");
    fs::write(&broken, vec![0u8; 128 * 1024])?;
    fs::write(first.with_extension("ferrex.json"), "{")?;
    scanner.full(&source).await?;
    let hidden = repo.review_local(&corpus, &awaiting_harbor).await?;
    assert!(hidden.has_repairs && hidden.entries.is_empty());
    assert!(repo.review_local(&corpus, &commit).await.is_err());
    let repair = repo.review_local(&corpus, &repairs("", None)).await?;
    assert_eq!(repair.repairs.len(), 2, "{repair:?}");
    assert!(repair.entries.is_empty() && !repair.applied);
    assert!(
        repair
            .repairs
            .iter()
            .any(|r| r.reason == RepairReason::Probe
                && r.filename == "Unreadable.mkv")
    );
    let filter = repo.review_local(&corpus, &repairs("s02e01", None)).await?;
    assert_eq!(filter.repairs.len(), 1);
    assert_eq!(filter.repairs[0].reason, RepairReason::Metadata);
    assert_eq!(
        filter.repairs[0].filename,
        first.file_name().unwrap().to_str().unwrap()
    );
    fs::remove_file(&broken)?;
    fs::remove_file(first.with_extension("ferrex.json"))?;
    scanner.full(&source).await?;
    assert!(
        !repo
            .review_local(&corpus, &repairs("", None))
            .await?
            .has_repairs
    );
    assert_eq!(
        repo.review_local(&corpus, &automatic("S02E01"))
            .await?
            .entries
            .len(),
        1
    );
    sqlx::query("INSERT INTO catalog_assets(library_id,root_path,relative_path,byte_len,modified_ns,available,issue)
        SELECT $1,$2,'tapes/'||n||'.mkv',1,1,false,'family_mismatch' FROM generate_series(1,51) n")
        .bind(lib.0).bind(folder.to_str().unwrap()).execute(&pool).await?;
    let one = repo.review_local(&corpus, &repairs("", None)).await?;
    assert_eq!(one.repairs.len(), 50);
    assert!(one.next.is_some());
    let two = repo.review_local(&corpus, &repairs("", one.next)).await?;
    assert_eq!(two.repairs.len(), 1);
    assert!(two.next.is_none() && !one.repairs.contains(&two.repairs[0]));
    use ferrex_core::database::repositories::reviews::{Reader, Reviews};
    let desk = Reviews::new(pool.clone());
    let viewer = Reader {
        account: reviewer,
        library: None,
    };
    let list = desk.anime_waiting(viewer).await?;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].library, lib.0);
    assert_eq!((list[0].pending, list[0].repairs), (7, 51));
    sqlx::query("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1")
        .bind(reviewer).execute(&pool).await?;
    assert!(desk.anime_waiting(viewer).await?.is_empty());
    assert!(
        repo.review_local(&corpus, &repairs("", None))
            .await
            .is_err()
    );
    Ok(())
}
