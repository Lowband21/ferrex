---
title: Intelligence tools and drafts
description: Query library context, run a local provider, follow events and retrieve a draft through the intelligence API.
sidebar:
  order: 8
  label: Intelligence API
---

The authenticated `/api/v1/intelligence` API supplies library context and can run a model against a limited set of tools. Use [collection discovery](/developer/semantic-discovery/) for the collection builder.

## Configure a model

The model runtime starts disabled. Start an OpenAI-compatible service and configure its address and advertised model name. For example, if the service runs on the same host as the Ferrex process, set these variables on the server.

```dotenv
FERREX_INTELLIGENCE_ENABLED=true
FERREX_INTELLIGENCE_BASE_URL=http://localhost:8081/v1
FERREX_INTELLIGENCE_MODEL=gemma-4-12b
```

Supply `FERREX_INTELLIGENCE_API_KEY_FILE` if the provider requires a credential. Restart Ferrex and check `GET /api/v1/intelligence/provider/status` as a signed-in user. In a container, `localhost` refers to the container. Use an address reachable by the server.

Review [model timeouts, byte limits and concurrency](/operator/settings/#discovery) before raising a limit. Prompts and tool results go to the configured provider.

## Read library context

All paths below are relative to `/api/v1/intelligence`. See [request and response types](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-api-types/src/api/types/intelligence.rs) for pagination and size limits.

| Request | Result |
| --- | --- |
| `POST /libraries/overview` or `POST /facets` | Library counts, summaries and facets |
| `POST /candidates:search` | Matching items and references to their sources |
| `POST /timed-text:search` | Timestamped snippets when [subtitle indexing](/operator/settings/#subtitle-search) is enabled |
| `POST /items/{media_id}/context` or `POST /items/{media_id}/related` | Context or related items for an ID such as `movie:<uuid>` |
| `POST /artifacts:search` or `GET /artifacts/{artifact_id}` | Stored summaries and sources |

## Follow a run

1. Send `POST /runs`. Read `GET /runs/{run_id}` for status and draft IDs.
2. Subscribe to `GET /runs/{run_id}/events` for server-sent events. Reconnect with `Last-Event-ID` after the last sequence received.
3. To request cancellation, send `POST /runs/{run_id}:cancel`. Read status again to confirm the outcome.
4. Fetch `GET /drafts` or `GET /drafts/{artifact_id}` as the owner. For tool-call summaries use `POST /runs/{run_id}/audit`.

The [runtime](https://github.com/Lowband21/ferrex/tree/main/crates/ferrex-core/src/application/intelligence_runtime) limits tools to scoped reads and draft creation. References must come from the run's inputs or tool results. Creating a draft records its sources and leaves playback, library contents and published entries unchanged.
