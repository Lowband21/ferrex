---
title: Search and collection drafts
description: Configure a model for collection drafts, check capabilities and recover a request without starting a second run.
sidebar:
  order: 7
  label: Collection discovery
---

[Search](/start/playback/) uses the library index through `POST /api/v1/search`. It works with discovery off. The optional [collection builder](/start/collections/#build-a-collection-from-an-idea) starts model work only when someone asks for a draft.

To [trace shared credits or compare choices](/start/connections/) using the local catalog, use the [connections API](/reference/api/#explore-connections). It works independently of collection drafts.

## Provider settings

Discovery starts disabled. Choose a provider, configure the server and restart it. These examples show **server environment variables**. For containers, the file and socket paths must exist inside the container.

### Local Qwen service

Run a compatible chat service on a private Unix socket. Give the Ferrex service account access to it. This example keeps generation local and turns off external research.

```dotenv
FERREX_DISCOVERY_ENABLED=true
FERREX_DISCOVERY_RELIABILITY_ENABLED=true
FERREX_DISCOVERY_QWEN4_SOCKET=/run/ferrex-qwen/chat.sock
FERREX_DISCOVERY_RESEARCH_REQUESTS_PER_OPERATION=0
FERREX_DISCOVERY_PARALLEL_ENABLED=false
```

Use an absolute socket path. Allow for cold starts within the 180-second local request timeout. Socket failures do not switch to a hosted model.

### Hosted discovery

Hosted requests can send descriptions and library metadata to OpenRouter and incur charges. Leave the socket variable unset. Give the server a readable provider key file and a persistent, writable location for its spending ledger. Keep the ledger through restarts.

```dotenv
FERREX_DISCOVERY_ENABLED=true
FERREX_DISCOVERY_RELIABILITY_ENABLED=true
FERREX_DISCOVERY_API_KEY_FILE=/run/secrets/discovery-key
FERREX_DISCOVERY_RELIABILITY_BUDGET_LEDGER=/config/discovery/budget.json
FERREX_DISCOVERY_RESEARCH_REQUESTS_PER_OPERATION=0
```

Check the [provider implementation](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-core/src/infra/intelligence/discovery_provider.rs) before enabling external research or changing budgets. The separate [intelligence API](/developer/intelligence-foundation/) has its own model settings.

## Calling the API

Use an authenticated account. Paths below are relative to `/api/v1/discovery`.

1. Read `GET /pipeline-capabilities` and `GET /profiles`. Only offer draft creation when enabled and use the advertised profiles. A capability flag alone cannot verify that a provider is reachable or funded.
2. Send `POST /runs` once with a fresh request ID. In this example `luna` is a wire identifier for the server-configured profile, including local Qwen. Watch history defaults to off.
3. Read `GET /requests/{request_id}` until the request reaches a terminal state. After a connection failure, look up that same ID. To cancel, send `POST /proposals/{proposal_id}/cancel`.

```json
{
  "request_id": "019222a0-5bdf-7038-888b-d03c016ebdaa",
  "prompt": "Choose three mysteries for a rainy evening.",
  "target_count": 3,
  "pipeline": { "planner_profile": "luna", "selector_profile": "luna" }
}
```

### Review and refine

`GET /proposals/{proposal_id}/considered` pages the evaluated titles without another model call. Its cursor is tied to the revision and sort order. `POST /proposals/{proposal_id}/considered:lookup` restores up to 48 specific identities.

Send `POST /refinements` with a new request ID, the parent proposal ID and its exact revision. Use `instruction` for a plain change or `scope` and `steering` for a targeted one. Include the viewer's recorded decisions. Keep the previous revision available until the change succeeds.

Saving a collection is a [separate operation](https://github.com/Lowband21/ferrex/blob/main/docs/collections-api.md). The server rechecks library access, membership and evidence. A draft lock keeps a pick during refinement. A pin belongs to a saved collection.

## Build a channel

Check `GET /api/v1/channels/capabilities` for `builder_version: 1`. Use the same authenticated account for planning, source lookup, preview and save. Each explicit submission to `POST /api/v1/channels/build` requests one structured response from the configured planning provider. This endpoint supplies the idea and previous answers, with no catalog, watch history or tools.

```json
{
  "request_id": "019222a0-5bdf-7038-888b-d03c016ebdab",
  "prompt": "Alternate my saved Shorts collection with Signal Grove, two titles at a time.",
  "answers": [],
  "use_defaults": false
}
```

Verify the echoed `data.request_id` and handle `data.suggestion.kind` using the [channel builder types](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-api-types/src/api/types/channels/builder.rs).

- `question` offers two to four choices. Send the original idea with a fresh ID and append `{"question": "...", "answer": "..."}` to `answers`. Free text works too. Set `use_defaults` to skip the question and request a draft. After three answers the server only accepts a draft.
- `personal` gives the source order, turn length and per-source rules for progress, collection rotation and catching up. Resolve each source before previewing. The scheduler uses one turn length. When the proposed turns differ, the server offers the requested lengths as a question. If defaults are requested, it uses the first source's turn.
- `lineup` gives a maximum size and a single collection to snapshot in the fixed lineup editor.

A source idea carries a name, never a catalog ID. Resolve `series` and `saved_collection` through the account's pickers. Confirm ambiguous matches. For `build_collection`, offer to pass its prompt and optional `target_count` to a separate [discovery run](#calling-the-api). The count selects distinct titles independently of the episode count per turn. Allow the viewer to review the results. Use the collection ID only after confirming the private creation receipt for that request. The saved collection has its own lifetime.

Ideas are limited to 2,048 bytes and each answer to 1,024 bytes. Planning is stateless. A request ID correlates the response and cannot be used to poll or deduplicate another submission. Avoid automatic retries. A busy account gets HTTP 429. An invalid suggestion, an unavailable provider and a timeout return 502, 503 and 504 respectively. Only the ordinary channel preview and save endpoints can turn these suggestions into a channel.

### Check channel suggestions

Run `cargo test --locked -p ferrex-core --lib channel_builder` for the offline rule and question tests. The `semantic_discovery` integration test `channel_builder_private_collection_feeds_snapshot_and_rotation` also checks the reviewed membership, private ownership, saved lineup and forecast with a scripted provider and [disposable database](/developer/sqlx-postgres-workflow/#run-database-tests).

For an opt-in check of a local model, set `FERREX_DISCOVERY_QWEN4_SOCKET` to the absolute path of an authorized chat socket in an isolated Unix test environment. Leave external research credentials and the research ledger unset. The rule cases use synthetic ideas and report timings without opening a library.

```sh
export FERREX_DISCOVERY_RELIABILITY_ENABLED=true
export FERREX_DISCOVERY_PARALLEL_ENABLED=false
export FERREX_DISCOVERY_RESEARCH_REQUESTS_PER_OPERATION=0
cargo test --locked -p ferrex-core --lib local_channel_builder_ -- --ignored --nocapture --test-threads=1
```

With the same socket and disposable database, `cargo test --locked -p ferrex-core --test semantic_discovery channel_builder_collection_to_lineup -- --ignored --nocapture` runs the collection and scheduling check with local inference.

## Test a client

Use the [request types](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-api-types/src/api/types/semantic_discovery.rs) and run `cargo test --locked -p ferrex-core --test semantic_discovery` with the [disposable test database](/developer/sqlx-postgres-workflow/#run-database-tests). The default suite uses fixtures and a scripted provider. Test a slow draft, reconnect and refinement separately on each client.

For a controlled diagnostic build, see [private discovery diagnostics](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-server/DISCOVERY_DIAGNOSTICS.md). Captures can contain prompts and library details. Keep them out of public issues.
