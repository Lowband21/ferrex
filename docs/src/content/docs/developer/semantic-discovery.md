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

## Test a client

Use the [request types](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-api-types/src/api/types/semantic_discovery.rs) and run `cargo test --locked -p ferrex-core --test semantic_discovery` with the [disposable test database](/developer/sqlx-postgres-workflow/#run-database-tests). The default suite uses fixtures and a scripted provider. Test a slow draft, reconnect and refinement separately on each client.

For a controlled diagnostic build, see [private discovery diagnostics](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-server/DISCOVERY_DIAGNOSTICS.md). Captures can contain prompts and library details. Keep them out of public issues.
