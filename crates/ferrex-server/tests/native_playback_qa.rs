//! Opt-in real-router server for normal MainActivity playback QA.
//! No native player, EOF, observation, watch history or device session is faked.
use anyhow::{Context, Result, ensure};
use axum::{
    Router,
    body::Body,
    extract::Request,
    middleware::{self, Next},
    response::Response,
};
use ferrex_core::{
    api::{
        routes::v1,
        types::{
            channels::*, content_access::UpdateContentAccessRequest, home::*,
        },
    },
    database::repositories::channels::PostgresChannelRepository,
};
use ferrex_flatbuffers::{fb, uuid_helpers::fb_to_uuid};
use ferrex_model::{EpisodeID, LibraryId, MediaID, MovieID, SeriesID};
use ferrex_server::{
    handlers::users::{CreateUserParams, UserService},
    infra::startup::NoopStartupHooks,
};
use futures_util::StreamExt;
use reqwest::{Client, Method};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    net::SocketAddr,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use uuid::Uuid;
mod common;
#[path = "fixtures/home_rows.rs"]
mod fixture;

#[derive(Deserialize)]
struct MediaManifest {
    schema: u16,
    files: Vec<Clip>,
}
#[derive(Deserialize)]
struct Clip {
    name: String,
    path: PathBuf,
    seconds: u64,
    bytes: u64,
    sha256: String,
}

fn private_json(path: &Path, value: &Value) -> Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(&serde_json::to_vec_pretty(value)?)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(())
}

async fn api<T: DeserializeOwned>(
    client: &Client,
    origin: &str,
    path: &str,
    method: Method,
    token: Option<&str>,
    body: Option<Value>,
) -> Result<T> {
    let mut request = client.request(method, format!("{origin}{path}"));
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request.send().await?;
    // Never include an auth response body or request headers in failure logs.
    ensure!(
        response.status().is_success(),
        "QA HTTP request {path} returned {}",
        response.status()
    );
    let value: Value = response.json().await?;
    serde_json::from_value(
        value.get("data").context("missing API data")?.clone(),
    )
    .context("QA response shape")
}

async fn seed_media(
    pool: &PgPool,
    root: &Path,
    clips: &[Clip],
    libraries: fixture::Libraries,
) -> Result<()> {
    fixture::seed(pool, libraries, 0, 1, false).await?;
    // Bulk SeasonReferenceRow requires a real created timestamp; episode fallback
    // to Utc::now would otherwise make rebuilt fixture archives nondeterministic.
    sqlx::query("UPDATE season_references SET created_at=discovered_at WHERE series_id=$1 AND created_at IS NULL")
        .bind(fixture::id(1)).execute(pool).await?;
    sqlx::query("UPDATE episode_references SET created_at=discovered_at WHERE series_id=$1 AND created_at IS NULL")
        .bind(fixture::id(1)).execute(pool).await?;
    for library in [libraries.movies, libraries.series] {
        sqlx::query("UPDATE libraries SET name=$2,paths=ARRAY[$3],auto_scan=false,watch_for_changes=false WHERE id=$1")
            .bind(library).bind(if library == libraries.movies { "QA Movies" } else { "QA Episodes" })
            .bind(root.join("media").to_str().context("media path UTF-8")?).execute(pool).await?;
    }
    for (index, clip) in clips.iter().enumerate() {
        let n = index as u128 + 1;
        // Production file paths are unique. Distinct hard links let the movie
        // and episode fixtures use the same verified bytes as separate files.
        let movie_path =
            root.join("media").join(format!("movie-{}", clip.name));
        fs::hard_link(&clip.path, &movie_path)?;
        let technical = json!({"duration":clip.seconds,"width":320,"height":180,"video_codec":"h264",
            "audio_codec":"aac","bitrate":1_064_000,"framerate":12.0,"file_size":clip.bytes,
            "color_primaries":null,"color_transfer":null,"color_space":null,"bit_depth":8,"parsed_info":null});
        // Distinct movie/series logical UUIDs are required by real Begin admission.
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,$5,$6)")
            .bind(fixture::movie_file(1000+n)).bind(libraries.movies).bind(fixture::id(1000+n))
            .bind(movie_path.to_str().context("movie path UTF-8")?).bind(&clip.name).bind(i64::try_from(clip.bytes)?).execute(pool).await?;
        sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title) VALUES($1,$2,$3,$4,$5)")
            .bind(fixture::id(1000+n)).bind(libraries.movies).bind(fixture::movie_file(1000+n)).bind(9_000_000+n as i64)
            .bind(format!("QA {} - {} seconds", index+1, clip.seconds)).execute(pool).await?;
        sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('movie',$1,$2,$3,now())")
            .bind(fixture::id(1000+n)).bind(9_000_000+n as i64).bind(json!({"id":9_000_000+n as i64,"title":format!("QA {} - {} seconds",index+1,clip.seconds),"overview":"Original generated H.264/AAC QA media","runtime":clip.seconds.div_ceil(60),"images":{"posters":[],"backdrops":[],"logos":[],"stills":[]},"cast":[],"crew":[],"external_ids":{}})).execute(pool).await?;
        for (file, path) in [
            (fixture::movie_file(1000 + n), &movie_path),
            (fixture::episode_file(1, n), &clip.path),
        ] {
            sqlx::query("UPDATE media_files SET file_path=$2,filename=$3,file_size=$4,technical_metadata=$5,is_available=true,tombstoned_at=NULL WHERE id=$1")
                .bind(file).bind(path.to_str().context("clip path UTF-8")?).bind(&clip.name)
                .bind(i64::try_from(clip.bytes)?).bind(&technical).execute(pool).await?;
        }
        let title = format!("QA {} - {} seconds", index + 1, clip.seconds);
        sqlx::query("UPDATE movie_references SET title=$2 WHERE id=$1")
            .bind(fixture::id(1000 + n))
            .bind(&title)
            .execute(pool)
            .await?;
        sqlx::query("INSERT INTO episode_metadata(episode_id,tmdb_id,name,season_number,episode_number,runtime,overview) VALUES($1,$2,$3,1,$4,$5,'Generated H.264/AAC native playback fixture')")
            .bind(fixture::episode(1, n)).bind(9_100_000 + index as i64).bind(&title).bind(n as i32)
            .bind(clip.seconds.div_ceil(60) as i32).execute(pool).await?;
        let poster = Uuid::now_v7();
        sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt,is_primary) VALUES($1,'poster',$2,$3,'movie',320,480,0,0,true)")
            .bind(poster).bind(format!("/qa-{}.png", poster.simple())).bind(fixture::id(1000+n)).execute(pool).await?;
        sqlx::query("INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,runtime,overview,primary_poster_image_id) SELECT id,library_id,batch_id,tmdb_id,$2,$3,'Generated H.264/AAC native playback fixture',$4 FROM movie_references WHERE id=$1")
            .bind(fixture::id(1000+n)).bind(&title).bind(clip.seconds.div_ceil(60) as i32).bind(poster).execute(pool).await?;
        sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||jsonb_build_object('title',$2::text,'runtime',$3::integer,'primary_poster_iid',$4::uuid) WHERE media_kind='movie' AND media_id=$1")
            .bind(fixture::id(1000+n)).bind(&title).bind(clip.seconds.div_ceil(60) as i32).bind(poster).execute(pool).await?;
    }
    let poster = Uuid::now_v7();
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt,is_primary) VALUES($1,'poster',$2,$3,'series',320,480,0,0,true)")
        .bind(poster).bind(format!("/qa-{}.png", poster.simple())).bind(fixture::id(1)).execute(pool).await?;
    sqlx::query("UPDATE series SET title='QA EOF Series' WHERE id=$1")
        .bind(fixture::id(1))
        .execute(pool)
        .await?;
    sqlx::query("INSERT INTO series_metadata(series_id,tmdb_id,name,number_of_seasons,number_of_episodes,overview,primary_poster_image_id) VALUES($1,1000001,'QA EOF Series',1,3,'Two real EOF transitions into a long pause/starve clip',$2)")
        .bind(fixture::id(1)).bind(poster).execute(pool).await?;
    sqlx::query("UPDATE media_metadata_snapshots SET payload=payload||jsonb_build_object('name','QA EOF Series','number_of_seasons',1,'number_of_episodes',3,'primary_poster_iid',$2::uuid) WHERE media_kind='series' AND media_id=$1")
        .bind(fixture::id(1)).bind(poster).execute(pool).await?;
    // Single episode JSON hydration does not visit its season. The Android
    // resolver also loads the real series bundle, whose season metadata is required.
    sqlx::query("INSERT INTO season_metadata(season_id,tmdb_id,name,episode_count,overview,primary_poster_image_id) VALUES($1,9200001,'QA Season 1',3,'Generated H.264/AAC native playback fixture',$2)")
        .bind(fixture::season(1)).bind(poster).execute(pool).await?;
    fixture::refresh(pool).await?;
    Ok(())
}

/// Match Android's real episode admission path: typed FlatBuffers series, season,
/// and concrete episode/file identities, not merely a non-null JSON reference.
async fn verify_android_series_bundle(
    client: &Client,
    origin: &str,
    token: &str,
    library: Uuid,
    clips: &[Clip],
) -> Result<()> {
    let response = client.post(format!("{origin}/api/v1/libraries/{library}/series-bundles:fetch"))
        .bearer_auth(token).header("accept", ferrex_flatbuffers::FLATBUFFERS_MIME)
        .header("content-type", ferrex_flatbuffers::FLATBUFFERS_MIME)
        .body(ferrex_flatbuffers::conversions::batch_sync::serialize_series_bundle_fetch_request(&[fixture::id(1)]))
        .send().await?;
    ensure!(
        response.status().is_success(),
        "Android series-bundle admission HTTP {}",
        response.status()
    );
    ensure!(
        response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            == Some(ferrex_flatbuffers::FLATBUFFERS_MIME),
        "Android series-bundle response MIME mismatch"
    );
    let bytes = response.bytes().await?;
    let decoded =
        flatbuffers::root::<fb::library::SeriesBundleFetchResponse>(&bytes)?;
    let bundles = decoded
        .bundles()
        .context("Android series bundles missing")?;
    ensure!(bundles.len() == 1, "Expected one Android series bundle");
    let bundle = bundles.get(0);
    ensure!(
        fb_to_uuid(bundle.series_id()) == fixture::id(1),
        "Android bundle series identity mismatch"
    );
    let items = bundle.items().context("Android bundle items missing")?;
    ensure!(
        items.len() == 5,
        "Android bundle must contain exactly one series, one season and three episodes"
    );
    let mut series = 0;
    let mut seasons = 0;
    let mut episodes = std::collections::BTreeSet::new();
    for item in items {
        if let Some(reference) = item.variant_as_series_reference() {
            ensure!(
                fb_to_uuid(reference.id()) == fixture::id(1)
                    && fb_to_uuid(reference.library_id()) == library,
                "Android series owner/identity mismatch"
            );
            series += 1;
        } else if let Some(reference) = item.variant_as_season_reference() {
            ensure!(
                fb_to_uuid(reference.id()) == fixture::season(1)
                    && fb_to_uuid(reference.library_id()) == library,
                "Android season owner/identity mismatch"
            );
            ensure!(
                reference.created_at().is_some()
                    && reference.details().is_some(),
                "Android season hydration incomplete"
            );
            seasons += 1;
        } else if let Some(reference) = item.variant_as_episode_reference() {
            let number = reference.episode_number() as usize;
            ensure!(
                (1..=clips.len()).contains(&number),
                "Unexpected Android episode number"
            );
            let id = fixture::episode(1, number as u128);
            ensure!(
                fb_to_uuid(reference.id()) == id
                    && fb_to_uuid(reference.library_id()) == library
                    && fb_to_uuid(reference.series_id()) == fixture::id(1)
                    && fb_to_uuid(reference.season_id()) == fixture::season(1),
                "Android episode parent/owner/identity mismatch"
            );
            ensure!(
                reference
                    .details()
                    .and_then(|d| d.name())
                    .is_some_and(|name| !name.is_empty()),
                "Android episode metadata incomplete"
            );
            let file = reference
                .file()
                .context("Android episode playable file absent")?;
            ensure!(
                fb_to_uuid(file.id())
                    == fixture::episode_file(1, number as u128)
                    && file.library_id().map(fb_to_uuid) == Some(library)
                    && file.media_id_uuid().map(fb_to_uuid) == Some(id)
                    && file.media_id_type()
                        == fb::common::VideoMediaType::Episode,
                "Android episode playable-file binding mismatch"
            );
            ensure!(
                file.metadata().is_some_and(
                    |m| m.duration() == clips[number - 1].seconds as f64
                ),
                "Android episode measured duration mismatch"
            );
            ensure!(episodes.insert(id), "Duplicate Android episode identity");
        }
    }
    ensure!(
        series == 1 && seasons == 1 && episodes.len() == 3,
        "Android bundle must contain series, season and all three playable episodes"
    );
    Ok(())
}

async fn snapshot(
    pool: &PgPool,
    root: &Path,
    owner: Uuid,
    label: &str,
) -> Result<()> {
    let value: Value = sqlx::query_scalar("SELECT jsonb_build_object('captured_at',now(),'channel_mode',(SELECT document FROM channel_modes WHERE owner_id=$1),'channels',(SELECT jsonb_agg(document ORDER BY id) FROM channels WHERE owner_id=$1),'viewings',(SELECT jsonb_agg(to_jsonb(v) ORDER BY viewing_id) FROM watch_viewings v WHERE owner_id=$1),'watch_events',(SELECT jsonb_agg(to_jsonb(e) ORDER BY event_order) FROM watch_events e WHERE owner_id=$1),'channel_receipts',(SELECT jsonb_agg(to_jsonb(r) ORDER BY command_id) FROM channel_receipts r WHERE owner_id=$1),'watch_receipts',(SELECT jsonb_agg(to_jsonb(r) ORDER BY command_id) FROM watch_command_receipts r WHERE owner_id=$1),'ordinary_progress',(SELECT jsonb_agg(to_jsonb(p) ORDER BY media_uuid) FROM user_watch_progress p WHERE user_id=$1),'episode_state',(SELECT jsonb_agg(to_jsonb(e) ORDER BY tmdb_series_id,season_number,episode_number) FROM user_episode_state e WHERE user_id=$1))")
        .bind(owner).fetch_one(pool).await?;
    private_json(
        &root.join(format!("ledger-{label}-{}.json", Uuid::now_v7())),
        &value,
    )
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "real normal-app QA server; explicit owned root and generated media required"]
async fn native_playback_qa_server(pool: PgPool) -> Result<()> {
    let root = PathBuf::from(
        std::env::var("FERREX_NATIVE_PLAYBACK_QA_ROOT")
            .context("explicit QA root required")?,
    )
    .canonicalize()?;
    ensure!(
        fs::read_to_string(root.join(".native-playback-qa"))?
            == "ferrex-native-playback-qa-v1\n",
        "wrong QA ownership marker"
    );
    let metadata = root.metadata()?;
    ensure!(
        metadata.permissions().mode() & 0o077 == 0
            && metadata.uid() == fs::metadata("/proc/self")?.uid(),
        "QA root must be owned and 0700"
    );
    ensure!(
        !root.join("ready.json").exists()
            && !root.join("credentials.json").exists()
            && !root.join("STOP").exists(),
        "choose a fresh server run root"
    );
    let revision = std::env::var("FERREX_NATIVE_PLAYBACK_QA_REVISION")
        .context("exact source revision required")?;
    ensure!(
        revision.len() == 40 && revision.bytes().all(|v| v.is_ascii_hexdigit()),
        "invalid source revision"
    );
    let port: u16 = std::env::var("FERREX_NATIVE_PLAYBACK_QA_PORT")
        .unwrap_or_else(|_| "39182".into())
        .parse()?;
    ensure!(port > 1024, "QA port must be unprivileged");
    let media: MediaManifest =
        serde_json::from_slice(&fs::read(root.join("media.json"))?)?;
    ensure!(
        media.schema == 1 && media.files.len() == 3,
        "three generated clips required"
    );
    for (clip, seconds) in media.files.iter().zip([35, 40, 600]) {
        ensure!(
            clip.path.canonicalize()?.starts_with(root.join("media"))
                && clip.seconds == seconds,
            "wrong generated clip identity"
        );
        let bytes = fs::read(&clip.path)?;
        ensure!(
            bytes.len() as u64 == clip.bytes
                && format!("{:x}", Sha256::digest(&bytes)) == clip.sha256,
            "generated clip bytes changed"
        );
    }
    let (router, state, _temporary_config) =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?
            .into_parts();
    let role = state
        .unit_of_work()
        .rbac
        .get_all_roles()
        .await?
        .into_iter()
        .find(|role| role.name == "admin")
        .context("admin role missing")?;
    let username = "native_playback_qa";
    let password = format!("Qa#{}!", Uuid::now_v7().simple());
    let user = UserService::new(&state)
        .create_user(CreateUserParams {
            username: username.into(),
            display_name: "Native playback QA".into(),
            password: password.clone(),
            role_ids: vec![role.id],
            is_active: true,
            ..Default::default()
        })
        .await?;
    let libraries = fixture::Libraries::new();
    seed_media(&pool, &root, &media.files, libraries).await?;
    state
        .unit_of_work()
        .content_access
        .update_policy(
            user.id,
            user.id,
            UpdateContentAccessRequest {
                expected_revision: 1,
                all_libraries: false,
                library_ids: vec![
                    LibraryId(libraries.movies),
                    LibraryId(libraries.series),
                ],
            },
        )
        .await?;
    let listener =
        tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
            .await?;
    let origin = format!("http://127.0.0.1:{port}");
    let gate = root.join("gate-stream-bytes");
    let delay = root.join("stream-chunk-delay-ms");
    let stop = root.join("STOP");
    let gate_copy = gate.clone();
    let delay_copy = delay.clone();
    let stop_copy = stop.clone();
    // Fault injection wraps only an already-authenticated production stream
    // body. Tickets, routes, ranges and all control/authority requests stay real.
    let router: Router = router.with_state(state.clone()).layer(middleware::from_fn(move |request: Request, next: Next| {
        let media = request.uri().path().strip_prefix("/api/v1/stream/").is_some_and(|id| Uuid::parse_str(id).is_ok());
        let gate = gate_copy.clone(); let stop = stop_copy.clone(); let delay = delay_copy.clone();
        async move {
            let response: Response = next.run(request).await;
            if !media { return response; }
            response.map(|body| Body::from_stream(async_stream::stream! {
                let mut stream = body.into_data_stream();
                while let Some(chunk) = stream.next().await {
                    while gate.exists() && !stop.exists() { tokio::time::sleep(Duration::from_millis(200)).await; }
                    // Controlled delivery makes a genuine native buffering target
                    // observable without inventing progress in the player.
                    if let Some(ms) = fs::read_to_string(&delay).ok().and_then(|value| value.trim().parse::<u64>().ok()).filter(|ms| *ms <= 5_000) {
                        tokio::time::sleep(Duration::from_millis(ms)).await;
                    }
                    yield chunk;
                }
            }))
        }
    }));
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
    });
    let client = Client::builder().timeout(Duration::from_secs(15)).build()?;
    let login: Value = api(
        &client,
        &origin,
        v1::auth::LOGIN,
        Method::POST,
        None,
        Some(json!({"username":username,"password":password})),
    )
    .await?;
    let token = login["access_token"]
        .as_str()
        .context("login access token absent")?;
    let repository = PostgresChannelRepository::new(pool.clone());
    let episodes = (1..=3)
        .map(|n| MediaID::Episode(EpisodeID(fixture::episode(1, n))))
        .collect::<Vec<_>>();
    let finite_preview = repository
        .preview(
            user.id,
            ChannelPreviewRequest {
                title: "QA Finite - 35s then 40s then 10m".into(),
                library_id: LibraryId(libraries.series),
                additional_library_ids: vec![],
                source: ChannelSource::Manual {
                    media_ids: episodes.clone(),
                },
                policy: ChannelPolicy::default(),
            },
        )
        .await?;
    let finite = repository
        .save(
            user.id,
            SaveChannelRequest {
                preview_id: finite_preview.preview_id,
                command_id: Uuid::now_v7(),
            },
        )
        .await?;
    let negotiation = ChannelNegotiation {
        personal_channels_version: Some(PERSONAL_CHANNELS_VERSION),
        collection_source_version: Some(COLLECTION_SOURCE_VERSION),
        ..Default::default()
    };
    let personal_preview = repository
        .personal_preview(
            user.id,
            PersonalChannelPreviewRequest {
                channel_id: None,
                expected_definition_revision: None,
                draft: PersonalChannelDraft {
                    title: "QA Personal - shared history".into(),
                    source_order: SourceOrder::Ordered,
                    turn_length: TurnLength::EpisodeCount { episodes: 3 },
                    sources: vec![SourceEntryDraft {
                        source_id: Uuid::now_v7(),
                        source: PersonalChannelSource::Series {
                            media_id: MediaID::Series(SeriesID(fixture::id(1))),
                        },
                        collection_processing:
                            CollectionProcessing::AfterEpisode,
                        progress_policy: ChannelProgressPolicy::Ordinary,
                        independent_start: None,
                        caught_up: CaughtUpBehavior::Wait,
                    }],
                },
            },
            negotiation,
        )
        .await?;
    let personal = repository
        .save_personal(
            user.id,
            SaveChannelRequest {
                preview_id: personal_preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            negotiation,
        )
        .await?;
    let independent_preview = repository
        .personal_preview(
            user.id,
            PersonalChannelPreviewRequest {
                channel_id: None,
                expected_definition_revision: None,
                draft: PersonalChannelDraft {
                    title: "QA Personal - independent EOF".into(),
                    source_order: SourceOrder::Ordered,
                    turn_length: TurnLength::EpisodeCount { episodes: 3 },
                    sources: vec![SourceEntryDraft {
                        source_id: Uuid::now_v7(),
                        source: PersonalChannelSource::Series {
                            media_id: MediaID::Series(SeriesID(fixture::id(1))),
                        },
                        collection_processing:
                            CollectionProcessing::AfterEpisode,
                        progress_policy: ChannelProgressPolicy::Independent,
                        independent_start: Some(IndependentStart::Beginning),
                        caught_up: CaughtUpBehavior::Wait,
                    }],
                },
            },
            negotiation,
        )
        .await?;
    let independent_personal = repository
        .save_personal(
            user.id,
            SaveChannelRequest {
                preview_id: independent_preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            negotiation,
        )
        .await?;
    let home: HomeResponse = api(
        &client,
        &origin,
        "/api/v1/home?sources_version=2&include_hidden=true",
        Method::GET,
        Some(token),
        None,
    )
    .await?;
    let mut rows = home
        .rows
        .iter()
        .map(|row| HomePreference {
            row_key: row.row_key.clone(),
            hidden: row.hidden,
            pinned: row.pinned,
            position: row.position,
        })
        .collect::<Vec<_>>();
    rows.push(HomePreference {
        row_key: "channels".into(),
        hidden: false,
        pinned: true,
        position: rows.len() as u32,
    });
    let _: HomeLayoutResponse = api(
        &client,
        &origin,
        v1::home::LAYOUT,
        Method::PUT,
        Some(token),
        Some(serde_json::to_value(HomeLayoutRequestV2 {
            schema_version: 2,
            mutation_id: Uuid::now_v7(),
            expected_revision: home.layout_revision,
            expected_catalog_revision: home.catalog_revision,
            rows,
            suggestion_action: Some(HomeSuggestionAction::SaveChoices),
            channels: HomeChannelsChangeV1::Set {
                channel_ids: vec![
                    finite.id,
                    personal.id,
                    independent_personal.id,
                ],
            },
        })?),
    )
    .await?;
    let references: Value = api(&client, &origin, v1::media::RESOLVE_REFERENCES, Method::POST, Some(token), Some(json!({
        "schema_version":1,"request_id":Uuid::now_v7(),"media_ids":[MediaID::Movie(MovieID(fixture::id(1003))),MediaID::Series(SeriesID(fixture::id(1))),episodes[0]],"expected":null
    }))).await?;
    ensure!(
        references["items"]
            .as_array()
            .context("reference items missing")?
            .iter()
            .all(|item| !item["reference"].is_null()),
        "native reference hydration unavailable"
    );
    verify_android_series_bundle(
        &client,
        &origin,
        token,
        libraries.series,
        &media.files,
    )
    .await?;
    let file = fixture::movie_file(1003);
    let ticket: Value = api(
        &client,
        &origin,
        &format!("/api/v1/stream/{file}/ticket"),
        Method::GET,
        Some(token),
        None,
    )
    .await?;
    let ranged = client
        .get(format!("{origin}/api/v1/stream/{file}"))
        .query(&[(
            "access_token",
            ticket["access_token"]
                .as_str()
                .context("playback ticket absent")?,
        )])
        .header("range", "bytes=0-31")
        .send()
        .await?;
    ensure!(
        ranged.status() == reqwest::StatusCode::PARTIAL_CONTENT,
        "production range stream unavailable"
    );
    ensure!(
        ranged.bytes().await?.as_ref()
            == &fs::read(&media.files[2].path)?[..32],
        "range bytes differ from generated media"
    );
    let observations: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM watch_viewings WHERE owner_id=$1",
    )
    .bind(user.id)
    .fetch_one(&pool)
    .await?;
    ensure!(
        observations == 0,
        "setup must not synthesize native playback observations"
    );
    let database: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&pool)
        .await?;
    private_json(
        &root.join("credentials.json"),
        &json!({"origin":origin,"username":username,"password":password,"account_id":user.id}),
    )?;
    snapshot(&pool, &root, user.id, "ready").await?;
    let stat = fs::read_to_string("/proc/self/stat")?;
    let start_ticks = stat
        .rsplit_once(')')
        .context("process identity")?
        .1
        .split_whitespace()
        .nth(19)
        .context("process start ticks")?
        .parse::<u64>()?;
    private_json(
        &root.join("ready.json"),
        &json!({"schema":1,"kind":"native-playback-qa-ready","source_revision":revision,
        "origin":origin,"pid":std::process::id(),"pid_start_ticks":start_ticks,"database":database,"account_id":user.id,"credentials_path":root.join("credentials.json"),
        "android_component":"com.ferrex.android.debug/com.ferrex.android.MainActivity","entry":"normal username/password login; production MainActivity only",
        "media_manifest":root.join("media.json"),"movies_library_id":libraries.movies,"series_library_id":libraries.series,
        "ordinary_movie":MediaID::Movie(MovieID(fixture::id(1003))),"series":MediaID::Series(SeriesID(fixture::id(1))),"episodes":episodes,
        "finite_channel_id":finite.id,"personal_channel_id":personal.id,"independent_personal_channel_id":independent_personal.id,"stop_file":stop,"stream_gate_file":gate,
        "snapshot_request_file":root.join("SNAPSHOT"),"self_checks":["real login","current Home source configuration","ordinary reference hydration","typed Android FlatBuffers series/season/episode/file admission","ticket and exact HTTP 206 range","no seeded native observations"],
        "limits":["synthetic SDR media only","normal production route factory with NoopStartupHooks; no scanner or external provider workers","generated placeholder artwork identity, not artwork acceptance","this readiness is not native playback acceptance"]}),
    )?;
    println!(
        "Native playback QA ready: {} (credentials are private; never print them)",
        root.join("ready.json").display()
    );
    let started = Instant::now();
    let mut last_snapshot = None;
    while !stop.exists()
        && started.elapsed() < Duration::from_secs(2 * 60 * 60)
        && !server.is_finished()
    {
        let changed = fs::metadata(root.join("SNAPSHOT"))
            .ok()
            .and_then(|m| m.modified().ok());
        if changed.is_some() && changed != last_snapshot {
            snapshot(&pool, &root, user.id, "requested").await?;
            last_snapshot = changed;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    snapshot(&pool, &root, user.id, "stopped").await?;
    let exited_early = server.is_finished();
    server.abort();
    let _ = server.await;
    private_json(
        &root.join("stopped.json"),
        &json!({"source_revision":revision,"pid":std::process::id(),"elapsed_seconds":started.elapsed().as_secs(),"stop_file_present":stop.exists(),"server_finished_early":exited_early}),
    )?;
    ensure!(
        !exited_early,
        "QA server exited before stop/two-hour deadline"
    );
    Ok(())
}
