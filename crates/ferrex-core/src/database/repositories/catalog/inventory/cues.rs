//! One binding owns the disc. Each verified interval owns its listening
//! state, edition and credits. Renames preserve that state and recuts do
//! not silently transfer it to a different piece of audio.
use super::*;
use crate::domain::scan::catalog::LocalFields;

fn cd_frame(ms: u64) -> Result<i64> {
    // INDEX 01 is parsed to the nearest millisecond. At 75 Hz that
    // representation is reversible, even at non-integral milliseconds.
    i64::try_from((u128::from(ms) * 75 + 500) / 1000).map_err(|_| invalid())
}

fn excerpt(lyrics: &Lyrics, start: u64, end: u64) -> Option<Lyrics> {
    let mut lines = Vec::new();
    let shift = -i64::from(lyrics.offset_ms);
    for original in &lyrics.lines {
        let at = original.at_ms?.saturating_add_signed(shift);
        if !(start..end).contains(&at) {
            continue;
        }
        let mut line = original.clone();
        line.at_ms = Some(at - start);
        line.words.retain_mut(|word| {
            let at = word.at_ms.saturating_add_signed(shift);
            if !(start..end).contains(&at) {
                return false;
            }
            word.at_ms = at - start;
            true
        });
        lines.push(line);
    }
    (!lines.is_empty()).then_some(Lyrics {
        offset_ms: 0,
        lines,
    })
}

fn track_fields(
    fields: &LocalFields,
    notes: &MediaNotes,
    track: &CueTrack,
    end: u64,
) -> Result<(LocalFields, MediaNotes)> {
    let mut detail = fields.clone();
    detail.title = Some(track.title.clone());
    // Disc-wide video links and track identifiers cannot identify a song.
    detail.video_link = None;
    let mut selected = notes.clone();
    let tags = selected.music.as_mut().ok_or_else(invalid)?;
    tags.track = Some(track.number);
    tags.total_tracks = tags
        .total_tracks
        .or_else(|| tags.cue_tracks.last().map(|t| t.number));
    tags.cue_tracks.clear();
    tags.duration_ms =
        Some(end.checked_sub(track.start_ms).ok_or_else(invalid)?);
    tags.track_gain_mdb = None;
    tags.track_peak = None;
    tags.recording_id = None;
    tags.release_track_id = None;
    if let Some(name) = &track.performer
        && tags.artists.as_slice() != std::slice::from_ref(name)
    {
        tags.artists = vec![name.clone()];
        tags.artist_ids.clear();
    }
    selected.lyrics = notes
        .lyrics
        .as_ref()
        .and_then(|l| excerpt(l, track.start_ms, end));
    selected.lyric_tracks.retain_mut(|track_lyrics| {
        if let Some(sheet) = excerpt(&track_lyrics.sheet, track.start_ms, end) {
            track_lyrics.sheet = sheet;
            true
        } else {
            false
        }
    });
    selected.ensure_primary_lyrics();
    detail.notes = Some(selected.clone());
    Ok((detail, selected))
}

impl PostgresCatalogRepository {
    pub(super) async fn organize_cues(
        tx: &mut PgConnection,
        item: ItemRef,
        fields: &LocalFields,
        notes: &MediaNotes,
    ) -> Result<()> {
        let library = item.library.0;
        let source = item.item.0;
        let tags = notes.music.as_ref().ok_or_else(invalid)?;
        if !tags.valid_cues() {
            return Err(invalid());
        }
        let rate = tags.sample_rate.filter(|r| (1..=768000).contains(r));
        let active = tags.cue_tracks.len() > 1 && rate.is_some();
        let mut first = Vec::new();
        let mut after = Vec::new();
        if active {
            for track in &tags.cue_tracks {
                first.push(cd_frame(track.start_ms)?);
            }
            after.extend(first.iter().copied().skip(1));
            after.push(-1i64);
        }
        let withdrawn = sqlx::query_scalar!(
            "UPDATE ferrex.catalog_cue_tracks c SET active=false
              WHERE library_id=$1 AND source_id=$2 AND active
                AND NOT EXISTS (SELECT FROM unnest($3::bigint[],$4::bigint[]) AS keep(lo,hi)
                    WHERE keep.lo=c.first_frame AND keep.hi=c.after_frame)
              RETURNING c.item_id",library,source,&first,&after
        ).fetch_all(&mut *tx).await?;
        let changed = active || !withdrawn.is_empty();
        Self::withdraw_ranges(
            tx,
            item,
            active,
            withdrawn,
            LibraryFamily::Music,
        )
        .await?;
        if !active {
            Self::organize_one(tx, item, ItemKind::Recording, fields, notes)
                .await?;
            if changed {
                Self::refresh_imported_lists(tx, item).await?;
            }
            return Ok(());
        }
        let rate = rate.ok_or_else(invalid)? as i32;
        let duration = tags.duration_ms.ok_or_else(invalid)?;
        Self::prune_placements(tx, item, vec![], vec![], LibraryFamily::Music)
            .await?;
        Self::save_notes(tx, item, notes, None, false).await?;
        let asset = sqlx::query_scalar!(
            "SELECT asset_id FROM ferrex.catalog_local_bindings WHERE library_id=$1 AND item_id=$2",
            library,source
        ).fetch_one(&mut *tx).await?;
        for (i, track) in tags.cue_tracks.iter().enumerate() {
            let end = tags
                .cue_tracks
                .get(i + 1)
                .map_or(duration, |next| next.start_ms);
            let ms =
                i64::try_from(end - track.start_ms).map_err(|_| invalid())?;
            let (detail, selected) = track_fields(fields, notes, track, end)?;
            let prior = sqlx::query_scalar!(
                "UPDATE ferrex.catalog_cue_tracks SET active=true,sample_rate=$5,duration_ms=$6
                  WHERE library_id=$1 AND source_id=$2 AND first_frame=$3 AND after_frame=$4
                  RETURNING item_id",library,source,first[i],after[i],rate,ms
            ).fetch_optional(&mut *tx).await?;
            let child = if let Some(id) = prior {
                sqlx::query!(
                    "UPDATE ferrex.catalog_items SET title=CASE WHEN title_pinned THEN title ELSE $3 END,
                        published_on=$4 WHERE library_id=$1 AND id=$2",library,id,track.title,detail.published_on
                ).execute(&mut *tx).await?;
                id
            } else {
                let id = Uuid::new_v4();
                let edition = Uuid::new_v4();
                let rendition = Uuid::new_v4();
                sqlx::query!(
                    "INSERT INTO ferrex.catalog_items(library_id,id,kind,family,title,published_on)
                     VALUES ($1,$2,'music.recording','music',$3,$4)",library,id,track.title,detail.published_on
                ).execute(&mut *tx).await?;
                sqlx::query!("INSERT INTO ferrex.catalog_editions(library_id,id,item_id) VALUES($1,$2,$3)",
                    library,edition,id).execute(&mut *tx).await?;
                sqlx::query!("INSERT INTO ferrex.catalog_renditions(library_id,id,edition_id,content)
                    VALUES($1,$2,$3,'audio')",library,rendition,edition).execute(&mut *tx).await?;
                sqlx::query!("INSERT INTO ferrex.catalog_parts(library_id,rendition_id,position,asset_id)
                    VALUES($1,$2,0,$3)",library,rendition,asset).execute(&mut *tx).await?;
                sqlx::query!(
                    "INSERT INTO ferrex.catalog_cue_tracks
                        (library_id,source_id,item_id,first_frame,after_frame,sample_rate,duration_ms)
                     VALUES ($1,$2,$3,$4,$5,$6,$7)",library,source,id,first[i],after[i],rate,ms
                ).execute(&mut *tx).await?;
                id
            };
            Self::slice_art(tx, library, source, child).await?;
            Self::organize_one(
                tx,
                ItemRef {
                    library: item.library,
                    item: ItemId(child),
                },
                ItemKind::Recording,
                &detail,
                &selected,
            )
            .await?;
        }
        Self::refresh_imported_lists(tx, item).await
    }
}
