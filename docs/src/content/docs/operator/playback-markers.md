---
title: Manage playback markers
description: Inspect chapter coverage, schedule local analysis and correct the opening, credits or last scene for one file.
sidebar:
  label: Playback markers
---

Open **Playback markers** under **Manage** in the web or desktop console.
Choose a Films or Series library you can edit. Each entry represents one
playable file. A different release can have different chapter times.
Anime's split episodes keep their existing marker controls.

## Follow a scan

The panel at the top of **Library overview** updates automatically.
The bar shows how many files in one request have finished, including
failed attempts that exhausted all four tries. The numbers below separate
successes and failures. Files cancelled or replaced by a later request
are listed separately and leave the total. A file or season rescan can run
ahead of the library scan while its progress bar stays visible. The bar is
omitted when the remaining scope has no files. For work carried over from an earlier server, the total starts at
the files still outstanding when the server was upgraded.

The queue counts cover the whole library. A file can be waiting, running,
waiting for indexing, due for a retry or failed. A running file shows
the step and time spent on it. Select a file to inspect its current attempt.
**Library coverage** counts the latest usable results across all files.
A successful chapter check may find no named chapters or skip points.

| State | What to do |
| --- | --- |
| Scans paused | Choose **Resume scans**. The queue is saved, including chapter checks and manual analysis. You do not need to submit it again. |
| Outside scan hours | Check the next opening in UTC. To allow work all day, set both hours to the same value and save the library settings. |
| Waiting for playback, conversion or a hardware test | Scans resume automatically. Recent playback can take up to two minutes to clear. |
| Working on another library | The server shares one worker across libraries. Leave the page at any time. |
| Waiting for indexing | Check the library scan and the file’s catalog match. A file spanning several episodes may lack a unique timing reference. |
| Waiting to retry | Check the error and the next eligible retry time. A pause or a closed window still applies. |
| Scans need attention | Choose **Show failed** and open a file for the reason. After correcting the problem, use **Retry failed** to retry only failed files. |
| Scan status out of date | The console lost contact. It retries automatically. Use **Refresh** for a new snapshot. |
| Scan worker unavailable | The console reached Ferrex but the worker has stopped reporting. Check the server logs. |

**Pause scans** stops new work in the selected library and lets the worker
give up an active claim. Published results remain available. **Cancel
library scans** removes outstanding work instead. Starting another scan
for the same files replaces their pending work.

## Start with chapters

New files supply chapter names and times during background inspection.
For a library that was already present, use **Check library chapters**.
For one missing file, choose **Check chapters** on the file. This checks
chapter names and sidecars. **Analyze file** also examines sound and
pictures. Use **Library overview** to return to the whole queue.

Names such as *End Credits*, *Closing Credits*, *After Credits Scene* and
*Mid-Credits Scene* have distinct meanings. In an episode, a plausibly
sized *OP* or *ED* can identify a theme. A film chapter named *Ending*
alone is too ambiguous.

## Check a film with extra scenes

Choose a file. Read the inherited markers and any suggestions, then add,
split or adjust the draft intervals. The editor accepts times such as
`1:25` and `1:02:03.450`. Check the sound as well as the picture at both
ends. A voice can begin over black.

Use the boundary controls to inspect up to two seconds on either side.
The stills carry times from the video. Choosing a still sets that boundary
to its time. Sound is available when Ferrex can align the audio and the
host can play it. You need permission both to stream the file and to
edit the library. These short previews leave watch history untouched.

For a film lasting exactly two hours you might enter this list.

| Kind | Start | End |
| --- | --- | --- |
| Credits | 1:50:00 | 1:55:00 |
| Extra scene | 1:55:00 | 1:55:30 |
| Credits | 1:55:30 | 1:59:25 |
| Extra scene | 1:59:25 | 1:59:45 |
| Credits | 1:59:45 | 2:00:00 |

**Preview** shows the proposed jump targets and finish decision. Check
that each jump lands before the nearest scene. Leave unknown material
outside a skip or mark it protected. You can add a scene without knowing
where the credits start.

Leave **Finish at** blank to use the automatic rule. Set it explicitly
only after checking everything that follows. An earlier finish needs
continuous credits, an ending or a labelled preview through the end of
the file. A finish cannot cut off an extra scene.

**Save for this file** replaces the full inherited list. An empty saved
list hides inherited markers. Undo restores the previous edit. Reset goes
back to inherited markers. If the file changes, review its new timings
before saving. Ferrex keeps a previous cut's corrections separate from
the replacement.

## Check a reported jump

Files with timing reports appear first. Check the start and landing
of the reported interval. Identical reports are grouped together.
A missed-scene report on an automatically placed opening puts that
placement on hold for new cue requests on this file. Other episodes
keep their own timings.

Save corrected markers or dismiss the reports after confirming that the
current jumps are safe. Reset and Undo also clear reports. Dismissing
reports keeps the current edit and any approved example. If another
report arrives while you work, refresh and check it before saving.

## Supply your own markers

If you keep local metadata next to a video, Ferrex understands a
`markers` array in a file such as `Concert.ferrex.json` beside
`Concert.mkv`. Use ordered, nonoverlapping intervals in milliseconds.
Use `Concert.mkv.ferrex.json` to name the exact file. This takes
precedence over `Concert.ferrex.json` and works when you keep two cuts
with the same name and different extensions. Use the exact filename in
large folders too. Ferrex checks up to 8,192 entries before declining
an ambiguous short name.

The console's saved list takes precedence. Run **Check chapters** to read
a changed sidecar. Replacing a file can leave old times in a sidecar.
Ferrex holds those times for review if they match the previous cut.
Update the ranges, or check and save them for this file in **Playback markers**.

```json
{
  "markers": [
    { "kind": "opening", "start_ms": 45000, "end_ms": 135000 },
    { "kind": "ending", "start_ms": 1320000, "end_ms": 1410000 },
    { "kind": "post_credits", "start_ms": 1410000, "end_ms": 1430000 }
  ]
}
```

The other supported sidecar kinds are `recap` and `preview`. A preview
means a teaser for what comes next. It stays protected from skipping.
To hide inherited marks, supply an empty array. Omitting `markers` lets
the server use the file's named chapters.

## Analyze locally

Local analysis and the picture and sound previews at a boundary require
a Linux server. You can also enter timings directly or supply a sidecar.

**Analyze file** and **Analyze library** run additional local analysis.
For recurring openings, start with one season. Select an eligible
episode and choose **Analyze season**. Check the number of files and
estimated reads before confirming. The estimate includes other editions
in that season, even if a search hid them. **Cancel season scans** leaves
existing results in place. If the episode moved to another season,
refresh the list and check the new selection.

Analysis can be paused, cancelled or restricted to a daily window in UTC.
Equal start and end hours permit work at any time. Playback and conversion
take priority.

By default additional analysis of new files is off. Enabling it asks
Ferrex to look for repeated sound and pictures within a season and for
credit imagery, changes of scene and possible returns to the story near
the end of a single file. The server keeps bounded local measurements.
The cache limit controls disposable episode features. Reducing it can
require a later scan to read the files again. A zero limit disables
feature retention.

A saved or sidecar list covers the whole cut. For a standalone film
with that list, Ferrex skips automatic analysis. You can still request
it explicitly. Episodes can still contribute to a shared theme.

If the opening or ending scan fails, Ferrex can keep useful findings
from the other end while the job retries. Automatic retries become
eligible after one, four and nine minutes. After four failed attempts,
the file stays in **Show failed** until you retry, replace or cancel the
job. A failed probe and a readable file with no chapters are different
results.

Inspect suggested scenes and credits before saving them. An uncertain
region is a reason to keep playing. A possible return to the story after
detected credits can give viewers who enable hints a message without a
timestamp. Machine suggestions alone cannot establish an earlier finish.

To reuse an opening, save its verified interval on an analyzed episode
and approve it as an example. Each other episode still needs its own
match. The library must separately allow using reviewed themes for
prompts. Resetting the source edit withdraws that approval.

Library settings let you turn off navigation and completion separately.
Existing viewings retain the finish decision they started with.

## When a file has no reliable ending

The server uses `FERREX_WATCH_COMPLETION_THRESHOLD` for ordinary progress.
The default is `0.95`. Raising it to `0.98` keeps a two-hour film pending
at 1:55:12 (96%) and finishes it at 1:57:36 (98%). This also applies to
films whose credits started much earlier. Editing an individual file
avoids changing the policy for other titles.

Resume normally requires 30 seconds of progress, 2% watched and at
least 60 seconds remaining. The server variables are
`FERREX_WATCH_RESUME_MIN_POSITION_SECONDS`,
`FERREX_WATCH_RESUME_MIN_PROGRESS_RATIO` and
`FERREX_WATCH_RESUME_MIN_REMAINING_SECONDS`. A pending bookmark for a
verified late scene can still be used inside the last minute.
