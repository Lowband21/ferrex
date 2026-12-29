//! One exact release lookup. No audio, collection paths, search strings,
//! user identities, listening history or artwork are sent.
use super::*;
use std::sync::LazyLock;
use tokio::sync::Mutex;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Profile {
    contact: String,
    libraries: Vec<Uuid>,
}

static NEXT: LazyLock<Mutex<tokio::time::Instant>> =
    LazyLock::new(|| Mutex::new(tokio::time::Instant::now()));

impl Profile {
    pub(super) fn enabled(&self, library: Uuid) -> bool {
        self.libraries.len() <= 128
            && self.libraries.contains(&library)
            && self.contact.len() <= 192
            && self
                .contact
                .bytes()
                .all(|b| b.is_ascii_graphic() && !matches!(b, b'(' | b')'))
            && (self.contact.contains('@')
                || self.contact.starts_with("https://"))
    }

    pub(super) async fn lookup(
        &self,
        client: &Client,
        item: &ReviewInput,
        cache: &mut HashMap<String, Value>,
    ) -> Option<LocalCorrection> {
        let tags = item.music.as_ref().filter(|m| !m.video)?;
        let id = tags.release_id.filter(|id| !id.is_nil())?;
        if tags.recording_id.is_none() && tags.release_track_id.is_none() {
            return None;
        }
        let key = id.to_string();
        if !cache.contains_key(&key) {
            if cache.len() >= 5 {
                return None;
            }
            // At most one request per second for the entire Ferrex process.
            // Even a cancelled request consumes its interval.
            let mut next = NEXT.lock().await;
            tokio::time::sleep_until(*next).await;
            *next = tokio::time::Instant::now() + Duration::from_millis(1100);
            let agent = format!(
                "Ferrex/{} ({})",
                env!("CARGO_PKG_VERSION"),
                self.contact
            );
            let request=client.get(format!(
                "https://musicbrainz.org/ws/2/release/{id}?inc=artist-credits+labels+recordings+release-groups&fmt=json"
            )).header("User-Agent",agent);
            let answer = json(request, 2 * 1024 * 1024).await;
            if answer.is_none() {
                *next = tokio::time::Instant::now() + Duration::from_secs(60);
            }
            cache.insert(key.clone(), answer.unwrap_or_default());
        }
        resolve(tags, cache.get(&key)?)
    }
}

fn uuid(value: &Value) -> Option<Uuid> {
    Uuid::parse_str(value.as_str()?)
        .ok()
        .filter(|id| !id.is_nil())
}

fn credits(value: &Value) -> Option<Vec<(Uuid, String)>> {
    let entries = value.as_array()?;
    if !(1..=32).contains(&entries.len()) {
        return None;
    }
    entries
        .iter()
        .map(|row| {
            let artist = &row["artist"];
            Some((
                uuid(&artist["id"])?,
                label(&row["name"]).or_else(|| label(&artist["name"]))?,
            ))
        })
        .collect()
}

fn position(value: &Value) -> Option<u16> {
    u16::try_from(value["position"].as_u64()?)
        .ok()
        .filter(|n| *n > 0)
}

fn resolve(tags: &MusicTags, release: &Value) -> Option<LocalCorrection> {
    let id = uuid(&release["id"])?;
    if tags.release_id != Some(id) || tags.video {
        return None;
    }
    let mut selected = None;
    for medium in release["media"].as_array()? {
        let disc = position(medium)?;
        for track in medium["tracks"].as_array()? {
            let recording = uuid(&track["recording"]["id"])?;
            let entry = uuid(&track["id"])?;
            let number = position(track)?;
            // Never associate on a title or track index alone. A repeated
            // recording needs its release track ID or an unambiguous position.
            if tags.release_track_id.is_some_and(|v| v != entry)
                || tags.recording_id.is_some_and(|v| v != recording)
                || tags.release_track_id.is_none()
                    && (tags.recording_id.is_none()
                        || tags.disc.is_some_and(|d| d != disc)
                        || tags.track.is_some_and(|t| t != number))
            {
                continue;
            }
            if selected.is_some() {
                return None;
            }
            if let (Some(local), Some(source)) =
                (tags.duration_ms, track["length"].as_u64())
                && local.abs_diff(source) > 10_000
            {
                return None;
            }
            let album_artists = credits(&release["artist-credit"])?;
            let artists = credits(&track["artist-credit"])
                .or_else(|| credits(&track["recording"]["artist-credit"]))?;
            let data = ReleaseCredits {
                release: id,
                recording,
                track: entry,
                group: uuid(&release["release-group"]["id"]),
                year: release["date"]
                    .as_str()
                    .and_then(|date| date.get(..4)?.parse().ok()),
                catalog_number: release["label-info"]
                    .as_array()
                    .and_then(|v| v.first())
                    .and_then(|v| label(&v["catalog-number"])),
                country: label(&release["country"]),
                artists,
                album_artists,
            };
            let correction = LocalCorrection {
                title: Some(label(&track["title"])?),
                collection: Some(label(&release["title"])?),
                number: Some(number.to_string()),
                volume: Some(disc),
                release: Some(data),
                ..Default::default()
            };
            if !correction.valid(LibraryFamily::Music) {
                return None;
            }
            selected = Some(correction);
        }
    }
    selected
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn catalog_release_matching_requires_ids_and_disambiguates_repeated_recordings()
     {
        let id = Uuid::new_v4();
        let recording = Uuid::new_v4();
        let track = Uuid::new_v4();
        let artist = Uuid::new_v4();
        let credit = json!([{"name":"Ensemble","artist":{"id":artist}}]);
        let row = |id: Uuid, p: u16| {
            json!({"id":id,"position":p,"title":"Studio","length":65000,
                "artist-credit":credit,"recording":{"id":recording}})
        };
        let response = json!({"id":id,"title":"Pair","artist-credit":credit,
            "media":[{"position":1,"tracks":[row(track,1),row(Uuid::new_v4(),2)]}]});
        let mut tags = MusicTags {
            release_id: Some(id),
            ..Default::default()
        };
        assert!(resolve(&tags, &response).is_none());
        tags.recording_id = Some(recording);
        assert!(resolve(&tags, &response).is_none());
        tags.track = Some(1);
        let resolved = resolve(&tags, &response).unwrap();
        let fields = resolved.release.unwrap();
        assert_eq!(fields.track, track);
        assert_eq!(fields.artists, vec![(artist, String::from("Ensemble"))]);
        tags.track = Some(3);
        assert!(resolve(&tags, &response).is_none());
        tags.release_track_id = Some(track);
        assert_eq!(
            resolve(&tags, &response).unwrap().number.as_deref(),
            Some("1")
        );
        tags.duration_ms = Some(15_000);
        assert!(resolve(&tags, &response).is_none());
    }
}
