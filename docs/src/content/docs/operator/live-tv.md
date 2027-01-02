---
title: Live TV and recordings
description: Connect a receiver or playlist, schedule programmes and manage recording space without changing the collection mount.
sidebar:
  order: 4
  label: Live TV
---

**Channels → Live TV** opens the programme guide. The personal channels beside it still play their own lineups. **Recordings** brings the recorder's schedule, saved programmes, problems and Trash together. The server runs the schedule even when every player is closed.

Live TV starts off disabled. The server needs FFmpeg, a source you can access from the server network and a separate writable folder. Guide data is optional for live viewing and timed recordings. You can start watching as soon as the channels appear, even while the guide is loading. Only connect sources you are entitled to use.

## Set up the server

1. Create a private folder on the recording disk. Give the Ferrex service account read and write access. Use a filesystem with hard links, file locking and atomic file creation. Keep the folder outside every scanned library, including parent folders scanned recursively.
2. In [Compose](/install/compose/), uncomment or add the recording mount under the Ferrex service. Keep the collection read-only. Recreate the container with `docker compose up -d`. On a native install, give Ferrex the absolute path and allow the service to write there. [NixOS](/install/nixos/#recording-volume) has a module option for a separate recording volume.
3. As an administrator, open **Libraries → Live TV** in the [server console](/operator/console/). You can also search the console for **DVR** and select **Live TV**. Choose **Set up storage**, enter the path **inside** the server and review the limits. Open **Buffer size and retention** for automatic cleanup and Trash settings. Choose **Review**, then **Save settings**.
4. Add a source. Check **Stream and guide options** for connection limits, guide overrides and codec conversion. Choose who can watch and who can record. Review and save each change. Choose **Apply saved settings** to review the interruption. **Apply now** closes live players and loads the new lineup. If a recording is active, finishing or ready to start within four minutes, apply after it finishes. A booking flagged as a conflict still allows changes so you can correct its settings. Saved changes also take effect at the next server start.
5. Return to **Live TV** in the console and refresh the status. Check disk space, stream use and how many channels have current or upcoming listings. For people with access to selected libraries, also grant the two new recording libraries for the source under **People**. Sign back into a player if its library list has not refreshed.

```yaml
volumes:
  - ./config:/config
  - ./media:/media:ro
  - ./recordings:/recordings
```

The server creates `.ferrex-dvr-v1` under the recording folder and checks its owner marker at startup. Keep the mount point and the server's identity stable. Back up this entire folder, including hidden files and hard links, alongside the [database and server folder](/operator/backups/). A database backup alone does not include video. Files added to a permanent library continue to live on this disk.

## Connect a source

| Source | What to enter |
| --- | --- |
| M3U or M3U8 | Use an HTTP or HTTPS playlist URL and, if needed, an XMLTV guide URL. Ferrex also understands the first guide listed in `x-tvg-url` or `url-tvg`. An HLS media or master playlist represents one channel. |
| Dispatcharr | Copy the M3U export URL and XMLTV URL from the desired profile. Use addresses reachable **from the Ferrex server**. You can also use an emulated HDHomeRun endpoint. Keep upstream provider selection and failover in Dispatcharr. |
| HDHomeRun | Enter the device or emulator base URL, such as `http://192.0.2.10/`. Ferrex reads `discover.json` and `lineup.json`. A receiver's lineup alone may have no schedule. Add a matching XMLTV guide. Ferrex uses the tuner's advertised count or falls back to one. A configured limit can lower it. |
| Xtream Codes | Connect the provider once under [Sources](/operator/sources/), then choose that account in **Live TV** and apply the settings. It supplies the lineup, guide and shared connection limit. You can override the guide with XMLTV. |

With Xtream, Ferrex first tries the account’s XMLTV export. When the panel has no usable export, Ferrex requests individual station listings as you browse. Give the guide a moment to fill in. Search covers the programme details already received. Channels with recording rules refresh even with every player closed. Supplying an explicit guide overrides this behaviour.

For live TV alone, leave the provider’s on-demand titles out of your libraries. If you use both, a movie can occupy a connection that a recording will need. Removing an account from Live TV leaves its on-demand use alone. For the guide, live viewing and capture, the viewer needs permission in both [Who may watch](/operator/sources/#decide-who-may-watch) and **Live TV**. Narrowing the provider’s audience interrupts its active streams. Viewers who still have access can reconnect. For saved programmes, choose the audience under **Live TV** and check the recording library grants.

Use a server-side file for a local playlist or guide. The console accepts network addresses only for these inputs. Playlist streams need HTTP or HTTPS addresses. In a local HLS file, use absolute network URLs for variants and segments and allow their origins. A playlist cannot grant access to another server file. An announced guide, redirected URL, playlist entry, HLS variant or segment on another origin requires approval in **Additional stream origins**. Enter comma-separated origins including scheme and non-default port. The configured playlist and guide origins are already allowed, as is the tuner's stream port 5004. Only authorize servers you trust. Use a network policy to limit what those servers can reach.

Ferrex keeps addresses on the server. An address can contain a private token. Restrict access to the configuration and its backups, avoid logging query strings at a proxy and use TLS across untrusted networks. The console leaves saved addresses blank when you edit a source. Enter an address to replace it.

### Stop a source

To stop using a tuner or provider and keep watching saved programmes, edit the source and turn on **Recordings only**. Save and apply the change. Ferrex stops connecting to that source, including for guide updates. Recordings stay visible to their existing audience. Retention and Trash deadlines still apply. Rules stay saved, but airings during the pause are missed. Turn the setting off to resume. In `live-tv.toml`, use `recordings_only = true` in that source's section.

**Remove** also closes access to the source's recording libraries. Keep a private copy of its configuration first. Once applied, automatic cleanup and Trash deadlines pause for that source. Its files still use space and count toward the quota. To restore access, put the source back in `live-tv.toml` with its original `id` and the intended audience. Apply the settings. Items already in Trash get a full recovery period. A new playlist or tuner added through the console gets a new ID.

These changes leave editions already filed into other libraries in place.

### Channel numbers and guide matches

Ferrex matches XMLTV identifiers first and uses an unambiguous name as a fallback. Under **Correct a channel**, type part of a station name or number and choose **Find channel**. Select a result to correct just that station. The lookup uses the running lineup and shows whether guide information is available. You can also enter the playlist's `tvg-id`, the tuner's channel number or the Xtream stream number as the channel key. For a playlist missing `tvg-id`, use the channel number or the normalized name. Set the XMLTV channel ID to override a match. A correction can also change a display name, number, sort position or visibility for everyone. Removing the correction restores the source values.

Individual viewers can choose favourites, hide channels and pin stations in their own order. **Move to top** puts a station ahead of the other pins on every device. **Reset order** returns the station to its place in the source lineup. **Show hidden** lets you undo a personal hide. A hidden channel is a display preference. Use source and library permissions to restrict access.

### File example

The console writes `live-tv.toml` in the [server folder](/operator/server-folder/), usually `/config` in a container or `/var/lib/ferrex` on NixOS. You can maintain the file directly. Use absolute server paths. Refresh the console and apply your changes, or restart Ferrex. To move a recording volume, stop Ferrex, copy the entire volume with its hidden marker and hard links, then mount it at the original server path before restarting. Replace the example addresses and account IDs before enabling the example.

```toml
[storage]
directory = "/recordings"
quota_gib = 100
reserve_mib = 2048
buffer_minutes = 60
buffer_mib = 4096
trash_hours = 48

[[sources]]
id = "local"
name = "Local stations"
kind = "m3u"
location = "/config/local.m3u"
guide = "/config/listings.xml.gz"
origins = ["https://stream.example.org"]
users = ["9cb78eba-9f86-4023-9f07-e160fa800923"]
recorders = ["9cb78eba-9f86-4023-9f07-e160fa800923"]
streams = 2
share = true
refresh_minutes = 360
mode = "compatible"

[sources.channels."station.example"]
guide_id = "station.news"
number = "7.2"
order = 10

[[sources]]
id = "antenna"
name = "Antenna"
kind = "hdhomerun"
location = "http://192.0.2.10/"
guide = "/config/antenna.xml"
all_users = true
recorders = []
```

- Keep `id` stable when changing a URL. It identifies the source's recording libraries, rules and channels. Use letters, digits, dots, hyphens or underscores. For `kind = "xtream"`, use the shared account UUID as `id` and omit `location` and `streams`.
- Specify `users` or `all_users = true`. Omitting `recorders` lets admitted viewers record. An empty list makes a source view-only. An account also needs streaming permission and access to both recording libraries. A restricted PIN session can browse and watch. Use a full session for changes.
- By default only recorders with the library update permission can use **Add to Library**. To let other recorders file into specific libraries, select them in the source editor or set `file_into` to a list of library UUIDs. This applies to individual recordings and rules. It never grants permission to watch the library.
- `share = true` lets viewers and recordings on the same channel use one stream. Disable it if the source requires separate connections. A playlist defaults to one stream. Each active tune has its own rolling buffer, bounded by time and bytes.
- Add `keep_days` or `keep_latest` under `[storage]` to set optional age or per-rule limits on unprotected recordings. If a rule has its own limit, the shorter limit applies. Neither limit is enabled initially.

### Choose codecs and tracks

With `mode = "copy"`, Ferrex keeps the source codecs. It serves clear HLS transport segments directly from the buffer and uses FFmpeg to repackage other inputs. Embedded audio and compatible subtitles travel with the video.

- For HLS with separate audio playlists, Ferrex reads up to two tracks from the selected variant's group, starting with its default. Allow the audio origin too if it is different.
- With transport-stream HLS, Ferrex follows up to two WebVTT subtitle languages in the selected group. It matches cues to the video clock and saves plain text with the recording. Fonts and styling can differ between players. Embedded DVB subtitles depend on decoder support. Check the recording details for a warning if an incompatible subtitle format had to be left out.

Use `mode = "compatible"` for H.264 video and AAC audio on a client that cannot decode the broadcast. This requires an FFmpeg build with libx264 and enough CPU to convert every active channel in real time. The mode applies to recordings too.

## Watch and record

**Channels** shows **Live TV** and **Recordings** to viewers with access to a live source, even while the first listings load. If a viewer only has access to saved broadcasts, they see **Recordings** alone. Everyone else sees their usual channels. After a change to access, reopen **Channels**. Administrators can always find setup under **Libraries → Live TV**.

Open **Channels → Live TV**. Wide screens put stations on the same time scale. On TV, press Up or Down to change stations while keeping your place in time. Press Right past the last time slot to see the next two hours on the same station. A phone in portrait shows what’s on now and next. Choose the station for the full list, including short programmes grouped together on the time scale.

Where the guide shows **Set timer** in a gap, select it to start a timer there. The timer defaults to one hour or less if another listing starts sooner. For shorter gaps, open the station and choose **Set a timer**. If the guide omits an end time, Ferrex uses the next listing and marks the end as estimated. To record for a different length, use a timer.

Search from **Now** to see up to 32 matches per station over the next seven days. Select a date or time to narrow the results. Open a future listing to schedule it. Opening a listing leaves the tuner free. **Watch live** starts playback. The previous and next channel controls follow the filtered lineup across guide pages.

The time behind live tells you how much newer video is available. Where guide data is available, the programme title follows your playback position as you rewind. **Jump to live** takes you to the newest playable part. The buffer starts when the server tunes the channel. You can rewind as far as the oldest part still in the buffer. A long pause can outlast that window.

If the connection drops while you confirm a live recording, check **Recordings**. Retrying the same request from the player reuses the booking if it reached the server. When the programme changes, check the new title before recording.

### Choose a recording

| You want to capture | How to schedule it |
| --- | --- |
| What's on right now | Choose **Record now** on the station or confirm the recording from the live player. Capture starts at the live edge, even if you rewound the player. If the listing changes before you confirm, check the current programme and try again. |
| One programme | Open it in the guide and choose **Record programme**. If it’s already on and the server has been buffering that station, Ferrex can include the beginning. |
| A series | Choose **Record series**. Ferrex follows the title on this station over the next two weeks and updates the schedule as new listings arrive. Select **New episodes only** to skip both marked repeats and airings without a reliable new marker. |
| A time slot, even on a station without listings | Choose **Set a timer**. Give it a name, start time and duration. To repeat, select the days of the week. The timer keeps the same local time in its original time zone. |

When the clocks go back, a local time can occur twice. Ferrex shows the UTC offset beside that time. For example, in London the first 01:30 is **01:30 +01:00** and the second is **01:30 +00:00**. The timer offers both starts. A weekly timer uses the chosen start on its first day and records once per selected day.

Before saving, check the station, time and recording summary. **More options** lets you change padding, priority, retention and the destination. If a new booking conflicts with another, choose **Review** to see the affected recording. Compare the overlapping times in **Recordings → Needs attention**.

If two of your bookings need the same tuner, open the programme you want. Under **Would skip**, choose **Record … instead** or **Compare airings** for long or matching titles. Check both titles and times before you confirm. This leaves both rules intact. Ferrex checks the schedule again before skipping anything. You can’t skip a protected airing or interrupt a capture this way.

A one-time timer creates a single video. A repeating timer groups its recordings as episodes under the timer's name. For a weekday bulletin, for example, select Monday through Friday and set **Keep latest** to 3. Give different timers distinct names.

Ferrex uses episode information to avoid scheduling duplicates when possible. Turn on **Allow repeats** if you want another edition. Start and end padding use tuner time. Check **Recordings** for conflicts before closing the player.

In **Rules**, select **Edit rule** to change which episodes to record. Ferrex keeps explicit skips and recordings already underway. Age and count changes also apply to earlier unprotected recordings from that rule. Protected and permanently filed recordings are exempt. Automatic cleanup waits while someone is playing the selected recording.

### Start watching during capture

Open the station or go to **Recordings → Watch**. Choose **Watch from beginning** once the first part of the recording is ready. This plays the capture without using another tuner or provider connection. The station shows the active recording even when you’re browsing a different day.

Live and growing playback use one screen per account. Opening another live player replaces the previous one. Closing the player leaves scheduled captures running.

If Ferrex needs a tuner, it reuses a compatible channel first. A scheduled recording can take over a tuner used only for live viewing. The player warns you shortly before a scheduled change and can finish playing its buffer. Existing recordings and on-demand sessions keep their connections.

If you stop partway through, Ferrex saves the last playback position the player reported. Once the file is ready, the usual **Continue Watching** rules apply. A short preview may be too brief to appear there. A newer viewing or a cleared position on another device takes precedence over the older player.

### Find a finished recording

**Recordings → Watch** puts active recordings first and groups completed episodes by series. A progress bar shows how far you got on your account. Resume an unfinished episode, open the episode list to choose another, or start over. You can filter by type when several kinds of broadcasts are available.

Use **Schedule** for active and upcoming bookings and **All activity** for individual captures. Each capture is a separate film or episode with its own history. Use the usual library player to resume on another device or synchronize playback across screens. Numbered episodes can advance to the next available episode in the series. To keep a series together in one permanent library, choose the destination on its rule.

Guide categories appear in library genre filters and collection rules. A film’s title shows when it was recorded in UTC. Ferrex uses a complete guide date for the film’s release date and leaves it blank if the guide only supplies a year.

Your schedule, active recordings, rules and Trash are private. Once a recording finishes, people with access to its recording library see it in **Recordings** with a **Shared** label. Each person has their own watch history. Only the person who scheduled the recording can protect, file or delete it. After filing, other viewers can find the edition in its new library if they have access.

## Decide what to keep

| Action | What happens |
| --- | --- |
| **Protect** | Keep the recording in the managed library. Automatic cleanup skips it. It still counts toward the quota, and you can delete it yourself. |
| **Add to Library** | File the same edition permanently in a compatible film or TV library. The file stays on the recording disk and keeps its identity and playback history. The DVR stops counting it toward its quota and cannot delete it. You can select the destination on a rule too. |
| **Delete** | Move the recording to Trash for the recovery period. **Restore** returns it protected. The space is released after expiry. |

Ferrex checks access before filing. It only offers compatible libraries whose current audience fits within the recording's audience. If the destination becomes ineligible or library grants are being edited, the new file stays protected in Recordings. Once access is settled, use **Add to Library** again. After filing, the destination library governs local access. Check its grants when changing who can see it. A recording stays off shares with other servers, even when the destination library itself is shared.

Ferrex checks the disk owner and file identity before reclaiming space. A replaced file or a recording already marked permanent survives cleanup even if the database is older.

## Diagnose problems

| Symptom | What to check |
| --- | --- |
| The guide is empty | Check the source status in the console, viewer grants, address and allowed origins. Test from the server network. A tuner may need a channel scan in its own setup. |
| A station has no programmes | Check its XMLTV ID, time offset, guide date range and next refresh. A failed refresh can leave the last usable listings on screen. Use a timer while fixing the guide. |
| A scheduled recording shows a conflict | Compare the padded intervals. Change priorities, shorten the padding, cancel a booking or choose a later showing. **Search guide for this title** checks the next week across visible channels, including stations outside your favourites. Check the episode. If you keep the first booking or a partial copy, use **Allow repeats** on the next one. A forecast cannot reserve a physical tuner against a different application. |
| Tuning fails | Check whether another station, recording or provider connection uses the last slot. For a codec problem, enable conversion and check FFmpeg. An interrupted feed retries while the tune remains open. |
| Add to Library has no choices | Check that you can add recordings to the destination under Live TV. Choose a film library for one-off videos or a TV library for episodes. Everyone who can watch the destination, including accounts set to access all libraries, must already have access to the recording library. |
| A recording is partial or failed | Open the recording for its reason. Ferrex tries to resume a still-open recording after restart. Playback cannot replace a gap in reception. Retry a recoverable capture or choose another showing. |
| Space is low | Check both the quota and free disk space. When the recorder has recent samples for a station, it uses that station’s data rate to warn about space for the next day. Estimates never cancel a recording. Budget for the active buffers and a temporary output as large as the recording while Ferrex finishes it. Increase space or adjust limits. Automatic cleanup starts when the quota has 2% left or 256 MiB left, whichever is smaller, or when free space is within 16 MiB of the disk reserve. It moves the oldest eligible items to Trash. They still use space until the recovery period ends. Protected and permanent media remain in place. |
| Storage is offline | Restore the original mount, permissions and hidden owner marker. Keep only one recorder on that volume. Never point the recorder at another server's managed folder. |

Ferrex accepts unencrypted streams. Provider catch-up, commercial removal and DRM playback are outside the recorder. Do not publish a private stream URL, screen ticket or provider playlist to other people.
