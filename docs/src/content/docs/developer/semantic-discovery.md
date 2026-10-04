---
title: "Global Search and explicit Discovery"
description: "Account-scoped grouped search, bounded semantic proposals, startup opt-in, and release acceptance checks."
---

Typing, debounce, Search, and Enter call the deterministic `POST /api/v1/search` endpoint. Results group movies and series before pagination. Episodes appear only when their own title, number, or credit matches. Server cards include navigation metadata, so first-run search works without a synchronized client library cache. Cursors bind the query, filters, account, server, content policy, and corpus revision.

The separate **Discover** action starts `POST /api/v1/discovery/runs`. Clients read `GET /api/v1/discovery/proposals/{proposal_id}` and cancel with `POST /api/v1/discovery/proposals/{proposal_id}/cancel`. Discover keeps library, movie/series, genre, and year filters. Rating, resolution, watch-status, episode, and season filters currently block Discover with an explicit explanation. Watch history is excluded unless the request explicitly opts in.

## Server startup opt-in

Discovery is disabled by default and uses a separate provider configuration from the existing local intelligence runtime. Configure these environment variables through the deployment's declarative service configuration:

```dotenv
FERREX_DISCOVERY_ENABLED=true
FERREX_DISCOVERY_API_KEY_FILE=/run/secrets/ferrex-openrouter-key
```

`FERREX_DISCOVERY_API_KEY` is also supported; the file setting takes precedence. File contents are trimmed, and the configuration's debug output redacts the key. Do not put the key in the repository. Startup configuration alone does not permit background refreshes: an administrator must separately enable a positive durable token/request budget with `GET`/`PUT /api/v1/admin/discovery/budget`. Its default is disabled with zero allowance. These settings do not modify the local Gemma provider.

The pinned route is OpenRouter's `nvidia/nemotron-3-super-120b-a12b:free`, restricted to provider `Nvidia`, zero prompt/completion price, no provider fallback, and at most 2,500 output tokens per completion. A run has an interpretation phase, authorized keyset retrieval across the whole requested corpus, at most 48 candidates, at most six configured TMDB metadata requests, selection, and server validation/persistence. There is one shared schema correction across phases and no provider network retry. Truncated provider completions are rejected. Reference titles retain context even when excluded from the final selection.

The full run has a deadline; coverage explicitly says whether retrieval completed. Model-visible metadata is bounded and separate from canonical server evidence. The server validates selected identities, hard constraints, permissions, and metadata freshness. Catalog facts and model interpretation render separately. Interpretation cannot supply unsupported age/safety guarantees. One interactive run per account and one background run globally are allowed; queued/running interactive work takes priority. Durable reservations account for dispatches before network requests and retain the worst-case reservation if usage is unknown. Restart recovery records abandoned work as failed instead of replaying hosted requests.

## Verification

The PostgreSQL `global_search` and `semantic_discovery` integration tests use isolated migrated databases and scripted model providers. They cover episode floods, exact identities, permission changes, filters, pagination, completed-watch ledger semantics, the 1,999/2,000/2,001 boundary, correction limits, cancellation, recovery, and durable budgets. Client tests cover cold caches, stale responses, actual cursor fetching, explicit semantic invocation, and cancellation of late prepared runs.

The ignored `global_search_scale` integration test builds 30,000 works and 90,000 episodes and reports/asserts warm p95 below 750 ms for exact titles, person credits, a common episode title, and a common work token. Run it in the project's Nix development environment with the isolated test database:

```sh
cargo test -p ferrex-core --test global_search_scale -- --ignored --nocapture
```

This test exercises real grouping and card hydration. A passing mechanism/unit test does not establish recommendation quality, scale latency, or native phone/TV interaction acceptance; those require the corresponding release checks.
