//! A room or a programme can ask for the same video again without carrying
//! a stream URL, a capability, a source path or a previous viewer's position.
//! The file UUID identifies the exact cut, including its source generation.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VideoSelection {
    pub item: Uuid,
    pub file: Uuid,
    pub episode: bool,
}

impl VideoSelection {
    pub fn from_manifest(manifest: &Manifest) -> Option<Self> {
        let [part] = manifest.parts.as_slice() else {
            return None;
        };
        let episode = match manifest.kind {
            ItemKind::Episode => true,
            ItemKind::Movie => false,
            _ => return None,
        };
        if !manifest.valid() || !manifest.content.video() {
            return None;
        }
        let (start, end) = match part.extent {
            Extent::Whole => (0, 0),
            Extent::Segment { start_ms, end_ms } => (start_ms, end_ms),
            Extent::Shared { .. } => return None,
        };
        let mut bytes = Vec::with_capacity(144);
        bytes.extend_from_slice(b"ferrex/catalog/video/v1");
        bytes.push(u8::from(episode));
        for id in [
            manifest.target.item.0,
            manifest.edition.0,
            manifest.rendition.0,
            part.id.0,
            part.asset.0,
        ] {
            bytes.extend_from_slice(id.as_bytes());
        }
        bytes.extend_from_slice(&manifest.revision.to_be_bytes());
        bytes.extend_from_slice(&part.asset_revision.to_be_bytes());
        bytes.extend_from_slice(&start.to_be_bytes());
        bytes.extend_from_slice(&end.to_be_bytes());
        Some(Self {
            item: manifest.target.item.0,
            file: Uuid::new_v5(&manifest.target.library.0, &bytes),
            episode,
        })
    }

    pub fn kind(self) -> ItemKind {
        if self.episode {
            ItemKind::Episode
        } else {
            ItemKind::Movie
        }
    }
}
