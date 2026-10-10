//! Server-maintained catalog definitions. No shipping starter catalog is enabled.
use crate::{
    api::types::{collections::*, home::*, system_collections::*},
    application::lab_selection::canonical_hash,
    domain::content_access::AuthorizedCorpus,
    error::{MediaError, Result},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;
pub const CONTINUE_WATCHING: &str = "continue_watching";
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeRuleKind {
    RecentlyAddedMovies,
    RecentlyAddedSeries,
    NewestMovieReleases,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeDefinition {
    pub row_key: String,
    pub title: String,
    pub reason: String,
    pub rule: HomeRuleKind,
    pub requires_taste_consent: bool,
}
#[derive(Debug, Clone)]
pub struct HomeCatalog {
    definitions: Vec<HomeDefinition>,
    revision: String,
}
impl HomeCatalog {
    pub fn production() -> Self {
        Self::new(vec![]).expect("empty catalog is valid")
    }
    /// Trusted server construction, never deserialized from an HTTP request.
    pub fn new(definitions: Vec<HomeDefinition>) -> Result<Self> {
        let mut keys = HashSet::new();
        if definitions.len() > 8
            || definitions.iter().any(|d| {
                d.row_key.is_empty()
                    || d.row_key.len() > 80
                    || d.row_key == CONTINUE_WATCHING
                    || !d.row_key.bytes().all(|b| {
                        b.is_ascii_lowercase()
                            || b.is_ascii_digit()
                            || b == b'_'
                    })
                    || !keys.insert(d.row_key.clone())
                    || d.title.trim().is_empty()
                    || d.title.len() > 512
                    || d.reason.len() > 1024
            })
        {
            return Err(MediaError::InvalidMedia(
                "home_invalid_catalog".into(),
            ));
        }
        let revision = canonical_hash(&(1, &definitions))?;
        Ok(Self {
            definitions,
            revision,
        })
    }
    pub fn revision(&self) -> &str {
        &self.revision
    }
    pub fn definitions(&self) -> impl Iterator<Item = &HomeDefinition> {
        self.definitions
            .iter()
            .filter(|d| !d.requires_taste_consent)
    }
    pub fn definition(&self, key: &str) -> Option<&HomeDefinition> {
        self.definitions().find(|d| d.row_key == key)
    }
    pub fn preferences(
        &self,
        stored: &[HomePreference],
    ) -> Vec<HomePreference> {
        let by_key: BTreeMap<_, _> =
            stored.iter().map(|p| (p.row_key.as_str(), p)).collect();
        let keys = std::iter::once(CONTINUE_WATCHING)
            .chain(self.definitions().map(|d| d.row_key.as_str()));
        let mut rows: Vec<_> = keys
            .enumerate()
            .map(|(position, key)| {
                by_key.get(key).map(|p| (*p).clone()).unwrap_or(
                    HomePreference {
                        row_key: key.into(),
                        hidden: false,
                        pinned: key == CONTINUE_WATCHING,
                        position: position as u32,
                    },
                )
            })
            .collect();
        rows.sort_by_key(|r| (!r.pinned, r.position, r.row_key.clone()));
        for (i, row) in rows.iter_mut().enumerate() {
            row.position = i as u32;
        }
        rows
    }
    pub fn validate_layout(&self, rows: &[HomePreference]) -> Result<()> {
        let expected: HashSet<_> = self
            .preferences(&[])
            .into_iter()
            .map(|p| p.row_key)
            .collect();
        let keys: HashSet<_> = rows.iter().map(|p| p.row_key.clone()).collect();
        let positions: HashSet<_> = rows.iter().map(|p| p.position).collect();
        if rows.len() != expected.len()
            || keys != expected
            || positions.len() != rows.len()
            || rows.iter().any(|p| p.position >= rows.len() as u32)
        {
            return Err(MediaError::InvalidMedia("home_invalid_layout".into()));
        }
        Ok(())
    }
}
impl HomeDefinition {
    pub fn system_definition(
        &self,
        account: Uuid,
        server: Uuid,
    ) -> SystemCollectionDefinition {
        let mut def = match self.rule {
            HomeRuleKind::RecentlyAddedMovies => {
                system_recently_added_movies_collection(account, None)
            }
            HomeRuleKind::RecentlyAddedSeries => {
                system_recently_added_series_for_scope(account, None)
            }
            HomeRuleKind::NewestMovieReleases => {
                system_recently_released_movies_collection(account, None)
            }
        };
        def.stable_key =
            format!("system:native-home:{server}:{account}:{}", self.row_key);
        def.section_id = self.row_key.clone();
        def.title = self.title.clone();
        def.reason = Some(self.reason.clone());
        def.placement.shelf_key = "native:home".into();
        def.rule = self.rule(account);
        def
    }
    pub fn rule(&self, account: Uuid) -> DynamicCollectionRule {
        let mut rule = match self.rule {
            HomeRuleKind::RecentlyAddedMovies => {
                system_recently_added_movies_collection(account, None).rule
            }
            HomeRuleKind::RecentlyAddedSeries => {
                system_recently_added_series_for_scope(account, None).rule
            }
            HomeRuleKind::NewestMovieReleases => {
                system_recently_released_movies_collection(account, None).rule
            }
        };
        // Home recency means all available titles, including completed ones. Preserve
        // the legacy Explore factories' viewing-status behavior for their callers.
        if let CollectionRulePredicate::All { clauses } = &mut rule.predicate {
            clauses.retain(|p| {
                !matches!(
                    p,
                    CollectionRulePredicate::Field {
                        field: CollectionRuleField::WatchStatus,
                        ..
                    }
                )
            });
        }
        rule
    }
    pub fn scoped_rule(
        &self,
        c: &AuthorizedCorpus,
        limit: u32,
    ) -> DynamicCollectionRule {
        let mut rule = self.rule(c.account_id());
        rule.predicate = CollectionRulePredicate::All {
            clauses: vec![
                rule.predicate,
                CollectionRulePredicate::Field {
                    field: CollectionRuleField::LibraryId,
                    operator: CollectionRuleOperator::In,
                    value: CollectionRuleValue::Uuids(
                        c.library_ids().iter().map(|id| id.0).collect(),
                    ),
                },
            ],
        };
        rule.limit.max_items = Some(limit);
        rule
    }
    pub fn copy_request(
        &self,
        account: Uuid,
        title: String,
        catalog_revision: &str,
    ) -> Result<CreateCollectionRequest> {
        let rule = self.rule(account);
        Ok(CreateCollectionRequest {
            title,
            description: Some(self.reason.clone()),
            kind: CollectionKind::DynamicRule,
            source: CollectionSource::DynamicRule,
            owner: CollectionOwner {
                owner_type: CollectionOwnerType::User,
                user_id: Some(account),
                device_id: None,
                display_name: None,
            },
            scope: CollectionScope::User,
            visibility: CollectionVisibility::Private,
            presentation: CollectionPresentationMode::Shelf,
            media_scope: match self.rule {
                HomeRuleKind::RecentlyAddedSeries => {
                    CollectionMediaScope::Types {
                        media_types: vec![CollectionMediaKind::Series],
                    }
                }
                _ => CollectionMediaScope::Types {
                    media_types: vec![CollectionMediaKind::Movie],
                },
            },
            duplicate_policy: CollectionDuplicatePolicy::DeduplicateMedia,
            artwork: Default::default(),
            theme: Default::default(),
            provenance: Some(CollectionProvenance {
                source: CollectionSource::DynamicRule,
                imported_from: Some(format!(
                    "home:{}@{}",
                    self.row_key, catalog_revision
                )),
                rule_hash: Some(rule.rule_hash()?),
                ..Default::default()
            }),
            rule: Some(rule),
        })
    }
}
