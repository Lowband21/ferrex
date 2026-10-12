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
            let ids = states
                .iter()
                .filter_map(|s| match s.key {
                    ArchiveKey::Series(id) => Some(id),
                    _ => None,
                })
                .collect::<HashSet<_>>();
            let (series, seasons, episodes) = if states.len() >= 32 {
                let (s, se, e) = tokio::join!(
                    uow.media_refs.get_library_series(&library),
                    uow.media_refs.get_library_seasons(&library),
                    uow.media_refs.get_library_episodes(&library)
                );
                (
                    s.map_err(internal)?,
                    se.map_err(internal)?,
                    e.map_err(internal)?,
                )
            } else {
                let mut all = (vec![], vec![], vec![]);
                for id in &ids {
                    let (s, se, e) = tokio::join!(
                        uow.media_refs.get_series_reference(id),
                        uow.media_refs.get_series_seasons(id),
                        uow.media_refs.get_series_episodes(id)
                    );
                    all.0.push(s.map_err(internal)?);
                    all.1.extend(se.map_err(internal)?);
                    all.2.extend(e.map_err(internal)?);
                }
                all
            };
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
        for _ in 0..3 {
            let mut states = uow
                .media_refs
                .archive_publications(library, kind)
                .await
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
            for (source, bytes) in build_archives(uow, library, &dirty).await? {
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
                for (source, bytes) in build_archives(
                    uow,
                    library,
                    std::slice::from_ref(&loaded.publication),
                )
                .await?
                {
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
                Ok::<_, StatusCode>(Bytes::from(
                    fb::serialize_movie_batch_data(&fb::MovieBatch {
                        batch_id: dto.batch_id.as_u32(),
                        version,
                        movies: &dto.movies,
                    }),
                ))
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
        Ok(Bytes::from(fb::serialize_batch_fetch_response(&borrowed)))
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
