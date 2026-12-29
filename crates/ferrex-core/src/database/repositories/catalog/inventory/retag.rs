//! Keep a recording's identity for verified tag-only changes. Any
//! unverified change stays offline until an administrator reviews the
//! proposed source and a later scan sees exactly that source again.
use super::*;

impl PostgresCatalogRepository {
    pub(super) async fn retag(
        tx: &mut PgConnection,
        run: &Inventory,
        prior: &Previous,
        incoming: &Inspection,
    ) -> Result<bool> {
        let library = run.library.0;
        let item = prior.item.ok_or_else(invalid)?.0;
        let current = &incoming.candidate;
        if prior.moved_recording(current) {
            return Ok(prior.verified_move(incoming));
        }
        let stamp = &current.observed;
        let mut verified = false;
        let mut proposed = None;
        if prior.root == current.root
            && prior.relative == current.relative
            && let Some(local) = &incoming.item
            && !local.metadata_invalid
            && local.kind == ItemKind::Recording
            && let Some((old, new)) =
                prior.facts.as_ref().zip(incoming.streams.as_ref())
            && old.content == Content::Audio
            && new.content == Content::Audio
        {
            verified = old.same_recording(new);
            if !verified
                && old.duration_ms.zip(new.duration_ms).is_some_and(|(a, b)| {
                    a > 0 && b > 0 && a.abs_diff(b) <= 250
                })
            {
                let name = new
                    .title
                    .as_deref()
                    .or(local.fields.title.as_deref())
                    .unwrap_or("Untitled");
                let artist = new.artist.as_deref().unwrap_or("Unknown artist");
                let label = format!(
                    "{artist} · {name} · {} ms · {}",
                    new.duration_ms.unwrap_or_default(),
                    new.audio_codec.as_deref().unwrap_or("Audio")
                );
                proposed = Some(serde_json::json!({
                    "label":label.chars().take(384).collect::<String>(),
                    "len":stamp.byte_len,"when":stamp.modified_ns,"file":stamp.file_key,
                    "duration":new.duration_ms,"codec":new.audio_codec,"digest":new.notes.audio_digest,
                    "id":new.notes.music.recording_id,"asset":prior.id.0,
                }));
            }
        }
        let mut accepted = false;
        if prior.pending && proposed.is_some() {
            accepted=sqlx::query_scalar!(
                "SELECT retain_audio FROM ferrex.catalog_review_sources
                  WHERE library_id=$1 AND item_id=$2 AND pending_audio=$3 FOR UPDATE",
                library,item,proposed.as_ref()
            ).fetch_optional(&mut *tx).await?.unwrap_or(false);
        }
        if accepted {
            proposed = None;
        }
        if prior.pending || proposed.is_some() {
            sqlx::query!(
                "UPDATE ferrex.catalog_review_sources SET pending_audio=$3,retain_audio=false,revision=revision+1
                  WHERE library_id=$1 AND item_id=$2 AND pending_audio IS DISTINCT FROM $3",
                library,item,proposed.as_ref()
            ).execute(&mut *tx).await?;
        }
        Ok(verified || accepted)
    }
}
