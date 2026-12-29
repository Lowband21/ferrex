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

## Display the link between titles

Use the ordered blocks on the response. Each block has a `scope` string and
a list of `facts`. Keep each fact’s `label` next to its `value`. For example,
`Director` and `Ari Lane` form a single credit. Preserve long job titles
and punctuation in names. Omit the scope line when the string is empty.

- Put `groups[].shared` above the corresponding results. The first block
  is the selected link. It can name a team, a pair of subjects or a single
  credit. A later block can list other facts shared by the starting title
  and every match on this page. Following a saved link from an unrelated
  title does not make that title a member of the group.
- Keep `items[].evidence` with the individual result. A suggestion between
  two picks can have separate blocks for the two titles, or one for a
  connection shared by all three. On a person card, a title can be the
  label and a job the value. Keep the order supplied by the server.
- On older servers, fall back to the group title and detail when
  `shared` is absent or empty. Use `reasons` only when **both** `shared`
  and `evidence` are absent or empty. All the roles may already be in
  the heading. Keep using the supplied requests for actions and interest
  changes.

The server compares indexed identities and roles after applying filters
and pagination. Two people with the same display name can have different
identities. Each block describes selected evidence. An omitted credit
doesn't prove someone was absent from a film.

### Keep suggestions with the title or selected credit

On Details, request the current work’s connections. Show one suggestion near
Play, after the synopsis and episode controls. Prefer a shared credit with an
openable match. Exclude the starting title and duplicates.

A portrait starts a person request. Move the results directly under that row
until the viewer clears the selection. The same person can appear in several
sections or guest episodes. Use the provider person ID for the query.
Also remember the section and the exact occurrence for navigation.
Keep the short line anchored to the visible portrait. If the person scrolls
out of view, hide the line. For each film, show the person's role from
a fact with an empty scope. The current title's role belongs in About.

After opening a match and returning, recheck access and read the page
again before restoring focus. Discard late responses from earlier
selections. A title with no matches can omit its automatic suggestion.
Show an empty state if the viewer explicitly chose a person.

### Offer local titles on phone Details

Append `?related=true` to the initial movie or series Connections read.
Keep the request body and current `expected` grant unchanged. The optional
`related` array contains `title`, `subtitle`, a required `open` link and,
when there is a specific shared fact, a `reason` action. Older servers
can ignore the query parameter. Treat an absent or empty array as no row.
Other views, filtered queries and subsequent pages do not add results.

The server reads the selected edition’s stored recommendations and similar
titles once. It resolves positive TMDB IDs within the same media type
against the current playable catalog. A series needs an available episode.
The catalog groups duplicate editions. Local names, dates, artwork and
routes come from that catalog. Never match by name or render the raw
provider lists as a fallback. This read makes no request to TMDB.

Show **More like this** below Crew. Remove titles already featured near
Play. A portrait selection can change the credits above this row without
replacing its results or sending another title request. A poster opens
its `open` destination. For a reason, show `reason.label` with an arrow
and read `reason.request` from the original title when selected. Never
infer the request from its label or send an interest update. With no
reason, show **Suggested by TMDB** as plain text.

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

## First selection after launch

When a signed-in player requests a fresh version 2 content lease, the
server can start preparing its library index in the background. The
lease response proceeds immediately. Players can keep using the normal
Connections request. There is no extra startup request.

The server coalesces builds, skips repeat hints for the same set of
libraries for a minute and keeps up to three indexes in memory.
Preparation can skip a busy server or a full cache. If a viewer opens
Connections before the index is ready, that request can still wait for
the remaining work. Ready libraries remain readable during a build.

Every selection checks the library revisions and current access.
Preparation never reads personal watch history, interests or collection
membership. Those are resolved when the viewer requests them. A scan
can make a rebuild necessary even during an active session.

## Person profiles

A single-person `explore` response can include `profile`. Verify that
`profile.id` and the person in `profile.about.source` match the request.
Use the selected portrait’s role for this title. `department` describes
the person's work more generally. The server supplies `title_count` across
the authorized catalog. The first page of results may show only some of
these titles. Count the starting title even when the inline list omits it.

Offer **About** only for a verified preview. Send the supplied
`profile.about` request to the same read endpoint with the current grant.
It uses `view` set to `profile` and a single person. The expansion omits
the next request or returns a null `about`. The fields `biography`,
`birthplace`, `born`, `died` and `age` are optional. Display the supplied
dates as text. Age counts completed years at death when known, otherwise
as of today in UTC. Keep dates and biography out of navigation history.
Dismiss the sheet on a change of person, caller or access. A late answer
cannot replace a newer selection.

A preview reads the local person record and any ready metadata. It never
starts or waits for a TMDB request. After resolving the person in the
permitted graph, the server can fill missing fields on an explicit read
using its configured TMDB provider. That request uses the provider’s
person ID, key and language. It sends no account, title selection or watch
history. Local values take precedence. The server checks access again
before returning the result.

The provider allows two concurrent lookups with a three-second timeout
and a 256 KiB response limit. Its in-memory cache holds up to 256 people
for 12 hours and backs off for 90 seconds after a failed read. Changing
the provider configuration replaces the cache. A missing provider or
a failed read still yields local fields and playable credits.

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
