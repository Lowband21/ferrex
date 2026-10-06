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

## Optional planned evaluation pipeline

Requests that omit `pipeline` retain the incumbent contract and historical proposal digests. The experimental contract is version 3, with query-plan and evaluation-snapshot version 1. It requires explicit server enablement with `FERREX_DISCOVERY_RELIABILITY_ENABLED=true`, the shared existing credential file, and a durable `FERREX_DISCOVERY_RELIABILITY_BUDGET_LEDGER`. Both Super and Astra, classifier judgments, research, retries, and probe work share the same fixed $10 ledger. The runtime caches one provider instance so concurrency controls and terminal stops also apply across runs. This experiment does not enable collection refresh: automatic Save, enabling automatic refresh later, and manual refresh of experimental rules are rejected until a separate refresh budget policy exists.

`pipeline` selects separate planning and selection profiles (`super` or `astra`), an advisory-classifier toggle, and an explicit evaluation processing bound. The planner authors supported filters and semantic criteria, with authorized read-only `catalog_facets` and `filter_preview` tools. Code preserves typed constraints and recognized affirmative numeric/genre clauses; an affirmative '80s release request becomes 1980–1989 on Discover and Refine. The classic/pre-CGI example uses an editable 1970–1999 practical-effects working interpretation. A later explicit hard constraint that conflicts with a Keep or retained manual addition returns a conflict. Successive Refine requests preserve accumulated explicit constraints and exclusions.

Retrieval walks the authorized corpus in deterministic 256-row windows and persists every evaluated eligible identity up to the requested processing bound. Four classifier workers preserve independent match and evidence-sufficiency judgments, omitted values, raw receipts, exact evidence hashes, and earlier judgments after research. These probabilities are uncalibrated and never exclude a candidate. Missing evidence keeps the candidate uncertain. Research is bounded and keeps attributed excerpts separate from catalog metadata. Every provider disclosure rechecks current authority and evidence; chat turns additionally recheck the frozen reference packet. Stage deadlines reserve time for final selection and immutable snapshot publication.

The final selector browses stored evidence with read-only `candidate_page`, `candidate_details`, and `candidate_research`. It receives bounded packets and complete tool exchanges, while server-side evidence stays intact. Exact title, year, kind, and reference must agree; citation annotations remain advisory. Requested counts up to 10,000 remain visible even when explicit time, context, or tool limits produce a partial result. Retrieval, classification, and model inspection counts are separate, and uncertain choices receive a server-rendered label.

`GET /api/v1/discovery/proposals/{proposal_id}/considered` pages the immutable evaluated snapshot by relevance, title, or year. Its cursor binds snapshot revision and sort; browsing never calls a provider. `POST /api/v1/discovery/proposals/{proposal_id}/considered:lookup` hydrates at most 48 exact evaluated identities for restoring manual review. Both check current authority and evidence before and after card hydration. Save accepts the exact ordered reviewed membership, including evaluated candidates outside the model's choices, and requires matching proposal and evidence revisions. Membership, policy, projections, and replay receipts remain atomic. Refine accepts that reviewed membership and preserves retained additions without turning them into collection Pins.

## Verification

The PostgreSQL `global_search` and `semantic_discovery` integration tests use isolated migrated databases and scripted model providers. They cover episode floods, exact identities, permission changes, filters, pagination, completed-watch ledger semantics, the 1,999/2,000/2,001 boundary, correction limits, cancellation, recovery, and durable budgets. Client tests cover cold caches, stale responses, actual cursor fetching, explicit semantic invocation, and cancellation of late prepared runs.

The ignored `global_search_scale` integration test builds 30,000 works and 90,000 episodes and reports/asserts warm p95 below 750 ms for exact titles, person credits, a common episode title, and a common work token. Run it in the project's Nix development environment with the isolated test database:

```sh
cargo test -p ferrex-core --test global_search_scale -- --ignored --nocapture
```

This test exercises real grouping and card hydration. A passing mechanism/unit test does not establish recommendation quality, scale latency, or native phone/TV interaction acceptance; those require the corresponding release checks.
