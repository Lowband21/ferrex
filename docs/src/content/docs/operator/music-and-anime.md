---
title: Music and Anime libraries
description: Enable a library type, import local metadata and choose how to play a collection.
sidebar:
  order: 4.5
---

Music and Anime are experimental. Each starts off. Enabling a type makes it available in **Libraries** and **Add Library**. You still choose the folders and who has access. Enabling Music does not connect another program.

## Choose where to start

| Your collection | What to choose | First check |
| --- | --- | --- |
| Albums, songs and optional music videos | [Music](#music) in Add Library | Open a complete album. Play past the end of a track, select a lyric line and return to the queue. |
| A whole Films or Series library dedicated to anime | Optionally enable anime matching on that library | Check [Review](#approve-a-local-title) for local proposals. In **Anime orders**, switch one series to a different order and confirm its bookmark. |
| Films and episodes you want to browse together | [Anime](#films-and-series-together) in Add Library | In **Review**, approve one film and a couple of episodes. Check the order with a viewer account. |

**Upgrading an existing server?** Leave the current libraries and matching settings in place. After the upgrade, check a familiar film and the resume point of an episode. Add Music or Anime from **Libraries → Add library** when you have folders for them. There is no conversion step. Keep each folder in one library. A new Anime library starts with its own entries and watch history.

You can start any of these trials without a provider key. [Metadata sources](#check-matches-with-a-metadata-source), [offline copies](#save-media-for-an-outage) and [Music Assistant](#connect-music-assistant) each have their own settings.

## Enable one type at a time

In the [console](/operator/console/), go to **All settings → Experimental**. Enable **Music libraries** or **Anime libraries** and restart Ferrex. In a container you can set the corresponding [environment variables](/operator/settings/). For a file-based setup, merge the settings you need into `ferrex.toml`.

```toml
[experimental]
music = true
anime = true
music_bridge = false

[folders]
music = "/media/music"
```

For environment-based deployments use `FERREX__EXPERIMENTAL__MUSIC=true` and `FERREX__EXPERIMENTAL__ANIME=true` independently. `FERREX__FOLDERS__MUSIC` takes an absolute path. Restart every server process after changing a switch. Use an updated player before testing new library types.

The Music folder is optional. When set, the Music picker stays inside it. Use the path visible to the server. Keep the mount read-only and grant Ferrex directory traversal and file read access. Other library types still use the media folder. When the folder is unavailable, check the mount before changing the library or deleting anything.

If you used the catalog rehearsal to try Music, enable Music explicitly before upgrading. The rehearsal switch no longer enables Music or Anime.

Start small. Scan a complete album and a few videos, check **Review**, and try playback with a second account. Turning a type off and restarting hides the corresponding libraries and stops their scans. It leaves their records and source files in place. Confirmed matches and existing video library types stay intact when anime matching is turned off.

## Back up the library

Keep a matching backup of the database and server folder before upgrading. The server folder can restore the library configuration, including anime matching, and the last accepted local corrections. On a rescan a correction needs the original folder, path, file identity, size, modification time and source type. Recheck **Review** after a move or restore onto a different disk. The database backup also preserves account activity, playlists, queues, access and watch history. Folder recovery alone cannot restore them.

After a restore, check **Libraries → Scanning** before running a scan. A mixed Anime library can recover its TMDB lookup and artwork choices along with its folders. Check the server’s metadata credentials separately. Compare one previously approved title and one pending file with **Review**. If you merged any watch histories, open **Preview separation** to check the affected releases and counts, then cancel. The link and its viewing events need the database backup.

An existing Music library can recover the per-library MusicBrainz setting from the server folder. A backup from before the setting was added restores it as off. Keep the database backup for album decisions, listening history, artwork pins and playlist entries.

## Browse by a tag

On desktop, open a library in **Browse**. Use the menu beside the library name to choose **Albums**, **Songs**, **Series**, **Episodes** or another section. Open **Filters** and pick a category. Choose a suggested tag or search for one, optionally add a listening or watch filter, then apply the selection. Use **Wide** to see more detail. Opening a title and going back returns to the same section and scroll position.

In TV layout, choose **Browse by…**. On phones and Android TV, scroll through the library filters. Choose a category, then a suggestion, or search for a tag. The results link to tracks, shows and films in that library.

For Music, try a composer, work, performer, conductor, label, year or codec. In Anime, explore studios, genres, formats, cast, writing and directing credits, premiere seasons, years and languages. A show includes languages found in its files. Check the individual release for available audio and subtitles. Premiere seasons use the earliest known local date and calendar quarters.

## Music

Add a **Music** library. A single folder tree can contain recordings, art, lyrics, playlists and music videos.

```text
Records/
  Example Ensemble/
    Live Session/
      cover.jpg
      CD1/
        01 Arrival.flac
        01 Arrival.lrc
        01 Arrival.flac.ferrex.json
        01 Arrival.mp4
        01 Arrival.mp4.ferrex.json
      CD2/
        01 Return.flac
  Sunday.m3u8
```

- Use album, album artist, track, disc and compilation tags. Ferrex reads ID3v2.3/2.4, Vorbis comments in FLAC, Ogg Vorbis and Opus, iTunes MP4 metadata and APEv2 text fields alongside the stream probe. Keep separate artist values when tagging a collaboration. Slashes and ampersands can be part of a name. Give separate editions distinct MusicBrainz release IDs when possible. For untagged release IDs, grouping uses the album folder and release tags. A CD or Disc folder can sit below the album. A recording can occur on several releases. Give two issues of the same album distinct release IDs and the same MusicBrainz release group ID. Open an album to compare editions while keeping each track list and cover separate.
- Use a picture embedded in a track or local cover art, such as `cover.jpg` beside the media. For a multi-disc release, put a shared cover in the album folder or give each disc its own art. Open the album on desktop to [choose a cover](#fill-missing-album-covers).
- Supply lyrics in a same-stem UTF-8 `.lrc` or `.txt` file. Local lyrics take priority over embedded lyrics, including ID3 synchronized lyrics timed in milliseconds. Timed lines can be selected to seek. Check offsets after seeking or switching recordings.
- Use local paths in M3U or M3U8. Paths must resolve to imported files in the same root. Repeated entries keep their order. Edit the original file to change an imported playlist. Saved and smart playlists belong to the viewer. To follow a tag, select a category and name, open Playlists and save a smart playlist. Matching songs and regular story episodes update after a rescan. A language filter checks each episode before including it.
- In the album and song lists on desktop or phone, select a track name for details or use its play control. The first numbers give disc and track, then running time, when available. Start playback from the album details for the whole release, including tracks beyond the current page.
- **Listen** plays audio. Open the linked video to watch it. Standalone videos appear under Videos. Add the following small file beside each member of a pair. For Music, keep the original extension before `.ferrex.json`.

```json
{"recording":"session-arrival","same_timeline":true}
```

The recording value is a library-local identifier of your choice. Use the same value for related versions. Leave `same_timeline` false for a performance with an introduction or a different cut. Switching at the current time requires an explicit match on both files and durations within 250 milliseconds. Other versions start independently.

During live playback, **Versions** lists the available alternatives. **Watch here** and **Listen here** carry the clock between verified presentations. On a compatible server, they keep one listening session, credit the first item you played and update just this occurrence in the running queue. Playing the video separately starts its own session. A linked video with no lyrics can show sheets from a single verified recording. Multiple possible sources leave the choice unresolved. For independent edits, choosing the original again returns to its paused position while the same queue entry is current. Exit a party before changing versions.

**Listen** starts the selected track from the beginning. Use **Resume** for a paused song. Switching to a separate video edit preserves the paused track and its place in the album. Choose the linked recording again to return. With a verified shared timeline the switch follows the current time in either direction.

On desktop, open **Now playing → Up Next** and choose the pencil (**Edit queue**). Use the double arrow (**Move to…**) on an upcoming entry and choose where it should go. **Remove from queue** affects only that copy. **Undo queue edit** reverses the last change. [Playback queues](/start/playback/#make-a-queue-for-this-session) can include songs, movies and episodes. Edits stay in that session until you choose to save the order.

On a phone, open the queue and use **Play next** to move one occurrence. Swipe the entry to the right on iPhone or choose **Edit** on Android. **Undo queue edit** reverses the last addition, removal or move, including a whole album added at once. If an added song is playing, choose another entry first. Shuffling or restoring the order clears Undo.

For a live Music queue, open **Sleep timer** from the queue. A timed pause works while the player is minimized and leaves your place ready to resume. **Finish this item** allows the current entry to end, even if repeat is on, and prevents the next entry from starting. Choosing another queue entry yourself cancels that setting. Timers stay on the playing device and end when you close the queue.

On desktop, choose the history icon (**Recent queues**) in **Playlists** or open [Devices](/start/devices/) to choose the session you want. **Resume queue** in a library continues an unfinished order. Ferrex rechecks access and preserves repeated items, repeat mode and the original order before shuffling. Keep a [playlist](/start/music-playlists/) for an order you want to retain.

Two devices can play the same song in separate sessions. Once the newer player reports playback, **Resume** on the title follows that player. A later pause or stop from the first player leaves this position alone. With library history enabled, each session can earn its own listen, even if the plays overlap. In a group, several devices on the same account contribute to one listen for that occurrence. For a playlist set to **Independent**, Ferrex leaves the account’s listening history unchanged.

To play a queue on several of your own devices, choose **Play on my devices** on the source player and use [Devices](/start/music-playlists/#use-another-device). Use **Add** to listen on another player at the same time. **Move** hands playback to a ready player. **Remove** releases a player. When there is no active group, **Resume queue** starts a personal copy.

**Move playback here** transfers a solo stream from another device in this library. Use the same full account and stop any current player on the destination first. Ferrex checks the new device’s access and reads the selected version before transferring the queue. It carries over the latest confirmed position, any repeat or shuffle setting, and elapsed listening time. A short overlap is possible until the old player checks its access. A changed queue or simultaneous checkpoint can require a retry. Disconnected copies and Music Assistant room queues are independent.

**Folders** follows the source hierarchy. **Start radio** builds up to 32 audio selections from a song, artist, genre or album and mixes in other library picks. The queue uses the current viewer’s favorites and recent plays. No listening data leaves the server for recommendations.

On desktop, open **Now playing → Visualizer** while a song is playing. Choose **Bar**, **Circle Split**, **String**, **Wave** or **Polygon**. You can switch to **Artwork**, **Up Next** or [timed lyrics](/start/music-and-anime/#listen-while-browsing) while the same track plays. If Ferrex cannot get samples from this output, the audio continues.

On phones and Android TV, choose **Spectrum** in the listening screen. The visualizer needs samples from the local player. Some receivers and direct audio outputs keep those samples on the playback device. If the spectrum is unavailable, playback controls still work. Ferrex uses no microphone or second network stream for the visualizer.

**ReplayGain** is optional. Track mode uses each recording’s adjustment. Album mode preserves the relative levels on a tagged release. Mobile playback applies attenuation with peak protection. Positive adjustments stop at the original volume. Untagged recordings play at the original level. On desktop, use Original for the embedded ReplayGain tags.

**Original** sends the source to the player. The device must support its container and codec. For a limited connection, select stereo AAC at 128 or 256 kbps before playing. The first request prepares a seekable file. Allow extra time and free space in the conversion cache. Ferrex can run two audio conversions at once and keeps up to eight temporary outputs of 256 MiB each. Very long tracks can exceed the size or time limit. Select Original to retry. Keep the originals even when playback normally uses AAC.

To choose between translations, put language files such as `Recording.fr.lrc` and `Recording.ja-Latn.lrc` alongside `Recording.flac`. For two files with the same stem, use the full name, for example `Recording.flac.fr.lrc`. Select **Language** or the globe in the player. Each sheet keeps its own lines, word timings and offset. To display two lines together in a single sheet, give both the same timestamp. On desktop, choose **Browse lyrics** to read ahead while the music continues. **Follow along** returns to the current line. Choosing a timed line also resumes tracking. These controls work on downloaded music. During online playback, adjust the timing in 100 millisecond steps and choose **Save timing** to remember the offset for your account on this recording. The adjustment applies to all its languages. Renew an existing download to pick up saved changes.

The primary sheet and up to six additional languages share a size limit with the other local tags. Ferrex reads UTF-8 files up to 64 KiB apiece. Use a short language tag and leave the default untagged. A recording without an untagged sheet or embedded lyrics uses the first available language. The [OpenSubsonic lyrics response](https://opensubsonic.github.io/docs/responses/structuredlyrics/) also carries the available sheets.

### Match albums with MusicBrainz

Open a Music library in **Libraries → Scanning**, or choose Music when adding one. **Match albums with MusicBrainz during scans** starts off. Turn it on only for the library you want to look up. You don’t need a MusicBrainz account or an API key. Save and scan. Local playback can start before the comparisons finish. The server resumes pending work after a restart.

With this setting on, Ferrex can send a release ID or the album and artist names to [MusicBrainz](https://musicbrainz.org/doc/MusicBrainz_API/Search) over HTTPS. The service also sees the server IP address and application identifier. Ferrex compares track names, artist credits, disc positions and lengths locally. It sends no files, paths, audio fingerprints, account information or playback history. Turn the switch off to stop new matching requests.

Ferrex can automatically use one unambiguous official edition when the full track list, positions and credits agree, each duration is within two seconds and there is no conflicting edition information. An incomplete search, several plausible editions or missing evidence requires a decision. Scans keep local tags and human edits. A match adds release and track IDs and fills missing edition details in Ferrex. It does not rewrite files, move tracks between albums or replace listening history.

1. In **Review**, choose **Album matches** for the Music library. If the library also has possible moves or file repairs, look beside the local file controls.
2. To narrow the list, enter part of the album or artist name and choose **Find**. This searches all stored comparisons in the library, including later pages. The text stays on your Ferrex server. **Ready** shows finished comparisons with at least one edition you can choose. **Waiting** shows comparisons scheduled for another attempt. Select either filter again to clear it. Combine **Ready** with **No cover** to find albums where choosing the correct edition could help fill in artwork. These filters use saved data and never contact a provider.
3. Compare the edition information and the track lists side by side. Check the date, medium and catalog number if two editions share the same songs. Incomplete or conflicting pairings can be inspected, with **Use this edition** unavailable.
4. Choose **Use this edition** or **Keep local tags**, then confirm. In **Decided**, use **Undo decision** to reopen the album. Ferrex leaves the same evidence for manual review after an undo.
5. For a service failure, allow time for retry. If the tags are wrong, correct them and scan again. A missing release on MusicBrainz never prevents local playback.

Ferrex checks up to 25 search results locally, then compares full track lists for up to five editions and 300 tracks per album. It prioritizes editions with the right track count and keeps incomplete comparisons in Review. If MusicBrainz is busy, Ferrex backs off across libraries and keeps completed edition comparisons for up to a day. A retry can continue with the missing editions. After a TLS failure Ferrex waits at least 15 minutes and verifies the connection again before accepting metadata. Repeated failures extend the wait. Check the server clock and certificate chain if the problem persists. A normal scan can pick up albums left on a TLS error by an earlier version. Existing Review decisions and pending retry times are preserved. The public [rate limit](https://musicbrainz.org/doc/MusicBrainz_API/Rate_Limiting) applies across the server. A large collection can take time. The [Cover Art Archive](#fill-missing-album-covers) has its own switch. You can use either lookup independently.

### Fill missing album covers

Run a normal library scan after the upgrade. This also checks existing albums for local pictures. It can reuse the earlier audio verification when the media is unchanged.

To see what still needs a picture on desktop, open **Albums** and choose **Filters → Artwork → Missing artwork → Apply**. The total counts albums across the library. Use **Has artwork** to check the ones that already have a cover. The filter also works for Music artists, Anime series and films.

Sign in with permission to update libraries. Open an album or artist and choose **More → Edit cover…**. Select one of the alternative images from the library, or use **Choose image…** for a JPEG, PNG or WebP up to 8 MiB. Compare it with the current picture before choosing **Save cover**. This changes the cover for everyone with access. Ferrex stores the image on the server and leaves the source files alone.

To remove a manual choice, select **Restore automatic…** and **Confirm restore**. Ferrex checks the available sources again. The album can be blank if none has an image.

**Cover Art Archive for Music** starts off. To allow release lookups across Music libraries, enable it under **All settings → Experimental** alongside **Music libraries**, then restart Ferrex. The corresponding file setting is `music_cover_art_archive = true` under `[experimental]`, or set `FERREX__EXPERIMENTAL__MUSIC_COVER_ART_ARCHIVE=true`. Run a library scan to include existing albums. The first scan can recheck older file tags without repeating audio identification.

A pinned cover wins. Otherwise, Ferrex uses local sidecars and embedded pictures first. A published album still missing a cover needs one MusicBrainz **release** ID. The tags and catalog can agree on the ID, or a library with [MusicBrainz matching](#match-albums-with-musicbrainz) enabled can supply a verified edition. Use `MUSICBRAINZ_ALBUMID` or **MusicBrainz Album Id** for the specific edition. A release group, recording ID or unverified suggestion is insufficient.

Ferrex requests the [500-pixel front thumbnail](https://musicbrainz.org/doc/Cover_Art_Archive/API) over HTTPS. The Cover Art Archive and Internet Archive can see the release ID, server IP address and Ferrex version. Ferrex sends no names, paths, audio, fingerprints, account details or listening history. A redirect must identify the same release. The server checks and normalizes the JPEG and delivers it through the usual library permissions. Tracks without their own pictures and the artist can inherit it.

The server looks for missing covers in the background after a completed inventory. New verified releases join this work automatically. Requests are spaced at least one second apart across libraries. Scanning and local playback continue if the provider is offline. A missing or invalid image waits at least a day before another scan can retry it. Service errors pause requests across libraries. Cached images survive restarts and manual overrides.

Artwork comes from the [Cover Art Archive](https://musicbrainz.org/doc/Cover_Art_Archive), curated by the MusicBrainz community and hosted by the Internet Archive. [MusicBrainz data licenses](https://musicbrainz.org/doc/About/Data_License) exclude cover art. Respect the rights of artists and labels and check permissions before sharing images. See [copyright and removal information](https://musicbrainz.org/doc/Copyright_and_DMCA_Compliance).

### Publish a playlist

[Music playlists](/start/music-playlists/) use the same visibility picker as channels. The library owner controls library access. The playlist owner chooses the audience, progress and listening history for that list. A shared list starts with a common bookmark. New personal playlists are private.

Allow streaming and group creation for a listener who can start a group. Other participants need streaming and permission to join. Use a registered device signed in to Ferrex. Each screen opens the same recording and rendition with its own account. The server can send different audio bitrates to different listeners. An external OpenSubsonic player or room does not automatically join a Ferrex group.

An active group keeps its own order. New groups evaluate the publisher's current filters. Back up the database to keep audience settings and saved places. After a server restart use **Play together** again. Existing list entries, duplicates and saved places retain their identities.

### Play a disc image as tracks

Keep a UTF-8 CUE sheet beside the image. Use the same stem or one sheet in the folder. Each `FILE` must name a sibling file exactly. Two or more ordered audio tracks with valid `INDEX 01` starts and a known sample rate create separate songs. Each starts at its own index and ends at the next index or the end of the file. An `INDEX 00` lead-in stays with the preceding track. Plain text for an entire disc cannot be assigned to individual songs. Timed lyrics use the disc clock and are adjusted for each track.

Search, albums, playlists, downloads and Music Assistant use the individual tracks. Every M3U entry for the disc expands to the current tracks in order, including repeated entries. Edits to the sheet update imported playlists. A personal playlist keeps the exact tracks you saved. The original file stays intact. Original quality for a disc track uses a temporary FLAC file made from the decoded interval. The AAC options use the same interval. The first request needs time and space for conversion. For unusually long tracks, check the conversion limits above.

A title or performer change preserves the listen count and saved position. Changing an index creates new listening records for the affected intervals. Removing the sheet restores the full recording. Reinstating the original intervals restores their saved history. A player needs to reopen an interval after it has been withdrawn. Listening exports carry a `cue` field for each disc track. It gives the inclusive `first_frame` and, except for the last track, the exclusive `after_frame` at 75 frames per second. Import requires matching boundaries. Referring to the entire file cannot transfer history to one track.

### Edit tags without losing listening history

On first import, Ferrex reads each recording to recognize tag edits, including full disc images. Allow time for the extra reads over a network share. It compares FLAC frames and stream information or MP3 data without the outer tags. On a Linux server it can also compare decoded samples for other audio containers. Each verification has a time limit of 30 seconds to 10 minutes, depending on file size. A timeout leaves the file without proof for automatic history retention. An unchanged file uses cached information.

When the complete audio matches and its format, duration and recording identifiers agree, editing tags at the same path keeps the track, history and playlist entries. A watch event for an audio file also triggers verification if an editor kept the original size and timestamp. A routine scan reuses the cached result for an unchanged file. If the share does not deliver watch events, make sure the editor updates modification times. Reopen active playback after a change.

### Move a recording to another disk

Keep both folders in the same Music library. Move the file and its sidecars, update any paths in M3U lists and run a full scan. If the original is still present, Ferrex treats the incoming file as another copy, including a second hard link. A rename that preserves a unique file identifier can keep the original item after audio verification.

For a new file identifier Ferrex checks all folders before deciding. It can carry over an item automatically when one earlier file disappeared, only one replacement was found, the complete audio and clock agree and both sets of tags identify the same release and track. MusicBrainz release and release-track IDs help. Without those IDs, supply the album, artist, track title and number. Check disc numbers, edition details and CUE entries too. A shared recording ID alone can refer to several editions.

If a possible move needs attention, open **Review → Music → Possible moves**. Compare the incoming file with the earlier paths and catalog numbers. Folder numbers follow the library’s configured order.

- **Keep this history** carries favorites, listening history and playlist entries forward with the earlier item.
- **Import separately** creates another item. The earlier one keeps its history and playlist entries.
- Confirm the choice, then run a full scan. **Withdraw choice** works until the scan applies it. Ferrex verifies the recording again. A changed file or a different set of candidates can require another decision.
- If a drive looks empty, reconnect it and scan again. An empty mount cannot prove a recording moved. Removing a folder from the library also prevents an automatic transfer. Ferrex never opens the former folder to make this comparison.

### Replace a recording at its current path

If Ferrex cannot verify a change at the same path, it keeps the old track unavailable. For an audio replacement within 250 ms of the original duration, search for **changed file** in **Review**. Select one, choose **Preview keeping this recording’s history** and check the proposed file. Apply only if both files are the same recording. Scan the library again. Another change requires another review. You can withdraw confirmation before the scan. For a different recording, keep the new file at an unused path. Avoid reusing a previous track’s name for unrelated music.

### Share future plays with ListenBrainz

This is optional. The server operator and the listener both need to set it up. ListenBrainz can publish listening activity, including the track, artist, album, MusicBrainz identifiers and time of play. Imported totals, media paths, resume positions and Ferrex account identifiers are excluded.

1. Configure **Experimental → ListenBrainz accounts** on a trusted server with a protected secret and restart. Map a Ferrex account UUID to the ListenBrainz username and token. Use a separate account and token for each person. For example, the JSON format is `{"00000000-0000-4000-8000-000000000001":{"user":"listener","token":"replace-with-user-token"}}`.
2. In the desktop player, open a Music library, then **Listening data → ListenBrainz → Check connection**. Check the displayed user. Choose **Share new plays with ListenBrainz** to validate the token and allow new plays from this library. Repeat for each library. A changed token or username requires a new opt-in.
3. Ferrex submits plays from full logins after the play-count threshold, including offline listens reported after reconnecting. Move and retries keep the same play identity. Songs without usable artist and title tags are skipped.
4. Check the counts under **Refresh status**. **Send pending listens** handles queued deliveries. After rate limiting, wait at least five minutes before trying again. Unconfirmed deliveries are kept separate to prevent duplicate submissions. **Disconnect and clear pending listens** removes consent and unsent entries. Earlier shares remain on ListenBrainz. Revoke unused tokens there.

### Move listening data between servers

In the desktop player, sign in with your full account, open a Music library and select **Listening data**. Choose **Export JSON** and a new filename. Keep this file somewhere private. It includes titles, release and artist information, favorites, ratings, totals and your complete manual audio playlists. It omits media, paths, passwords, listening timestamps and resume positions. Smart rules, shared folder playlists, empty lists and lists containing missing tracks or videos stay on the original server.

On the receiving server, finish scanning the original files. Select the intended library and sign in as the person who will use it. **Preview import** sends the selected file to this Ferrex server. Review the match totals and input row numbers before choosing **Import matched data**. Nothing is imported just by opening a file. Each playlist requires every entry to match. Repeat occurrences keep their order. The first matched row for a recording supplies its listening data.

A larger play count raises your total. Existing rating and favorite edits win. The import records no new playback events. Reopening an imported snapshot shows the receipt. **Undo last import** removes only that batch’s added plays, unchanged preferences and untouched playlists. A later import replaces the undo option. Newer plays, edits and modified playlists survive undo. A changed library can require a fresh preview.

To convert another program’s export, save a UTF-8 JSON file in the following form. Use a new random UUID for each distinct snapshot.

```json
{
  "format": 1,
  "source": "Previous server",
  "snapshot": "51049830-dd02-43a7-be49-6e2a1cef08de",
  "recordings": [
    {
      "path": "Ensemble/Session/CD1/First.flac",
      "title": "First",
      "artist": "Ensemble",
      "album": "Session",
      "disc": 1,
      "track": 1,
      "favorite": true,
      "rating": 4,
      "plays": 12
    }
  ],
  "lists": [{ "name": "Rehearsal", "entries": [0, 0] }]
}
```

The optional MusicBrainz identifiers are `release_track_id`, `recording_id` and `release_id`. Prefer a release-track ID. A path is relative to a root of the selected library. Replace an old NAS prefix with the corresponding relative path. Both slash styles work. Ferrex compares the path to its inventory and never opens a supplied path. Absolute paths, network addresses and traversal are rejected. Where IDs and paths are absent, include title, artist, album and any disc and track numbers. Ambiguous entries need clearer evidence. Ratings run from 1 to 5 with 0 for unrated. Playlists reference recording indexes starting at 0. One archive can hold up to 16 MiB, 60,000 recordings and 1,024 playlists. The receiving library can be larger. When a full song list would exceed the limit, Ferrex exports only songs with plays, ratings, favorites or personal playlist entries. If that set is still too large, the export fails without dropping any of your listening data. Keep a database backup for a full migration.

### Try Android Auto with an active listening session

On the phone start a song. While parked, choose **Share this library with Android Auto for this session** and connect the car. The Android Auto companion must be recognized by Android as a trusted media controller. Only the current Music library is offered, using temporary media IDs. Choose Albums, Artists, Songs or Genres. Selecting a song adds it next and plays it through the existing queue. A changed selection can require reopening its list.

Use **End Android Auto sharing** or stop the listening session to end browsing. This preview requires a live phone connection. Cold start, offline car browsing, voice search and CarPlay have not been qualified. Test with a parked vehicle or the Android Auto head unit emulator before relying on this control path.

## Check matches with a metadata source

Local tags, sidecars and file names work without a metadata service. For TMDB, set the key under **Settings → Metadata** and choose **Use TMDB in Review** on the Anime library. No JSON is required. For [automatic album matching](#match-albums-with-musicbrainz), use the Music library setting. It needs neither a provider key nor a JSON profile. For Shoko or manual MusicBrainz checks of individual files, set **Metadata sources for Review** in Experimental to a JSON object and restart. Include only the sources you use. An Anime library may use TMDB and Shoko together. Keep MusicBrainz on Music libraries. For example, the first library below maps a Ferrex scan root to managed folder 3 on a Shoko server. Use the exact root as Ferrex sees it and the corresponding folder ID from Shoko. Their relative paths must agree.

```json
{
  "shoko": {
    "endpoint": "http://127.0.0.1:8111",
    "key": "replace-with-a-dedicated-key",
    "roots": {
      "018fbc3f-1462-7df3-806d-11646f3c8b24": { "/media/Anime": 3 }
    }
  },
  "musicbrainz": {
    "contact": "operator@example.org",
    "libraries": ["018fbc3f-1462-7df3-806d-11646f3c8b25"]
  }
}
```

In **Review**, select files and choose **Check TMDB**, **Check Shoko** or **Check MusicBrainz**. Compare the proposed rows, then apply them or cancel and narrow your selection. A batch saves only verified matches. Use **Preview undo** to roll back the last change to the selected files. A rescan may require another preview.

- **TMDB.** Earlier installations may have a TMDB list in **Metadata sources for Review**. Those libraries keep manual checks until you change their TMDB setting in the library form. A refused key, throttling message or timeout leaves the files unchanged. Resolve the error before retrying. Enter one title, optionally with a year in parentheses, or an ID such as `movie/123` or `tv/456`. Use one film or a selection of episodes from one series. Choose **Find titles** to compare names, years and IDs. Select **Use** to fill the title field. With a TV ID, **Find episode orders** lists [groups supplied for that show](https://developer.themoviedb.org/reference/tv-series-episode-groups). Use the order that matches the files or leave the group blank for ordinary seasons. **Check TMDB** previews the actual matches before publication. Ferrex sends the lookup text or IDs and episode coordinates. It keeps the local filename filter, paths and watch history on the server.
- **Shoko for Films and Series.** Map the library and root as above for each library using the Anime profile. Open a pending local film or episode, choose **Check Shoko** and compare the title, type, number and AniDB references with the proposal. A series folder by itself cannot identify a release. This comparison leaves the proposed title and order unchanged. Correct a disagreement in the sidecar or choose an appropriate catalog match before approving. Only library editors can request the comparison.
- **Shoko for both layouts.** Ferrex sends selected relative file names to the configured [Shoko v3 server](https://docs.shokoanime.com/api/use-the-api-with-swagger) using a [dedicated API key](https://docs.shokoanime.com/shoko-server/settings/api-keys). Use HTTPS or numeric loopback HTTP. File length, folder, relative path, local series and episode identifiers, and AniDB references must agree. Check Shoko requires [one complete episode](https://github.com/ShokoAnime/ShokoServer/blob/v6.0.1/Shoko.Server/API/v3/Models/Shoko/FileCrossReference.cs) per file. Multi-episode files, incomplete parts, missing coverage data and conflicting identifiers remain for manual review. Neither playback history nor files are sent.
  Shoko itself can contact AniDB. For local viewing history, check [Shoko’s AniDB settings](https://docs.shokoanime.com/shoko-server/settings/anidb) before scanning. The MyList options **Add Files**, **Read Watched / Read Unwatched** and **Set Watched / Set Unwatched** default to on in Shoko. Turn all three off to keep the list and watch history local. Leave rename and move actions off for a read-only share.
- **Manual Music comparison.** This profile checks existing release IDs. For albums without IDs, see [automatic matching](#match-albums-with-musicbrainz). The manual comparison requests only release identifiers from the public [MusicBrainz metadata service](https://musicbrainz.org/doc/MusicBrainz_API). Supply a real operator contact in the profile. A tagged release also needs a matching release track ID or unambiguous recording ID. Ferrex limits a preview to five releases and spaces outgoing lookups [at least a second apart](https://musicbrainz.org/doc/MusicBrainz_API/Rate_Limiting). For larger selections, preview one album at a time.

### Verify new releases during a scan

For an existing **Films** or **Series** library with the Anime profile, the regular video scanner checks new titles with the configured catalog. A title, year or ID conflict needs a reviewer. A film without a year needs a matching catalog ID for an automatic match. Existing matches and explicit corrections take precedence. The regular matcher for libraries without the profile is unchanged.

For a mixed **Anime** library, choose **Add Library** or edit the library. Under **Scanning**, choose **Use TMDB in Review**. Leave **Match during scans** off to check titles by hand. Enable it to let Ferrex check new files and pending proposals. Save, then scan. The choice applies to manual and scheduled scans and watched folders. Turn off **Match during scans** to stop automatic lookups. The library keeps its published titles.

An automatic lookup sends the search title and year or a provider ID to TMDB and requests the relevant season. Folder names and filenames may supply the title. Ferrex does not send a path, file, listening record or account identifier.

Enable **Download posters and backdrops** separately for both manual and automatic checks. Ferrex requests the title’s poster and backdrop from [TMDB’s image service](https://developer.themoviedb.org/docs/image-basics). The service sees the requested image paths and the server’s IP address. Ferrex keeps local and pinned images first, reuses downloaded pictures for the same title and leaves episode stills alone. An unavailable picture does not prevent a title match. Pictures from a manual lookup enter the catalog only when you apply the suggestion.

For a film, give Ferrex the title and year, for example `Quiet Waters (2022).mkv`, or include the TMDB movie ID in its NFO. An episode needs a series match and a verified season and episode, for example `Harbor S02E01.mkv`. A title search must yield a single exact match, and its catalog details must agree. If the filename includes an episode title after the number, Ferrex compares it locally against the returned episode. A mismatch goes to **Review**. Ferrex can reuse a season answer for other episodes during the same scan.

If the file is named `Harbor S02E01 [Part 1].mkv`, Ferrex keeps it in **Review** even if the catalog has exactly one episode at that number. Check whether another file completes the episode. Brackets can also identify an extra or a different cut. Keep those labels until you know which copy you have.

A season folder alone cannot tell Ferrex whether a bare episode number uses broadcast or absolute numbering. Include the season and episode in the filename or give both in a matching sidecar. Absolute numbers, conflicting evidence, ambiguous names, specials, combined releases and manual version mappings stay in **Review**. A lookup failure leaves the file there too. Previously approved releases keep their identity during a provider outage.

Review a changed assignment separately. A changed NFO identifier counts even if the episode number and title are unchanged. The last approved version stays available. Check the incoming file and provider references in the preview. Publishing the local version does not copy the previous provider’s title, plot or identity. Look up a new match before accepting if you want catalog details. Automatic matches never merge watched status with another library.

To audit the results, open **Review**, choose the Anime library and select **Automatic only**. **Automatic · TMDB ID** means the scanner verified a supplied film or series ID. **Automatic · Exact title** means it found one exact result and checked the title details. Ferrex also checks the episode coordinates. When a sidecar supplies an episode title it has to agree with that episode. Mixed references that Ferrex cannot independently verify stay in Review.

Compare the scanned and current details. Preview a correction or undo the automatic assignment before applying it. A manual change removes that file from **Automatic only**. **Edited only** finds saved overrides outside that list. Changing the metadata leaves watched status separate unless you explicitly link it.

For a file that needs Review, look beside its filename and select it for an explanation. **Check title**, **Check order** and **Check evidence** call for a closer look at that match. **Rate limited** and **Provider unavailable** can often be resolved by scanning later. Batch approval publishes the selected local assignments. Compare the preview before applying it.

### Use TMDB for film and series metadata

In **Settings → Metadata**, enter a key for this server. For anime matching on Films or Series, a title identifies a possible show. The scanner also needs a reliable episode address. A file labeled episode 13 could be the first episode of another season. Use the [episode groups](https://developer.themoviedb.org/reference/tv-episode-group-details) supplied for the show when available, or check the release yourself. Changing a viewing order keeps the same identity and history.

For mixed Anime, **Check TMDB** uses aired season and episode numbers unless you supply a TMDB episode group ID. Use an absolute group for a release named by its overall episode number. For a group that starts with a single continuous list, position 13 in that list resolves to the aired entry in that position. A missing or ambiguous mapping, a range, a fractional recap or a conflicting ID stays unresolved. If several files represent one episode, verify them individually. You can preview up to four seasons at once. The editor shows the proposed provider IDs and numbers. Check the count and choose **Publish selection** for new releases or **Apply corrections** for existing items. Only the previewed matches are saved. **Preview undo** shows how to restore prior details.

[TMDB’s developer FAQ](https://developer.themoviedb.org/docs/faq) describes attributed noncommercial use and commercial licensing. Review the terms for your deployment before connecting a service or redistributing its content. A provider can see the lookup terms and IDs that the server sends it. Keep credentials on the server. A metadata license and a license to distribute the underlying video, audio, images or lyrics are separate.

## Save media for an outage

Downloads are off even when Music or Anime is enabled. Set **Offline copies of music and anime** in Experimental to a value from 1 through 30, then restart. Use zero to stop issuing permits. Use a short period on shared devices. Each full sign-in needs both download and streaming rights. A playback PIN or Music Assistant key cannot request copies.

On a phone or desktop, open a recording, album, playlist or playable item in an Anime library. Choose the listening quality before downloading. Use **Downloads** to check progress, continue an interrupted transfer, renew a copy or remove it. Leave the app running for the transfer. Each sign-in starts with a 16 GiB budget. In **Downloads**, adjust **Download limit** from 1 to 256 GiB. The menu appears after the device has initialized its download store. The reserved amount includes the full size of partial transfers, artwork and subtitles. Choose a value that fits the device. Reducing it leaves all copies intact, so remove unwanted items first to see smaller limits. A single media file can be up to 64 GiB. Allow a little extra room for stored metadata and encryption. Renew before leaving the network. A changed file or different audio quality can require another copy.

For existing video libraries with anime matching enabled, open **Anime films** or **Anime orders**, select a film or episode and choose **Download**. Ferrex selects the same file as Play. A single file shared by multiple episodes is still available through the ordinary online player. Only a whole, unambiguous film or episode can be saved separately. The device needs to support the original container, audio and video. Ferrex also checks for matching subtitle files and saves them alongside the video within the download limits. Reconnecting updates the usual watch history. A newer watch, clear or undo on another device wins a conflict. **Standard view** returns to the normal film or series screen.

**Download playlist** saves the current order and history setting, including repeated tracks. Download again to refresh them. An Independent list keeps its own place on this device and never sends plays to the server. Opening an item from **All downloads** uses ordinary library history. A partial transfer keeps the copies already saved. The previous playlist stays available until the replacement finishes. Removing a list keeps the individual copies. Removing a downloaded item removes it from each local list. Online playlists are unaffected.

The device keeps encrypted media, local timing data, playback positions and unsent listens. Desktop requires automatic sign-in. Signing out removes the local key. Someone who can use the signed-in device can play the copies. An offline player cannot see a permission change immediately. It checks again after reconnecting and stops at the local deadline even without a connection. Set the period to zero and reconnect each device to withdraw copies sooner.

A later position saved on another device wins a conflict. An eligible offline listen can still count. If **Downloads** says a position is saved on this device only, finish syncing pending plays, then choose **Renew**. The device takes the current server position for that copy and can send new bookmarks again. Finish playback and reconnect before signing out to send pending progress.

If a source disappears or a disc is recut, its unsent plays can remain pending. Ferrex keeps them in order and continues syncing other titles. On reconnect it retries waiting plays with their original IDs. Restoring the exact source may help. A removed permit or a different cut cannot transfer its listens to a replacement. Access changes and connection failures stop the sync until Ferrex can check the account again.

## Anime

For a new collection, choose [Anime in Add library](#films-and-series-together). A single Anime library can hold both films and episodes.

An existing **Films** or **Series** library dedicated to anime can use **Anime matching** instead. That option applies to the entire library and adds release names to provider lookup. It keeps the existing library identities and watch history. You can leave the option off on all other libraries.

### Approve a local title

If a Films or Series library has anime matching on and no provider can identify a new title, Ferrex puts it in **Review**. Even a clear filename, NFO or release sidecar needs approval. The proposal is absent from Home, Search and playback until an authorized reviewer chooses **Publish local title** and the scan checks it again. You can use a server without a TMDB key.

Open the unmatched item in the web or desktop console. Check the title and location. Choose **Publish local title** to keep that film or series in this library without an online identifier. First approve the series title. Each new local episode file then appears with its season and episode numbers. An extra with a local key needs review even when TMDB identified the rest of the series. A file containing a range of episodes has one decision for the whole range. Choose a release to see a shortcut for selecting up to 100 proposals already loaded from its series or library. Check the names and files together. Leave out any uncertain ones and choose **Publish selected local titles**. Ferrex checks every selection again before publication. If a proposal changed, reopen just that item. Conflicting provider IDs, multiple plausible titles and unclear episode ranges need correction. A changed proposal needs a fresh review. An unchanged one keeps its decision on rescan. Identically named local files in two different roots need separate approvals.

The watch history of a local title belongs to this library copy. An online show with the same episode numbers stays separate. **Take back** withdraws permission for future local imports at this location. It preserves existing entries and viewing history.

### Add metadata to an approved title

Open **Review → Decided** on the desktop or web console and select the approved film or series. Search for its TMDB title. Compare the name, year and other details, then choose **Attach metadata**. Ferrex keeps the local title, adds the provider’s alternate names to search and saves the available synopsis, date and artwork references. Scanning again uses those saved details. **Remove TMDB metadata** drops the attachment and keeps the original approval. The film file and episode assignments stay where they are.

For an Anime library, choose the published files in **Review**, use **Check TMDB**, then review and apply the proposed fields. Choose a numbering group when the collector’s numbering differs from the aired order. This can change the displayed titles and grouping. The provider reference alone leaves watch histories separate.

### Preview shared watch history

Reviewers with permission to update the library can choose **Preview merge** on the attached title or selected Anime releases. This checks TMDB using the title IDs and episode coordinates. Watch data stays on the server. The preview covers the provider identity across Ferrex, including any copies already linked to it.

1. Compare each release with its destination. For a Series library, only individually approved, single, numbered episodes with an exact aired match qualify. In a mixed library Ferrex also verifies the reviewed TMDB episode ID. Skipped files stay separate. If you already grouped alternate cuts under the same exact TMDB episode key, the preview lists how many cuts share the decision and counts all their bookmarks. Every file must be approved, available and consistent with that episode. Separate a linked group before adding or changing a cut.
2. Read the account counts. Each row shows watched marks on both sides, the completion counts before and after, how many people would gain or lose a mark, and the number of bookmarks that will stay in place. No viewer names or positions are shown. If two proposed cuts have the same destination, exclude one and preview the other first.
3. Choose **Confirm merge** only for a verified selection. Each page covers at most 100 items. A merge preview checks up to 16 distinct films or seasons at once. Choose **Preview next page** to continue. Each page needs its own confirmation. An updated bookmark, another decision, an access change or ten minutes of elapsed time can invalidate the preview. Make a fresh one if the server refuses the change.
4. To undo a link, choose **Preview separation**, inspect the affected marks, then **Confirm separation**. This works without contacting TMDB. Separate a linked title before removing its metadata.

If a file has gone missing, choose its library in **Review** and open **Linked histories**. The list also includes files that are currently unavailable. Select **Include and preview** for the entries to separate. This list starts with nothing selected and uses the titles saved at the time of the merge.

A merge only shares watched status and the completion count within each account. The latest watched or unwatched decision wins. Ferrex counts a single playback or repeated bulk operation once. Two imported baseline marks count as one. Each edit of the video keeps its own bookmark. Separate playback histories, channel positions and media files stay intact. Separating the copies recalculates each history from its own events, including plays made since the merge. The preview skips titles with incomplete legacy watch history. Other eligible titles can still be confirmed. Attaching metadata is safe while a title is skipped. If a viewer’s older records have no corresponding playback events, keep those histories separate. Ferrex never fills in missing plays from a title match.

For example, a viewer finished a broadcast cut and paused halfway through a longer disc version. A merge can mark both watched while leaving the disc bookmark where the viewer stopped. A later separation restores independent watched marks. No time conversion between edits is needed.

### Order a series you already have

On a Series library with anime matching enabled, scan once and choose **Anime orders** in that library’s header. Pick a series and use **Up Next** to select the order. **Standard view** returns to the regular library. Each viewer can choose independently. The episodes still play through the same video player and use the same watch history.

For example, if a release file is named `[Studio] Harbor - 013v2 [1080p].mkv`, put this beside it in `[Studio] Harbor - 013v2 [1080p].ferrex.json`.

```json
{ "season": 2, "episode": "1", "absolute": "13", "chronological": 3 }
```

To search an existing series by another name, add `originaltitle`, `alternatetitle` or `romanizedtitle` to its `tvshow.nfo`, or use `aliases` in a release sidecar. Scan the library to update those names in Search and **Anime orders**. Search results still point to the existing series.

For an existing Series episode, the same file can also supply a `markers` list with `kind`, `start_ms` and `end_ms`. Use times from the whole file. After scanning, **Skip opening**, **Skip ending** and **Skip recap** appear during those intervals on the regular player. Ferrex checks the probed file duration and the player clock. It ignores conflicting times, a missing duration and a skip to the very end. A gap or renumbering never transfers markers to a different file. In regular playback you can [review the timings for a specific file](/operator/playback-markers/). A saved list replaces the sidecar for that file. An empty saved list suppresses the controls.

An exact local number can resolve an absolute release without an online numbering service. Check that any NFO and local hints agree. An ambiguous fractional recap needs an explicit provider coordinate. The labels in this file can order episodes independently of their playback keys. Editing only a sort field and rescanning preserves the provider match, original file and completions. Use the ordinary matching tools for an identity correction. In a Films library, a file-specific title and release date can guide an unmatched film while existing identifiers, local NFO names and confirmed matches keep priority.

Story and broadcast use the normal episode numbers where no sort key exists. Add `order`, `broadcast`, `disc_order`, `absolute`, `chronological` or `released` to give an episode a place. Unnumbered extras and optional episodes stay out of Up Next unless placed explicitly. An in-progress resume takes priority. Home, channel creation and the connected remote read the same saved preference. When you start playback, Ferrex sends that viewer’s order with the normal playback ticket. The player matches it against the episodes it has loaded from this series. If that list is incomplete, refresh the library before using Next. A series with more than 8,192 eligible episodes uses single-item playback. Desktop and Android pause automatic advancement across a numbering gap in aired order or between two placements of the same file. Manual Next on a connected remote follows this series even if another accessible library carries the same show. Existing channel sessions keep their published lineup. The Series profile uses the normal player’s treatment of combined files. The interval and alternate-cut options below apply to the mixed library.

In **Anime orders**, each viewer can also choose a series language preference independently of the order. For example, choose Japanese with English subtitles or English with signs and songs. The player uses the languages and labels on each episode’s available tracks. If the dub is missing, it looks for full subtitles. A manual choice for the current session takes priority. Choose **Automatic** to return to account defaults.

For an existing Films library, open **Anime films** to search that library and save a film for offline playback. Use the film’s own NFO or `aliases` in its `.ferrex.json` file to add searchable release names. Ferrex keeps the provider match and displays its usual title. Removing the names and rescanning removes them from search.

### Films and series together

For a new mixed collection choose **Anime**. Ferrex reads local release names, tags, chapters, `tvshow.nfo`, item NFO and optional JSON. Keep series in named folders. Use explicit seasons such as `Season 2` and `S02E01` where available. Check the classification of films, numbered specials and multi-episode files in **Review**. A file with multiple episodes and no verified boundaries plays as one file.

New releases in **Anime** need approval in **Review** unless [automatic TMDB matching](#verify-new-releases-during-a-scan) verifies the exact film or episode. Choose the library and select **Awaiting review**. Filter by name to handle one series at a time. Select one or more, then choose **Preview publication**. Check the titles, episode numbers and filenames. You can correct details before publishing or preview a match from TMDB or a configured Shoko server. Choose **Publish selection** to add the reviewed releases together. Ferrex checks the source files and the proposed versions again. After a change, scan the folder and reopen the selection.

If you change the sidecar on a published release, Ferrex keeps the last approved match visible while a new assignment waits in **Review**. Check both titles and the proposed episode placement. Approval keeps the same file’s item ID and history. An alias, credit or theme marker alone can update without another decision. Replacing the actual media file is a separate operation.

On the **All libraries** page in **Review**, choose the row showing your library’s waiting releases. The number includes proposed replacements. Files that need a repair have their own count.

If a scan cannot prepare a proposal, open **Needs repair** in the same Review pane. Search by relative filename. Fix unreadable files, video streams or malformed sidecars on disk and rescan. A replacement at a known path stays unavailable to protect the original's progress. Restore the original and give the new release a different path. These files have no approval control and cannot join a batch.

Until first publication, the files have no public catalog entries and cannot appear in Home, Search, episode orders, channels or downloads. Existing titles remain available. A matching server-folder backup can restore an approval for an unchanged release.

To distinguish two shows with the same name, include the show’s provider ID in `tvshow.nfo` or give all the files in one show the same `series_key`. An episode ID is never used as a series ID. Ferrex reads studio, genre, cast, director and writer names for local search. Put a series poster in the show folder and use `season01-poster.jpg` for a season. A file-specific poster takes precedence. For a landscape episode still, use the video name with a `-thumb` suffix, such as `Arrival-thumb.jpg` alongside `Arrival.mkv`. The desktop uses the still in episode rows, in Wide view and on the episode page. It falls back to the poster when a still is unavailable. The same spoiler preference applies to both images.

For film and episode descriptions, put a short **plot** or **outline** in the matching item NFO, or set **synopsis** in the JSON below. The JSON value takes priority. An approved TMDB preview can fill in a missing description without replacing local text. Ferrex displays up to 2 KiB of plain text. Hiding unwatched titles hides their descriptions too. On Android TV choose **Read synopsis** for longer text. Use **Back** to return to the title.

For `Arrival.mkv`, use `Arrival.ferrex.json`. This example sets the episode label, alternate names and independent positions. Use whole milliseconds for chapter boundaries and ensure each range fits the actual file.

```json
{
  "title": "Arrival",
  "series": "The Crossing",
  "studios": ["Sample Studio"],
  "genres": ["Drama"],
  "aliases": ["Crossing", "渡り"],
  "season": 2,
  "episode": "1",
  "absolute": "13",
  "order": 20,
  "broadcast": 13,
  "disc_order": 12,
  "chronological": 30,
  "released": "2024-04-11",
  "markers": [{"kind":"opening","start_ms":75000,"end_ms":162000}]
}
```

To include a film in the same story, give it the same series name and key if set, `"format":"Film"` and an `order`. Supply positions on every file you want in a custom sequence. Use `optional` for extras outside the main story. On the series page choose an available order for Play and Up Next. Individual viewers can also choose audio and subtitle languages. A specific episode can override the series. Labels such as “Signs & Songs” help distinguish a partial track from full subtitles. On a device with limited subtitle support check the available tracks before watching.

### Find the next episode on desktop

Open a series in an Anime library. The main play button follows the suggested episode or film. A resume time belongs to the actual cut you were watching. Use the season selector to choose an episode, or switch to another available order. Check the gap indicator before skipping ahead. **Play from the beginning** starts the order again.

To update your watched status without playing the file, open a film or episode and use **Mark watched** or **Mark unwatched**. Look in **More** if the button is tucked away. For a single season, select it under **Seasons** and open **Season details**. For the entire series, stay on the series page. Choose **Mark episodes…**, select the new status and check the number of available episodes that would change. Confirm to include specials in that selection. Linked films remain separate. A manual mark preserves the saved playback position. Marking something unwatched also keeps its earlier plays.

### Save and share a video

To save an ordered episode list, use **More → Add season to playlist…** on a season or **More → Add series to playlist…** on the series. Check the order, episode count and any included films before adding the selection.

Use **Save** on a film or series to add it to a manual collection. Open the collection from another device to return to the same title. Each viewer still needs access to the original library. Removing a grant or disabling Anime hides those members without changing the collection on disk. The regular video index and dynamic rules still use the matching options of the original Films and Series libraries.

For a finite channel, use a saved collection as the source. A series contributes its unwatched items in the selected order, including interleaved films. Preview the lineup before accepting it. The scheduler keeps the channel position. The player opens the original library video to update its own bookmark. Losing access stops further delivery and hides affected entries. Personal channel rules based on provider IDs still require a matched film or series.

For a watch party start the video first. Every participant needs a current client, streaming access and a grant for that library. Ferrex asks each participant to open the same cut through their own account. A whole video or a verified part of a double feature has a clock the party can share. An ambiguous range cannot start a party. If the source or split points change, start again from the updated title. Each participant chooses audio and subtitles locally.

### Find the song in an episode

In Music, give the audio file a local recording key using its `track.flac.ferrex.json` file. Use `{"recording":"harbor-opening-studio"}` for example. You can use the same key on a matching music video. The example below shows an episode's song credits. Merge the `themes` field into the existing sidecar.

```json
{"themes": [{"role":"opening","recording":"harbor-opening-studio"}]}
```

Choose **Music** on the episode detail page to open the track in its own library. Press Listen there to start it. The song has its own queue and history. Roles can be `opening`, `ending`, `insert` or `theme`, with up to eight credits per title. A split episode inherits the file's credits unless it has a `themes` list of its own. Use an empty list for an episode with no theme.

Ferrex looks for one audio track among the viewer's enabled Music libraries. Add a MusicBrainz `release_track_id` to the credit to pick a specific release when the key occurs more than once. Inaccessible, unavailable and ambiguous matches stay hidden. Title spoiler protection hides song credits too.

### Use a subtitle file

In an Anime or Music library, keep the video name and add a language or label before the subtitle extension. Put the file beside the video or in a `Subs`, `Sub`, `Subtitles` or `Subtitle` folder directly below it.

```text
Beacon - 01.mkv
Beacon - 01.en.ass
Beacon - 01.en.signs.forced.ass
Subs/Beacon - 01.ja.sdh.srt
```

Open the player’s subtitle menu. Desktop, iPhone and Android can open SRT, WebVTT, ASS and SSA text tracks. Prefer UTF-8. A subtitle file must be a regular file of at most 4 MiB. A part can expose up to 24 such tracks. Symlinks, unrelated names and hidden entries are skipped. Keep each title in its own directory when working with very large folders. Reopen the video after replacing a file. For a file split into multiple episodes, time the subtitles against the complete file.

Downloads can include up to 12 MiB of valid subtitle text per video. They have the same space budget, lifetime and account as the video. Renew the copy to refresh the files. Confirm the tracks in **Downloads** before going offline. For the most reliable typography, embed required fonts and subtitles in the video before importing it. Direct playback uses the device’s subtitle renderer. For complex typography on Android, try **Use server**. The server uses attached fonts for embedded ASS. A separate ASS file uses fonts available to the server.

### Play video on Android phone and TV

Start with the original. For a device that struggles with a file, or to render styled subtitles, choose **Picture and sound** in the player. With a Linux server you can select the audio and subtitle tracks, then choose **Use server**. **Adaptive** lets the player change the picture quality as the connection changes. The fixed limits are 360p, 720p and 1080p.

This mode converts video to H.264 SDR and audio to AAC with at most two channels. FFmpeg needs a working H.264 encoder and the subtitles filter with libass for styled text. Ferrex reads embedded fonts from the selected file. Subtitles become part of the picture. Select **Off** or a different subtitle and apply again to change them. The original retains any HDR and multichannel information. Conversion needs a live connection and does not change downloads. Return to the original if the server lacks a suitable encoder or conversion is too slow.

### Split a file at confirmed boundaries

For a file containing two complete episodes, add a list of intervals to its same-stem `.ferrex.json`. Supply a unique file-local key for each interval. Keep the same key when changing labels. Start and end are in milliseconds from the beginning of the file. An episode includes its start and stops before its end.

```json
{
  "series": "Harbor",
  "season": 1,
  "episodes": [
    {"key": "a", "episode": "1", "title": "Departure", "start_ms": 0, "end_ms": 1420000},
    {"key": "b", "episode": "2", "title": "Return", "start_ms": 1420000, "end_ms": 2810000}
  ]
}
```

After scanning, each episode has its own clock. At 01:00 in the second episode the file is at 24:40. Markers in the sidecar still use file time. Only markers fully inside an episode appear there. Give an interval its own `absolute`, `order` or `episode_key` when needed. Use 2–32 ordered intervals within the probed duration, with no overlap. Confirm the whole library audience may access the complete file. A boundary is a playback instruction, and downloads include the entire file.

Remove the list and rescan to return to combined playback. Separate and combined histories stay separate. Changing a boundary invalidates the old resume point. If a sidecar fails validation, check the scan report and correct it before relying on the mapping.

### Group a story across series and films

A series owns its seasons. A franchise is another way to view episodes and films across several series in this library. In **Review**, select the files, set **Franchise**, then check and apply the preview. Set **Story position** on individual works. You can also use the `franchise` and `order` fields in an item sidecar. Leave `series` and its ID specific to that show. An unnumbered film without any ordering information appears under extras.

Open **Franchises** to play that wider story. Selecting an order for Home tells Ferrex which sequence to follow for an episode in both places. With no preference, the series wins. An episode uses the same bookmark wherever you start it. To remove an association, enter a single hyphen in the franchise field and preview the result.

### Hide spoilers

On a series in an Anime library, choose **Hide unwatched titles and images**. Until you finish an episode, your account sees its series and episode number in place of the title. This also hides the description, episode still and credits in refreshed lists, Home, search, episode details and reopened queues. Completion of a confirmed alternate cut counts. Choose **Show unwatched titles and images** to reverse the preference. Search still matches the real words. Already open screens and saved downloads may keep earlier labels.

### Autoplay and numbering

When two adjacent, whole-number episodes jump forward in a regular season, look for **Numbering gap**. Autoplay in the default story, episode, broadcast and absolute orders stops at that jump. Use Next or open the later episode to proceed. Unavailable items in an unshuffled video queue also stop automatic playback. Ferrex does not guess numbers for specials, fractional labels, cross-season jumps or alternative film orders.

### Keep alternate releases together

Set the same `episode_key` on each version of **one episode within the library**. For example, two sidecars can use `"episode_key":"crossing-013"` with `"cut":"Broadcast"` and `"cut":"Disc"`. Use a different key for every other episode, even in another series. Review exposes the same fields. Shoko and TMDB matches keep separate provider references. Neither assigns this grouping key automatically. A number or similar name alone never groups two files.

Set `"preferred_cut":true` on one copy to choose it for generated watch orders. Available releases come first, then preference and release version. Open the details to see the other cuts. Finishing any version counts for the episode. Each version keeps its own resume point. Set a matching `timeline` string only for releases verified to share the exact clock. Even then, Ferrex requires the lengths to agree within 250 milliseconds before offering to switch in place. A different edit starts at its own beginning when switching. Very large groups of more than 17 files stay visible individually so you can repair them.

### Skip themes during playback

**Skip opening**, **Skip ending** and **Skip recap** work on the current episode’s timestamps. **Auto-skip themes** starts off. Enable it on the desktop playback controls or in the mobile or TV queue for a connected Anime session. It stays with this queue and has no control over a watch party.

Automatic skips use the first normal entry into a marked opening or ending. They leave a recap, preview and post-credit scene alone. A rewind lets you watch a skipped theme. A theme that overlaps another marker, runs for less than 10 seconds or more than three minutes, or ends within two seconds of the end of the video remains a manual choice.

### Find and correct skip times

On a Linux server, open **Review** and select three to six distinct episodes of one season. Use unmarked, single-episode files between 10 and 90 minutes long. Choose **Find openings and endings**. Keep the selection and choose the same action again to check progress. One comparison can run at a time. It has three minutes to finish. If another reviewer is running one, wait and try again.

Ferrex checks for repeated audio near each end of a file, then checks for matching moving pictures. It needs agreement with two other episodes. It can miss alternate themes, unusual timing, silent credits or an opening after a long cold open. It ignores files with chapter markers or existing marker corrections. The comparison runs locally and keeps no audio or frames after use.

Check both boundaries of each proposed interval before applying it. Keep any dialogue, cold opens or scenes after the credits. If one suggestion is wrong, cancel, select the file alone and set its markers by hand. In **Replace markers**, enter the complete list in time order. Use minutes and seconds, with optional milliseconds. For example, enter `OP 0:21.500-1:51, ED 21:00-22:30, post 22:30-23:00`. You can also use `recap` and `preview`. Leave the field blank to keep the existing markers, or type `none` to hide them. Select **Preview** to check the times. Apply and undo work like other corrections.

## Correct a local match

In **Review**, select the Music or Anime library. Filter by title, filename or credit. Select files, change shared fields or edit an individual item, then preview the result. Apply the preview only if it looks right. Refresh and preview again if a scan or another edit changed an item. Undo restores the previous correction. Reset restores the scanned metadata. These actions change the Ferrex database and leave your media and sidecars alone.

## Connect Music Assistant

The read-only adapter is optional. It implements the OpenSubsonic requests for Music Assistant library browsing and streaming. Use HTTPS and omit query strings from all reverse proxy and access logs. The provider sends a credential in the URL. Never paste a stream URL into an issue.

1. Enable **Music** and **Music Assistant and OpenSubsonic**, restart, then create and scan a small Music library.
2. As an administrator, open **Connections → Keys → Make a key**. Choose **Music** with the library name. Make a different key for each library and provider. Copy the key once.
3. In the [Music Assistant Subsonic provider](https://www.music-assistant.io/music-providers/subsonic/), enter the Ferrex server address and choose API token authentication. Use the key as the token. Leave legacy authentication, podcasts, radio stations and write-back off. Start with a test collection that does not duplicate a production source.
4. Check the track count, one album, a cover, a repeated playlist entry and seeking. Revoke the key in Connections and confirm a new stream is refused. Use a fresh key for continued listening.

The key exposes playable audio, metadata, artwork, local lyrics and imported playlists in its one library. An owner can also [include an individual Public playlist](/start/music-playlists/#include-a-playlist-in-music-assistant). This allows every key for the library to read the playlist name and available audio entries in order. Smart lists reflect the owner’s current filters. Never enable this for a list whose selections should remain inside Ferrex. Personal history, filter definitions, ratings, music videos and administration stay outside the key’s scope. Disabling the bridge and restarting removes the routes. Revoke unused keys separately. Music Assistant manages synchronization and queue playback. Its [Home Assistant integration](https://www.home-assistant.io/integrations/music_assistant/) can control the configured players.


### Allow specific people to control selected rooms

This is a separate opt-in. The read-only key above lets Music Assistant fetch music. To let Ferrex issue commands in the opposite direction, create a dedicated Music Assistant token, then use **Music Assistant room access** in the server's experimental settings. Use a secret store or a protected server settings file. Keep the token out of deployment source code. See the [Music Assistant API](https://www.music-assistant.io/api/) for provider instance and queue identifiers.

Supply one JSON object, restart, and replace every sample value. Use the **identifier** of the Ferrex Music key from Connections, never its secret value. The accounts list uses Ferrex account UUIDs. Each queue maps a display name to a Music Assistant queue ID.

```json
{
  "endpoint": "https://music.example.org/api",
  "provider": "opensubsonic_instance",
  "token": "replace-with-dedicated-music-assistant-token",
  "key_id": "replace-with-ferrex-key-id",
  "accounts": ["00000000-0000-4000-8000-000000000001"],
  "queues": {"Kitchen": "replace-with-player-queue-id"},
  "volume_players": {"Kitchen": "replace-with-player-id"}
}
```

Use HTTPS, or use HTTP on a numeric loopback address on the server. Redirects are refused. A signed-in account also needs streaming access and access to that Music library. PIN sessions cannot use the room controls.

Open a recording or album and choose **Music Assistant**, then the room. **Add to room queue** keeps its current entries. **Replace queue and play** asks before discarding them. Pause, Resume, Previous, Next, ten-second skips and Stop act on the room's current queue, including items someone else added. When two rooms are configured, **Move room queue** asks before replacing the other room's queue. Music Assistant transfers the queue and handles its clock. Local playback is independent.

Omit the optional **volume_players** property to keep volume controls off. To allow volume changes, grant Music Assistant player control in addition to queue control, and map the same room label to its player or group ID. Each press requests one volume step. Confirm you have the correct destination in Music Assistant first. After a timeout, check the queue in Music Assistant before trying again. Clearing the profile and restarting disables these controls. Revoke the corresponding token in Music Assistant if it is no longer needed.

### Check a room from Home Assistant

[Home Assistant’s Music Assistant actions](https://www.home-assistant.io/integrations/music_assistant/) work through the same Music Assistant server. Use the entity created by that integration for the intended room. Home Assistant needs no Ferrex key.

1. In **Developer tools → Actions**, run `music_assistant.get_library` or `music_assistant.search` to find an imported album. Check the source, date and edition. Use the returned URI to avoid selecting a namesake.
2. Use `music_assistant.play_media` with a spare player and the selected URI. Prefer adding to the queue. Inspect the current item and queue with `music_assistant.get_queue`.
3. If Ferrex room access is enabled, pause the room from Ferrex. Resume from Home Assistant and verify both address the same queue. With a second idle player you can move it in Ferrex or use `music_assistant.transfer_queue` once in Home Assistant. Confirm the destination can be replaced before transferring.
4. Keep any older source out of this trial to avoid double imports. When switching, check the counts, repeated tracks, covers, multi-disc order, seeking and music-video exclusion before retiring the old source. Room plays with a read-only key stay outside individual Ferrex listening histories.
