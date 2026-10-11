//! Typed, qualified viewport reads. Index construction happens at installation,
//! never while rendering. Carts stay shared with the canonical repository.
use super::*;

#[derive(Debug, Clone, Copy)]
pub struct QualifiedMediaQuery {
    pub media_id: MediaID,
    pub expected_library: Option<LibraryId>,
}
#[derive(Debug, Clone)]
pub enum QualifiedMedia {
    Movie(MovieYoke),
    Series(SeriesYoke),
    Season(SeasonYoke),
    Episode(EpisodeYoke),
}
impl QualifiedMedia {
    pub(super) fn try_to_model(&self) -> RepositoryResult<Media> {
        let owned = match self {
            Self::Movie(m) => {
                m.get().try_to_model().map(|m| Media::Movie(Box::new(m)))
            }
            Self::Series(m) => {
                m.get().try_to_model().map(|m| Media::Series(Box::new(m)))
            }
            Self::Season(m) => {
                m.get().try_to_model().map(|m| Media::Season(Box::new(m)))
            }
            Self::Episode(m) => {
                m.get().try_to_model().map(|m| Media::Episode(Box::new(m)))
            }
        };
        owned.map_err(|e| RepositoryError::DeserializationError(e.to_string()))
    }
    pub fn key(&self) -> CatalogueKey {
        match self {
            Self::Movie(m) => CatalogueKey {
                library_id: LibraryId(m.get().library_id.as_uuid()),
                media_id: MediaID::Movie(MovieID(m.get().id.to_uuid())),
            },
            Self::Series(m) => CatalogueKey {
                library_id: LibraryId(m.get().library_id.as_uuid()),
                media_id: MediaID::Series(SeriesID(m.get().id.to_uuid())),
            },
            Self::Season(m) => CatalogueKey {
                library_id: LibraryId(m.get().library_id.as_uuid()),
                media_id: MediaID::Season(SeasonID(m.get().id.to_uuid())),
            },
            Self::Episode(m) => CatalogueKey {
                library_id: LibraryId(m.get().library_id.as_uuid()),
                media_id: MediaID::Episode(
                    ferrex_core::player_prelude::EpisodeID(
                        m.get().id.to_uuid(),
                    ),
                ),
            },
        }
    }
}
#[derive(Debug, Clone)]
pub struct QualifiedMediaRecord {
    pub key: CatalogueKey,
    pub media: QualifiedMedia,
}
#[derive(Debug, Clone)]
pub struct QualifiedMediaLookup {
    pub generation: u64,
    /// One result per query, in the original order. Missing/denied/ambiguous
    /// identities never substitute another media kind or library.
    pub records: Vec<Option<QualifiedMediaRecord>>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Source {
    Archive,
    Overlay(CatalogueOverlay),
    Runtime,
}
#[derive(Debug, Default)]
pub(super) struct QualifiedIndex {
    libraries: HashSet<LibraryId>,
    records:
        HashMap<MediaID, HashMap<LibraryId, HashMap<Source, QualifiedMedia>>>,
    installed: HashMap<(LibraryId, Source), Vec<MediaID>>,
}
impl QualifiedIndex {
    fn insert(
        &mut self,
        expected: CatalogueKey,
        source: Source,
        media: QualifiedMedia,
    ) {
        // A container header alone cannot authorize a mismatched nested record.
        if media.key() != expected {
            return;
        }
        self.records
            .entry(expected.media_id)
            .or_default()
            .entry(expected.library_id)
            .or_default()
            .insert(source, media);
        self.installed
            .entry((expected.library_id, source))
            .or_default()
            .push(expected.media_id);
    }
    fn remove_source(&mut self, library: LibraryId, source: Source) {
        for id in self
            .installed
            .remove(&(library, source))
            .unwrap_or_default()
        {
            if let Some(owners) = self.records.get_mut(&id) {
                if let Some(sources) = owners.get_mut(&library) {
                    sources.remove(&source);
                    if sources.is_empty() {
                        owners.remove(&library);
                    }
                }
                if owners.is_empty() {
                    self.records.remove(&id);
                }
            }
        }
    }
    pub(super) fn archive(cart: &Arc<AlignedVec>) -> Self {
        let mut result = Self::default();
        let libraries = unsafe {
            rkyv::access_unchecked::<ArchivedVec<ArchivedLibrary>>(cart)
        };
        for (li, library) in libraries.iter().enumerate() {
            let library_id = LibraryId(library.get_id().as_uuid());
            if !library.enabled {
                continue;
            }
            result.libraries.insert(library_id);
            for (mi, media) in library
                .media()
                .into_iter()
                .flat_map(|media| media.iter())
                .enumerate()
            {
                let payload = match media {
                    ArchivedMedia::Movie(_) => {
                        QualifiedMedia::Movie(MovieYoke::attach_to_cart(
                            Arc::clone(cart),
                            move |cart| match archived_member(cart, li, mi) {
                                ArchivedMedia::Movie(m) => m,
                                _ => unreachable!(),
                            },
                        ))
                    }
                    ArchivedMedia::Series(_) => {
                        QualifiedMedia::Series(SeriesYoke::attach_to_cart(
                            Arc::clone(cart),
                            move |cart| match archived_member(cart, li, mi) {
                                ArchivedMedia::Series(m) => m,
                                _ => unreachable!(),
                            },
                        ))
                    }
                    ArchivedMedia::Season(_) => {
                        QualifiedMedia::Season(SeasonYoke::attach_to_cart(
                            Arc::clone(cart),
                            move |cart| match archived_member(cart, li, mi) {
                                ArchivedMedia::Season(m) => m,
                                _ => unreachable!(),
                            },
                        ))
                    }
                    ArchivedMedia::Episode(_) => {
                        QualifiedMedia::Episode(EpisodeYoke::attach_to_cart(
                            Arc::clone(cart),
                            move |cart| match archived_member(cart, li, mi) {
                                ArchivedMedia::Episode(m) => m,
                                _ => unreachable!(),
                            },
                        ))
                    }
                };
                result.insert(
                    CatalogueKey {
                        library_id,
                        media_id: payload.key().media_id,
                    },
                    Source::Archive,
                    payload,
                );
            }
        }
        result
    }
    pub(super) fn movie_batch(
        &mut self,
        library: LibraryId,
        batch_id: MovieBatchId,
        cart: Arc<AlignedVec>,
    ) {
        let source = Source::Overlay(CatalogueOverlay::MovieBatch(batch_id));
        self.remove_source(library, source);
        let batch = unsafe {
            rkyv::access_unchecked::<rkyv::Archived<MovieReferenceBatchResponse>>(
                &cart,
            )
        };
        for (i, movie) in batch.movies.iter().enumerate() {
            let id = MediaID::Movie(MovieID(movie.id.to_uuid()));
            let yoke = MovieYoke::attach_to_cart(
                Arc::clone(&cart),
                move |cart| unsafe {
                    &rkyv::access_unchecked::<
                        rkyv::Archived<MovieReferenceBatchResponse>,
                    >(cart)
                    .movies[i]
                },
            );
            self.insert(
                CatalogueKey {
                    library_id: library,
                    media_id: id,
                },
                source,
                QualifiedMedia::Movie(yoke),
            );
        }
    }
    pub(super) fn series_bundle(
        &mut self,
        library: LibraryId,
        id: SeriesID,
        cart: Arc<AlignedVec>,
    ) {
        let source = Source::Overlay(CatalogueOverlay::SeriesBundle(id));
        self.remove_source(library, source);
        let bundle = unsafe {
            rkyv::access_unchecked::<
                rkyv::Archived<
                    ferrex_core::player_prelude::SeriesBundleResponse,
                >,
            >(&cart)
        };
        let series =
            SeriesYoke::attach_to_cart(Arc::clone(&cart), |cart| unsafe {
                &rkyv::access_unchecked::<
                    rkyv::Archived<
                        ferrex_core::player_prelude::SeriesBundleResponse,
                    >,
                >(cart)
                .series
            });
        self.insert(
            CatalogueKey {
                library_id: library,
                media_id: MediaID::Series(id),
            },
            source,
            QualifiedMedia::Series(series),
        );
        for (i, season) in bundle.seasons.iter().enumerate() {
            let id = MediaID::Season(SeasonID(season.id.to_uuid()));
            let yoke = SeasonYoke::attach_to_cart(
                Arc::clone(&cart),
                move |cart| unsafe {
                    &rkyv::access_unchecked::<
                        rkyv::Archived<
                            ferrex_core::player_prelude::SeriesBundleResponse,
                        >,
                    >(cart)
                    .seasons[i]
                },
            );
            self.insert(
                CatalogueKey {
                    library_id: library,
                    media_id: id,
                },
                source,
                QualifiedMedia::Season(yoke),
            );
        }
        for (i, episode) in bundle.episodes.iter().enumerate() {
            let id = MediaID::Episode(ferrex_core::player_prelude::EpisodeID(
                episode.id.to_uuid(),
            ));
            let yoke = EpisodeYoke::attach_to_cart(
                Arc::clone(&cart),
                move |cart| unsafe {
                    &rkyv::access_unchecked::<
                        rkyv::Archived<
                            ferrex_core::player_prelude::SeriesBundleResponse,
                        >,
                    >(cart)
                    .episodes[i]
                },
            );
            self.insert(
                CatalogueKey {
                    library_id: library,
                    media_id: id,
                },
                source,
                QualifiedMedia::Episode(yoke),
            );
        }
    }
    pub(super) fn runtime(
        &mut self,
        key: CatalogueKey,
        entry: &RuntimeMediaEntry,
    ) {
        let cart = entry.cart();
        let media = unsafe { rkyv::access_unchecked::<ArchivedMedia>(&cart) };
        let payload = match media {
            ArchivedMedia::Movie(_) => {
                QualifiedMedia::Movie(MovieYoke::attach_to_cart(cart, |cart| {
                    match runtime_member(cart) {
                        ArchivedMedia::Movie(m) => m,
                        _ => unreachable!(),
                    }
                }))
            }
            ArchivedMedia::Series(_) => QualifiedMedia::Series(
                SeriesYoke::attach_to_cart(cart, |cart| {
                    match runtime_member(cart) {
                        ArchivedMedia::Series(m) => m,
                        _ => unreachable!(),
                    }
                }),
            ),
            ArchivedMedia::Season(_) => QualifiedMedia::Season(
                SeasonYoke::attach_to_cart(cart, |cart| {
                    match runtime_member(cart) {
                        ArchivedMedia::Season(m) => m,
                        _ => unreachable!(),
                    }
                }),
            ),
            ArchivedMedia::Episode(_) => QualifiedMedia::Episode(
                EpisodeYoke::attach_to_cart(cart, |cart| match runtime_member(
                    cart,
                ) {
                    ArchivedMedia::Episode(m) => m,
                    _ => unreachable!(),
                }),
            ),
        };
        // Replace this one identity without retaining repeated SSE versions.
        if let Some(sources) = self
            .records
            .get_mut(&key.media_id)
            .and_then(|owners| owners.get_mut(&key.library_id))
        {
            sources.remove(&Source::Runtime);
        }
        if let Some(ids) =
            self.installed.get_mut(&(key.library_id, Source::Runtime))
        {
            ids.retain(|id| *id != key.media_id);
        }
        self.insert(key, Source::Runtime, payload);
    }
    pub(super) fn remove_runtime(&mut self, key: CatalogueKey) {
        if let Some(owners) = self.records.get_mut(&key.media_id) {
            if let Some(sources) = owners.get_mut(&key.library_id) {
                sources.remove(&Source::Runtime);
                if sources.is_empty() {
                    owners.remove(&key.library_id);
                }
            }
            if owners.is_empty() {
                self.records.remove(&key.media_id);
            }
        }
        if let Some(ids) =
            self.installed.get_mut(&(key.library_id, Source::Runtime))
        {
            ids.retain(|id| *id != key.media_id);
        }
    }
    pub(super) fn owners(&self, id: MediaID) -> Vec<LibraryId> {
        self.records
            .get(&id)
            .map(|owners| owners.keys().copied().collect())
            .unwrap_or_default()
    }
    pub(super) fn clear_runtime(&mut self) {
        for library in self
            .installed
            .keys()
            .filter_map(|(library, source)| {
                (*source == Source::Runtime).then_some(*library)
            })
            .collect::<Vec<_>>()
        {
            self.remove_source(library, Source::Runtime);
        }
    }
}
fn archived_member(
    cart: &AlignedVec,
    library: usize,
    media: usize,
) -> &ArchivedMedia {
    // The seed was validated before indexes/yokes were built; immutable carts
    // keep these exact positions and their archived types alive.
    unsafe {
        &rkyv::access_unchecked::<ArchivedVec<ArchivedLibrary>>(cart)[library]
            .media()
            .unwrap()[media]
    }
}
fn runtime_member(cart: &AlignedVec) -> &ArchivedMedia {
    unsafe { rkyv::access_unchecked::<ArchivedMedia>(cart) }
}
impl MediaRepo {
    fn indexed_payload<'a>(
        &self,
        key: CatalogueKey,
        sources: &'a HashMap<Source, QualifiedMedia>,
    ) -> Option<&'a QualifiedMedia> {
        if self.catalogue_deleted.contains(&key) {
            return None;
        }
        let payload = sources
            .get(&Source::Runtime)
            .filter(|_| self.catalogue_runtime.contains_key(&key))
            .or_else(|| {
                sources
                    .iter()
                    .filter(|(source, _)| matches!(source, Source::Overlay(_)))
                    .max_by_key(|(source, _)| match source {
                        Source::Overlay(CatalogueOverlay::MovieBatch(id)) => {
                            id.as_u32()
                        }
                        _ => 0,
                    })
                    .map(|(_, media)| media)
            })
            .or_else(|| sources.get(&Source::Archive))?;
        (payload.key() == key).then_some(payload)
    }

    /// Compatibility point reads have a typed ID but no owner or authority.
    /// Resolve only an unambiguous installed owner, using the same validated
    /// sources and typed tombstones as qualified reads. Never consult UUID-only
    /// overlays or indexes, which may belong to a different kind or library.
    pub(super) fn legacy_typed_media_internal(
        &self,
        id: MediaID,
    ) -> RepositoryResult<QualifiedMedia> {
        let not_found = || RepositoryError::NotFound {
            entity_type: "media".into(),
            id: id.to_uuid().to_string(),
        };
        let owners = self
            .qualified_index
            .records
            .get(&id)
            .ok_or_else(not_found)?;
        let mut eligible = owners.iter().filter_map(|(library, sources)| {
            // Legacy callers also build runtime/bundle-only repositories with
            // no library seed. Preserve those reads without relaxing the
            // authority and installed-library checks on qualified_media.
            if !self.libraries_index.is_empty()
                && (!self.qualified_index.libraries.contains(library)
                    || !self.libraries_index.contains(library.as_uuid()))
            {
                return None;
            }
            self.indexed_payload(
                CatalogueKey {
                    library_id: *library,
                    media_id: id,
                },
                sources,
            )
        });
        let first = eligible.next().ok_or_else(not_found)?;
        if eligible.next().is_some() {
            return Err(not_found());
        }
        Ok(first.clone())
    }

    pub(crate) fn record_qualified_runtime(
        &mut self,
        key: CatalogueKey,
        entry: &RuntimeMediaEntry,
    ) {
        self.qualified_index.runtime(key, entry);
    }
    pub(crate) fn clear_qualified_runtime(&mut self) {
        self.qualified_index.clear_runtime();
    }
    pub(crate) fn qualified_media_internal(
        &self,
        authority: &ContentAccessSnapshot,
        expected_generation: Option<u64>,
        queries: &[QualifiedMediaQuery],
    ) -> RepositoryResult<QualifiedMediaLookup> {
        if expected_generation.is_some_and(|g| g != self.catalogue_generation)
            || !authority.is_current_at(std::time::SystemTime::now().into())
        {
            return Err(RepositoryError::QueryFailed(
                "Stale catalogue generation or authority".into(),
            ));
        }
        let records = queries
            .iter()
            .map(|query| {
                let owners =
                    self.qualified_index.records.get(&query.media_id)?;
                let mut eligible =
                    owners.iter().filter_map(|(library, sources)| {
                        if query
                            .expected_library
                            .is_some_and(|expected| expected != *library)
                            || !self.qualified_index.libraries.contains(library)
                            || !self.libraries_index.contains(library.as_uuid())
                            || !authority
                                .permitted_library_ids
                                .contains(library)
                        {
                            return None;
                        }
                        let receipt = self.catalogue_receipts.get(library)?;
                        let original = receipt.authority.as_ref()?;
                        if original.account_id != authority.account_id
                            || original.server_id != authority.server_id
                            || original.policy_revision
                                != authority.policy_revision
                            || original.corpus_revision
                                != authority.corpus_revision
                            || original
                                .permitted_library_ids
                                .iter()
                                .collect::<HashSet<_>>()
                                != authority
                                    .permitted_library_ids
                                    .iter()
                                    .collect::<HashSet<_>>()
                        {
                            return None;
                        }
                        let key = CatalogueKey {
                            library_id: *library,
                            media_id: query.media_id,
                        };
                        self.indexed_payload(key, sources).map(|payload| {
                            QualifiedMediaRecord {
                                key,
                                media: payload.clone(),
                            }
                        })
                    });
                let first = eligible.next()?;
                // An unqualified ID never chooses an arbitrary permitted owner.
                if eligible.next().is_some() {
                    None
                } else {
                    Some(first)
                }
            })
            .collect();
        Ok(QualifiedMediaLookup {
            generation: self.catalogue_generation,
            records,
        })
    }
}
