//! Home routes use one explicit server-owned catalog; tests may inject fixtures.
use crate::infra::{
    app_state::AppState,
    errors::{AppError, AppResult},
};
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::StatusCode,
    routing::{get, post, put},
};
use ferrex_core::{
    api::{
        ApiResponse,
        routes::v1,
        types::{
            catalog_indices::CATALOG_INDEX_PREPARING,
            collections::CollectionMember,
            discovery::{
                DiscoveryItem, DiscoveryRatingSummary,
                discovery_item_from_continue_watching, release_year_from_date,
            },
            home::*,
            media_cards::{
                MEDIA_CARDS_VERSION, ResolveMediaCardsRequest,
                ResolveMediaCardsResponse,
            },
        },
    },
    database::repositories::home::{
        HomeChannelRead, HomeError, HomeMediaFields, HomeRepository,
    },
    domain::{
        content_access::AuthorizedCorpus,
        home::{
            CHANNELS_ROW, CONTINUE_WATCHING, HomeCatalog, attached_collection,
        },
    },
    error::MediaError,
    types::{Media, MediaID},
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};
use uuid::Uuid;

mod collection_media;
mod rows;

pub fn routes(catalog: Arc<HomeCatalog>) -> Router<AppState> {
    Router::new()
        .route(v1::home::ROOT, get(read))
        .route(v1::home::READ_ROWS, post(rows::read))
        .route(v1::home::LAYOUT, put(layout))
        .route(v1::home::ALBUM_COLLECTION, post(album_collection))
        .route(v1::home::ATTACH, post(attach))
        .route(v1::home::DETACH, post(detach))
        // matchit rejects a parameter followed by a colon suffix; capture the
        // segment and admit only the exact public :copy action below.
        .route("/api/v1/home/rows/{row_action}", post(copy))
        .layer(DefaultBodyLimit::max(32 * 1024))
        .layer(Extension(catalog))
}
fn error(e: HomeError) -> AppError {
    let status = match e {
        HomeError::Invalid(_) => StatusCode::UNPROCESSABLE_ENTITY,
        HomeError::Conflict(_) => StatusCode::CONFLICT,
        HomeError::NotFound => StatusCode::NOT_FOUND,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    AppError::new(status, e.to_string())
}
/// Request-local facts only. Each occurrence still owns its position, reason
/// and subtitle. An invalid card belongs to the rows containing its typed ID.
struct MemberFields {
    allowed: HashSet<MediaID>,
    cards: AppResult<HashMap<MediaID, AppResult<HomeMediaFields>>>,
}

impl MemberFields {
    async fn read(
        state: &AppState,
        repo: &HomeRepository,
        c: &AuthorizedCorpus,
        ids: &[MediaID],
    ) -> AppResult<Self> {
        let allowed = state
            .unit_of_work()
            .content_access
            .ensure_media_access_many(c, ids)
            .await?;
        let titles = allowed
            .iter()
            .copied()
            .filter(|id| matches!(id, MediaID::Movie(_) | MediaID::Series(_)))
            .collect::<Vec<_>>();
        let cards = if titles.is_empty() {
            Ok(HashMap::new())
        } else {
            repo.media_card_fields(&titles)
                .await
                .map(|fields| {
                    fields
                        .into_iter()
                        .map(|(id, card)| (id, card.map_err(AppError::from)))
                        .collect()
                })
                .map_err(error)
        };
        Ok(Self { allowed, cards })
    }

    fn card(&self, id: MediaID) -> AppResult<&HomeMediaFields> {
        let copy_error =
            |e: &AppError| AppError::new(e.status, e.message.clone());
        self.cards
            .as_ref()
            .map_err(copy_error)?
            .get(&id)
            .ok_or_else(|| MediaError::NotFound("home_media_not_found".into()))?
            .as_ref()
            .map_err(copy_error)
    }
}

/// Media and library access are checked here. Image IDs must still go
/// through `authorize_home_art` before sending the assembled rows.
async fn project(
    state: &AppState,
    repo: &HomeRepository,
    c: &AuthorizedCorpus,
    members: Vec<CollectionMember>,
    reason: &str,
    shared: Option<&MemberFields>,
) -> AppResult<Vec<DiscoveryItem>> {
    let uow = state.unit_of_work();
    // Attached collections and individual reads keep their own projection.
    // Visit members in order so access conflicts and per-card errors retain
    // their precedence over errors later in the same row.
    let own;
    let fields = match shared {
        Some(fields) => fields,
        None => {
            let ids = members.iter().map(|m| m.media_id).collect::<Vec<_>>();
            own = MemberFields::read(state, repo, c, &ids).await?;
            &own
        }
    };
    let mut items = vec![];
    for member in members {
        if !fields.allowed.contains(&member.media_id) {
            return Err(AppError::conflict("home_authority_changed"));
        }
        let mut item = DiscoveryItem::new(member.media_id, member.title);
        item.subtitle = member.subtitle;
        item.reason = Some(reason.into());
        let library = match member.media_id {
            MediaID::Movie(_) | MediaID::Series(_) => {
                let card = fields.card(member.media_id)?;
                item.title = card.title.clone();
                item.poster_iid = card.poster_iid;
                item.backdrop_iid = card.backdrop_iid;
                item.release_date = card.release_date.clone();
                item.runtime_minutes = card.runtime_minutes;
                item.ratings = DiscoveryRatingSummary {
                    audience: card.vote_average,
                    critic: None,
                };
                card.library_id
            }
            MediaID::Season(_) | MediaID::Episode(_) => {
                match uow
                    .media_refs
                    .get_media_reference(&member.media_id)
                    .await?
                {
                    Media::Season(s) => {
                        item.title = s.details.name;
                        item.poster_iid = s.details.primary_poster_iid;
                        item.release_date = s.details.air_date;
                        item.runtime_minutes = s.details.runtime;
                        s.library_id
                    }
                    Media::Episode(e) => {
                        item.title = e.details.name;
                        item.backdrop_iid = e.details.primary_still_iid;
                        item.release_date = e.details.air_date;
                        item.runtime_minutes = e.details.runtime;
                        item.ratings = DiscoveryRatingSummary {
                            audience: e.details.vote_average,
                            critic: None,
                        };
                        e.library_id
                    }
                    Media::Movie(_) | Media::Series(_) => {
                        return Err(AppError::internal(
                            "home_media_kind_mismatch",
                        ));
                    }
                }
            }
        };
        if !c.permits_library(library) {
            return Err(AppError::conflict("home_authority_changed"));
        }
        item.release_year = item
            .release_date
            .as_deref()
            .and_then(release_year_from_date);
        items.push(item);
    }
    Ok(items)
}

/// Verify the art already on the cards before looking up optional Continue
/// backdrops. A slow catalog must not consume the budget for every poster.
async fn authorize_home_art(
    state: &AppState,
    c: &AuthorizedCorpus,
    rows: &mut [HomeRow],
    deadline: tokio::time::Instant,
) -> AppResult<()> {
    let mut allowed = HashSet::new();
    let lookup = async {
        let mut seen = HashSet::new();
        let iids: Vec<_> = rows
            .iter()
            .flat_map(|row| &row.items)
            .flat_map(|item| [item.poster_iid, item.backdrop_iid])
            .flatten()
            .filter(|iid| seen.insert(*iid))
            .collect();
        let uow = state.unit_of_work();
        // Keep completed checks in display order if a large Home runs out
        // of time. Even the largest row fits in a single batch.
        for batch in iids.chunks(128) {
            allowed.extend(
                uow.content_access.ensure_images_access(c, batch).await?,
            );
        }
        if let Some(row) = rows
            .iter_mut()
            .find(|r| r.kind == HomeRowKind::ContinueWatching)
        {
            project_continue_backdrops(state, c, &mut row.items).await?;
            let extra: Vec<_> = row
                .items
                .iter()
                .filter_map(|item| item.backdrop_iid)
                .filter(|iid| seen.insert(*iid))
                .collect();
            if !extra.is_empty() {
                allowed.extend(
                    uow.content_access.ensure_images_access(c, &extra).await?,
                );
            }
        }
        Ok::<_, AppError>(())
    };
    match tokio::time::timeout_at(deadline, lookup).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) if error.status == StatusCode::CONFLICT => {
            return Err(error);
        }
        Ok(Err(_)) => tracing::debug!("Some Home media artwork unavailable"),
        Err(_) => tracing::debug!("Home media artwork timed out"),
    }
    for item in rows.iter_mut().flat_map(|row| &mut row.items) {
        item.poster_iid = item.poster_iid.filter(|iid| allowed.contains(iid));
        item.backdrop_iid =
            item.backdrop_iid.filter(|iid| allowed.contains(iid));
    }
    Ok(())
}

async fn project_continue_backdrops(
    state: &AppState,
    c: &AuthorizedCorpus,
    items: &mut [DiscoveryItem],
) -> AppResult<()> {
    if items.is_empty() {
        return Ok(());
    }
    // Continue cards use Movie/Series parent identities, even when playback
    // targets an Episode. Reuse one bounded authorized summary batch rather
    // than hydrating full Media or fetching images for individual cards.
    let mut media_ids = Vec::with_capacity(items.len());
    for item in items.iter() {
        if !media_ids.contains(&item.media_id) {
            media_ids.push(item.media_id);
        }
    }
    let bytes = match state
        .unit_of_work()
        .indices
        .prepare_media_cards_authorized(
            c,
            ResolveMediaCardsRequest {
                schema_version: MEDIA_CARDS_VERSION,
                request_id: Uuid::now_v7(),
                media_ids,
                expected: None,
            },
        )
        .await
    {
        Ok(bytes) => bytes,
        // Optional art must not make operational Continue depend on a cold
        // presentation index. A later Home read fills the ready summary.
        Err(MediaError::Conflict(reason))
            if reason == CATALOG_INDEX_PREPARING =>
        {
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    let cards: ApiResponse<ResolveMediaCardsResponse> =
        serde_json::from_slice(&bytes)
            .map_err(|_| AppError::internal("home_card_projection_invalid"))?;
    let cards = cards.data.ok_or_else(|| {
        AppError::internal("home_card_projection_unavailable")
    })?;
    let backdrops: HashMap<_, _> = cards
        .items
        .into_iter()
        .filter_map(|card| Some((card.media_id, card.summary?.backdrop_iid?)))
        .collect();
    for item in items.iter_mut() {
        item.backdrop_iid = backdrops.get(&item.media_id).copied();
    }
    Ok(())
}
/// The media are already ranked by the watch repository. Merge once, before
/// limiting, with the same stable ID tie-break. Clients keep ordinary playback
/// targets in their native list and use the returned positions for presentation.
fn place_channels(
    watch: &mut Vec<ferrex_core::domain::watch::ContinueWatchingItem>,
    channels: &HomeChannelRead,
    limit: usize,
) -> Vec<HomeChannelSlot> {
    let mut result = Vec::new();
    for (watched, slot) in &channels.recent {
        let before = watch.partition_point(|item| {
            item.last_watched > *watched
                || (item.last_watched == *watched
                    && item.card_media_id <= slot.channel_id)
        });
        let index = before + result.len();
        if index >= limit {
            break;
        }
        let mut placed = slot.clone();
        placed.continue_index = Some(index as u32);
        result.push(placed);
    }
    watch.truncate(limit.saturating_sub(result.len()));
    result
}

pub async fn read(
    State(state): State<AppState>,
    Extension(c): Extension<AuthorizedCorpus>,
    Extension(catalog): Extension<Arc<HomeCatalog>>,
    headers: axum::http::HeaderMap,
    Query(q): Query<HomeQuery>,
) -> AppResult<Json<ApiResponse<HomeResponse>>> {
    let limit = q.limit.unwrap_or(20);
    if !(1..=40).contains(&limit) {
        return Err(AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "home_invalid_limit",
        ));
    }
    let repo =
        HomeRepository::new(state.postgres().pool().clone(), catalog.clone());
    let source_aware = match q.sources_version {
        None => false,
        Some(2) => true,
        _ => {
            return Err(AppError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "home_unsupported_sources_version",
            ));
        }
    };
    let collection_media = source_aware && headers.get(COLLECTION_MEDIA_HEADER)
        .is_some_and(|version| version == "1");
    let separate_channel_resume = match q.channel_resume_version {
        None => false,
        Some(1) if source_aware => true,
        _ => {
            return Err(AppError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "home_unsupported_channel_resume_version",
            ));
        }
    };
    let (
        (
            layout_revision,
            prefs,
            enrollment,
            catalog_revision,
            channels,
            retained_nonempty,
            management,
        ),
        display,
    ) = if source_aware {
        tokio::time::timeout(
            Duration::from_secs(5),
            repo.snapshot_for_display(&c, separate_channel_resume),
        )
        .await
        .map_err(|_| {
            AppError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "home_source_timeout",
            )
        })?
        .map_err(error)?
    } else {
        let (revision, prefs, enrollment) =
            repo.snapshot(&c).await.map_err(error)?;
        let revision_key = catalog.revision_for(&prefs);
        (
            (
                revision,
                prefs,
                enrollment,
                revision_key,
                None,
                false,
                HomeChannelsConfigStateV1::NotConfigured,
            ),
            HomeChannelRead::default(),
        )
    };
    // One budget across all rows; never reset a per-row timer into an unbounded GET.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let catalog_keys = prefs
        .iter()
        .filter(|pref| {
            !pref.hidden && catalog.definition(&pref.row_key).is_some()
        })
        .map(|pref| pref.row_key.clone())
        .collect::<Vec<_>>();
    let mut evaluations = None;
    let mut catalog_fields = None;
    let mut rows = vec![];
    let mut channel_slots = Vec::new();
    for pref in prefs {
        if pref.hidden && !q.include_hidden {
            continue;
        }
        if source_aware && pref.row_key == CHANNELS_ROW {
            let channel_ids = channels
                .as_ref()
                .map(|c| c.channel_ids.clone())
                .unwrap_or_default();
            let unavailable =
                !pref.hidden && retained_nonempty && channel_ids.is_empty();
            rows.push(HomeRow {
                row_key: pref.row_key,
                kind: HomeRowKind::Channels,
                title: "Channels".into(),
                reason: None,
                collection_id: None,
                definition_revision: None,
                position: pref.position,
                pinned: pref.pinned,
                hidden: pref.hidden,
                state: if pref.hidden {
                    HomeRowState::Hidden
                } else if unavailable {
                    HomeRowState::Unavailable
                } else if channel_ids.is_empty() {
                    HomeRowState::Empty
                } else {
                    HomeRowState::Ready
                },
                items: vec![],
                evaluated_at: None,
                can_copy: false,
                unavailable_reason: unavailable
                    .then(|| "home_channels_unavailable".into()),
                source: Some(HomeRowSource::Channels {
                    version: 1,
                    channel_ids,
                }),
            });
            continue;
        }
        let resume = pref.row_key == CONTINUE_WATCHING;
        let definition = catalog.definition(&pref.row_key);
        let attached = attached_collection(&pref.row_key);
        let mut row = HomeRow {
            row_key: pref.row_key.clone(),
            kind: if resume {
                HomeRowKind::ContinueWatching
            } else {
                HomeRowKind::Collection
            },
            title: definition.map(|d| d.title.clone()).unwrap_or_else(|| {
                if resume {
                    "Continue watching"
                } else {
                    "Collection unavailable"
                }
                .into()
            }),
            reason: definition.map(|d| d.reason.clone()),
            collection_id: None,
            definition_revision: None,
            position: pref.position,
            pinned: pref.pinned,
            hidden: pref.hidden,
            state: if pref.hidden {
                HomeRowState::Hidden
            } else {
                HomeRowState::Empty
            },
            items: vec![],
            evaluated_at: None,
            can_copy: definition.is_some(),
            source: if resume {
                Some(HomeRowSource::Operational)
            } else {
                None
            },
            unavailable_reason: None,
        };
        if !pref.hidden || attached.is_some() {
            let result = tokio::time::timeout_at(deadline, async {
                if let Some(id) = attached {
                    let snapshot = repo
                        .collection_snapshot(
                            &c,
                            id,
                            (!pref.hidden).then_some(limit as u16),
                        )
                        .await
                        .map_err(error)?
                        .ok_or_else(|| {
                            AppError::not_found("home_source_unavailable")
                        })?;
                    let ordered = collection_media && !pref.hidden && snapshot.requires_ordered_window;
                    let (members, catalog) = if ordered {
                        collection_media::window(
                            &state, &c, id, snapshot.definition_revision, snapshot.items,
                            limit as usize,
                        ).await?
                    } else { (snapshot.items, Vec::new()) };
                    // Bind the ordered targets in this viewer's actual window.
                    // An album-only collection has no legacy discovery members.
                    let membership_fingerprint = if !ordered {
                        snapshot.membership_fingerprint
                    } else {
                        let video = members.iter().map(|entry| entry.media_id).collect::<Vec<_>>();
                        let placed = catalog.iter().map(|entry| (entry.position, entry.summary.target)).collect::<Vec<_>>();
                        Some(ferrex_core::application::lab_selection::canonical_hash(
                            &("home_collection_media_v1", video, placed)
                        )?)
                    };
                    row.title = snapshot.title;
                    row.collection_id = Some(id);
                    row.definition_revision =
                        Some(snapshot.definition_revision.to_string());
                    row.evaluated_at = Some(snapshot.evaluated_at);
                    row.source = Some(HomeRowSource::Collection {
                        collection_id: id,
                        catalog,
                        definition_revision: snapshot.definition_revision,
                        rule_hash: snapshot.rule_hash,
                        window_limit: snapshot.window_limit,
                        membership_fingerprint,
                        evaluated_at: snapshot.evaluated_at,
                    });
                    if !pref.hidden && !members.is_empty() {
                        row.items = project(
                            &state,
                            &repo,
                            &c,
                            members,
                            "",
                            None,
                        )
                        .await?;
                    }
                } else if resume {
                    let mut watch = state
                        .unit_of_work()
                        .watch_status
                        .get_continue_watching_authorized(&c, limit as usize)
                        .await?;
                    let placed =
                        place_channels(&mut watch, &display, limit as usize);
                    row.items = watch
                        .iter()
                        .map(discovery_item_from_continue_watching)
                        .collect();
                    channel_slots = placed;
                } else {
                    if evaluations.is_none() {
                        let keys = catalog_keys
                            .iter()
                            .map(String::as_str)
                            .collect::<Vec<_>>();
                        evaluations = Some(
                            repo.evaluate_many(&c, &keys, limit)
                                .await
                                .map_err(error),
                        );
                        // The evaluator bounds this set to visible catalog rows
                        // times the negotiated limit. A failed shared query
                        // falls back to individual rows under the same deadline.
                        if let Some(Ok(rows)) = &evaluations
                            && rows.len() > 1
                        {
                            let ids = rows
                                .values()
                                .flat_map(|(_, _, members)| {
                                    members.iter().map(|m| m.media_id)
                                })
                                .collect::<Vec<_>>();
                            match MemberFields::read(&state, &repo, &c, &ids)
                                .await
                            {
                                Ok(fields) if fields.cards.is_ok() => {
                                    catalog_fields = Some(fields)
                                }
                                Err(e) if e.status == StatusCode::CONFLICT => {
                                    return Err(e);
                                }
                                _ => {}
                            }
                        }
                    }
                    let (id, hash, members) = match evaluations
                        .as_mut()
                        .expect("evaluated catalog")
                    {
                        Ok(rows) => {
                            rows.remove(&pref.row_key).ok_or_else(|| {
                                AppError::not_found("home_not_found")
                            })?
                        }
                        Err(error) => {
                            return Err(AppError::new(
                                error.status,
                                error.message.clone(),
                            ));
                        }
                    };
                    row.collection_id = Some(id);
                    row.source = Some(HomeRowSource::Catalog {
                        definition_revision: hash.clone(),
                    });
                    row.definition_revision = Some(hash);
                    row.items = project(
                        &state,
                        &repo,
                        &c,
                        members,
                        row.reason.as_deref().unwrap_or(""),
                        catalog_fields.as_ref(),
                    )
                    .await?;
                }
                Ok::<(), AppError>(())
            })
            .await;
            match result {
                Ok(Ok(())) => {
                    row.state = if pref.hidden {
                        HomeRowState::Hidden
                    } else if row.displayed_len() == 0 {
                        HomeRowState::Empty
                    } else {
                        HomeRowState::Ready
                    };
                    if !pref.hidden && row.evaluated_at.is_none() {
                        row.evaluated_at = Some(chrono::Utc::now());
                    }
                }
                Ok(Err(e)) if e.status == StatusCode::CONFLICT => {
                    return Err(e);
                }
                failure => {
                    row.items.clear();
                    if let Some(HomeRowSource::Collection { catalog, .. }) = &mut row.source {
                        catalog.clear();
                    }
                    row.state = HomeRowState::Unavailable;
                    row.unavailable_reason = Some(
                        if failure.is_err() {
                            "home_evaluation_timeout"
                        } else {
                            "home_evaluation_unavailable"
                        }
                        .into(),
                    );
                }
            }
        }
        rows.push(row);
    }
    let continue_channel_ids: Vec<_> =
        channel_slots.iter().map(|slot| slot.channel_id).collect();
    let placed: HashSet<_> = continue_channel_ids.iter().copied().collect();
    channel_slots.extend(
        display
            .shelf
            .into_iter()
            .filter(|slot| !placed.contains(&slot.channel_id)),
    );
    // Only decorate cards that survived the mixed limit. A slow image lookup
    // must not hold the layout lock or consume the Home evaluation budget.
    let art_deadline =
        deadline.min(tokio::time::Instant::now() + Duration::from_millis(250));
    let channel_art = async {
        if channel_slots.is_empty() {
            return;
        }
        match tokio::time::timeout_at(
            art_deadline,
            repo.attach_channel_art(&c, &mut channel_slots),
        )
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(_)) => tracing::warn!("Home channel artwork unavailable"),
            Err(_) => tracing::debug!("Home channel artwork timed out"),
        }
    };
    let (media_art, ()) = tokio::join!(
        authorize_home_art(&state, &c, &mut rows, art_deadline),
        channel_art,
    );
    media_art?;
    let current = state
        .unit_of_work()
        .content_access
        .resolve_corpus(c.account_id())
        .await?;
    if current.server_id() != c.server_id()
        || current.policy_revision() != c.policy_revision()
        || current.corpus_revision() != c.corpus_revision()
    {
        return Err(AppError::conflict("home_authority_changed"));
    }
    Ok(Json(ApiResponse::success(HomeResponse {
        schema_version: if source_aware { 2 } else { 1 },
        server_id: c.server_id(),
        authority: HomeAuthority {
            policy_revision: c.policy_revision(),
            corpus_revision: c.corpus_revision(),
        },
        catalog_status: if catalog.definitions().next().is_some() {
            HomeCatalogStatus::Ready
        } else {
            HomeCatalogStatus::Unconfigured
        },
        catalog_revision,
        layout_revision,
        taste: HomeTaste {
            supported: false,
            enabled: false,
        },
        rows,
        channels_config_v1: source_aware.then_some(management),
        continue_channel_ids,
        channel_slots,
        row_sources: Some(ferrex_core::domain::home::source_support(
            source_aware,
        )),
        suggestions: Some(HomeSuggestions::new(
            enrollment,
            catalog.recommendations(),
        )),
    })))
}
pub async fn layout(
    State(state): State<AppState>,
    Extension(c): Extension<AuthorizedCorpus>,
    Extension(catalog): Extension<Arc<HomeCatalog>>,
    Json(r): Json<HomeLayoutCommand>,
) -> AppResult<Json<ApiResponse<HomeLayoutResponse>>> {
    let repository =
        HomeRepository::new(state.postgres().pool().clone(), catalog);
    let response = match r {
        HomeLayoutCommand::Legacy(request) => {
            repository.layout(&c, request).await
        }
        HomeLayoutCommand::Sources(request) => {
            repository.layout_sources(&c, request).await
        }
    }
    .map_err(error)?;
    Ok(Json(ApiResponse::success(response)))
}
pub async fn copy(
    State(state): State<AppState>,
    Extension(c): Extension<AuthorizedCorpus>,
    Extension(catalog): Extension<Arc<HomeCatalog>>,
    Path(key): Path<String>,
    Json(r): Json<HomeCopyRequest>,
) -> AppResult<Json<ApiResponse<HomeCopyResponse>>> {
    let key = key
        .strip_suffix(":copy")
        .ok_or_else(|| AppError::not_found("home_not_found"))?;
    Ok(Json(ApiResponse::success(
        HomeRepository::new(state.postgres().pool().clone(), catalog)
            .copy(&c, key, r)
            .await
            .map_err(error)?,
    )))
}

async fn album_collection(
    State(state): State<AppState>,
    Extension(c): Extension<AuthorizedCorpus>,
    Json(request): Json<AlbumCollectionRequest>,
) -> AppResult<Json<ApiResponse<AlbumCollection>>> {
    use ferrex_core::database::repositories::collections::PostgresCollectionRepository;
    let features = crate::infra::config::catalog_features(state.config());
    let repo = PostgresCollectionRepository::new(state.postgres().pool().clone());
    Ok(Json(ApiResponse::success(
        repo.album_collection(&c, request, features).await?,
    )))
}

pub async fn attach(
    State(state): State<AppState>,
    Extension(c): Extension<AuthorizedCorpus>,
    Extension(catalog): Extension<Arc<HomeCatalog>>,
    Json(r): Json<HomeAttachRequest>,
) -> AppResult<Json<ApiResponse<HomeSourceMutationResponse>>> {
    Ok(Json(ApiResponse::success(
        HomeRepository::new(state.postgres().pool().clone(), catalog)
            .attach(&c, r)
            .await
            .map_err(error)?,
    )))
}
pub async fn detach(
    State(state): State<AppState>,
    Extension(c): Extension<AuthorizedCorpus>,
    Extension(catalog): Extension<Arc<HomeCatalog>>,
    Json(r): Json<HomeDetachRequest>,
) -> AppResult<Json<ApiResponse<HomeSourceMutationResponse>>> {
    Ok(Json(ApiResponse::success(
        HomeRepository::new(state.postgres().pool().clone(), catalog)
            .detach(&c, r)
            .await
            .map_err(error)?,
    )))
}
