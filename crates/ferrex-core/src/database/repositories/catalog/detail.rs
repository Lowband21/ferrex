use super::*;

impl PostgresCatalogRepository {
    /// Fetch one title's bounded detail on demand, including the available
    /// editions, so the client can choose one without loading an entire graph.
    pub async fn detail(
        &self,
        corpus: &AuthorizedCorpus,
        target: ItemRef,
    ) -> Result<Detail> {
        let library = target.library.0;
        let id = target.item.0;
        let mut tx = self.authorized(corpus, target.library).await?;
        let row=sqlx::query!(
            r#"SELECT e.title AS "title!",e.kind AS "kind!",e.revision AS "revision!",e.available AS "available!",
                      l.library_type AS "family!",i.published_on AS "published_on?",coalesce(b.album,disc.album) AS "album?"
                 FROM ferrex.catalog_entries e JOIN ferrex.libraries l ON l.id=e.library_id AND l.enabled
                 LEFT JOIN ferrex.catalog_items i ON i.library_id=e.library_id AND i.id=e.id
                 LEFT JOIN ferrex.catalog_local_bindings b ON b.library_id=e.library_id AND b.item_id=e.id
                 LEFT JOIN ferrex.catalog_cue_tracks c ON c.library_id=e.library_id AND c.item_id=e.id AND c.active
                 LEFT JOIN ferrex.catalog_local_bindings disc ON disc.library_id=c.library_id AND disc.item_id=c.source_id
                WHERE e.library_id=$1 AND e.id=$2"#,
            library,id
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        let orderings = sqlx::query_scalar!(
            r#"SELECT DISTINCT scheme AS "scheme!" FROM ferrex.catalog_orderings
                WHERE library_id=$1 AND parent_id=$2 ORDER BY 1 LIMIT 65"#,
            library,
            id
        )
        .fetch_all(&mut *tx)
        .await?;
        let choices=sqlx::query!(
            r#"SELECT p.edition_id AS "edition!",p.rendition_id AS "rendition!",
                      p.content AS "content!",e.label AS "label?",bool_and(p.available) AS "available!",
                      (count(*)=1 AND bool_and(p.start_ms IS NULL AND p.end_ms IS NULL
                           AND p.shared_ordinal IS NULL)) AS "whole_file!"
                 FROM ferrex.catalog_manifest_parts p LEFT JOIN ferrex.catalog_editions e
                      ON e.library_id=p.library_id AND e.id=p.edition_id AND e.item_id=p.item_id
                WHERE p.library_id=$1 AND p.item_id=$2
                GROUP BY p.edition_id,p.rendition_id,p.preference,p.content,e.label
                ORDER BY p.preference,p.edition_id,p.rendition_id LIMIT $3"#,library,id,MAX_RENDITIONS as i64+1
        ).fetch_all(&mut *tx).await?;
        if orderings.len() > 64 || choices.len() > MAX_RENDITIONS {
            return Err(invalid());
        }
        let mut renditions = Vec::with_capacity(choices.len());
        for choice in choices {
            let content =
                Content::from_code(&choice.content).ok_or_else(invalid)?;
            if !ItemKind::from_code(&row.kind)
                .is_some_and(|kind| kind.accepts(content))
            {
                continue;
            }
            renditions.push(Rendition {
                edition: EditionId(choice.edition),
                rendition: RenditionId(choice.rendition),
                label: choice.label,
                content,
                available: choice.available,
                whole_file: choice.whole_file,
            });
        }
        let images = sqlx::query!(
            "SELECT slot,width,height,revision FROM ferrex.catalog_artwork
              WHERE library_id=$1 AND item_id=$2 ORDER BY slot",
            library,
            id
        )
        .fetch_all(&mut *tx)
        .await?;
        let mut artwork = Vec::with_capacity(images.len());
        for image in images {
            let slot = match image.slot.as_str() {
                "cover" => ArtSlot::Cover,
                "backdrop" => ArtSlot::Backdrop,
                "thumbnail" => ArtSlot::Thumbnail,
                _ => continue,
            };
            artwork.push(ArtworkInfo {
                slot,
                width: image.width as u32,
                height: image.height as u32,
                revision: image.revision,
            });
        }
        let credits=sqlx::query!(
            "SELECT role,credited_as FROM ferrex.catalog_credits WHERE library_id=$1 AND item_id=$2
             ORDER BY role,position LIMIT $3",library,id,MAX_CREDITS as i64+1
        ).fetch_all(&mut *tx).await?;
        let more_credits = credits.len() > MAX_CREDITS;
        let credits = credits
            .into_iter()
            .take(MAX_CREDITS)
            .map(|credit| Credit {
                role: credit.role,
                name: credit.credited_as,
            })
            .collect();
        let uploaded=sqlx::query!(
            "SELECT site,external_id,channel_id,playlist_id,playlist_position FROM ferrex.catalog_uploads
              WHERE library_id=$1 AND item_id=$2",library,id
        ).fetch_optional(&mut *tx).await?.map(|r|UploadInfo {site:r.site,external_id:r.external_id,channel_id:r.channel_id,
            playlist_id:r.playlist_id,playlist_position:r.playlist_position});
        let mut media: Option<MediaNotes> = sqlx::query_scalar!(
            r#"SELECT notes AS "notes!" FROM ferrex.catalog_display_notes WHERE library_id=$1 AND item_id=$2"#,
            library,id
        ).fetch_optional(&mut *tx).await?
         .map(serde_json::from_value).transpose()?;
        if let Some(notes) = &mut media
            && row.kind == ItemKind::Release.code()
            && let Some(group) =
                notes.music.as_ref().and_then(|m| m.release_group_id)
        {
            // A common group only permits comparing releases. The issue
            // retains its own art, ordered discs, play history and versions.
            notes.related=sqlx::query!(
                r#"SELECT a.item_id,concat_ws(' · ',i.title,
                     nullif(n.notes#>>'{music,edition}',''),n.notes#>>'{music,year}',
                     nullif(n.notes#>>'{music,country}',''),nullif(n.notes#>>'{music,label}',''),
                     nullif(n.notes#>>'{music,catalog_number}','')) AS "label!"
                    FROM ferrex.catalog_aliases a
                    JOIN ferrex.catalog_items i ON i.library_id=a.library_id AND i.id=a.item_id AND i.kind='music.release'
                    JOIN ferrex.catalog_media_notes n ON n.library_id=a.library_id AND n.item_id=a.item_id
                   WHERE a.library_id=$1 AND a.item_id<>$2 AND a.provider='musicbrainz'
                     AND a.entity='release_group' AND a.provenance='tags' AND a.external_id=$3
                     AND EXISTS (SELECT FROM ferrex.catalog_placements p WHERE p.library_id=a.library_id
                            AND p.parent_id=a.item_id AND p.scheme IN ('album','videos'))
                   ORDER BY n.notes#>>'{music,year}',i.title,a.item_id LIMIT 16"#,
                library,id,group.to_string()
            ).fetch_all(&mut *tx).await?.into_iter().map(|r|RelatedMedia{
                item:ItemId(r.item_id),title:r.label,video:false,same_timeline:false
            }).collect();
        } else if let Some(notes) = &mut media
            && notes.music.is_some()
        {
            let related = sqlx::query!(
                r#"SELECT related_id AS "item_id!", title AS "title!", video AS "video!",
                          aligned AS "verified!"
                     FROM ferrex.catalog_recording_links
                    WHERE library_id=$1 AND item_id=$2
                    ORDER BY lower(title),related_id LIMIT 16"#,library,id
            ).fetch_all(&mut *tx).await?;
            notes.related = related
                .into_iter()
                .map(|r| RelatedMedia {
                    item: ItemId(r.item_id),
                    title: r.title,
                    video: r.video,
                    same_timeline: r.verified,
                })
                .collect();
            // A video can inherit sheets from exactly one verified recording.
            // Count the whole group, including links outside the menu window.
            if notes.music.as_ref().is_some_and(|m| m.video)
                && notes.lyrics.is_none()
                && notes.related.iter().any(|r| r.same_timeline)
            {
                let candidates = sqlx::query_scalar!(
                    r#"SELECT related_id AS "id!" FROM ferrex.catalog_recording_links
                        WHERE library_id=$1 AND item_id=$2 AND aligned AND NOT video LIMIT 2"#,
                    library,id
                ).fetch_all(&mut *tx).await?;
                if let [source] = candidates.as_slice()
                    && let Some(value) = sqlx::query_scalar!(
                        "SELECT notes FROM ferrex.catalog_media_notes WHERE library_id=$1 AND item_id=$2",
                        library,source
                    ).fetch_optional(&mut *tx).await?
                {
                    let audio: MediaNotes = serde_json::from_value(value)?;
                    if audio.valid_lyrics() {
                        notes.lyrics = audio.lyrics;
                        notes.lyric_language = audio.lyric_language;
                        notes.lyric_tracks = audio.lyric_tracks;
                    }
                }
            }
        }
        if let Some(notes) = &mut media
            && notes
                .anime
                .as_ref()
                .is_some_and(|a| a.episode_key.is_some())
        {
            let cuts=sqlx::query!(
                r#"SELECT other.item_id AS "item!",other.label AS "label!",
                         (mine.timeline IS NOT NULL AND mine.timeline=other.timeline
                          AND mine.duration_ms>0 AND other.duration_ms>0
                          AND abs(mine.duration_ms-other.duration_ms)<=250) AS "aligned?"
                    FROM ferrex.catalog_episode_cuts mine
                    JOIN ferrex.catalog_episode_cuts other ON other.library_id=mine.library_id
                      AND other.work=mine.work AND other.item_id<>mine.item_id AND other.available
                   WHERE mine.library_id=$1 AND mine.item_id=$2
                   ORDER BY other.preferred DESC,other.version DESC,other.item_id LIMIT 16"#,library,id
            ).fetch_all(&mut *tx).await?;
            notes.related = cuts
                .into_iter()
                .map(|r| RelatedMedia {
                    item: ItemId(r.item),
                    title: r.label,
                    video: true,
                    same_timeline: r.aligned.unwrap_or(false),
                })
                .collect();
        }
        if matches!(row.family.as_str(), "music" | "mixed_video") {
            let viewer =
                Self::viewer_on(&mut tx, corpus.account_id(), target).await?;
            media.get_or_insert_with(MediaNotes::default).viewer = Some(viewer);
        } else if row.family == "tvshows"
            && self.features.is_none_or(|f| f.anime)
        {
            if row.kind == "tv.series" {
                if let Some(viewer) =
                    Self::profile_viewer(&mut tx, corpus.account_id(), target)
                        .await?
                {
                    let notes = media.get_or_insert_with(MediaNotes::default);
                    notes.viewer = Some(viewer);
                    let aliases = sqlx::query_scalar!(
                        r#"SELECT title AS "title!" FROM ferrex.profile_series_aliases
                           WHERE library_id=$1 AND series_id=$2 AND title<>$3
                           ORDER BY title LIMIT 32"#,library,id,row.title
                    ).fetch_all(&mut *tx).await?;
                    if !aliases.is_empty() {
                        notes.anime = Some(AnimeTags {
                            aliases,
                            ..Default::default()
                        });
                    }
                }
            } else if row.kind == "tv.episode" {
                let tags = sqlx::query_scalar!(
                    r#"SELECT evidence AS "evidence!" FROM ferrex.profile_episodes
                        WHERE library_id=$1 AND id=$2 AND jsonb_typeof(evidence)='object'"#,library,id
                ).fetch_optional(&mut *tx).await?;
                if let Some(value) = tags {
                    let mut tags: AnimeTags = serde_json::from_value(value)?;
                    tags.candidate_markers.clear();
                    media.get_or_insert_with(MediaNotes::default).anime =
                        Some(tags);
                }
            }
        }
        let mut summary = Summary {
            target,
            kind: row.kind,
            title: row.title,
            revision: row.revision,
            available: row.available,
            byline: None,
            gap_from: None,
            cover_revision: artwork
                .iter()
                .find(|a| a.slot == ArtSlot::Cover)
                .map(|a| a.revision),
        };
        Self::describe_music_on(&mut tx, [&mut summary]).await?;
        let hidden = row.family == "mixed_video"
            && Self::hide_titles_on(
                &mut tx,
                corpus.account_id(),
                [&mut summary],
            )
            .await?;
        if hidden {
            artwork.clear();
            if let Some(notes) = &mut media {
                if let Some(anime) = &mut notes.anime {
                    anime.synopsis = None;
                    anime.aliases.clear();
                    anime.cast.clear();
                }
                for (i, related) in notes.related.iter_mut().enumerate() {
                    related.title = format!("Version {}", i + 1);
                }
            }
        }
        let themes = if !hidden
            && row.family == "mixed_video"
            && self.features.is_none_or(|f| f.music)
            && summary.available
            && matches!(
                summary.known_kind(),
                Some(ItemKind::Movie | ItemKind::Episode)
            ) {
            Self::themes_on(&mut tx, corpus, target).await?
        } else {
            Vec::new()
        };
        let collection_video =
            if row.family == "mixed_video" && summary.available {
                sqlx::query_scalar!(
                    r#"SELECT id AS "id!" FROM ferrex.catalog_collection_media
               WHERE library_id=$1 AND item_id=$2 AND enabled"#,
                    library,
                    id
                )
                .fetch_optional(&mut *tx)
                .await?
            } else {
                None
            };
        let overview = if matches!(row.family.as_str(), "music" | "mixed_video")
        {
            let preference = media.as_ref().and_then(|notes| {
                notes.viewer.as_ref()?.watch_order.as_deref()
            });
            Self::overview_on(
                &mut tx,
                corpus.account_id(),
                &summary,
                &orderings,
                preference,
            )
            .await?
        } else {
            None
        };
        tx.commit().await?;
        Ok(Detail {
            overview,
            collection_video,
            summary,
            themes,
            media,
            orderings,
            renditions,
            credits: if hidden { vec![] } else { credits },
            more_credits: !hidden && more_credits,
            artwork,
            uploaded,
            published_on: row.published_on,
            album: row.album,
        })
    }
}
