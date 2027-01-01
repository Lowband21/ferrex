//! MusicBrainz may accept a search and only part of its release lookups.
//! Keep the ordered IDs on the existing private comparison row. A retry
//! can then request just the missing editions. Never extend the lifetime
//! on another failure or infer completeness from the candidates so far.
use super::*;
use serde::{Deserialize, Serialize};

const VALID_FOR: i64 = 24 * 60 * 60;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Search {
    pub ids: Vec<Uuid>,
    pub complete: bool,
    started: i64,
}

impl Search {
    pub fn new(ids: Vec<Uuid>, complete: bool) -> Self {
        Self {
            ids,
            complete,
            started: chrono::Utc::now().timestamp(),
        }
    }

    pub fn resume(work: &Work, comparison: &mut Comparison) -> Option<Self> {
        let (album, choices) = work.partial()?;
        let new = &comparison.album;
        if album.tracks != new.tracks
            || album.title != new.title
            || album.artist != new.artist
            || album.edition != new.edition
        {
            return None;
        }
        let search: Self =
            serde_json::from_value(choices.get("_search_v1")?.clone()).ok()?;
        let age = chrono::Utc::now().timestamp().checked_sub(search.started)?;
        if !(0..VALID_FOR).contains(&age)
            || search.ids.is_empty()
            || search.ids.len() > LIMIT
            || search.ids.iter().enumerate().any(|(index, id)| {
                id.is_nil() || search.ids[..index].contains(id)
            })
            || album.candidates.len() >= search.ids.len()
        {
            return None;
        }
        let mut patches = json!({});
        for (index, candidate) in album.candidates.iter().enumerate() {
            if !search.ids.contains(&candidate.id)
                || album.candidates[..index]
                    .iter()
                    .any(|c| c.id == candidate.id)
            {
                return None;
            }
            if candidate.selectable {
                let key = candidate.id.to_string();
                let local = choices.get(&key)?.as_object()?;
                let expected = json!(candidate.id);
                if local.len() != work.members.len() + 1
                    || std::iter::once(work.album)
                        .chain(work.members.iter().map(|m| m.item))
                        .any(|item| {
                            local
                                .get(&item.to_string())
                                .and_then(|v| v.get("release_id"))
                                != Some(&expected)
                        })
                {
                    return None;
                }
                patches[key] = Value::Object(local.clone());
            }
        }
        comparison.choices = patches;
        comparison.album.candidates.clone_from(&album.candidates);
        Some(search)
    }

    pub fn save(&self, comparison: &mut Comparison) {
        comparison.choices["_search_v1"] = json!(self);
    }
}
