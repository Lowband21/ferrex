//! Instructions for a private, portable cut. Only the manifest may be sent
//! between servers. The rest of this protocol binds it to a viewer's library.
//! All indices start at zero. Times are half-open presentation milliseconds.
use super::{MAX_REEL_CLIPS, MAX_REEL_MS, StoryReel};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const VERSION: u16 = 1;
pub const MAX_SOURCES: usize = 64;
pub const MAX_SCENES: usize = 512;
pub const MAX_LINKS: usize = 128;
pub const MAX_DURATION_MS: u64 = 12 * 60 * 60 * 1000;
pub const MAX_DOCUMENT: usize = 256 * 1024;
pub const MAX_NAME: usize = 120;
pub const MIN_SCENE_MS: u64 = 500;
const MAX_SOURCE_MS: u64 = 7 * 86_400_000;

/// For looking up possible matches, never for approving a match.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Work {
    Movie {
        tmdb_id: i64,
    },
    Episode {
        series_tmdb_id: i64,
        season: u16,
        episode: u16,
    },
    /// A file without a reliable catalogue match can still be supplied
    /// explicitly, with an exact content digest.
    // A struct variant applies deny_unknown_fields to this object too.
    Unknown {},
}

impl Work {
    pub fn has_catalog_id(self) -> bool {
        !matches!(self, Self::Unknown {})
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edition {
    pub work: Work,
    pub sha256: String,
    pub duration_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    /// Index into the editions.
    pub source: u16,
    pub start_ms: u64,
    pub end_ms: u64,
}

/// A flashback becomes eligible once the trigger has finished. The trigger,
/// every prerequisite and every returned scene must be independently played.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub trigger: u16,
    #[serde(default)]
    pub requires: Vec<u16>,
    pub replay: Vec<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Instructions {
    pub scenes: Vec<Scene>,
    /// The separate, explicitly requested cut. Empty for callback packs.
    #[serde(default)]
    pub order: Vec<u16>,
    #[serde(default)]
    pub links: Vec<Link>,
}

/// This is the entire portable format. No path, URL, title, executable
/// expression, account identifier or caption body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub version: u16,
    pub editions: Vec<Edition>,
    pub instructions: Instructions,
}

impl Manifest {
    /// Validate before resolving or opening any files. Return the duration
    /// of the full cut, with zero denoting a pack of links only.
    pub fn duration_ms(&self) -> Option<u64> {
        if self.version != VERSION
            || self.editions.len() > MAX_SOURCES
            || self.editions.is_empty()
        {
            return None;
        }
        for edition in &self.editions {
            if edition.sha256.len() != 64
                || !edition
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                || !(MIN_SCENE_MS..=MAX_SOURCE_MS)
                    .contains(&edition.duration_ms)
                || match edition.work {
                    Work::Unknown {} => false,
                    Work::Movie { tmdb_id } => tmdb_id <= 0,
                    Work::Episode { series_tmdb_id, .. } => series_tmdb_id <= 0,
                }
            {
                return None;
            }
        }
        self.instructions.validate(self.editions.len(), |index| {
            self.editions[index].duration_ms
        })
    }
}

impl Instructions {
    pub fn scene(&self, index: u16) -> Option<&Scene> {
        self.scenes.get(index as usize)
    }

    fn length(&self, order: &[u16]) -> Option<u64> {
        order.iter().try_fold(0u64, |total, index| {
            let scene = self.scene(*index)?;
            total.checked_add(scene.end_ms.checked_sub(scene.start_ms)?)
        })
    }

    fn validate(
        &self,
        sources: usize,
        duration: impl Fn(usize) -> u64,
    ) -> Option<u64> {
        if !(1..=MAX_SOURCES).contains(&sources)
            || self.scenes.is_empty()
            || self.scenes.len() > MAX_SCENES
            || self.order.len() > MAX_SCENES
            || self.links.len() > MAX_LINKS
            || (self.order.is_empty() && self.links.is_empty())
        {
            return None;
        }
        let mut used = vec![false; sources];
        for scene in &self.scenes {
            let index = scene.source as usize;
            if index >= sources
                || scene.end_ms > duration(index)
                || scene.end_ms.checked_sub(scene.start_ms)? < MIN_SCENE_MS
            {
                return None;
            }
            used[index] = true;
        }
        if used.contains(&false) {
            return None;
        }
        for link in &self.links {
            self.scene(link.trigger)?;
            if link.requires.len() > MAX_SOURCES
                || link.replay.is_empty()
                || link.replay.len() > MAX_REEL_CLIPS as usize
                || link.replay.contains(&link.trigger)
                || link.requires.contains(&link.trigger)
                || self.length(&link.replay)? > MAX_REEL_MS
            {
                return None;
            }
            for at in &link.requires {
                self.scene(*at)?;
            }
        }
        let length = self.length(&self.order)?;
        (length <= MAX_DURATION_MS).then_some(length)
    }
}

/// A reference for this viewer on this server, before export or after import.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub file_id: Uuid,
    pub revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub sources: Vec<Binding>,
    pub instructions: Instructions,
}

impl Draft {
    /// Reject malformed instructions before any file needs to be opened.
    /// Exact duration and version checks still follow on the server.
    pub fn well_formed(&self) -> bool {
        self.instructions
            .validate(self.sources.len(), |_| MAX_SOURCE_MS)
            .is_some()
            && self.sources.iter().enumerate().all(|(i, b)| {
                !b.file_id.is_nil()
                    && !b.revision.is_empty()
                    && !self.sources[..i].iter().any(|s| s.file_id == b.file_id)
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inspection {
    pub manifest: Manifest,
    /// Empty for catalogue lookup. Supply an explicit file in the
    /// corresponding slot to disambiguate multiple copies.
    #[serde(default)]
    pub files: Vec<Option<Uuid>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Match {
    Exact { binding: Binding },
    Missing,
    Ambiguous,
    OtherCut,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Matching {
    pub sources: Vec<Match>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Save {
    /// A private name chosen locally. Never exported or used in a replay.
    pub name: String,
    pub manifest: Manifest,
    pub sources: Vec<Binding>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub id: Uuid,
    pub name: String,
    pub duration_ms: u64,
    pub links: u16,
    pub position_ms: u64,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct List {
    /// Omit while composing to list cuts from other authorized videos.
    pub file_id: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Library {
    pub edits: Vec<Saved>,
}

/// A separate action in the player's edits menu, with a warning that this
/// may include scenes the viewer hasn't seen. Never inferred from a replay.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Play {
    pub start_ms: u64,
    pub include_unseen: bool,
    pub expected_revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    pub start_ms: u64,
    pub total_ms: u64,
    pub next_ms: Option<u64>,
    pub reel: StoryReel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    pub expected_revision: u64,
    pub reel_id: Uuid,
    /// Absolute time on the edit clock. The server verifies this is in
    /// the leased window before advancing the separate checkpoint.
    pub position_ms: u64,
}

/// Propose a rebinding only while both cuts are locally available. A
/// projection is for author review and never supplies playback evidence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Align {
    pub manifest: Manifest,
    pub source: u16,
    pub original: Option<Uuid>,
    pub target: Binding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Matched,
    VisualOnly,
    Gap,
    Ambiguous,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    pub scene: u16,
    pub status: Confidence,
    pub candidate: Option<super::StoryRange>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    pub suggestions: Vec<Suggestion>,
    /// Only supplied if every requested scene matches by picture and sound
    /// and the resulting document passes normal validation.
    pub revised: Option<Manifest>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const EXAMPLE: &str =
        include_str!("../../../../fixtures/story-v1.ferrex.json");

    #[test]
    fn reject_an_invalid_draft_before_hashing_any_media() {
        let document: Manifest = serde_json::from_str(EXAMPLE).unwrap();
        let mut draft = Draft {
            instructions: document.instructions,
            sources: (0..2)
                .map(|_| Binding {
                    file_id: Uuid::now_v7(),
                    revision: "local".to_owned(),
                })
                .collect(),
        };
        assert!(draft.well_formed());
        draft.instructions.scenes[0].end_ms = u64::MAX;
        assert!(!draft.well_formed());
        draft.instructions.scenes[0].end_ms = 10500;
        draft.sources[0].file_id = draft.sources[1].file_id;
        assert!(!draft.well_formed());
        draft.sources.pop();
        assert!(!draft.well_formed());
    }

    #[test]
    fn one_portable_document_carries_a_cut_and_a_separate_protected_link() {
        let manifest: Manifest = serde_json::from_str(EXAMPLE).unwrap();
        assert_eq!(manifest.duration_ms(), Some(10_500));
        let as_json = serde_json::to_value(&manifest).unwrap();
        assert_eq!(as_json, serde_json::from_str::<Value>(EXAMPLE).unwrap());
        // Unknown fields are rejected before inspecting local copies.
        for pointer in [
            "",
            "/editions/0",
            "/editions/0/work",
            "/instructions",
            "/instructions/scenes/1",
            "/instructions/links/0",
        ] {
            let mut v = as_json.clone();
            v.pointer_mut(pointer).unwrap()["url"] =
                json!("file:///not-an-instruction");
            assert!(
                serde_json::from_value::<Manifest>(v).is_err(),
                "{pointer}"
            );
        }
    }

    #[test]
    fn unnamed_work_has_no_hidden_fields_and_keeps_its_wire_shape() {
        let shape = json!({"kind": "unknown"});
        let work = serde_json::from_value::<Work>(shape.clone()).unwrap();
        assert_eq!(serde_json::to_value(work).unwrap(), shape);
        for extra in [
            json!({"kind": "unknown", "path": "private"}),
            json!({"kind": "unknown", "tmdb_id": 1}),
        ] {
            assert!(serde_json::from_value::<Work>(extra).is_err());
        }
    }

    #[test]
    fn ambiguous_keys_and_non_integer_times_are_not_portable() {
        for (key, replacement) in [
            (r#""version": 1"#, r#""vers\u0069on":1, "version":1"#),
            (r#""trigger": 2"#, r#""trigger":2, "trigger":2"#),
            ("10500", "105e2"),
            ("10500", "10500.0"),
        ] {
            let changed = EXAMPLE.replacen(key, replacement, 1);
            assert_ne!(changed, EXAMPLE);
            assert!(serde_json::from_str::<Manifest>(&changed).is_err());
        }
    }

    #[test]
    fn reject_malformed_or_out_of_budget_instructions_even_for_imported_json() {
        let original: Value = serde_json::from_str(EXAMPLE).unwrap();
        for (pointer, value) in [
            ("/version", json!(2)),
            ("/editions/0/work/series_tmdb_id", json!(0)),
            ("/editions/0/sha256", json!("A".repeat(64))),
            ("/editions/1/duration_ms", json!(8000)),
            ("/instructions/scenes/0/source", json!(2)),
            ("/instructions/scenes/0/start_ms", json!(u64::MAX)),
            ("/instructions/scenes/0/end_ms", json!(5499)),
            ("/instructions/order", json!([1, 3])),
            ("/instructions/order", json!(vec![0; MAX_SCENES + 1])),
            ("/instructions/links/0/replay", json!([2])),
            ("/instructions/links/0/replay", json!([])),
            ("/instructions/links/0/requires", json!([3])),
            ("/instructions/links/0/requires", json!([2])),
        ] {
            let mut v = original.clone();
            *v.pointer_mut(pointer).unwrap() = value;
            assert!(
                serde_json::from_value::<Manifest>(v)
                    .unwrap()
                    .duration_ms()
                    .is_none(),
                "{pointer}"
            );
        }
    }
}
