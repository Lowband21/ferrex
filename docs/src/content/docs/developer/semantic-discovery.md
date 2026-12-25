---
title: "Library search and the collection builder"
description: "Find a title, build a collection from an idea, track a draft and save reviewed picks."
---

## Find a title

Open **Search** and enter a title or a person’s name. Use **Movies** or **Series** to switch between results. Look under **Series** for episodes that match by title, number or credit. You can search while a collection draft is running or needs attention. Typing in Search uses the library index and never starts a draft.

The client sends searches to `POST /api/v1/search`. The server groups movies and series before pagination and returns navigation metadata on each card. This lets the client open details before its library cache has synchronized. Cursors bind the query, filters, account, server, content policy and catalog revision.

## Build a collection

1. Go to **Collections** and choose **Build a collection**. Describe a theme, mood or occasion. Choosing a sample fills in the description so you can edit it before continuing.
2. Choose **Build draft**. Ferrex considers movies and series available to your account. Watch history is off by default. You can return to Collections to check the draft. When the server reports progress, you can see the elapsed time for **Your idea**, **Library review** and **Title selection**. **Not reported** means there’s no measurement for a stage yet. Stages can overlap, so their durations may add up to more than the total.
3. Review the picks. Remove titles to leave them out or restore them if you change your mind. To refine the draft, describe a change such as “Keep the mystery, but make it funny and under 100 minutes.” Use **Refine picks** on the player or Android phone, **Refine draft** on Android TV, or **Refine** on iOS. Each change builds on your original idea. If it fails, the previous picks stay available.
4. Choose **Review & save**, check the included titles and enter a name. Confirm with **Create collection** on the player or **Save collection** on Android and iOS. Your new collection is private and refreshes manually.

On the player and Android, **Lock** keeps a title through refinements. **Also considered** shows alternatives you can add. **Review more titles** continues the same plan when there is more of the catalog to check. The player and Android phone can also refine a selection, one title or a specific quality. Use **Pin** when saving to keep favorites on future refreshes.

## Recover an interrupted draft

On the player, select **All drafts** in the builder to open **Collection drafts**. In Search, **All searches** opens **Search history**. Clearing one history leaves the other intact.

On Android, open **Collections** and choose the action shown for your draft.

- **Resume draft** opens the verified picks.
- **View draft progress** follows an active build. You can leave this screen and return later.
- **Check draft** opens recovery. Choose **Check again** to read the original request without sending a new one.
- **Set aside** asks for confirmation, keeps a copy on this device and frees the editor for a new idea. The server may still finish the build. To return to it, open **Stored drafts** in the idea editor under the same account.

If the server cannot accept new builds, Android keeps the description editable. If the draft is ready but its save is unconfirmed, choose **Check collection save**. Use **Check saved result** on the phone or **Check save** on TV before retrying that save.

On iOS, return to **Collections** during the same session and choose **View draft progress** or **Resume draft**. **New draft** asks before discarding the current picks. An unconfirmed save stays separate. Look under **Pending saves** for **Collection from draft** to check it, including after reopening the app.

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

`GET /api/v1/discovery/proposals/{proposal_id}/considered` pages the frozen snapshot by relevance, title or year. Its cursor binds revision and sort. `POST /api/v1/discovery/proposals/{proposal_id}/considered:lookup` restores up to 48 exact evaluated identities. Browsing does not invoke a model. Saving checks proposal and evidence revisions and accepts explicit reviewed membership, including evaluated manual additions. A draft lock uses the temporary keep list. A collection pin applies to the saved collection.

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
