//! Enrich a bounded, authorized window with the primary music credits.
//! Do not page lyrics, artwork bytes or whole tag sets into compact cards.
use super::*;

impl PostgresCatalogRepository {
    pub(super) async fn describe_music_on<'a>(
        tx: &mut PgConnection,
        rows: impl IntoIterator<Item = &'a mut Summary> + Send,
    ) -> Result<()> {
        let mut music = rows
            .into_iter()
            .filter(|s| {
                matches!(s.kind.as_str(), "music.recording" | "music.release")
            })
            .collect::<Vec<_>>();
        if music.is_empty() {
            return Ok(());
        }
        let libraries =
            music.iter().map(|s| s.target.library.0).collect::<Vec<_>>();
        let items = music.iter().map(|s| s.target.item.0).collect::<Vec<_>>();
        for row in sqlx::query!(
            r#"SELECT p.ord AS "offset!",
                      n.notes#>>'{music,artists,0}' AS "artist?",
                      n.notes#>>'{music,artists,1}' AS "second?",
                      n.notes#>>'{music,album_artists,0}' AS "lead?",
                      n.notes#>>'{music,album}' AS "album?",
                      n.notes#>>'{music,edition}' AS "edition?",
                      n.notes#>>'{music,year}' AS "year?",
                      n.notes#>>'{music,track}' AS "track?",
                      n.notes#>>'{music,disc}' AS "disc?",
                      n.notes#>>'{music,video}' AS "video?",
                      n.notes#>>'{music,duration_ms}' AS "duration?"
                 FROM unnest($1::uuid[],$2::uuid[]) WITH ORDINALITY p(lib,item,ord)
                 JOIN ferrex.catalog_display_notes n ON n.library_id=p.lib AND n.item_id=p.item"#,
            &libraries,&items
        ).fetch_all(tx).await? {
            let entry=music.get_mut(row.offset as usize - 1).ok_or_else(invalid)?;
            let mut fields=Vec::new();
            if entry.kind=="music.release"{
                fields.extend(row.lead.or(row.artist));
                fields.extend(row.year);
                fields.extend(row.edition);
            }else{
                if row.video.as_deref()==Some("true"){fields.push("Video".into());}
                if let Some(track)=row.track {
                    fields.push(match row.disc{
                        Some(disc)=>format!("{disc}.{track}"),
                        None=>format!("#{track}"),
                    });
                }
                if let Some(ms)=row.duration.and_then(|v|v.parse::<u64>().ok()){
                    let seconds=ms.saturating_add(500)/1000;
                    fields.push(format!("{}:{:02}",seconds/60,seconds%60));
                }
                if let Some(mut name)=row.artist.or(row.lead){
                    if let Some(second)=row.second{
                        name.push_str(", ");
                        name.push_str(&second);
                    }
                    fields.push(name);
                }
                fields.extend(row.album);
            }
            let line=fields.join(" · ").chars().filter(|c|!c.is_control()).take(124).collect::<String>();
            if !line.trim().is_empty(){entry.byline=Some(line);}
        }
        Ok(())
    }
}
