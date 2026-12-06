//! One publication path for manifests, cache fills, FlatBuffers and scan events.
//! Durable rkyv bytes are the hash domain. Warm manifests read only fences;
//! cache fills after restart reload exactly those bytes without rehydration.
use axum::{body::Bytes, http::StatusCode};
use dashmap::DashMap;
use ferrex_core::{
    api::types::{
        MovieReferenceBatchBlob, MovieReferenceBatchBundleResponse,
        MovieReferenceBatchResponse, SeriesBundleBlob,
        SeriesBundleBundleResponse, SeriesBundleResponse,
    },
    application::unit_of_work::AppUnitOfWork,
    database::repository_ports::media_references::{
        ArchiveKey, ArchivePublication,
    },
    types::{LibraryId, SeriesID},
};
use ferrex_flatbuffers::conversions::batch_data as fb;
use rayon::prelude::*;
use sha2::Digest;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use tokio::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArchiveWireFormat {
    Rkyv,
    FlatBuffers,
}
#[derive(Debug, Clone)]
struct Artifact {
    publication: ArchivePublication,
    bytes: Bytes,
    flatbuffers: Option<Bytes>,
}
#[derive(Debug, Default)]
struct LibraryState {
    artifacts: HashMap<ArchiveKey, Artifact>,
    bundles: HashMap<
        ArchiveWireFormat,
        (Vec<(ArchiveKey, u64, Option<u64>)>, Bytes),
    >,
    /// Kinds whose legacy version rows are known in sync with their
    /// publications. Cleared before any publish and set only after its
    /// reconcile succeeds, so an error or a dropped request in between leaves
    /// the next refresh to heal them; also heals publications made before a
    /// restart or by an older server.
    reconciled_kinds: HashSet<String>,
}
#[derive(Debug, Default)]
pub struct ArchiveCache {
    libraries: DashMap<LibraryId, Arc<Mutex<LibraryState>>>,
}

fn internal(err: impl std::fmt::Display) -> StatusCode {
    tracing::error!(error=%err,"archive publication failed");
    StatusCode::INTERNAL_SERVER_ERROR
}
pub(crate) fn content_hash(bytes: &[u8]) -> u64 {
    let digest = sha2::Sha256::digest(bytes);
    u64::from_be_bytes(digest[..8].try_into().expect("sha256 prefix"))
}
#[derive(Debug)]
enum CanonicalArchive {
    Movie(MovieReferenceBatchResponse),
    Series(SeriesBundleResponse),
}
impl CanonicalArchive {
    fn serialize(self) -> Result<Bytes, StatusCode> {
        let bytes = match self {
            Self::Movie(dto) => rkyv::to_bytes::<rkyv::rancor::Error>(&dto),
            Self::Series(dto) => rkyv::to_bytes::<rkyv::rancor::Error>(&dto),
        }
        .map_err(internal)?;
        Ok(Bytes::from(bytes.into_vec()))
    }
}
/// Series per bulk hydration round; bounds `= ANY($1)` arrays and peak rows.
const SERIES_HYDRATION_CHUNK: usize = 2048;

async fn build_archives(
    uow: &AppUnitOfWork,
    library: LibraryId,
    states: &[ArchivePublication],
) -> Result<Vec<(ArchivePublication, Bytes)>, StatusCode> {
    let mut inputs = Vec::with_capacity(states.len());
    if states.is_empty() {
        return Ok(vec![]);
    }
    match states[0].key {
        ArchiveKey::Movie(_) => {
            let ids = states
                .iter()
                .filter_map(|s| match s.key {
                    ArchiveKey::Movie(id) => Some(id),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let movies = uow
                .media_refs
                .get_movie_references_for_batches(&library, &ids)
                .await
                .map_err(internal)?;
            let mut grouped: HashMap<_, Vec<_>> = HashMap::new();
            for movie in movies {
                if let Some(id) = movie.batch_id {
                    grouped.entry(id).or_default().push(movie);
                }
            }
            for state in states {
                let ArchiveKey::Movie(id) = state.key else {
                    return Err(StatusCode::INTERNAL_SERVER_ERROR);
                };
                let mut movies = grouped.remove(&id).unwrap_or_default();
                movies.sort_by_key(|m| m.id.to_uuid());
                inputs.push((
                    state.clone(),
                    CanonicalArchive::Movie(MovieReferenceBatchResponse {
                        library_id: library,
                        batch_id: id,
                        movies,
                    }),
                ));
            }
        }
        ArchiveKey::Series(_) => {
            let ordered = states
                .iter()
                .filter_map(|s| match s.key {
                    ArchiveKey::Series(id) => Some(id),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let ids = ordered.iter().copied().collect::<HashSet<_>>();
            // Hydrate exactly the dirty series, a bounded chunk per bulk round
            // (a fixed ~30 statements) rather than ~20 statements per series or
            // the whole library. A series deleted after the manifest read is
            // absent here and skipped below; the next pass no longer lists it.
            let (mut series, mut seasons, mut episodes) =
                (vec![], vec![], vec![]);
            for chunk in ordered.chunks(SERIES_HYDRATION_CHUNK) {
                let refs = chunk.iter().collect::<Vec<_>>();
                let (s, se, e) = tokio::join!(
                    uow.media_refs.get_series_bulk(&refs),
                    uow.media_refs.get_seasons_for_series(chunk),
                    uow.media_refs.get_episodes_for_series(chunk)
                );
                series.extend(s.map_err(internal)?);
                seasons.extend(se.map_err(internal)?);
                episodes.extend(e.map_err(internal)?);
            }
            let mut series = series
                .into_iter()
                .filter(|s| s.library_id == library && ids.contains(&s.id))
                .map(|s| (s.id, s))
                .collect::<HashMap<_, _>>();
            let mut season_map: HashMap<SeriesID, Vec<_>> = HashMap::new();
            let mut episode_map: HashMap<SeriesID, Vec<_>> = HashMap::new();
            for s in seasons {
                if ids.contains(&s.series_id) {
                    season_map.entry(s.series_id).or_default().push(s);
                }
            }
            for e in episodes {
                if ids.contains(&e.series_id) {
                    episode_map.entry(e.series_id).or_default().push(e);
                }
            }
            for state in states {
                let ArchiveKey::Series(id) = state.key else {
                    return Err(StatusCode::INTERNAL_SERVER_ERROR);
                };
                let Some(mut series) = series.remove(&id) else {
                    continue;
                };
                let mut seasons = season_map.remove(&id).unwrap_or_default();
                let mut episodes = episode_map.remove(&id).unwrap_or_default();
                seasons
                    .sort_by_key(|s| (s.season_number.value(), s.id.to_uuid()));
                episodes.sort_by_key(|e| {
                    (
                        e.season_number.value(),
                        e.episode_number.value(),
                        e.id.to_uuid(),
                    )
                });
                series.details.available_seasons = Some(seasons.len() as u16);
                series.details.available_episodes = Some(episodes.len() as u16);
                inputs.push((
                    state.clone(),
                    CanonicalArchive::Series(SeriesBundleResponse {
                        library_id: library,
                        series_id: id,
                        series,
                        seasons,
                        episodes,
                    }),
                ));
            }
        }
    }
    tokio::task::spawn_blocking(move || {
        inputs
            .into_par_iter()
            .map(|(state, dto)| Ok((state, dto.serialize()?)))
            .collect::<Result<Vec<_>, StatusCode>>()
    })
    .await
    .map_err(internal)?
}

impl ArchiveCache {
    fn library(&self, id: LibraryId) -> Arc<Mutex<LibraryState>> {
        self.libraries
            .entry(id)
            .or_insert_with(|| Arc::new(Mutex::new(LibraryState::default())))
            .clone()
    }
    async fn refresh(
        &self,
        uow: &AppUnitOfWork,
        library: LibraryId,
        kind: &str,
        requested: Option<&HashSet<ArchiveKey>>,
        cache: &mut LibraryState,
    ) -> Result<Vec<ArchivePublication>, StatusCode> {
        // Manifest reads are pure; the legacy rows change only when a
        // publication does, so reconcile after publishing, and here whenever
        // they are not known in sync (first use, or an interrupted publish).
        if !cache.reconciled_kinds.contains(kind) {
            uow.media_refs
                .reconcile_archive_versions(library, kind)
                .await
                .map_err(internal)?;
            cache.reconciled_kinds.insert(kind.to_owned());
        }
        for _ in 0..3 {
            let mut states = match requested {
                Some(ids) => {
                    let keys = ids.iter().copied().collect::<Vec<_>>();
                    uow.media_refs
                        .archive_publications_for(library, kind, &keys)
                        .await
                }
                None => {
                    uow.media_refs.archive_publications(library, kind).await
                }
            }
            .map_err(internal)?;
            if let Some(ids) = requested {
                states.retain(|s| ids.contains(&s.key));
            }
            states.sort_by_key(|s| s.key.storage_key());
            let dirty = states
                .iter()
                .filter(|s| !s.is_current())
                .cloned()
                .collect::<Vec<_>>();
            if dirty.is_empty() {
                return Ok(states);
            }
            let built = build_archives(uow, library, &dirty).await?;
            cache.reconciled_kinds.remove(kind);
            let mut published = false;
            for (source, bytes) in built {
                if let Some(publication) = uow
                    .media_refs
                    .publish_archive(
                        library,
                        source.key,
                        source.source_revision,
                        content_hash(&bytes),
                        &bytes,
                    )
                    .await
                    .map_err(internal)?
                {
                    published = true;
                    cache.artifacts.insert(
                        source.key,
                        Artifact {
                            publication,
                            bytes,
                            flatbuffers: None,
                        },
                    );
                }
            }
            if published {
                uow.media_refs
                    .reconcile_archive_versions(library, kind)
                    .await
                    .map_err(internal)?;
                cache.reconciled_kinds.insert(kind.to_owned());
            }
        }
        Err(StatusCode::SERVICE_UNAVAILABLE)
    }
    pub async fn manifest(
        &self,
        uow: Arc<AppUnitOfWork>,
        library: LibraryId,
        kind: &str,
    ) -> Result<Vec<ArchivePublication>, StatusCode> {
        let entry = self.library(library);
        let mut cache = entry.lock().await;
        let states =
            self.refresh(&uow, library, kind, None, &mut cache).await?;
        let ids = states.iter().map(|s| s.key).collect::<HashSet<_>>();
        cache.artifacts.retain(|id, _| ids.contains(id));
        Ok(states)
    }
    async fn artifact<'a>(
        &self,
        uow: &AppUnitOfWork,
        library: LibraryId,
        state: &ArchivePublication,
        cache: &'a mut LibraryState,
    ) -> Result<&'a mut Artifact, StatusCode> {
        let valid = cache.artifacts.get(&state.key).is_some_and(|a| {
            a.publication.version == state.version
                && a.publication.content_hash == state.content_hash
        });
        if !valid {
            let loaded = uow
                .media_refs
                .load_published_archive(library, state.key)
                .await
                .map_err(internal)?
                .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
            // The source may change between the manifest and this read. Never
            // attach a newer payload to the earlier manifest's version.
            if loaded.publication.version != state.version
                || loaded.publication.content_hash != state.content_hash
            {
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            }
            if !validate_payload(library, state.key, &loaded.bytes)
                || Some(content_hash(&loaded.bytes))
                    != loaded.publication.content_hash
            {
                uow.media_refs
                    .discard_archive_payload(library, &loaded.publication)
                    .await
                    .map_err(internal)?;
                // Rebuild from the current source. A later manifest observes a
                // new version only if the repaired canonical hash changed.
                let built = build_archives(
                    uow,
                    library,
                    std::slice::from_ref(&loaded.publication),
                )
                .await?;
                cache.reconciled_kinds.remove(state.key.kind());
                for (source, bytes) in built {
                    if let Some(publication) = uow
                        .media_refs
                        .publish_archive(
                            library,
                            source.key,
                            source.source_revision,
                            content_hash(&bytes),
                            &bytes,
                        )
                        .await
                        .map_err(internal)?
                    {
                        uow.media_refs
                            .reconcile_archive_versions(
                                library,
                                state.key.kind(),
                            )
                            .await
                            .map_err(internal)?;
                        cache
                            .reconciled_kinds
                            .insert(state.key.kind().to_owned());
                        if publication.version != state.version
                            || publication.content_hash != state.content_hash
                        {
                            return Err(StatusCode::SERVICE_UNAVAILABLE);
                        }
                        cache.artifacts.insert(
                            state.key,
                            Artifact {
                                publication,
                                bytes,
                                flatbuffers: None,
                            },
                        );
                        return cache
                            .artifacts
                            .get_mut(&state.key)
                            .ok_or(StatusCode::INTERNAL_SERVER_ERROR);
                    }
                }
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            }
            cache.artifacts.insert(
                state.key,
                Artifact {
                    publication: loaded.publication,
                    bytes: Bytes::from(loaded.bytes),
                    flatbuffers: None,
                },
            );
        }
        cache
            .artifacts
            .get_mut(&state.key)
            .ok_or(StatusCode::INTERNAL_SERVER_ERROR)
    }
    pub async fn single(
        &self,
        uow: Arc<AppUnitOfWork>,
        library: LibraryId,
        key: ArchiveKey,
        format: ArchiveWireFormat,
    ) -> Result<Bytes, StatusCode> {
        let entry = self.library(library);
        let mut cache = entry.lock().await;
        let requested = HashSet::from([key]);
        let states = self
            .refresh(&uow, library, key.kind(), Some(&requested), &mut cache)
            .await?;
        let state = states.first().ok_or(StatusCode::NOT_FOUND)?;
        let artifact = self.artifact(&uow, library, state, &mut cache).await?;
        if format == ArchiveWireFormat::Rkyv {
            return Ok(artifact.bytes.clone());
        }
        if let Some(bytes) = &artifact.flatbuffers {
            return Ok(bytes.clone());
        }
        let bytes = artifact.bytes.clone();
        let version = artifact.publication.version;
        let encoded = tokio::task::spawn_blocking(move || match key {
            ArchiveKey::Movie(_) => {
                let dto = decode_movie(&bytes)?;
                let encoded = fb::serialize_movie_batch_data(&fb::MovieBatch {
                    batch_id: dto.batch_id.as_u32(),
                    version,
                    movies: &dto.movies,
                });
                warn_if_movie_answer_over_limit(
                    library,
                    dto.batch_id.as_u32(),
                    encoded.len(),
                );
                Ok::<_, StatusCode>(Bytes::from(encoded))
            }
            ArchiveKey::Series(_) => {
                let dto = decode_series(&bytes)?;
                Ok(Bytes::from(fb::serialize_series_bundle_data(
                    &fb::SeriesBundle {
                        version,
                        series: &dto.series,
                        seasons: &dto.seasons,
                        episodes: &dto.episodes,
                    },
                )))
            }
        })
        .await
        .map_err(internal)??;
        artifact.flatbuffers = Some(encoded.clone());
        Ok(encoded)
    }
    pub async fn bundle(
        &self,
        uow: Arc<AppUnitOfWork>,
        library: LibraryId,
        kind: &str,
        keys: Option<Vec<ArchiveKey>>,
        format: ArchiveWireFormat,
    ) -> Result<Bytes, StatusCode> {
        let requested = keys.map(|k| k.into_iter().collect::<HashSet<_>>());
        if requested.as_ref().is_some_and(|ids| ids.is_empty()) {
            return Err(StatusCode::BAD_REQUEST);
        }
        let entry = self.library(library);
        let mut cache = entry.lock().await;
        let mut states = self
            .refresh(&uow, library, kind, requested.as_ref(), &mut cache)
            .await?;
        if requested
            .as_ref()
            .is_some_and(|ids| ids.len() != states.len())
        {
            return Err(StatusCode::NOT_FOUND);
        }
        // Keep established numeric Movie order and UUID Series order.
        states.sort_by_key(|s| match s.key {
            ArchiveKey::Movie(id) => id.as_u32() as u128,
            ArchiveKey::Series(id) => id.to_uuid().as_u128(),
        });
        let signature = states
            .iter()
            .map(|s| (s.key, s.version, s.content_hash))
            .collect::<Vec<_>>();
        if requested.is_none() {
            if let Some((old, bytes)) = cache.bundles.get(&format) {
                if *old == signature {
                    return Ok(bytes.clone());
                }
            }
        }
        let mut artifacts = Vec::with_capacity(states.len());
        for state in &states {
            artifacts.push((
                state.clone(),
                self.artifact(&uow, library, state, &mut cache)
                    .await?
                    .bytes
                    .clone(),
            ));
        }
        let movies = kind == "movie";
        let bytes = tokio::task::spawn_blocking(move || {
            serialize_bundle(library, movies, format, artifacts)
        })
        .await
        .map_err(internal)??;
        if requested.is_none() {
            cache.bundles.insert(format, (signature, bytes.clone()));
        }
        Ok(bytes)
    }
}
fn validate_payload(library: LibraryId, key: ArchiveKey, bytes: &[u8]) -> bool {
    let mut aligned = rkyv::util::AlignedVec::<16>::new();
    aligned.extend_from_slice(bytes);
    match key {
        ArchiveKey::Movie(id) => rkyv::access::<
            rkyv::Archived<MovieReferenceBatchResponse>,
            rkyv::rancor::Error,
        >(&aligned)
        .is_ok_and(|dto| {
            dto.library_id.as_uuid() == library.0
                && dto.batch_id.0.to_native() == id.as_u32()
        }),
        ArchiveKey::Series(id) => rkyv::access::<
            rkyv::Archived<SeriesBundleResponse>,
            rkyv::rancor::Error,
        >(&aligned)
        .is_ok_and(|dto| {
            dto.library_id.as_uuid() == library.0
                && dto.series_id.to_uuid() == id.0
                && dto.series.id.to_uuid() == id.0
        }),
    }
}
/// One batch's FlatBuffers answer above `MOVIE_BATCH_ANSWER_LIMIT` is a batch
/// outside the size cap's envelope or one allocated before the cap. It is
/// still served (Android reads it), but iOS refuses answers over 32 MiB.
fn warn_if_movie_answer_over_limit(
    library: LibraryId,
    batch_id: u32,
    bytes: usize,
) {
    if bytes > fb::MOVIE_BATCH_ANSWER_LIMIT {
        tracing::warn!(
            %library,
            batch_id,
            bytes,
            limit = fb::MOVIE_BATCH_ANSWER_LIMIT,
            "movie batch answer exceeds its documented limit; iOS refuses answers over 32 MiB"
        );
    }
}
fn decode_movie(
    bytes: &[u8],
) -> Result<MovieReferenceBatchResponse, StatusCode> {
    // Bytes allocations need not be rkyv-aligned.
    let mut aligned = rkyv::util::AlignedVec::<16>::new();
    aligned.extend_from_slice(bytes);
    rkyv::from_bytes::<MovieReferenceBatchResponse, rkyv::rancor::Error>(
        &aligned,
    )
    .map_err(internal)
}
fn decode_series(bytes: &[u8]) -> Result<SeriesBundleResponse, StatusCode> {
    let mut aligned = rkyv::util::AlignedVec::<16>::new();
    aligned.extend_from_slice(bytes);
    rkyv::from_bytes::<SeriesBundleResponse, rkyv::rancor::Error>(&aligned)
        .map_err(internal)
}
fn serialize_bundle(
    library: LibraryId,
    movies: bool,
    format: ArchiveWireFormat,
    artifacts: Vec<(ArchivePublication, Bytes)>,
) -> Result<Bytes, StatusCode> {
    if movies {
        if format == ArchiveWireFormat::Rkyv {
            let batches = artifacts
                .into_iter()
                .map(|(s, bytes)| match s.key {
                    ArchiveKey::Movie(batch_id) => {
                        Ok(MovieReferenceBatchBlob {
                            batch_id,
                            bytes: bytes.to_vec(),
                        })
                    }
                    _ => Err(StatusCode::INTERNAL_SERVER_ERROR),
                })
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(Bytes::from(
                rkyv::to_bytes::<rkyv::rancor::Error>(
                    &MovieReferenceBatchBundleResponse {
                        library_id: library,
                        batches,
                    },
                )
                .map_err(internal)?
                .into_vec(),
            ));
        }
        let decoded = artifacts
            .iter()
            .map(|(s, b)| Ok((s.version, decode_movie(b)?)))
            .collect::<Result<Vec<_>, StatusCode>>()?;
        let borrowed = decoded
            .iter()
            .map(|(version, dto)| fb::MovieBatch {
                batch_id: dto.batch_id.as_u32(),
                version: *version,
                movies: &dto.movies,
            })
            .collect::<Vec<_>>();
        let encoded = fb::serialize_batch_fetch_response(&borrowed);
        if let [batch] = borrowed.as_slice() {
            warn_if_movie_answer_over_limit(
                library,
                batch.batch_id,
                encoded.len(),
            );
        }
        Ok(Bytes::from(encoded))
    } else {
        if format == ArchiveWireFormat::Rkyv {
            let bundles = artifacts
                .into_iter()
                .map(|(s, bytes)| match s.key {
                    ArchiveKey::Series(series_id) => Ok((
                        SeriesBundleBlob {
                            series_id,
                            bytes: bytes.to_vec(),
                        },
                        s.version,
                    )),
                    _ => Err(StatusCode::INTERNAL_SERVER_ERROR),
                })
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(Bytes::from(
                rkyv::to_bytes::<rkyv::rancor::Error>(
                    &SeriesBundleBundleResponse {
                        library_id: library,
                        bundles,
                    },
                )
                .map_err(internal)?
                .into_vec(),
            ));
        }
        let decoded = artifacts
            .iter()
            .map(|(s, b)| Ok((s.version, decode_series(b)?)))
            .collect::<Result<Vec<_>, StatusCode>>()?;
        let borrowed = decoded
            .iter()
            .map(|(version, dto)| fb::SeriesBundle {
                version: *version,
                series: &dto.series,
                seasons: &dto.seasons,
                episodes: &dto.episodes,
            })
            .collect::<Vec<_>>();
        Ok(Bytes::from(fb::serialize_series_bundle_fetch_response(
            &borrowed,
        )))
    }
}
/// Scan finalization uses the same persisted publisher and exact payload.
pub(crate) async fn publish_for_scan(
    uow: Arc<AppUnitOfWork>,
    library: LibraryId,
    key: ArchiveKey,
) -> Result<Bytes, StatusCode> {
    ArchiveCache::default()
        .single(uow, library, key, ArchiveWireFormat::Rkyv)
        .await
}
pub(crate) fn movie_members(
    bytes: &[u8],
) -> Result<Vec<ferrex_core::types::MovieReference>, StatusCode> {
    Ok(decode_movie(bytes)?.movies)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::database::PostgresDatabase;
    use uuid::Uuid;

    fn dirty(series: Uuid) -> ArchivePublication {
        ArchivePublication {
            key: ArchiveKey::Series(SeriesID(series)),
            source_revision: 2,
            published_revision: 1,
            version: 1,
            content_hash: None,
            has_payload: false,
            format_revision: 0,
        }
    }

    /// One tiny available Series (one Season, one Episode) with metadata;
    /// returns (library, series).
    async fn seed_series(pool: &sqlx::PgPool) -> (Uuid, Uuid) {
        let library = Uuid::now_v7();
        let present = Uuid::now_v7();
        let (season, file, episode, image) = (
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
        );
        // Positional ids: $1 library, $2 series, $3 season, $4 file,
        // $5 episode, $6 image. Each statement binds exactly what it uses.
        let ids = [library, present, season, file, episode, image];
        let seeds: [(&str, &[usize]); 9] = [
            (
                "INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,$1::text,'tvshows',ARRAY['/archive-unit'],false,false)",
                &[0],
            ),
            (
                "INSERT INTO series(id,library_id,tmdb_id,title,created_at) VALUES($1,$2,7,'Present','2021-01-01')",
                &[1, 0],
            ),
            (
                "INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'poster','/archive-unit',$2,'series',100,100,0,0)",
                &[5, 1],
            ),
            (
                "INSERT INTO series_metadata(series_id,tmdb_id,name,primary_poster_image_id) VALUES($1,7,'Present',$2)",
                &[1, 5],
            ),
            (
                "INSERT INTO season_references(id,series_id,library_id,season_number,tmdb_series_id,created_at) VALUES($1,$2,$3,1,7,'2021-01-01')",
                &[2, 1, 0],
            ),
            (
                "INSERT INTO season_metadata(season_id,tmdb_id,name,primary_poster_image_id) VALUES($1,8,'Season',$2)",
                &[2, 5],
            ),
            (
                "INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'episode','/archive-unit/1','1.mkv',1)",
                &[3, 0, 4],
            ),
            (
                "INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id,created_at) VALUES($1,$2,$3,$4,1,1,7,'2021-01-01')",
                &[4, 1, 2, 3],
            ),
            (
                "INSERT INTO episode_metadata(episode_id,tmdb_id,season_number,episode_number,name) VALUES($1,9,1,1,'Episode')",
                &[4],
            ),
        ];
        for (statement, binds) in seeds {
            let mut query = sqlx::query(statement);
            for index in binds {
                query = query.bind(ids[*index]);
            }
            query.execute(pool).await.expect(statement);
        }
        (library, present)
    }

    fn unit_of_work(pool: sqlx::PgPool) -> Arc<AppUnitOfWork> {
        Arc::new(
            AppUnitOfWork::from_postgres(Arc::new(
                PostgresDatabase::from_pool(pool),
            ))
            .expect("unit of work"),
        )
    }

    /// A dirty series removed between the manifest read and hydration is
    /// skipped (the next pass no longer lists it) instead of failing every
    /// other series in the same refresh.
    #[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
    async fn series_build_skips_a_series_deleted_after_the_manifest(
        pool: sqlx::PgPool,
    ) {
        let (library, present) = seed_series(&pool).await;
        let uow = unit_of_work(pool);
        let built = build_archives(
            &uow,
            LibraryId(library),
            &[dirty(present), dirty(Uuid::now_v7())],
        )
        .await
        .expect("a missing series must not fail the refresh");
        assert_eq!(built.len(), 1);
        assert_eq!(built[0].0.key, ArchiveKey::Series(SeriesID(present)));
        let dto = decode_series(&built[0].1).expect("canonical bundle");
        assert_eq!((dto.seasons.len(), dto.episodes.len()), (1, 1));
    }

    /// Manifest reads no longer write, so scan finalization must leave the
    /// legacy finalized `series_bundle_versioning` row itself, matching the
    /// publication it just made, with no later manifest read.
    #[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
    async fn publish_for_scan_finalizes_the_legacy_series_version_row(
        pool: sqlx::PgPool,
    ) {
        let (library, present) = seed_series(&pool).await;
        let uow = unit_of_work(pool.clone());
        let bytes = publish_for_scan(
            uow,
            LibraryId(library),
            ArchiveKey::Series(SeriesID(present)),
        )
        .await
        .expect("scan publication");
        let (published, hash): (i64, Option<String>) = sqlx::query_as(
            "SELECT version,content_hash::text FROM archive_publications WHERE library_id=$1 AND kind='series' AND archive_key=$2",
        )
        .bind(library)
        .bind(present.to_string())
        .fetch_one(&pool)
        .await
        .expect("publication row");
        assert_eq!(hash, Some(content_hash(&bytes).to_string()));
        let (finalized, version, bundle_hash): (bool, i64, Option<String>) =
            sqlx::query_as(
                "SELECT finalized,version,bundle_hash::text FROM series_bundle_versioning WHERE library_id=$1 AND series_id=$2",
            )
            .bind(library)
            .bind(present)
            .fetch_one(&pool)
            .await
            .expect("legacy version row written by the publish itself");
        assert!(finalized);
        assert_eq!(version, published);
        assert_eq!(bundle_hash, hash);
    }
    async fn legacy_series_row(
        pool: &sqlx::PgPool,
        library: Uuid,
        series: Uuid,
    ) -> Option<(bool, i64, Option<String>)> {
        sqlx::query_as(
            "SELECT finalized,version,bundle_hash::text FROM series_bundle_versioning WHERE library_id=$1 AND series_id=$2",
        )
        .bind(library)
        .bind(series)
        .fetch_optional(pool)
        .await
        .expect("legacy version row read")
    }

    /// (version, hash) of the committed current publication.
    async fn current_publication(
        pool: &sqlx::PgPool,
        library: Uuid,
        series: Uuid,
    ) -> (i64, Option<String>) {
        sqlx::query_as(
            "SELECT version,content_hash::text FROM archive_publications WHERE library_id=$1 AND kind='series' AND archive_key=$2 AND published_revision=source_revision AND payload IS NOT NULL",
        )
        .bind(library)
        .bind(series.to_string())
        .fetch_one(pool)
        .await
        .expect("the publication itself committed")
    }

    async fn reconciled(cache: &ArchiveCache, library: Uuid) -> bool {
        let entry = cache.library(LibraryId(library));
        entry.lock().await.reconciled_kinds.contains("series")
    }

    /// A publish whose reconcile never completes (here it fails; an error in a
    /// later publish or a dropped request is the same) leaves the legacy row
    /// stale behind a current manifest. The next manifest read must repair it.
    #[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
    async fn interrupted_publication_heals_legacy_rows_on_next_manifest(
        pool: sqlx::PgPool,
    ) {
        let (library, present) = seed_series(&pool).await;
        let uow = unit_of_work(pool.clone());
        let cache = ArchiveCache::default();
        // Rejects only rows actually written, so the leading reconcile (no
        // current publication yet) passes and the post-publish one fails.
        sqlx::raw_sql(
            "CREATE FUNCTION reject_legacy_write() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'injected legacy write failure'; END $$;
             CREATE TRIGGER reject_legacy_row BEFORE INSERT OR UPDATE ON series_bundle_versioning FOR EACH ROW EXECUTE FUNCTION reject_legacy_write();",
        )
        .execute(&pool)
        .await
        .expect("install failure");
        cache
            .manifest(Arc::clone(&uow), LibraryId(library), "series")
            .await
            .expect_err("the post-publish reconcile fails");
        let (published, hash) =
            current_publication(&pool, library, present).await;
        assert_ne!(
            legacy_series_row(&pool, library, present).await,
            Some((true, published, hash.clone()))
        );
        let known_in_sync_after_failure = reconciled(&cache, library).await;

        sqlx::raw_sql(
            "DROP TRIGGER reject_legacy_row ON series_bundle_versioning",
        )
        .execute(&pool)
        .await
        .expect("clear failure");
        let states = cache
            .manifest(Arc::clone(&uow), LibraryId(library), "series")
            .await
            .expect("manifest");
        assert!(states.iter().all(ArchivePublication::is_current));
        assert_eq!(
            legacy_series_row(&pool, library, present).await,
            Some((true, published, hash.clone()))
        );
        assert!(!known_in_sync_after_failure);
        assert!(reconciled(&cache, library).await);

        // The payload repair path publishes too: a stored hash that no longer
        // matches the bytes is republished under a new version. When that
        // reconcile fails, the next manifest read must still sync the row.
        let repair = ArchiveCache::default();
        repair
            .manifest(Arc::clone(&uow), LibraryId(library), "series")
            .await
            .expect("manifest");
        sqlx::raw_sql(&format!(
            "UPDATE archive_publications SET content_hash=1 WHERE library_id='{library}' AND kind='series';
             CREATE TRIGGER reject_legacy_statement BEFORE INSERT ON series_bundle_versioning FOR EACH STATEMENT EXECUTE FUNCTION reject_legacy_write();",
        ))
        .execute(&pool)
        .await
        .expect("mismatched stored hash");
        repair
            .single(
                Arc::clone(&uow),
                LibraryId(library),
                ArchiveKey::Series(SeriesID(present)),
                ArchiveWireFormat::Rkyv,
            )
            .await
            .expect_err("the repair's reconcile fails");
        let (repaired, repaired_hash) =
            current_publication(&pool, library, present).await;
        assert!(repaired > published);
        assert_eq!(repaired_hash, hash);
        let known_in_sync_after_repair_failure =
            reconciled(&repair, library).await;
        sqlx::raw_sql(
            "DROP TRIGGER reject_legacy_statement ON series_bundle_versioning",
        )
        .execute(&pool)
        .await
        .expect("clear failure");
        repair
            .manifest(Arc::clone(&uow), LibraryId(library), "series")
            .await
            .expect("manifest");
        assert_eq!(
            legacy_series_row(&pool, library, present).await,
            Some((true, repaired, repaired_hash))
        );
        assert!(!known_in_sync_after_repair_failure);
    }
}
