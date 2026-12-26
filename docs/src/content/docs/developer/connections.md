---
title: Media connections API
description: Explore local titles, compare two choices and trace credited people under the current content grant.
sidebar:
  order: 10
  label: Media connections
---

[Connections](/start/connections/) reads the server's existing catalog.
It runs independently of playback, model settings and
[collection drafts](/developer/semantic-discovery/). Use the ordinary
[authenticated v1 client](/reference/api/#start-a-session). The Rust contract lives in
`ferrex_api_types::api::types::connections`.

## Read a page

Send JSON to `POST /api/v1/discovery/connections`. Both ordinary sessions
and PIN viewing sessions can read. The smallest request opens a local title.

```json
{
  "source": { "work": { "Movie": "00000000-0000-4000-8000-000000000001" } }
}
```

A work uses an existing Ferrex media ID with the variant `Movie`, `Series`
or `Episode`. Use the parent series for a season. For a collection, set
`source` to `{"collection":"<collection UUID>"}`. People use numeric
provider IDs from the eligible work credits. Names are for display and search.

This example requests other work together for a cast member and a director.
The example identities are placeholders.

```json
{
  "source": { "person": 41 },
  "other": { "person": 73 },
  "filters": { "first_role": "Cast", "second_role": "Director" },
  "omit": [{ "work": { "Movie": "00000000-0000-4000-8000-000000000001" } }]
}
```

Set `view` to `trace` for a shortest credit path. An aggregate series
credit can be an endpoint. Only individual episodes or films connect two
people. To compare two starting titles, use a work for each endpoint and
keep the default `explore` view. Suggestion filters such as `max_minutes`
and `hide_watched` leave factual matches intact.

```json
{
  "source": { "work": { "Movie": "00000000-0000-4000-8000-000000000001" } },
  "other":  { "work": { "Movie": "00000000-0000-4000-8000-000000000002" } },
  "filters": { "max_minutes": 120, "hide_watched": true }
}
```

## Follow a result

1. Attach `expected` from the current content grant to each read. It has
   `account_id`, `server_id`, `policy_revision` and `corpus_revision`. The
   server compares this optional assertion to the authenticated session.
2. Decode `data` from a successful envelope. Match its `authority` to the
   same grant and verify the originating session and frame still exist.
   Discard every stale page. Check library access again before opening
   an item through its `open` identity.
3. Render `actions` on the page, groups and cards. Each is a label and a
   complete next `request`. Pass that request back to the read endpoint
   with the current grant. For a page with a `search_hint`, set `text` and
   reset `page` to zero. Leave filters, roles and exclusions intact.
4. Store previous requests only while the corresponding navigation frame
   and grant remain valid. Resolve Back with another read. Titles and
   matches can change after a scan.

The `credits` and `path` groups use observed credits. A `credits` group
can also recommend a title because it shares a known person or team.
Treat inferred themes as suggestions, even if a card also shares a
verified credit.
`coverage` counts available works with recorded credits. A positive count
doesn't establish a complete cast. A successful empty page includes a
notice. A search that hits its limit says so explicitly.

## Why titles appear together

Ferrex indexes credits in both directions and keeps a list of matching
titles for each subject. A title can belong to several groups. Candidate
groups come from the starting title or collection, within the libraries the
viewer can open. A scan can therefore change both the members and the most
useful way to describe a group.

For example, suppose an editor has eight films in a 100-title library
and a director has ten. If their credits occurred independently, about
0.8 films would carry both names. Four shared films would make this pair
a candidate for a recurring team. The same four films in a single known
franchise wouldn't be enough.

- A recurring group needs at least three titles, at least two distinct franchise
  groups or standalone works and a frequency at least 25% above the
  independent estimate. The server smooths the score to temper small
  samples. A pair of jobs held by one person doesn't qualify.
- For a collection, a pattern must occur more often inside the collection
  than outside after smoothing. The server requires at least two examples
  inside and a qualifying addition outside.
- For two picks, a candidate needs support from each. Ferrex ranks by
  the weaker connection first. It displays a shared reason separately.
  Watched and runtime controls apply to potential additions.
- A general keyword such as *investigation* needs another distinct
  keyword on the same side. The same rule applies to a keyword on at
  least five titles and more than a quarter of the available films and
  series. A credit on the opposite side cannot fill this gap. Ferrex
  can return both keywords as one selectable reason. The viewer can
  follow that pair even when it hasn’t qualified as a recurring group.
- An exact keyword can generate a theme of the same name. When the
  theme covers every occurrence of the keyword, it supplies one
  contribution to the score. Existing interests in either still resolve.
- During a credit trace, the search traverses only recorded links. It
  counts one edge for each step from a work to a person or back. Tied
  shortest paths may have different intermediaries. A viewer can ask for
  a new search that excludes a step. Use the ordered path cards as evidence.
  The summary can shorten long titles. Each work shows the adjacent people
  and their jobs. A person can have a different job on each side.

## Save a reason

When a viewer with full access explicitly chooses Follow or Unfollow,
send the group's `interest` object unchanged to
`POST /api/v1/discovery/interests`. It includes an opaque `topic`, a
`follow` boolean and the required `expected` grant. A successful write
echoes the object in `data`. Refresh the page after a write. If the reply
is lost, read the current state before offering another change.

The server keeps at most 64 interests per account. It resolves their
members on each read. When the last title disappears, an opaque removal
action lets the account discard the saved entry without exposing an
inaccessible name. A follow never changes a collection.

## Bounds and recovery

- Paths allow up to 12 credit edges and 600,000 edge visits. Requests
  allow 8 exclusions and 96 search characters. A paged group shows up
  to 16 results at a time.
- The server limits each eligible index to 150,000 source works including
  episodes and 3 million source credits. It reads up to 40 collection pages.
  Requests beyond these limits fail without returning a partial graph.
- A missing or inaccessible endpoint can return 404. Refresh access or
  reopen the starting title after 409. A busy server can return 429.
  If the server lacks the routes, leave ordinary details available.
