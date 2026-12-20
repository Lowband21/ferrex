---
title: "Global Search and explicit Discovery"
description: "Account-scoped grouped search, bounded semantic proposals, startup opt-in, and release acceptance checks."
---

Typing, debounce, Search, and Enter call the deterministic `POST /api/v1/search` endpoint. Results group movies and series before pagination. Episodes appear only when their own title, number, or credit matches. Server cards include navigation metadata, so first-run search works without a synchronized client library cache. Cursors bind the query, filters, account, server, content policy, and corpus revision.

## Using Discovery

Choose **Discover** for a set of suggestions. The interpretation above the results describes what Ferrex understood. Change it with a short request such as “Keep the mystery, but make it funny and under 100 minutes.” Use **What should change?** and **Preview picks** on desktop. On iOS, use **What should change?** and **Update picks**. On Android, choose **Follow up**. In couch mode, open **Refine remaining**. The next preview keeps the original request and applies the change in order. You can review the choices before saving anything.

- **Keep** holds a title in place. An exclusion removes a title. Desktop and Android also support changing only selected titles, targeting one title or quality, and adding works from **Also considered**.
- **Continue evaluating** uses the accepted plan and moves through the remaining catalog. Use a follow-up when the meaning should change. A new discovery starts a separate history.
- Status follows an active run to completion. If a connection fails, use the status action to read the original request. Avoid submitting a second copy. A failed adjustment leaves the earlier review available.

## Calling the API

Check `GET /api/v1/discovery/pipeline-capabilities` and the configured profiles. On explicit invocation, send `POST /api/v1/discovery/runs` with a fresh request ID. The legacy profile name `luna` selects the configured model on the Qwen server. Send both profile names when the server advertises the local model. The example uses the caller’s authorized libraries and leaves watch history off.

```json
{
  "request_id": "019222a0-5bdf-7038-888b-d03c016ebdaa",
  "prompt": "Choose three mysteries for a rainy evening.",
  "pipeline": { "planner_profile": "luna", "selector_profile": "luna" }
}
```

Read `GET /api/v1/discovery/requests/{request_id}` for the operation, its progress, and the final proposal and revision. Match the authority, request and run. While the server reports queued or running, keep reading even if no new activity arrives. After a transient read failure, retry the same request ID. Only an authoritative terminal response settles the operation. Cancellation uses `POST /api/v1/discovery/proposals/{proposal_id}/cancel`.

For a plain change, send `POST /api/v1/discovery/refinements` with a new operation ID and the exact parent ID and revision. An existing request ID always refers to the original operation. This example assumes no decisions have been made.

```json
{
  "request_id": "019222a3-045a-740a-b76f-3058de291870",
  "base_proposal_id": "019222a0-5bdf-7038-888b-d03c016ebdae",
  "base_revision": "<proposal_revision>",
  "instruction": "Keep it under 100 minutes."
}
```

For reviews with decisions, replace `instruction` with `scope` and `steering` using `DiscoveryRefinementRequest`. Send recorded `keep_media_ids`, `exclude_media_ids` and any ordered `reviewed_media_ids` when present. Each of up to eight changes has its own 512-byte allowance. The original text has 2,048 bytes. JSON escaping and previous changes do not consume that allowance.

`GET /api/v1/discovery/proposals/{proposal_id}/considered` pages the frozen snapshot by relevance, title or year. Its cursor binds revision and sort. `POST /api/v1/discovery/proposals/{proposal_id}/considered:lookup` restores up to 48 exact evaluated identities. Browsing does not invoke a model. Saving checks proposal and evidence revisions and accepts explicit reviewed membership, including evaluated manual additions. A temporary Keep is separate from a collection Pin.

## How local selection works

- **Interpretation.** Qwen returns a compact set of alternatives with hard catalog conditions, semantic questions and links to the inputs. The shared media intent compiler supplies the Boolean structure, evidence recipes and predicate identifiers. One scoped query resolves named entities when present. Ambiguous names stop the operation. Each condition points back to the viewer’s words. One judgment per alternative covers story and tone. Independent facts can have their own questions. The model has no planning tools. When research is funded, a public film term in the request can be looked up once. This consumes one search from the operation budget. A second pass is reserved for either a definition or an invalid answer. Accepted plan edits and Continue reuse their plan.
- **Evidence.** Retrieval reads authorized catalog metadata in batches using the same projection as Save. For local semantic decisions, an available synopsis suffices without refreshing provider metadata. Exact catalog filters still require their own coverage. Short clues and optional title suggestions influence retrieval order only. A suggestion has no authority to bypass filters, supply an ID or become evidence. Unknown fields stay unknown, even under negation. Each catalog page is checkpointed with its cursor. The server ranks the accumulated candidates before admission. Repeated summaries get lower priority on the local relevance pass. One in four slots explores the rest of the catalog in stable order. Exact matches need no semantic judgment. Local Qwen checks up to 48 titles at a time with the same unresolved questions. A story setting gets its own interpretive question. For independent facts, the model distinguishes known answers, irrelevant questions and missing evidence. Only a useful gap can request a search. The selector can consider a recalled scene as model knowledge, separate from catalog facts and citations. A title with a full credit projection gets its own request. Fit and evidence support are separate scores. Judgments are advisory. When enabled and funded, research uses exact work identities and criterion-specific evidence. Authorization and freshness checks surround provider work.
- **Picks.** The selector sees all eligible evaluated works, including earlier windows. If more scoped evidence is available, it can request stored details once. Only affirmative recommendations enter the result. A local key must match the independently supplied title, year and kind. Source citations require excerpts actually read. The server rechecks identities, filters, access and evidence before publishing. The proposal reports partial coverage when work remains.

The provider-independent compiler lives in `crates/ferrex-core/src/application/media_intent.rs`. It has no transport, database or publication authority. A consumer can reuse the plan while owning its own membership and publication rules. Hosted tool planning and older stored contracts continue to use their existing paths.

## Provider settings

Configure the service declaratively. A local-only setup uses a private Unix chat socket.

```dotenv
FERREX_DISCOVERY_ENABLED=true
FERREX_DISCOVERY_RELIABILITY_ENABLED=true
FERREX_DISCOVERY_QWEN4_SOCKET=/run/ferrex-qwen/chat.sock
FERREX_DISCOVERY_CANDIDATE_WINDOW=96
FERREX_DISCOVERY_RESEARCH_REQUESTS_PER_OPERATION=0
FERREX_DISCOVERY_PARALLEL_ENABLED=false
```

The socket handles interpretation, advisory decisions and selection. A cold model load counts toward the 180-second local request timeout and the overall run deadline. When the private generation endpoint returns HTTP 502 or 503, Ferrex waits one, three and then nine seconds between attempts within that same timeout. A disconnected socket, a timeout and a funded lookup do not trigger this retry. After a lookup, only candidates with changed evidence need new judgments. Ferrex does not send a router credential or fall back to a hosted model on socket errors. The local candidate window defaults to 96. The default research ceiling is eight per operation. Set it to zero for offline trials. Parallel search has a separate enable switch, key file, durable ledger and funding limit. Search uses [Parallel Turbo](https://docs.parallel.ai/search/modes), which supports English and Japanese queries. Existing Fast results retain their original attribution. The ledger preserves outstanding charges across restarts. Background refreshes require their own administrative budget.

## Verification

Use the Space's `legion-queue check` in a task workspace. Run the `ferrex-core` test target `semantic_discovery` with an isolated migrated PostgreSQL database. Its normal suite covers provider contracts, access changes, recovery, filters, revisions, evidence routing and budget boundaries.

The ignored `live_qwen` cases require the check environment to have a private Qwen chat socket and the local-only settings above. To also test lookup choices without issuing searches, remove both the key file and ledger variables from the environment before enabling Parallel and setting the operation limit to eight. Use the Cargo arguments `test --locked -p ferrex-core --test semantic_discovery live_qwen -- --ignored --nocapture --test-threads=1`. The cases use synthetic accounts, grants, files and summaries with close alternatives and remakes. They check stored results and stage timings. Keep case text synthetic and keep production credentials out of the check. For a local test of the research decision without dispatching searches, run the ignored library test `live_qwen_evidence_and_lookup_decisions` through the same queue. Exercise a slow run and a revision on each native client separately.
