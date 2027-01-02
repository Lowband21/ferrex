---
title: Add a library and fix matches
description: Organize films and episodes, add folders, run a scan and review unmatched or misidentified files.
sidebar:
  order: 4
  label: Libraries and matching
---

Open the [console](/operator/console/) with an account that can manage libraries. For online film and series matches, go to **Metadata** and add your [TMDB API key](https://www.themoviedb.org/settings/api) for titles, artwork and cast. If the key is rejected, correct it before trying the scan again.

Choosing a portrait searches the library’s credits. When a viewer opens [About](/start/connections/#read-about-someone), a server with a TMDB key can ask for missing details using the person’s TMDB ID and the configured language. The lookup sends no account name, viewing history or list of films. The library credits remain available if TMDB is offline.

For an audio collection or anime, see [Music and Anime libraries](/operator/music-and-anime/). Both are optional. Music can include videos, and Anime accepts films and episodes together. You can also keep an existing film or series library and turn on anime matching there. A [local-only match](/operator/music-and-anime/#approve-a-local-title) needs approval in **Review** before it becomes available.

## Organize your folders

For ordinary Films and Series libraries, keep films and series in separate folders. Names that include the year help distinguish remakes. For episodes, include the season and episode number in the filename.

```text
/media/
  Films/
    Dune (2021)/
      Dune (2021).mkv
  Series/
    Dark (2017)/
      Season 1/
        Dark S01E01.mkv
        Dark S01E02.mkv
```

In Docker, use the path **inside the container**. A mount of `/srv/video:/media:ro` makes `/srv/video/Films` available as `/media/Films`. The server needs permission to read the files and traverse their parent directories. It skips hidden folders and system folders such as NAS recycle bins.

### Add trailers

Put a trailer beside its film or series with `trailer` or `teaser` in its name, or into a `Trailers` folder there. The desktop player offers it on the page of the title.

```text
Dune (2021)/
  Dune (2021).mkv
  Dune (2021) Official Trailer.mkv
  Trailers/
    Sandworms.mkv
```

If a folder has several films, begin the name of a trailer with the title and year of its film. The same works in one `Trailers` folder for the whole library. For a series, a name such as `Dark Season 2 Trailer.mkv` or the season's folder tells which season it is about.

If a name is not clear, Ferrex looks at the length. A trailer takes ten minutes at most and less than half as long as its film. If Ferrex takes a film for a trailer, leave the word out of the filename.

## Add and scan

1. Choose **Libraries → Add a library**. Select **Films** or **Series** and give the library a name. The type is fixed when you save.
2. Choose **Add a folder**, navigate to the folder for that type and choose **Take this folder**. Add more folders of the same type if needed.
3. Leave **Keep it up to date** enabled and choose **Save**. Follow the scan under **Libraries**. When titles appear, check a movie or episode in a [player](/start/).

**Notice new files at once** listens for local changes. In automatic mode, Ferrex checks recognized network shares every 30 seconds by default. Mount shares before starting Ferrex. Restart a container if it missed the mount. If a mount misses changes, try [timer mode](/operator/configuration/#scanning).

Keep **Scan regularly** enabled to catch missed files and removals. If you turn it off when creating the library, you can defer the first scan and start it manually.

**Pause** keeps a scan's place across restarts and defers removals until the scan finishes. **Stop** ends the scan and keeps what it already found. Changing the folders restarts a running or paused scan with the new ones. Check **Last scans** for problems before starting another one.

## Leave files out

An empty `.ignore` skips a folder. To skip only matching files, put one pattern per line in it. Ferrex also reads `.plexignore`. Use **All settings → Skip folders** for exclusions that apply to every library.

A deleted or newly excluded title can remain visible for a while. Ferrex waits for the scan to finish, then checks again after a [grace period](/operator/settings/#scanningmissingkeep) of 15 minutes by default. If you undo the rule in time, the entry stays. **Log** names each file that leaves, or the first 50 if many leave at once.

## Move or remove a folder

Select the library and choose **Change**. Use the **×** beside a folder to leave it out. Its titles disappear after the same grace period and come back as they were if you add it again. The files stay on disk.

Titles stay longer while another folder of the library is empty or cannot be read, because its disk may be off. **Overview** names that folder.

The two moves below describe provider-matched Films and Series. For **local** anime titles, the approval belongs to that library and source. Moving to another disk or library can require a new decision and a separate watch history. **Music** can [recognize a verified recording](/operator/music-and-anime/#edit-tags-without-losing-listening-history) within a library. Before moving Music or Anime, [back up the database and server folder](/operator/backups/). Check playlists, **Review** and playback on the new path before retiring the original.

- **To another disk:** Mount it and copy the files first. Leave the old folder out and add the new one before choosing **Save**. Titles remain available and keep their history and matches.
- **To another library of the same type:** Leave the folder out and save. Then add it to the other library. Its titles bring along their watch history, places in collections and your decisions.

A library needs at least one folder, unless [a source is connected](/operator/sources/#keep-them-apart-from-your-own). To join two libraries with one folder each, start with the one you no longer need and replace its folder with any other that contains a file. Add the original folder to the library you keep. Delete the other library when that scan has finished. Deleting it earlier loses your decisions about its titles and their places in collections.

## Correct an opening or the end of a film

To add an intro, set a finish point or mark a scene after the credits,
open [Playback markers](/operator/playback-markers/) in the console. You can
check chapters on an existing library without matching its titles again.

## How Ferrex chooses a title

A match you confirmed in Ferrex comes first. Next, the scanner checks title IDs from a [connected program](/operator/connections/#programs-that-bring-films-and-series), then IDs in filenames, NFO files or `.plexmatch`. It can also match by name.

When a program and a file point to different titles, compare the sources in **Review**. Ferrex flags the conflict and keeps an existing library match until you change it.

## Correct a match

Open **Review**. Choose **Not matched** or **Could be wrong**, then select a file. Compare the filename and file details with the proposed titles.

- Choose a candidate and check what will change before selecting **Use**. If necessary, search by name or paste a TMDB, IMDb or TVDB link or number. Watch history follows a corrected match.
- Use **Keep as trailer** for a short file whose name does not say that it is one. It moves to the page of its film.
- Use **Ignore** for a file you want to leave out. To undo a choice, open **Decided** and choose **Take back**.
- Select several files to decide about them together. Check the affected titles before confirming.

Decisions survive later scans. Ferrex also records them in [`matches.json`](/operator/server-folder/#the-servers-folder).

## A title is missing

Check the mount and the server account's permissions first, especially if a disk or network share was offline. In **Review**, check **Cannot be read** for empty or damaged files and **Details missing** for missing artwork or metadata. After correcting the cause, scan again.

Ferrex skips symbolic links during scans. If **Cannot be read** lists a folder with links to videos or other folders, add or mount the actual media folder where the server can read it.

**Start over** rebuilds the library and interrupts playback from it. **Delete** removes the library. Both leave the original files on disk. For a missing share, restore the mount first.
