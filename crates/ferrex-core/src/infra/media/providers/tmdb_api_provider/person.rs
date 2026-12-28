//! Public information about a single credited person. Configuration changes
//! replace Access and its cache, including after a change of language.
use super::{Access, ProviderError, TmdbApiProvider};
use serde::Deserialize;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};
use tokio::sync::{OnceCell, Semaphore};

#[derive(Default, Deserialize)]
pub(crate) struct PersonDetails {
    pub id: i64,
    pub known_for_department: Option<String>,
    pub biography: Option<String>,
    pub birthday: Option<String>,
    pub deathday: Option<String>,
    pub place_of_birth: Option<String>,
}

type Read = Arc<OnceCell<Option<Arc<PersonDetails>>>>;

struct Cached {
    id: i64,
    started: Instant,
    read: Read,
}

pub(super) struct Profiles {
    entries: Mutex<VecDeque<Cached>>,
    permits: Semaphore,
}

impl Profiles {
    pub(super) fn new() -> Self {
        Self {
            entries: Mutex::default(),
            permits: Semaphore::new(2),
        }
    }

    fn slot(&self, id: i64, fetch: bool) -> Option<Read> {
        let mut entries =
            self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries.retain(|entry| {
            let ttl = match entry.read.get() {
                Some(Some(_)) => Duration::from_secs(12 * 60 * 60),
                _ => Duration::from_secs(90),
            };
            entry.started.elapsed() < ttl
        });
        if let Some(entry) = entries.iter().find(|entry| entry.id == id) {
            return Some(entry.read.clone());
        }
        if !fetch || self.permits.available_permits() == 0 {
            return None;
        }
        if entries.len() == 256 {
            entries.pop_front();
        }
        let read = Arc::new(OnceCell::new());
        entries.push_back(Cached {
            id,
            started: Instant::now(),
            read: read.clone(),
        });
        Some(read)
    }
}

impl TmdbApiProvider {
    /// A preview only peeks. It never waits for a pending request, even
    /// when somebody else is already reading this person's biography.
    pub(crate) async fn person_details(
        &self,
        id: i64,
        fetch: bool,
    ) -> Option<Arc<PersonDetails>> {
        let access = self.access();
        if !(1..=i64::from(i32::MAX)).contains(&id)
            || access.api_key.trim().is_empty()
        {
            return None;
        }
        let profiles = &access.profiles;
        let cell = profiles.slot(id, fetch)?;
        if !fetch {
            return cell.get()?.clone();
        }

        let value = cell
            .get_or_init(|| async {
                let _permit = profiles.permits.try_acquire().ok()?;
                let read = access.hear(self.fetch_person(&access, id));
                tokio::time::timeout(Duration::from_secs(3), read)
                    .await
                    .ok()?
                    .ok()
                    .map(Arc::new)
            })
            .await;
        if !Arc::ptr_eq(&access, &self.access()) {
            return None;
        }
        value.clone()
    }

    async fn fetch_person(
        &self,
        access: &Access,
        id: i64,
    ) -> Result<PersonDetails, ProviderError> {
        let mut query = vec![("api_key", access.api_key.as_str())];
        if let Some(language) = access.language.as_deref() {
            query.push(("language", language));
        }
        let bytes = self
            .bounded_metadata(format!("{}/person/{id}", access.address), &query)
            .await?;
        let person: PersonDetails =
            serde_json::from_slice(&bytes).map_err(|_| {
                ProviderError::ParseError("Invalid person metadata".into())
            })?;
        if person.id != id {
            return Err(ProviderError::ParseError(
                "Unexpected person identity".into(),
            ));
        }
        Ok(person)
    }
}
