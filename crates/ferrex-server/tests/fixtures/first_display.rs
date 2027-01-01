//! Opt-in wall time, payload and query-count profile of the personalized
//! desktop routes. Run in isolation with --ignored --nocapture --test-threads=1.
//! Seed, publication and timing are separate. No external server is used.
use super::*;
use axum::{
    Extension,
    extract::{Query, State},
};
use ferrex_core::{
    api::types::collections::{CollectionPagination, ListCollectionsRequest},
    database::{
        repositories::home::HomeRepository,
        repository_ports::collections::CollectionReadMode,
    },
    domain::home::CONTINUE_WATCHING,
};
use std::time::Instant;

#[path = "statement_probe.rs"]
mod statement_probe;

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "personalized Home and Collections profile on a private PostgreSQL fixture"]
async fn first_display_profile(pool: PgPool) -> Result<()> {
    statement_probe::install();
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let server = server(router.with_state(state.clone()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "view-timing").await?;
    let bearer = format!("Bearer {token}");
    let libraries = home_fixture::Libraries::new();
    let movies = std::env::var("FERREX_PROFILE_MOVIES")
        .ok()
        .map(|s| s.parse::<i32>())
        .transpose()?
        .unwrap_or(4000);
    assert!((100..=45000).contains(&movies));
    let shows = movies / 8;
    home_fixture::seed(&pool, libraries, movies, shows, false).await?;
    sqlx::query("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1")
        .bind(owner).execute(&pool).await?;
    for library in [libraries.movies, libraries.series] {
        sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)")
            .bind(owner).bind(library).execute(&pool).await?;
    }
    // Supply both normalized rule inputs and snapshot art. An empty cast or
    // a missing image for every item hides a large part of the read cost.
    sqlx::query(r#"INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt)
        SELECT lpad(to_hex(500000+tmdb_id),32,'0')::uuid, 'poster','/'||tmdb_id||'.jpg',id,'movie',600,900,0,0
        FROM movie_references WHERE library_id=$1"#).bind(libraries.movies).execute(&pool).await?;
    sqlx::query(r#"INSERT INTO movie_metadata(movie_id, library_id, batch_id, tmdb_id, title, release_date, runtime, vote_average, overview,primary_poster_image_id)
        SELECT id,library_id,batch_id,tmdb_id,title,date '2001-01-01'+(tmdb_id%2000)::int,
        70+tmdb_id%60,5+tmdb_id%5,repeat('subject ',128),lpad(to_hex(500000+tmdb_id),32,'0')::uuid
        FROM movie_references WHERE library_id=$1"#)
        .bind(libraries.movies).execute(&pool).await?;
    sqlx::raw_sql(r#"
        UPDATE media_metadata_snapshots s SET payload=payload||jsonb_build_object('primary_poster_iid',m.primary_poster_image_id)
        FROM movie_metadata m WHERE s.media_kind='movie' AND s.media_id=m.movie_id;
        INSERT INTO movie_genres(movie_id,library_id,batch_id,genre_id,name)
        SELECT movie_id,library_id,batch_id,28,'Action' FROM movie_metadata;
        INSERT INTO movie_keywords(movie_id,library_id,batch_id,keyword_id,name)
        SELECT movie_id,library_id,batch_id,n,'Subject '||n FROM movie_metadata CROSS JOIN generate_series(1,4) n;
        INSERT INTO persons(id,tmdb_id,name)
        SELECT lpad(to_hex(600000+n),32,'0')::uuid,n,'Performer '||n FROM generate_series(1,12) n;
        INSERT INTO movie_cast(movie_id,library_id,batch_id,person_id,person_tmdb_id,"character",order_index)
        SELECT m.movie_id,m.library_id,m.batch_id,p.id,p.tmdb_id,'Role '||p.tmdb_id,p.tmdb_id
        FROM movie_metadata m CROSS JOIN persons p WHERE p.tmdb_id BETWEEN 1 AND 12;
        ANALYZE persons; ANALYZE movie_cast; ANALYZE movie_keywords; ANALYZE movie_genres; ANALYZE tmdb_image_variants;
    "#).execute(&pool).await?;
    sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) SELECT $1,id,0,200,1000,500000+tmdb_id,500000+tmdb_id FROM movie_references WHERE library_id=$2 AND tmdb_id%10=0")
        .bind(owner).bind(libraries.movies).execute(&pool).await?;
    sqlx::query("INSERT INTO user_episode_state(user_id,tmdb_series_id,season_number,episode_number,position,duration,last_watched,is_completed,last_media_uuid) SELECT $1,tmdb_series_id,1,1,200,1000,500000,false,id FROM episode_references WHERE episode_number=1 AND tmdb_series_id%10=0")
        .bind(owner).execute(&pool).await?;
    sqlx::raw_sql("ANALYZE movie_references; ANALYZE series; ANALYZE media_files; ANALYZE episode_references; ANALYZE movie_metadata; ANALYZE user_watch_progress; ANALYZE user_episode_state").execute(&pool).await?;
    // A directory page with overlapping memberships exercises both menu
    // counts and repeated cover selection alongside the dynamic shelves.
    sqlx::query(r#"WITH shelves AS (
        INSERT INTO collection_definitions(stable_key,title,owner_type,owner_user_id,kind,source,scope,visibility)
        SELECT 'manual-'||n,'Shelf '||n,'user',$1,'manual','manual','user','private' FROM generate_series(1,24) n
        RETURNING id
    ) INSERT INTO collection_manual_memberships(collection_id,item_key,media_type,media_id,title_snapshot,position_key)
        SELECT s.id,'movie:'||m.movie_id,'movie',m.movie_id,m.title,m.tmdb_id
        FROM shelves s CROSS JOIN movie_metadata m WHERE m.tmdb_id<=8"#).bind(owner).execute(&pool).await?;
    let start = Instant::now();
    home_fixture::refresh(&pool).await?;
    println!(
        "FIRST_DISPLAY movies={movies} series={shows} publish_ms={:.2}",
        ms(start)
    );
    let catalog = Arc::new(HomeCatalog::production());
    let repo = HomeRepository::new(pool.clone(), catalog.clone());
    let uow = state.unit_of_work();
    let c = uow.content_access.resolve_corpus(owner).await?;
    let (revision, mut rows) = repo.preferences(&c).await?;
    let visible = [
        CONTINUE_WATCHING,
        "recently_added_movies",
        "recently_released_movies",
        "audience_rating_picks",
        "continue_series",
        "unwatched_series",
        "recently_added_series",
        "movies_up_to_90",
        "comedy_series",
    ];
    for row in &mut rows {
        row.hidden = !visible.contains(&row.row_key.as_str());
    }
    repo.layout(
        &c,
        HomeLayoutRequest {
            schema_version: 1,
            mutation_id: Uuid::now_v7(),
            expected_revision: revision,
            expected_catalog_revision: catalog.revision().to_owned(),
            rows,
            suggestion_action: Some(HomeSuggestionAction::SaveChoices),
        },
    )
    .await?;
    let source = "/api/v1/home?include_hidden=true&limit=20&sources_version=2&channel_resume_version=1";
    // The first HTTP response includes cold definition and shelf registration.
    let start = Instant::now();
    let first = server
        .get(source)
        .add_header("authorization", &bearer)
        .await;
    first.assert_status_ok();
    println!(
        "FIRST_DISPLAY home_first_http_ms={:.2} bytes={}",
        ms(start),
        first.as_bytes().len()
    );
    for run in 0..7 {
        let start = Instant::now();
        let (home, queries) = statement_probe::count(home::read(
            State(state.clone()),
            Extension(c.clone()),
            Extension(catalog.clone()),
            axum::http::HeaderMap::new(),
            Query(HomeQuery {
                include_hidden: true,
                limit: Some(20),
                sources_version: Some(2),
                channel_resume_version: Some(1),
            }),
        ))
        .await;
        let elapsed = ms(start);
        let response =
            home.map_err(|e| anyhow::anyhow!("{e:?}"))?.0.data.unwrap();
        assert_eq!(
            response.rows.iter().filter(|r| !r.hidden).count(),
            visible.len()
        );
        let unavailable = response
            .rows
            .iter()
            .filter(|r| r.state == HomeRowState::Unavailable)
            .count();
        let cards = response.rows.iter().map(|r| r.items.len()).sum::<usize>();
        let start = Instant::now();
        let _ = repo.snapshot_for_display(&c, true).await?;
        let layout = ms(start);
        let start = Instant::now();
        uow.watch_status
            .get_continue_watching_authorized(&c, 20)
            .await?;
        let resume = ms(start);
        let start = Instant::now();
        repo.evaluate_many(&c, &visible[1..], 20).await?;
        let rules = ms(start);
        let start = Instant::now();
        let (collections, list_queries) = statement_probe::count(
            uow.collections.authorized(&c)?.list_collections(
                ListCollectionsRequest {
                    page: CollectionPagination {
                        cursor: None,
                        limit: 50,
                    },
                    include_item_counts: true,
                    ..Default::default()
                },
                CollectionReadMode::Normal,
            ),
        )
        .await;
        let list = ms(start);
        let collections = collections?;
        assert!(collections.collections.len() >= 24);
        println!(
            "FIRST_DISPLAY run={run} home_ms={elapsed:.2} queries={queries} cards={cards} unavailable={unavailable} snapshot_ms={layout:.2} resume_ms={resume:.2} rules_ms={rules:.2} collections_ms={list:.2} listed={} list_queries={list_queries}",
            collections.collections.len()
        );
    }
    for run in 0..5 {
        for (name, path) in [
            ("home", source),
            (
                "collections",
                "/api/v1/collections?limit=50&include_item_counts=true",
            ),
            ("native_caps", v1::native::CAPABILITIES),
            ("guide_caps", "/api/v1/channels/capabilities"),
            (
                "desktop_caps",
                "/api/v1/channels/standard-desktop/capabilities?version=1",
            ),
            (
                "definitions",
                "/api/v1/channels?personal_channels_version=1&collection_source_version=1",
            ),
            (
                "mode",
                "/api/v1/channel-mode?personal_channels_version=1&collection_source_version=1",
            ),
        ] {
            let start = Instant::now();
            let result =
                server.get(path).add_header("authorization", &bearer).await;
            println!(
                "FIRST_DISPLAY run={run} route={name} ms={:.2} bytes={} status={}",
                ms(start),
                result.as_bytes().len(),
                result.status_code()
            );
            result.assert_status_ok();
        }
        let start = Instant::now();
        let result=server.post(v1::libraries::ALL_INDICES).add_header("authorization",&bearer)
            .json(&json!({"schema_version":1,"request_id":Uuid::now_v7(),"filters":{"genres":[],"sort":"title","order":"ascending"},"expected":null})).await;
        let index = ms(start);
        result.assert_status_ok();
        let start = Instant::now();
        let data = result.json::<ApiResponse<ferrex_core::api::types::catalog_indices::AllLibraryIndicesResponse>>().data.unwrap();
        let decode = ms(start);
        let ids = data
            .items
            .iter()
            .take(30)
            .map(|item| item.media_id)
            .collect::<Vec<_>>();
        let start = Instant::now();
        let cards=server.post(v1::media::RESOLVE_CARDS).add_header("authorization",&bearer)
            .json(&json!({"schema_version":1,"request_id":Uuid::now_v7(),"media_ids":ids,"expected":data.stamp})).await;
        cards.assert_status_ok();
        println!(
            "FIRST_DISPLAY run={run} index_ms={index:.2} index_bytes={} decode_ms={decode:.2} first_30_cards_ms={:.2} card_bytes={}",
            result.as_bytes().len(),
            ms(start),
            cards.as_bytes().len()
        );
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn directory_matches_the_authorized_member_page_including_artwork(
    pool: PgPool,
) -> Result<()> {
    use home_fixture::{episode, id, movie_file, season};
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let server = server(router.with_state(state.clone()))?;
    let (owner, _) =
        common::create_test_account(&server, &state, "directory-reader")
            .await?;
    let libraries = home_fixture::Libraries::new();
    home_fixture::seed(&pool, libraries, 24, 2, false).await?;
    sqlx::query("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1")
        .bind(owner).execute(&pool).await?;
    for library in [libraries.movies, libraries.series] {
        sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)")
            .bind(owner).bind(library).execute(&pool).await?;
    }
    sqlx::query("UPDATE media_files SET is_available=false WHERE id=$1")
        .bind(movie_file(2))
        .execute(&pool)
        .await?;
    sqlx::query(r#"INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt)
        SELECT lpad(to_hex(500000+tmdb_id),32,'0')::uuid, 'poster','/'||tmdb_id||'.jpg',id,'movie',600,900,0,0
        FROM movie_references WHERE library_id=$1"#).bind(libraries.movies).execute(&pool).await?;
    sqlx::query(r#"INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,primary_poster_image_id)
        SELECT id,library_id,batch_id,tmdb_id,title,lpad(to_hex(500000+tmdb_id),32,'0')::uuid
        FROM movie_references WHERE library_id=$1"#).bind(libraries.movies).execute(&pool).await?;

    // The first shelf starts with one unavailable and one disallowed movie.
    // Its smallest authorized ID comes *after* the cover window. The second
    // includes different types sharing a UUID. The last is entirely hidden.
    let mut long = vec![("movie", id(2)), ("movie", id(900_000))];
    long.extend((3..=24).rev().map(|n| ("movie", id(n))));
    let mixed = vec![
        ("movie", id(1)),
        ("series", id(1)),
        ("episode", episode(1, 1)),
        ("season", season(1)),
    ];
    let mut cases = Vec::new();
    for (title, items, count, poster) in [
        ("long", long, 22, Some(id(500_009))),
        ("mixed", mixed, 4, Some(id(500_001))),
        ("hidden", vec![("movie", id(900_000))], 0, None),
    ] {
        let shelf:Uuid=sqlx::query_scalar("INSERT INTO collection_definitions(stable_key,title,owner_type,owner_user_id) VALUES($1,$1,'user',$2) RETURNING id")
            .bind(title).bind(owner).fetch_one(&pool).await?;
        for (pos, (kind, media)) in items.into_iter().enumerate() {
            sqlx::query("INSERT INTO collection_manual_memberships(collection_id,item_key,media_type,media_id,position_key) VALUES($1,$2,$3::text::media_type,$4,$5::bigint)")
                .bind(shelf).bind(format!("{kind}:{media}")).bind(kind).bind(media).bind(pos as i64).execute(&pool).await?;
        }
        cases.push((shelf, count, poster));
    }
    let uow = state.unit_of_work();
    let corpus = uow.content_access.resolve_corpus(owner).await?;
    let repo = uow.collections.authorized(&corpus)?;
    let directory = repo
        .list_collections(
            ListCollectionsRequest {
                include_item_counts: true,
                ..Default::default()
            },
            CollectionReadMode::Normal,
        )
        .await?;
    for (shelf, count, poster) in cases {
        let card = directory
            .collections
            .iter()
            .find(|s| s.identity.id.0 == shelf)
            .unwrap();
        let detail = repo
            .get_collection_detail(
                card.identity.id,
                Default::default(),
                CollectionReadMode::Normal,
            )
            .await?
            .unwrap();
        assert_eq!(card.item_count, count);
        assert_eq!(card.artwork.poster_iid, poster);
        assert_eq!(card.item_count, detail.summary.item_count);
        assert_eq!(card.materialization, detail.summary.materialization);
        assert_eq!(card.artwork, detail.summary.artwork);
    }
    Ok(())
}

async fn seed_guide(
    pool: &PgPool,
    owner: Uuid,
    start: usize,
    count: usize,
) -> Result<Vec<Uuid>> {
    use ferrex_core::api::types::channels::*;
    use ferrex_model::{MediaID, SeriesID};
    let ids = management_retained_channels(pool, owner, count).await?;
    for (n, id) in ids.iter().enumerate() {
        let sources = (1..=4)
            .map(|k| SourceEntry {
                source_id: Uuid::now_v7(),
                source: PersonalChannelSource::Series {
                    media_id: MediaID::Series(SeriesID(home_fixture::id(
                        ((start + n) * 4 + k) as u128,
                    ))),
                },
                collection_processing: CollectionProcessing::AfterEpisode,
                progress_policy: ChannelProgressPolicy::Ordinary,
                independent_start: None,
                caught_up: CaughtUpBehavior::Wait,
            })
            .collect::<Vec<_>>();
        sqlx::query("UPDATE channels SET document=jsonb_set(jsonb_set(document,'{definition,sources}',$3),'{definition,title}',to_jsonb($4::text)) WHERE owner_id=$1 AND id=$2")
            .bind(owner).bind(id).bind(json!(sources)).bind(format!("Guide {}",start+n)).execute(pool).await?;
    }
    Ok(ids)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "explicit timing of the populated personal Channels directory"]
async fn populated_channels_directory_profile(pool: PgPool) -> Result<()> {
    use ferrex_core::{
        api::types::channels::{ChannelDocument, ChannelNegotiation},
        database::repositories::channels::PostgresChannelRepository,
    };
    statement_probe::install();
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let server = server(router.with_state(state.clone()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "guide-timing").await?;
    let bearer = format!("Bearer {token}");
    let libraries = home_fixture::Libraries::new();
    home_fixture::seed(&pool, libraries, 20, 500, false).await?;
    sqlx::query("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1")
        .bind(owner).execute(&pool).await?;
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)")
        .bind(owner).bind(libraries.series).execute(&pool).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let negotiation = ChannelNegotiation {
        personal_channels_version: Some(1),
        collection_source_version: Some(1),
    };
    // Measure the same twenty rows with and without eligible series
    // images. The first authorized series in each group owns its poster.
    let mut expected = std::collections::HashMap::new();
    for (start, count, posters) in
        [(0, 1, false), (1, 19, false), (20, 0, true)]
    {
        let n = start + count;
        for (i, id) in seed_guide(&pool, owner, start, count)
            .await?
            .into_iter()
            .enumerate()
        {
            expected.insert(
                id,
                home_fixture::id(600_001 + ((start + i) * 4) as u128),
            );
        }
        if posters {
            sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) SELECT lpad(to_hex(600000+n),32,'0')::uuid,'poster','/guide-series-'||n,lpad(to_hex(n),32,'0')::uuid,'series',100,150,0,0 FROM generate_series(1,80) n").execute(&pool).await?;
            sqlx::query("INSERT INTO series_metadata(series_id,tmdb_id,name,primary_poster_image_id) SELECT id,tmdb_id,title,lpad(to_hex(600000+tmdb_id-1000000),32,'0')::uuid FROM series WHERE library_id=$1 AND tmdb_id BETWEEN 1000001 AND 1000080").bind(libraries.series).execute(&pool).await?;
        }
        let read_guide = || async {
            let start = Instant::now();
            let response = server.get("/api/v1/channels/directory?version=1&personal_channels_version=1&collection_source_version=1")
                .add_header("authorization", &bearer).await;
            (response, ms(start))
        };
        // Alternate the two HTTP paths so each sees the same fixture both
        // before and after the other has had a chance to warm database pages.
        for run in 0..6 {
            let first = if run % 2 == 0 {
                Some(read_guide().await)
            } else {
                None
            };
            let start = Instant::now();
            let (list, mode) = tokio::join!(
                async {
                    server.get("/api/v1/channels?personal_channels_version=1&collection_source_version=1").add_header("authorization", &bearer).await
                },
                async {
                    server.get("/api/v1/channel-mode?personal_channels_version=1&collection_source_version=1").add_header("authorization", &bearer).await
                }
            );
            let http = ms(start);
            list.assert_status_ok();
            mode.assert_status_ok();
            let bytes = list.as_bytes().len() + mode.as_bytes().len();
            let start = Instant::now();
            let (definitions, reads) = statement_probe::count(
                repo.list_negotiated(owner, negotiation),
            )
            .await;
            let defs = ms(start);
            let start = Instant::now();
            let (sessions, mode_reads) = statement_probe::count(
                repo.mode_negotiated(owner, negotiation),
            )
            .await;
            let positions = ms(start);
            let definitions = definitions?;
            assert_eq!(definitions.len(), n);
            assert_eq!(sessions?.sessions.len(), n);
            let (response, directory_http) = match first {
                Some(pair) => pair,
                None => read_guide().await,
            };
            response.assert_status_ok();
            let directory_bytes = response.as_bytes().len();
            let start = Instant::now();
            let (projected, directory_queries) =
                statement_probe::count(repo.directory(owner)).await;
            let directory_ms = ms(start);
            let mut projected = projected?;
            assert_eq!(projected.entries.len(), n);
            let mut served: ferrex_core::api::types::channels::ChannelDirectoryV1 =
                serde_json::from_value(
                    response.json::<serde_json::Value>()["data"].clone(),
                )?;
            // Optional projection can time out independently on either
            // path. Check every explicit answer, then compare all guide data.
            let covers = served
                .entries
                .iter()
                .filter(|e| e.artwork.is_some())
                .count();
            for entry in served.entries.iter_mut().chain(&mut projected.entries)
            {
                if let Some(cover) = entry.artwork.take() {
                    if posters {
                        use ferrex_core::api::types::artwork::{
                            ArtworkImageCategory, ArtworkImageSource,
                            ArtworkOrigin,
                        };
                        let poster =
                            cover.poster.expect("a visible source poster");
                        assert_eq!(poster.iid, expected[&entry.id]);
                        assert_eq!(poster.origin, ArtworkOrigin::Automatic);
                        assert_eq!(
                            poster.image_source,
                            Some(ArtworkImageSource::Catalog {
                                category: ArtworkImageCategory::Poster
                            })
                        );
                    } else {
                        assert_eq!(cover, Default::default());
                    }
                }
            }
            assert_eq!(served, projected);
            for (entry, definition) in projected.entries.iter().zip(definitions)
            {
                let ChannelDocument::Personal(d) = definition else {
                    panic!("expected personal channel")
                };
                assert_eq!(entry.id, d.id);
                assert_eq!(entry.revision, d.revision);
                assert_eq!(entry.title, d.title);
                assert_eq!(entry.count, d.sources.len());
            }
            println!(
                "FIRST_DISPLAY directory_{n} run={run} http_ms={directory_http:.2} bytes={directory_bytes} directory_ms={directory_ms:.2} queries={directory_queries} covers={covers} posters={posters}"
            );

            println!(
                "FIRST_DISPLAY guide_{n} run={run} http_ms={http:.2} bytes={bytes} list_ms={defs:.2} list_queries={reads} mode_ms={positions:.2} mode_queries={mode_reads} posters={posters}"
            );
        }
    }
    Ok(())
}
