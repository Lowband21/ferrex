//! Set-based paging, preserving the library's item and occurrence identities.
use super::*;
use std::collections::HashMap;

const PAGE: u32 = 2000;
const MAX_EXPORT: usize = 65536;

fn number(p: &Params, key: &str, default: u32) -> Reply<u32> {
    p.get(key)
        .map_or(Ok(default), |n| n.parse().map_err(|_| 10))
}

async fn rows(
    state: &AppState,
    g: &Grant,
    kind: ItemKind,
    q: MusicIndexQuery<'_>,
) -> Reply<Vec<MusicRow>> {
    repository(state)
        .music_rows(&g.corpus, g.library, kind, &q)
        .await
        .map_err(|_| 0)
}

pub(super) async fn one(
    state: &AppState,
    g: &Grant,
    kind: ItemKind,
    id: Uuid,
) -> Reply<MusicRow> {
    rows(
        state,
        g,
        kind,
        MusicIndexQuery {
            id: Some(id),
            count: 1,
            ..Default::default()
        },
    )
    .await?
    .pop()
    .ok_or(70)
}

async fn all(
    state: &AppState,
    g: &Grant,
    kind: ItemKind,
    parent: Option<(Uuid, &str)>,
) -> Reply<Vec<MusicRow>> {
    let mut result = Vec::new();
    loop {
        let batch = rows(
            state,
            g,
            kind,
            MusicIndexQuery {
                count: PAGE,
                offset: result.len() as u32,
                parent: parent.map(|p| p.0),
                scheme: parent.map(|p| p.1),
                ..Default::default()
            },
        )
        .await?;
        let full = batch.len() == PAGE as usize;
        result.extend(batch);
        if result.len() > MAX_EXPORT {
            return Err(0);
        }
        if !full {
            return Ok(result);
        }
    }
}

fn audio_format(mime: &str, codec: Option<&str>) -> &'static str {
    match mime {
        "audio/flac" => "flac",
        "audio/mpeg" => "mp3",
        "audio/aac" => "aac",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "audio/ogg" if codec == Some("opus") => "opus",
        "audio/ogg" => "ogg",
        "audio/aiff" | "audio/x-aiff" => "aiff",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/webm" => "webm",
        "audio/x-matroska" => "mka",
        "audio/x-ms-wma" => "wma",
        _ => "bin",
    }
}

fn named(row: &MusicRow) -> Value {
    let tags = &row.tags;
    let mut value = json!({"id":row.id,"created":row.recorded.to_rfc3339()});
    let (kind, artist, mbid) = match row.kind {
        ItemKind::Artist => {
            value["name"] = json!(row.title);
            value["albumCount"] = json!(row.count);
            ("artist", None, None)
        }
        ItemKind::Release => {
            value["name"] = json!(row.title);
            value["title"] = json!(row.title);
            value["isDir"] = json!(true);
            value["songCount"] = json!(row.count);
            value["duration"] =
                json!(row.duration_ms.unwrap_or_default() / 1000);
            ("album", tags.album_artists.first(), tags.release_id)
        }
        _ => {
            let mime = row
                .media_type
                .as_deref()
                .unwrap_or("application/octet-stream");
            value["title"] = json!(row.title);
            value["isDir"] = json!(false);
            value["type"] = json!("music");
            value["mediaType"] = json!("song");
            value["isVideo"] = json!(false);
            if let Some(len) = row.byte_len {
                value["size"] = json!(len);
            }
            value["duration"] =
                json!(row.duration_ms.unwrap_or_default() / 1000);
            value["contentType"] = json!(mime);
            value["suffix"] = json!(audio_format(mime, tags.codec.as_deref()));
            if let Some(album) = row.album {
                value["albumId"] = json!(album);
                value["parent"] = json!(album);
            }
            if let Some(album) = &tags.album {
                value["album"] = json!(album);
            }
            if let Some(n) = tags.disc {
                value["discNumber"] = json!(n);
            }
            if let Some(n) = tags.track {
                value["track"] = json!(n);
            }
            if let Some(rate) = tags.bitrate {
                value["bitRate"] = json!(rate / 1000);
            }
            let mut gain = json!({});
            for (key, delta) in [
                ("trackGain", tags.track_gain_mdb),
                ("albumGain", tags.album_gain_mdb),
            ] {
                if let Some(mdb) = delta {
                    gain[key] = json!(f64::from(mdb) / 1000.);
                }
            }
            for (key, peak) in [
                ("trackPeak", tags.track_peak),
                ("albumPeak", tags.album_peak),
            ] {
                if let Some(peak) = peak.filter(|p| *p > 0) {
                    gain[key] = json!(f64::from(peak) / 1_000_000.);
                }
            }
            value["replayGain"] = gain;
            if let Some(depth) = tags.bits_per_sample {
                value["bitDepth"] = json!(depth);
            }
            if let Some(rate) = tags.sample_rate {
                value["samplingRate"] = json!(rate);
            }
            if let Some(channels) = tags.channels {
                value["channelCount"] = json!(channels);
            }
            (
                "song",
                tags.artists.first().or_else(|| tags.album_artists.first()),
                tags.recording_id,
            )
        }
    };
    if row.cover.is_some() {
        value["coverArt"] = json!(format!("{kind}:{}", row.id));
    }
    if let Some(name) = artist {
        value["artist"] = json!(name);
    }
    if let Some(person) = row.artist {
        value["artistId"] = json!(person);
    }
    if let Some(genre) = tags.genres.first() {
        value["genre"] = json!(genre);
        value["genres"] = Value::Array(
            tags.genres
                .iter()
                .map(|name| json!({"name":name}))
                .collect(),
        );
    }
    let people = |names: &[String]| -> Vec<Value> {
        names
            .iter()
            .filter_map(|name| {
                let (id, _) = row
                    .artists
                    .iter()
                    .find(|(_, n)| n.eq_ignore_ascii_case(name))?;
                Some(json!({"id":id,"name":name}))
            })
            .collect()
    };
    let credited = if row.kind == ItemKind::Release || tags.artists.is_empty() {
        &tags.album_artists
    } else {
        &tags.artists
    };
    if !credited.is_empty() {
        value["artists"] = Value::Array(people(credited));
    }
    if row.kind == ItemKind::Recording && !tags.album_artists.is_empty() {
        value["albumArtists"] = Value::Array(people(&tags.album_artists));
    }
    if let Some(year) = tags.year {
        value["year"] = json!(year);
    }
    if let Some(mbid) = mbid {
        value["musicBrainzId"] = json!(mbid);
    }
    value
}

fn list(rows: &[MusicRow]) -> Vec<Value> {
    rows.iter().map(named).collect()
}

async fn search(
    state: &AppState,
    g: &Grant,
    p: &Params,
    kind: ItemKind,
    label: &str,
) -> Reply<Vec<Value>> {
    let count = number(p, &format!("{label}Count"), 20)?;
    if count > PAGE {
        return Err(10);
    }
    let query = p
        .get("query")
        .map(|q| q.trim())
        .filter(|q| !q.is_empty() && *q != "\"\"");
    let hits = rows(
        state,
        g,
        kind,
        MusicIndexQuery {
            count,
            offset: number(p, &format!("{label}Offset"), 0)?,
            search: query,
            ..Default::default()
        },
    )
    .await?;
    Ok(list(&hits))
}

use ferrex_core::database::repositories::catalog::MusicImport;

fn list_meta(record: &MusicImport) -> Value {
    json!({"id":record.id,"name":record.name,"songCount":record.count,
        "duration":record.duration_ms/1000,"owner":"ferrex","public":true,
        "created":record.created.to_rfc3339(),"changed":record.changed.to_rfc3339()})
}

async fn imports(state: &AppState, g: &Grant) -> Reply<Value> {
    let records = repository(state)
        .music_imports(&g.corpus, g.library, None)
        .await
        .map_err(|_| 0_u16)?;
    let playlists = records.iter().map(list_meta).collect::<Vec<_>>();
    Ok(json!({"playlists":{"playlist":playlists}}))
}

async fn playlist_page(
    state: &AppState,
    g: &Grant,
    list: &MusicImport,
    batch: &[Uuid],
    writer: &mut wire::Playlist,
    out: &mut String,
) -> Reply<()> {
    let hits = rows(
        state,
        g,
        ItemKind::Recording,
        MusicIndexQuery {
            ids: Some(batch),
            count: batch.len() as u32,
            ..Default::default()
        },
    )
    .await?;
    let index: HashMap<_, _> = hits.iter().map(|row| (row.id, row)).collect();
    for id in batch {
        writer.entry(named(index.get(id).ok_or(70_u16)?), out);
    }
    if !g.valid(state).await {
        return Err(40);
    }
    if !repository(state)
        .music_list_available(&g.corpus, g.library, list.id, list.revision)
        .await
        .map_err(|_| 0u16)?
    {
        return Err(70);
    }
    Ok(())
}

pub(super) async fn playlist(
    state: &AppState,
    g: &Grant,
    id: Uuid,
    json: bool,
) -> Reply<Response> {
    use axum::body::{Body, Bytes};
    let list = repository(state)
        .music_imports(&g.corpus, g.library, Some(id))
        .await
        .map_err(|_| 0u16)?
        .pop()
        .ok_or(70u16)?;
    let (mut writer, mut head) = wire::Playlist::begin(json, list_meta(&list))?;
    let first = usize::min(PAGE as usize, list.ids.len());
    playlist_page(state, g, &list, &list.ids[..first], &mut writer, &mut head)
        .await?;
    // Errors before the first page can still use the protocol envelope.
    // On loss of authority mid-response, terminate the document. A partial
    // selection must never look like a complete, shorter playlist.
    let mime = if json {
        "application/json"
    } else {
        "application/xml; charset=utf-8"
    };
    let headers = [(header::CONTENT_TYPE, mime)];
    if first == list.ids.len() {
        head.push_str(writer.end());
        return Ok((headers, head).into_response());
    }
    let state = state.clone();
    let grant = g.clone();
    let pages = async_stream::stream! {
        yield Ok::<Bytes,std::io::Error>(Bytes::from(head));
        for ids in list.ids[first..].chunks(PAGE as usize){
            let mut page=String::new();
            if playlist_page(&state,&grant,&list,ids,&mut writer,&mut page).await.is_err(){
                yield Err(std::io::Error::other("Music playlist unavailable"));
                return;
            }
            yield Ok(Bytes::from(page));
        }
        yield Ok(Bytes::from_static(writer.end().as_bytes()));
    };
    Ok((headers, Body::from_stream(pages)).into_response())
}

async fn lyrics(state: &AppState, g: &Grant, track: Uuid) -> Reply<Value> {
    let lyrics = repository(state)
        .music_lyrics(&g.corpus, g.library, track)
        .await
        .map_err(|_| 70_u16)?;
    let structured:Vec<_> = lyrics.into_iter().map(|track| {
        let lyrics=track.sheet;
        let lines:Vec<_> = lyrics.lines.iter().enumerate().map(|(i,line)| {
            let mut value=json!({"value":line.text});
            if let Some(ms)=lyrics.seek_to(i,0) { value["start"]=json!(ms); }
            value
        }).collect();
        json!({"lang":track.language,"synced":lyrics.lines.first().is_some_and(|l|l.at_ms.is_some()),"line":lines})
    }).collect();
    Ok(json!({"lyricsList":{"structuredLyrics":structured}}))
}

pub(super) async fn read(
    state: &AppState,
    g: &Grant,
    endpoint: &str,
    p: &Params,
) -> Reply<Value> {
    use ItemKind::{Artist, Recording, Release};
    Ok(match endpoint {
        "ping" => json!({}),
        "tokenInfo" => json!({"tokenInfo":{"username":"ferrex-music"}}),
        "getOpenSubsonicExtensions" => json!({"openSubsonicExtensions":[
            {"name":"apiKeyAuthentication","versions":[1]},
            {"name":"songLyrics","versions":[1]},
            {"name":"formPost","versions":[1]}
        ]}),
        "getMusicFolders" => {
            json!({"musicFolders":{"musicFolder":[{"id":g.library.0,"name":g.name}]}})
        }
        "getArtists" => {
            let mut index: BTreeMap<String, Vec<Value>> = BTreeMap::new();
            for row in all(state, g, Artist, None).await? {
                let key = row
                    .title
                    .chars()
                    .next()
                    .filter(|c| c.is_alphabetic())
                    .map_or_else(|| "#".into(), |c| c.to_uppercase().collect());
                index.entry(key).or_default().push(named(&row));
            }
            let items: Vec<_> = index
                .into_iter()
                .map(|(name, artist)| json!({"name":name,"artist":artist}))
                .collect();
            json!({"artists":{"ignoredArticles":"","index":items}})
        }
        "getArtist" => {
            let artist = one(state, g, Artist, id(p)?).await?;
            let albums =
                all(state, g, Release, Some((artist.id, "albums"))).await?;
            let mut meta = named(&artist);
            meta["album"] = json!(list(&albums));
            json!({"artist":meta})
        }
        "getAlbum" => {
            let album = one(state, g, Release, id(p)?).await?;
            let songs =
                all(state, g, Recording, Some((album.id, "album"))).await?;
            let mut meta = named(&album);
            meta["song"] = json!(list(&songs));
            json!({"album":meta})
        }
        "getSong" => {
            json!({"song":named(&one(state,g,Recording,id(p)?).await?)})
        }
        "getAlbumList2" => {
            let sorting =
                p.get("type").map_or("alphabeticalByName", String::as_str);
            // A library key has no viewer identity or household play
            // history. Music Assistant still asks for recent and frequent
            // recommendations when the corresponding rows are enabled.
            if matches!(sorting, "frequent" | "recent" | "starred") {
                return Ok(json!({"albumList2":{"album":[]}}));
            }
            if !matches!(
                sorting,
                "alphabeticalByName"
                    | "alphabeticalByArtist"
                    | "newest"
                    | "random"
            ) {
                return Err(50);
            }
            let albums = rows(
                state,
                g,
                Release,
                MusicIndexQuery {
                    count: number(p, "size", 10)?,
                    offset: number(p, "offset", 0)?,
                    newest: sorting == "newest",
                    by_artist: sorting == "alphabeticalByArtist",
                    random: sorting == "random",
                    ..Default::default()
                },
            )
            .await?;
            json!({"albumList2":{"album":list(&albums)}})
        }
        "getArtistInfo2" => {
            let _artist = one(state, g, Artist, id(p)?).await?;
            json!({"artistInfo2":{"similarArtist":[]}})
        }
        "getAlbumInfo2" => {
            let album = one(state, g, Release, id(p)?).await?;
            let mut info = json!({});
            if let Some(mbid) = album.tags.release_id {
                info["musicBrainzId"] = json!(mbid);
            }
            json!({"albumInfo":info})
        }
        "search3" => json!({"searchResult3":{
            "artist":search(state,g,p,Artist,"artist").await?,
            "album":search(state,g,p,Release,"album").await?,
            "song":search(state,g,p,Recording,"song").await?,
        }}),
        "getPlaylists" => return imports(state, g).await,
        "getLyricsBySongId" => return lyrics(state, g, id(p)?).await,
        "getRandomSongs" => {
            let batch = rows(
                state,
                g,
                Recording,
                MusicIndexQuery {
                    count: number(p, "size", 10)?,
                    random: true,
                    ..Default::default()
                },
            )
            .await?;
            json!({"randomSongs":{"song":list(&batch)}})
        }
        "getSimilarSongs" | "getSimilarSongs2" => {
            let track = one(state, g, Recording, id(p)?).await?;
            let size = number(p, "count", 10)?.min(500);
            let batch = rows(
                state,
                g,
                Recording,
                MusicIndexQuery {
                    parent: track.artist,
                    scheme: track.artist.map(|_| "songs"),
                    random: true,
                    count: size + 1,
                    ..Default::default()
                },
            )
            .await?;
            let matching: Vec<_> = batch
                .iter()
                .filter(|r| r.id != track.id)
                .take(size as usize)
                .map(named)
                .collect();
            if endpoint == "getSimilarSongs" {
                json!({"similarSongs":{"song":matching}})
            } else {
                json!({"similarSongs2":{"song":matching}})
            }
        }
        // These collections belong to neither the issuer nor any other
        // viewer. The read-only source has no aggregate listening history.
        "getInternetRadioStations" => {
            json!({"internetRadioStations":{"internetRadioStation":[]}})
        }
        "getPodcasts" => json!({"podcasts":{"channel":[]}}),
        "getNewestPodcasts" => json!({"newestPodcasts":{"episode":[]}}),
        "getBookmarks" => json!({"bookmarks":{"bookmark":[]}}),
        "getTopSongs" => json!({"topSongs":{"song":[]}}),
        "getStarred2" => json!({"starred2":{"album":[],"artist":[],"song":[]}}),
        _ => return Err(50),
    })
}
