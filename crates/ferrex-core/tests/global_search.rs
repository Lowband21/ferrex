//! Contract-level PostgreSQL fixtures: episode floods, scope, filters and cursors.
use ferrex_core::{
    api::types::{ScalarRange, search::*},
    database::{
        repositories::{
            content_access::PostgresContentAccessRepository,
            query::PostgresQueryRepository,
            watch_status::PostgresWatchStatusRepository,
        },
        repository_ports::{
            content_access::ContentAccessRepository, query::QueryRepository,
            watch_status::WatchStatusRepository,
        },
    },
    domain::watch::WatchStatusFilter,
    query::types::{MediaTypeFilter, SearchField},
};
use ferrex_model::{EpisodeID, LibraryId, MediaID, MovieID, VideoMediaType};
use sqlx::PgPool;
use uuid::Uuid;

async fn movie(
    pool: &PgPool,
    library: Uuid,
    title: &str,
    tmdb: i64,
    available: bool,
) -> Uuid {
    let id = Uuid::new_v4();
    let file = Uuid::new_v4();
    let image = Uuid::new_v4();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,is_available,technical_metadata) VALUES($1,$2,$3,'movie',$4,$4,100,$5,'{\"height\":1080}')").bind(file).bind(library).bind(id).bind(format!("/tmp/{id}.mkv")).bind(available).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,$4,$5,1)").bind(id).bind(library).bind(file).bind(tmdb).bind(title).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'poster',$2,$3,'movie',600,900,0,0)").bind(image).bind(format!("/{image}.jpg")).bind(id).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,primary_poster_image_id,release_date,vote_average) VALUES($1,$2,1,$3,$4,$5,'2024-01-01',8)").bind(id).bind(library).bind(tmdb).bind(title).bind(image).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO movie_genres(movie_id,library_id,batch_id,genre_id,name) VALUES($1,$2,1,18,'Drama')").bind(id).bind(library).execute(pool).await.unwrap();
    id
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn original_and_alternate_titles_preserve_identity_scope_and_literal_priority(
    pool: PgPool,
) {
    let account = Uuid::new_v4();
    let library = Uuid::new_v4();
    let hidden = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Title variants')")
        .bind(account).bind(format!("variants-{account}")).execute(&pool).await.unwrap();
    for id in [library, hidden] {
        sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'movies',ARRAY['/tmp'])")
            .bind(id).bind(format!("Variant library {id}")).execute(&pool).await.unwrap();
    }
    sqlx::query("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1").bind(account).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)").bind(account).bind(library).execute(&pool).await.unwrap();
    let accented = movie(&pool, library, "Amélie", 1, true).await;
    let literal = movie(&pool, library, "Amelie", 2, true).await;
    let spirited = movie(&pool, library, "Spirited Away", 3, true).await;
    sqlx::query("UPDATE movie_metadata SET original_title='千と千尋の神隠し' WHERE movie_id=$1").bind(spirited).execute(&pool).await.unwrap();
    let numbered = movie(&pool, library, "A Sequel", 4, true).await;
    let twenty = movie(&pool, library, "Another Sequel", 5, true).await;
    let unavailable = movie(&pool, library, "Unavailable", 6, false).await;
    let denied = movie(&pool, hidden, "Denied", 7, true).await;
    for (id, lib, title, country) in [
        (spirited, library, "Sen to Chihiro no Kamikakushi", "JP"),
        (spirited, library, "Sen to Chihiro no Kamikakushi", "US"),
        (numbered, library, "Terminator 2", "US"),
        (twenty, library, "Terminator 20", "US"),
        (unavailable, library, "Secret name", "US"),
        (denied, hidden, "Secret name", "US"),
    ] {
        sqlx::query("INSERT INTO movie_alternative_titles(movie_id,library_id,batch_id,title,iso_3166_1) VALUES($1,$2,1,$3,$4)")
            .bind(id).bind(lib).bind(title).bind(country).execute(&pool).await.unwrap();
    }
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(account)
        .await
        .unwrap();
    let repository = PostgresQueryRepository::new(pool);
    for (text, expected, label) in [
        ("Amélie", accented, "Title match"),
        ("Ame\u{301}lie", accented, "Title match"),
        ("Amelie", literal, "Title match"),
        (
            "千と千尋の神隠し",
            spirited,
            "Original title: 千と千尋の神隠し",
        ),
        (
            "sen to chihiro",
            spirited,
            "Alternate title: Sen to Chihiro no Kamikakushi",
        ),
        ("terminator 2", numbered, "Alternate title: Terminator 2"),
    ] {
        let mut query = GlobalSearchRequest::new(text);
        query.fuzzy = false;
        let page = repository.global_search(&query, &corpus).await.unwrap();
        assert_eq!(
            page.groups[0].card.media_id,
            MediaID::Movie(MovieID(expected)),
            "{text}"
        );
        assert_eq!(page.groups[0].primary_match.as_ref().unwrap().label, label);
        if expected == spirited {
            assert_eq!(page.total_groups, 1, "aliases never duplicate a work");
            assert_eq!(page.groups[0].card.title, "Spirited Away");
        }
        if expected == numbered {
            assert_eq!(page.total_groups, 1, "sequel numbers remain exact");
        }
    }
    let hidden = repository
        .global_search(&GlobalSearchRequest::new("Secret name"), &corpus)
        .await
        .unwrap();
    assert_eq!(
        hidden.total_groups, 0,
        "alias lookup cannot admit hidden or unavailable titles"
    );
    let mut credits = GlobalSearchRequest::new("sen to chihiro");
    credits.fields = vec![SearchField::Cast];
    assert_eq!(
        repository
            .global_search(&credits, &corpus)
            .await
            .unwrap()
            .total_groups,
        0
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn title_completion_beats_credit_floods_across_pages(pool: PgPool) {
    let account = Uuid::new_v4();
    let library = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Title search fixture')")
        .bind(account).bind(format!("ranking-{account}")).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'Title search','movies',ARRAY['/tmp'])")
        .bind(library).execute(&pool).await.unwrap();
    let original = movie(&pool, library, "The Terminator", 1, true).await;
    let sequel =
        movie(&pool, library, "Terminator 2: Judgment Day", 2, true).await;
    movie(&pool, library, "Terminator Genisys", 3, true).await;
    movie(&pool, library, "A Making of The Terminator", 4, true).await;
    let alien = movie(&pool, library, "Alien", 5, true).await;
    let the_alien = movie(&pool, library, "The Alien", 6, true).await;
    movie(&pool, library, "Aliens", 7, true).await;
    movie(&pool, library, "Arnold Schwarzeneggr", 8, true).await;
    let rings = movie(&pool, library, "The Lord of the Rings", 9, true).await;
    let person = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO persons(id,tmdb_id,name) VALUES($1,800,'Terminator')",
    )
    .bind(person)
    .execute(&pool)
    .await
    .unwrap();
    for number in 0..30 {
        let id = movie(
            &pool,
            library,
            &format!("A Credit Result {number:02}"),
            100 + number,
            true,
        )
        .await;
        sqlx::query("INSERT INTO movie_cast(movie_id,library_id,batch_id,person_tmdb_id,person_id,character) VALUES($1,$2,1,800,$3,'Lead')")
            .bind(id).bind(library).bind(person).execute(&pool).await.unwrap();
    }
    let arnold = Uuid::new_v4();
    sqlx::query("INSERT INTO persons(id,tmdb_id,name) VALUES($1,801,'Arnold Schwarzenegger')")
        .bind(arnold).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO movie_cast(movie_id,library_id,batch_id,person_tmdb_id,person_id,character) VALUES($1,$2,1,801,$3,'Lead')")
        .bind(original).bind(library).bind(arnold).execute(&pool).await.unwrap();

    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(account)
        .await
        .unwrap();
    let repository = PostgresQueryRepository::new(pool);
    for (text, expected) in [
        ("termi", original),
        ("terminator", original),
        ("the terminator", original),
        ("terminator 2", sequel),
        ("alien", alien),
        ("the alien", the_alien),
        ("lord of the ri", rings),
        ("rings lord", rings),
    ] {
        let mut request = GlobalSearchRequest::new(text);
        request.page_size = 1;
        let page = repository.global_search(&request, &corpus).await.unwrap();
        assert_eq!(
            page.groups[0].card.media_id,
            MediaID::Movie(MovieID(expected)),
            "first page for {text:?}"
        );
        assert_eq!(
            page.groups[0].primary_match.as_ref().unwrap().field,
            SearchField::Title
        );
    }
    // A real person match leads before a speculative title typo.
    let people = repository
        .global_search(
            &GlobalSearchRequest::new("Arnold Schwarzenegger"),
            &corpus,
        )
        .await
        .unwrap();
    assert_eq!(
        people.groups[0].card.media_id,
        MediaID::Movie(MovieID(original))
    );
    assert_eq!(
        people.groups[0].primary_match.as_ref().unwrap().field,
        SearchField::Cast
    );

    let mut request = GlobalSearchRequest::new("termi");
    request.page_size = 2;
    let mut ids = Vec::new();
    let mut fields = Vec::new();
    loop {
        let page = repository.global_search(&request, &corpus).await.unwrap();
        assert_eq!(page.total_groups, 34);
        for group in page.groups {
            assert!(
                !ids.contains(&group.id),
                "no duplicate across relevance cursor pages"
            );
            ids.push(group.id);
            fields.push(group.primary_match.unwrap().field);
        }
        request.cursor = page.next_cursor;
        if request.cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        ids.len(),
        34,
        "no results lost across relevance cursor pages"
    );
    assert!(fields[..4].iter().all(|field| *field == SearchField::Title));
    assert!(fields[4..].iter().all(|field| *field == SearchField::Cast));
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn grouped_search_does_not_pad_descendants_or_starve_exact_works(
    pool: PgPool,
) {
    let account = Uuid::new_v4();
    let library = Uuid::new_v4();
    let hidden = Uuid::new_v4();
    let copies = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Search fixture')").bind(account).bind(format!("search-{account}")).execute(&pool).await.unwrap();
    for id in [library, hidden, copies] {
        sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'movies',ARRAY['/tmp'])").bind(id).bind(id.to_string()).execute(&pool).await.unwrap();
    }
    sqlx::query("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1").bind(account).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2),($1,$3)").bind(account).bind(library).bind(copies).execute(&pool).await.unwrap();
    // This fixture starts as an existing account awaiting the deliberate seed.
    sqlx::query("UPDATE catalog_index_watch_sequence SET global_watch_ready=false WHERE account_id=$1").bind(account).execute(&pool).await.unwrap();
    let signal = movie(&pool, library, "Signal", 10, true).await;
    movie(&pool, library, "Signal Returns", 11, true).await;
    let flood_movie = movie(&pool, library, "Flood", 12, true).await;
    movie(&pool, library, "Star Trek", 13, true).await;
    let wars = movie(&pool, library, "Star Wars", 14, true).await;
    movie(&pool, hidden, "Hidden Signal", 15, true).await;
    movie(&pool, library, "Unavailable Signal", 16, false).await;
    let series = Uuid::new_v4();
    let season = Uuid::new_v4();
    let image = Uuid::new_v4();
    sqlx::query("INSERT INTO series(id,library_id,title,tmdb_id,created_at) VALUES($1,$2,'Signal',100,now())").bind(series).bind(library).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO season_references(id,series_id,library_id,season_number,tmdb_series_id) VALUES($1,$2,$3,1,100)").bind(season).bind(series).bind(library).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'poster',$2,$3,'series',600,900,0,0)").bind(image).bind(format!("/{image}.jpg")).bind(series).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO series_metadata(series_id,tmdb_id,name,primary_poster_image_id,first_air_date,vote_average) VALUES($1,100,'Signal',$2,'2024-01-01',8)").bind(series).bind(image).execute(&pool).await.unwrap();
    // Hundreds of identically named episodes must consume one result group.
    let mut exact_episode = Uuid::nil();
    for number in 1i16..=320 {
        let id = Uuid::new_v4();
        let file = Uuid::new_v4();
        if number == 2 {
            exact_episode = id;
        }
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,technical_metadata) VALUES($1,$2,$3,'episode',$4,$4,100,'{\"height\":1080}')").bind(file).bind(library).bind(id).bind(format!("/tmp/{id}.mkv")).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,$5,100)").bind(id).bind(series).bind(season).bind(file).bind(number).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO episode_metadata(episode_id,tmdb_id,name,season_number,episode_number,air_date,vote_average) VALUES($1,$2,$3,1,$4,'2024-01-01',8)").bind(id).bind(1000+i64::from(number)).bind(if number==2 {"Unique Landing"} else {"Flood"}).bind(i32::from(number)).execute(&pool).await.unwrap();
    }
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(account)
        .await
        .unwrap();
    let repository = PostgresQueryRepository::new(pool.clone());
    let mut query = GlobalSearchRequest::new("Signal");
    query.page_size = 2;
    let page = repository.global_search(&query, &corpus).await.unwrap();
    assert_eq!(page.total_groups, 3);
    assert_eq!(page.groups.len(), 2);
    assert!(
        page.groups
            .iter()
            .any(|g| g.card.media_id == MediaID::Movie(MovieID(signal)))
    );
    assert!(
        page.groups.iter().all(|g| g.episodes.is_empty()),
        "parent title matches never manufacture descendants"
    );
    query.cursor = page.next_cursor.clone();
    let second = repository.global_search(&query, &corpus).await.unwrap();
    assert_eq!(second.groups.len(), 1);
    assert!(second.next_cursor.is_none());
    assert!(
        second
            .groups
            .iter()
            .all(|b| page.groups.iter().all(|a| a.id != b.id))
    );
    query.text = "Flood".into();
    assert!(
        repository.global_search(&query, &corpus).await.is_err(),
        "cursor binds query"
    );
    query.cursor = None;
    let flooded = repository.global_search(&query, &corpus).await.unwrap();
    assert_eq!(flooded.total_groups, 2);
    assert!(
        flooded
            .groups
            .iter()
            .any(|g| g.card.media_id == MediaID::Movie(MovieID(flood_movie)))
    );
    let group = flooded
        .groups
        .iter()
        .find(|g| !g.episodes.is_empty())
        .unwrap();
    assert_eq!(group.total_matching_episodes, 319);
    assert_eq!(group.episodes.len(), 8);
    assert!(group.primary_match.is_none());

    let mut tab = GlobalSearchRequest::new("Signal");
    tab.group_type = Some(GlobalSearchGroupType::Movie);
    tab.page_size = 1;
    let movies = repository.global_search(&tab, &corpus).await.unwrap();
    assert_eq!(movies.group_type, Some(GlobalSearchGroupType::Movie));
    assert_eq!(movies.total_groups, 2);
    assert_eq!(movies.groups.len(), 1);
    assert!(matches!(movies.groups[0].card.media_id, MediaID::Movie(_)));
    tab.cursor = movies.next_cursor.clone();
    let next_movie = repository.global_search(&tab, &corpus).await.unwrap();
    assert_eq!(next_movie.total_groups, 2);
    assert_eq!(next_movie.groups.len(), 1);
    assert_ne!(next_movie.groups[0].id, movies.groups[0].id);
    assert!(next_movie.next_cursor.is_none());
    tab.group_type = Some(GlobalSearchGroupType::Series);
    assert!(
        matches!(
            repository.global_search(&tab, &corpus).await,
            Err(ferrex_core::error::MediaError::Conflict(_))
        ),
        "a cursor from Movies cannot be reused for Series"
    );
    tab.cursor = None;
    let series_only = repository.global_search(&tab, &corpus).await.unwrap();
    assert_eq!(series_only.total_groups, 1);
    assert_eq!(series_only.group_type, Some(GlobalSearchGroupType::Series));
    assert!(matches!(
        series_only.groups[0].card.media_id,
        MediaID::Series(_)
    ));
    sqlx::query("UPDATE series_metadata SET original_name='La Señal' WHERE series_id=$1").bind(series).execute(&pool).await.unwrap();
    tab.text = "la senal".into();
    tab.fuzzy = false;
    let original_series =
        repository.global_search(&tab, &corpus).await.unwrap();
    assert_eq!(original_series.total_groups, 1);
    assert_eq!(original_series.groups[0].card.title, "Signal");
    assert_eq!(
        original_series.groups[0]
            .primary_match
            .as_ref()
            .unwrap()
            .label,
        "Original title: La Señal"
    );
    assert!(original_series.groups[0].episodes.is_empty());
    tab.fuzzy = true;
    tab.text = "Unique Landing".into();
    let episode_only = repository.global_search(&tab, &corpus).await.unwrap();
    assert_eq!(episode_only.total_groups, 1);
    assert!(episode_only.groups[0].primary_match.is_none());
    assert_eq!(episode_only.groups[0].total_matching_episodes, 1);
    assert_eq!(
        episode_only.groups[0].episodes[0].card.media_id,
        MediaID::Episode(EpisodeID(exact_episode))
    );
    tab.filters.media_type = Some(MediaTypeFilter::Series);
    assert_eq!(
        repository
            .global_search(&tab, &corpus)
            .await
            .unwrap()
            .total_groups,
        0,
        "group selection must not broaden an explicit matching-item filter"
    );
    tab.filters.media_type = Some(MediaTypeFilter::Episode);
    assert_eq!(
        repository
            .global_search(&tab, &corpus)
            .await
            .unwrap()
            .total_groups,
        1
    );
    tab.filters.library_ids = vec![hidden];
    assert_eq!(
        repository
            .global_search(&tab, &corpus)
            .await
            .unwrap()
            .total_groups,
        0,
        "group selection must not broaden authorized library scope"
    );

    for text in ["Unique Landing", "Signal S01E02"] {
        let exact = repository
            .global_search(&GlobalSearchRequest::new(text), &corpus)
            .await
            .unwrap();
        assert_eq!(exact.total_groups, 1);
        assert_eq!(
            exact.groups[0].episodes[0].card.media_id,
            MediaID::Episode(EpisodeID(exact_episode))
        );
    }
    let strict = repository
        .global_search(&GlobalSearchRequest::new("Star Wars"), &corpus)
        .await
        .unwrap();
    assert_eq!(strict.total_groups, 1);
    assert_eq!(
        strict.groups[0].card.media_id,
        MediaID::Movie(MovieID(wars))
    );
    let reordered = movie(&pool, library, "The Lord of the Rings A Journey Through Middle Earth Across Mountains Rivers Forests And Kingdoms", 30, true).await;
    let typo = movie(
        &pool,
        library,
        "Xena Warrior Princess The Long Journey Through Ancient Kingdoms",
        31,
        true,
    )
    .await;
    let recall = repository
        .global_search(&GlobalSearchRequest::new("rings lord"), &corpus)
        .await
        .unwrap();
    assert_eq!(
        recall.total_groups, 1,
        "full-token matching is independent of word order and title length"
    );
    assert_eq!(
        recall.groups[0].card.media_id,
        MediaID::Movie(MovieID(reordered))
    );
    let mut request = GlobalSearchRequest::new("xenz");
    let fuzzy = repository.global_search(&request, &corpus).await.unwrap();
    assert_eq!(
        fuzzy.total_groups, 1,
        "strong word typos must survive long-title retrieval"
    );
    assert_eq!(fuzzy.groups[0].card.media_id, MediaID::Movie(MovieID(typo)));
    request.fuzzy = false;
    assert_eq!(
        repository
            .global_search(&request, &corpus)
            .await
            .unwrap()
            .total_groups,
        0,
        "explicit fuzzy=false must be honored before pagination"
    );
    sqlx::query("UPDATE movie_metadata SET overview='A long journey of the rings through kingdoms of the lord' WHERE movie_id=$1").bind(reordered).execute(&pool).await.unwrap();
    let mut overview = GlobalSearchRequest::new("rings lord");
    overview.fields = vec![SearchField::Overview];
    assert_eq!(
        repository
            .global_search(&overview, &corpus)
            .await
            .unwrap()
            .total_groups,
        1,
        "explicit overview matching must retain all-token recall"
    );
    let person = Uuid::new_v4();
    sqlx::query("INSERT INTO persons(id,tmdb_id,name) VALUES($1,900,'Sigourney Weaver')").bind(person).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO movie_cast(movie_id,library_id,batch_id,person_tmdb_id,person_id,character) VALUES($1,$2,1,900,$3,'Lead')").bind(signal).bind(library).bind(person).execute(&pool).await.unwrap();
    let people = repository
        .global_search(&GlobalSearchRequest::new("Sigourney Weaver"), &corpus)
        .await
        .unwrap();
    assert_eq!(people.total_groups, 1);
    assert_eq!(
        people.groups[0].primary_match.as_ref().unwrap().field,
        SearchField::Cast
    );
    query = GlobalSearchRequest::new("Signal");
    query.filters.year_range = Some(ScalarRange {
        min: 2025,
        max: 2026,
    });
    assert_eq!(
        repository
            .global_search(&query, &corpus)
            .await
            .unwrap()
            .total_groups,
        0
    );
    query.filters.year_range = None;
    query.filters.genres = vec!["Comedy".into()];
    assert_eq!(
        repository
            .global_search(&query, &corpus)
            .await
            .unwrap()
            .total_groups,
        0
    );
    query.filters.genres.clear();
    query.filters.rating_range = Some(ScalarRange { min: 90, max: 100 });
    assert_eq!(
        repository
            .global_search(&query, &corpus)
            .await
            .unwrap()
            .total_groups,
        0
    );
    query.filters.rating_range = None;
    query.filters.resolution_range = Some(ScalarRange {
        min: 2160,
        max: 4320,
    });
    assert_eq!(
        repository
            .global_search(&query, &corpus)
            .await
            .unwrap()
            .total_groups,
        0
    );
    // After inspection the exact same search should find both the movie
    // and the series whose single high-resolution episode now qualifies.
    sqlx::query(
        "INSERT INTO media_inspections(media_file_id,source_size,source_modified_ms,facts_version,complete,facts)
         SELECT id,file_size,5000,$2,true,$3 FROM media_files WHERE media_id=ANY($1)",
    )
    .bind([signal, exact_episode].as_slice())
    .bind(ferrex_transcode::inspect::FACTS_VERSION)
    .bind(serde_json::json!({"container":"matroska","video":[{
        "index":0,"codec":"hevc","width":3840,"height":2160,"bit_depth":10,
        "chroma":"4:2:0","pixel_format":"yuv420p10le","transfer":"pq"
    }]}))
    .execute(&pool)
    .await
    .unwrap();
    let inspected = repository.global_search(&query, &corpus).await.unwrap();
    for id in [
        MediaID::Movie(MovieID(signal)),
        MediaID::Series(ferrex_model::SeriesID(series)),
    ] {
        assert!(inspected.groups.iter().any(|g| g.card.media_id == id));
    }
    query.filters.resolution_range = None;
    query.filters.watch_status = Some(WatchStatusFilter::Completed);
    assert_eq!(
        repository
            .global_search(&query, &corpus)
            .await
            .unwrap()
            .total_groups,
        0
    );
    let watch = PostgresWatchStatusRepository::new(pool.clone());
    watch
        .mark_media_watched(account, signal, VideoMediaType::Movie, None)
        .await
        .unwrap();
    watch
        .mark_media_watched(
            account,
            exact_episode,
            VideoMediaType::Episode,
            None,
        )
        .await
        .unwrap();
    let completed = repository.global_search(&query, &corpus).await.unwrap();
    assert_eq!(completed.total_groups, 1);
    assert_eq!(
        completed.groups[0].card.media_id,
        MediaID::Movie(MovieID(signal))
    );
    query.filters.watch_status = Some(WatchStatusFilter::Unwatched);
    assert!(
        repository
            .global_search(&query, &corpus)
            .await
            .unwrap()
            .groups
            .iter()
            .all(|g| g.card.media_id != MediaID::Movie(MovieID(signal)))
    );
    query.filters.watch_status =
        Some(WatchStatusFilter::RecentlyWatched { days: 1 });
    assert!(
        repository
            .global_search(&query, &corpus)
            .await
            .unwrap()
            .groups
            .iter()
            .any(|g| g.card.media_id == MediaID::Movie(MovieID(signal)))
    );
    sqlx::query("UPDATE user_completed_media SET completed_at=$2 WHERE user_id=$1 AND media_uuid=$3").bind(account).bind(chrono::Utc::now().timestamp_millis()-2*86_400_000).bind(signal).execute(&pool).await.unwrap();
    assert!(
        repository
            .global_search(&query, &corpus)
            .await
            .unwrap()
            .groups
            .iter()
            .all(|g| g.card.media_id != MediaID::Movie(MovieID(signal))),
        "RecentlyWatched uses millisecond timestamps and excludes old completions"
    );
    let mut episode_query = GlobalSearchRequest::new("Signal S01E02");
    episode_query.filters.watch_status = Some(WatchStatusFilter::Completed);
    assert_eq!(
        repository
            .global_search(&episode_query, &corpus)
            .await
            .unwrap()
            .groups[0]
            .episodes[0]
            .card
            .media_id,
        MediaID::Episode(EpisodeID(exact_episode))
    );
    // Global projection authority switches once; ordinary playback state does
    // not change with it. Duplicate concrete copies share one canonical fact.
    let flood_copy = movie(&pool, copies, "Flood Copy", 12, true).await;
    movie(&pool, hidden, "Flood Hidden Copy", 12, true).await;
    sqlx::query("INSERT INTO user_global_watch_state(owner_id,canonical_media_key,is_watched,completion_count,last_completed_at) VALUES($1,'v1:tmdb:movie:12',true,3,$2),($1,'v1:tmdb:episode:100:1:2',true,3,$2),($1,'v1:tmdb:movie:10',false,2,$2)")
        .bind(account).bind(chrono::Utc::now().timestamp_millis()).execute(&pool).await.unwrap();
    watch
        .update_watch_progress(
            account,
            &ferrex_core::domain::watch::UpdateProgressRequest {
                media_id: exact_episode,
                media_type: VideoMediaType::Episode,
                position: 400.0,
                duration: 1000.0,
                episode: None,
                last_media_uuid: Some(exact_episode),
            },
        )
        .await
        .unwrap();
    let ordinary_before = serde_json::to_value(
        watch.get_user_watch_state(account).await.unwrap(),
    )
    .unwrap();
    let next_before = serde_json::to_value(
        watch.get_next_episode(account, 100).await.unwrap(),
    )
    .unwrap();
    let mut global_query = GlobalSearchRequest::new("Flood");
    global_query.group_type = Some(GlobalSearchGroupType::Movie);
    global_query.filters.watch_status = Some(WatchStatusFilter::Completed);
    assert_eq!(
        repository
            .global_search(&global_query, &corpus)
            .await
            .unwrap()
            .total_groups,
        0,
        "global rows are not authoritative before setup"
    );
    query.filters.watch_status = Some(WatchStatusFilter::Completed);
    assert_eq!(
        repository
            .global_search(&query, &corpus)
            .await
            .unwrap()
            .total_groups,
        1,
        "existing watched titles survive the pre-seed interval"
    );
    sqlx::query("UPDATE catalog_index_watch_sequence SET global_watch_ready=true,sequence=sequence+1 WHERE account_id=$1").bind(account).execute(&pool).await.unwrap();
    let global_page = repository
        .global_search(&global_query, &corpus)
        .await
        .unwrap();
    assert_eq!(global_page.total_groups, 2);
    assert_eq!(global_page.group_type, Some(GlobalSearchGroupType::Movie));
    assert!(
        global_page
            .groups
            .iter()
            .any(|g| g.card.media_id == MediaID::Movie(MovieID(flood_copy)))
    );
    assert!(global_page.groups.iter().all(|g| {
        [LibraryId(library), LibraryId(copies)].contains(&g.card.library_id)
    }));
    assert_eq!(
        repository
            .global_search(&query, &corpus)
            .await
            .unwrap()
            .total_groups,
        0,
        "global false wins even with a nonzero lifetime count"
    );
    for filter in [WatchStatusFilter::Completed, WatchStatusFilter::InProgress]
    {
        episode_query.filters.watch_status = Some(filter);
        let result = repository
            .global_search(&episode_query, &corpus)
            .await
            .unwrap();
        assert_eq!(
            result.total_groups, 1,
            "global watched and ordinary partial are independent facts"
        );
        assert_eq!(
            result.groups[0].episodes[0].card.media_id,
            MediaID::Episode(EpisodeID(exact_episode))
        );
    }
    global_query.filters.watch_status =
        Some(WatchStatusFilter::RecentlyWatched { days: 1 });
    assert_eq!(
        repository
            .global_search(&global_query, &corpus)
            .await
            .unwrap()
            .total_groups,
        2
    );
    sqlx::query("UPDATE user_global_watch_state SET last_completed_at=$2 WHERE owner_id=$1 AND canonical_media_key='v1:tmdb:movie:12'").bind(account).bind(chrono::Utc::now().timestamp_millis()-2*86_400_000).execute(&pool).await.unwrap();
    assert_eq!(
        repository
            .global_search(&global_query, &corpus)
            .await
            .unwrap()
            .total_groups,
        0
    );
    assert_eq!(
        serde_json::to_value(
            watch.get_user_watch_state(account).await.unwrap()
        )
        .unwrap(),
        ordinary_before
    );
    assert_eq!(
        serde_json::to_value(
            watch.get_next_episode(account, 100).await.unwrap()
        )
        .unwrap(),
        next_before
    );
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT completion_count FROM user_global_watch_state WHERE owner_id=$1 AND canonical_media_key='v1:tmdb:movie:12'").bind(account).fetch_one(&pool).await.unwrap(), 3);
    query.filters.watch_status = None;
    query.filters.library_ids = vec![hidden];
    assert_eq!(
        repository
            .global_search(&query, &corpus)
            .await
            .unwrap()
            .total_groups,
        0
    );
    query.filters.library_ids.clear();
    query.page_size = 2;
    query.cursor = page.next_cursor;
    let changed =
        ferrex_core::api::types::content_access::UpdateContentAccessRequest {
            expected_revision: corpus.policy_revision(),
            all_libraries: false,
            library_ids: Vec::<LibraryId>::new(),
        };
    let access = PostgresContentAccessRepository::new(pool);
    access
        .update_policy(account, account, changed)
        .await
        .unwrap();
    let revoked = access.resolve_corpus(account).await.unwrap();
    assert!(
        repository.global_search(&query, &revoked).await.is_err(),
        "cursor binds account policy"
    );
}
