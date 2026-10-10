//! Server-maintained optional suggestions; picker recommendations never enable rows.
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
    MoviesUpTo90,
    ComedyMoviesUpTo110,
    Thrillers90To120,
    Documentaries75To120,
    Movies1980s,
    MoviesBefore1970,
    ScienceFictionMysteryMovies,
    ComedySeries,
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
        use HomeRuleKind::*;
        let definitions = [
            ("movies_up_to_90", "90 minutes or less", "Available movies with runtime 1–90 minutes, most recently added first.", MoviesUpTo90),
            ("comedy_movies_up_to_110", "Comedy under two hours", "Available movies tagged comedy with runtime 1–110 minutes, most recently added first.", ComedyMoviesUpTo110),
            ("thrillers_90_to_120", "Thriller night", "Available movies tagged thriller with runtime 90–120 minutes, newest release date first; unknown release dates last.", Thrillers90To120),
            ("documentaries_75_to_120", "Documentary night", "Available movies tagged documentary with runtime 75–120 minutes, most recently added first.", Documentaries75To120),
            ("movies_1980s", "From the 1980s", "Available movies released from 1980 through 1989, most recently added first.", Movies1980s),
            ("movies_before_1970", "Before 1970", "Available movies released in years 1–1969, newest release date first.", MoviesBefore1970),
            ("science_fiction_mystery_movies", "Science-fiction mysteries", "Available movies explicitly tagged both science fiction and mystery, most recently added first.", ScienceFictionMysteryMovies),
            ("comedy_series", "Comedy series", "Series explicitly tagged comedy with at least one available episode, most recently added first.", ComedySeries),
        ].into_iter().map(|(key, title, reason, rule)| HomeDefinition {
            row_key: key.into(), title: title.into(), reason: reason.into(), rule, requires_taste_consent: false,
        }).collect();
        Self::new(definitions).expect("approved catalog is valid")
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
        let rule_hashes = definitions
            .iter()
            .map(|definition| definition.rule(Uuid::nil()).rule_hash())
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let revision = canonical_hash(&(2, &definitions, rule_hashes))?;
        Ok(Self {
            definitions,
            revision,
        })
    }
    pub fn recommendations(&self) -> Vec<String> {
        [
            "movies_up_to_90",
            "documentaries_75_to_120",
            "movies_1980s",
            "comedy_series",
        ]
        .into_iter()
        .filter(|key| self.definition(key).is_some())
        .map(str::to_owned)
        .collect()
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
                        hidden: key != CONTINUE_WATCHING,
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
        let mut def = self.base_definition(account);
        def.stable_key =
            format!("system:native-home:{server}:{account}:{}", self.row_key);
        def.section_id = self.row_key.clone();
        def.title = self.title.clone();
        def.reason = Some(self.reason.clone());
        // Backing placement is not Home order. Isolate each stable row so reused
        // factory positions cannot collide or overwrite independent preferences.
        def.placement.shelf_key = format!("native:home:{}", self.row_key);
        def.rule = self.rule(account);
        def
    }
    pub fn rule(&self, account: Uuid) -> DynamicCollectionRule {
        let mut rule = self.base_definition(account).rule;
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
        if let CollectionRulePredicate::All { clauses } = &mut rule.predicate {
            use CollectionRuleField::{Genre, ReleaseYear, RuntimeMinutes};
            use CollectionRuleOperator::{
                Between, ContainsAll, Equals, GreaterThanOrEqual, LessThan,
            };
            use CollectionRuleValue::{
                Integer, Integers, String as Text, Strings,
            };
            let field =
                |field, operator, value| CollectionRulePredicate::Field {
                    field,
                    operator,
                    value,
                };
            let runtime = |low, high| {
                field(RuntimeMinutes, Between, Integers(vec![low, high]))
            };
            let genre = |name: &str| field(Genre, Equals, Text(name.into()));
            match self.rule {
                HomeRuleKind::MoviesUpTo90 => clauses.push(runtime(1, 90)),
                HomeRuleKind::ComedyMoviesUpTo110 => {
                    clauses.extend([genre("comedy"), runtime(1, 110)])
                }
                HomeRuleKind::Thrillers90To120 => {
                    clauses.extend([genre("thriller"), runtime(90, 120)])
                }
                HomeRuleKind::Documentaries75To120 => {
                    clauses.extend([genre("documentary"), runtime(75, 120)])
                }
                HomeRuleKind::Movies1980s => clauses.push(field(
                    ReleaseYear,
                    Between,
                    Integers(vec![1980, 1989]),
                )),
                HomeRuleKind::MoviesBefore1970 => clauses.extend([
                    field(ReleaseYear, GreaterThanOrEqual, Integer(1)),
                    field(ReleaseYear, LessThan, Integer(1970)),
                ]),
                HomeRuleKind::ScienceFictionMysteryMovies => {
                    clauses.push(field(
                        Genre,
                        ContainsAll,
                        Strings(vec![
                            "science fiction".into(),
                            "mystery".into(),
                        ]),
                    ))
                }
                HomeRuleKind::ComedySeries => clauses.push(genre("comedy")),
                _ => {}
            }
        }
        if !matches!(
            self.rule,
            HomeRuleKind::RecentlyAddedMovies
                | HomeRuleKind::RecentlyAddedSeries
                | HomeRuleKind::NewestMovieReleases
        ) {
            rule.limit.max_items = Some(20);
            rule.sort.keys[0].field = if matches!(
                self.rule,
                HomeRuleKind::Thrillers90To120 | HomeRuleKind::MoviesBefore1970
            ) {
                CollectionSortField::ReleaseDate
            } else {
                CollectionSortField::RecentlyAdded
            };
        }
        rule
    }
    fn base_definition(&self, account: Uuid) -> SystemCollectionDefinition {
        match self.rule {
            HomeRuleKind::RecentlyAddedSeries | HomeRuleKind::ComedySeries => {
                system_recently_added_series_for_scope(account, None)
            }
            HomeRuleKind::NewestMovieReleases => {
                system_recently_released_movies_collection(account, None)
            }
            _ => system_recently_added_movies_collection(account, None),
        }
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
        rule.limit.max_items =
            Some(limit.min(rule.limit.max_items.unwrap_or(limit)));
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
                HomeRuleKind::RecentlyAddedSeries
                | HomeRuleKind::ComedySeries => CollectionMediaScope::Types {
                    media_types: vec![CollectionMediaKind::Series],
                },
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
