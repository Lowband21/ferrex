# Collections API

For the viewer workflow, see [Make and share collections](https://docs.ferrexmedia.org/start/collections/). Clients use the [v1 router](../crates/ferrex-server/src/routes/v1.rs), [collection types](../crates/ferrex-api-types/src/api/types/collections.rs) and [authoring contract](../crates/ferrex-api-types/src/api/types/collection_authoring.rs). Use an authenticated session with the required library access.

## Save a search or edit a collection

The paths in this section are relative to `/api/v1/collections`. Check `GET /authoring-capabilities` for supported query fields, editing modes and batch limits. Keep a new operation UUID for each reviewed save.

| Operation | Request | What to retain |
| --- | --- | --- |
| Preview a search | `POST /browse-preview` | Normalized query, observation, completeness and warnings |
| Save the result | `POST /browse` or `PUT /{collection_id}/browse` | Reviewed input, `expected_observation` and, for updates, `expected_revision` |
| Load the editor | `GET /{collection_id}/authoring` and `GET /{collection_id}/authoring-members` | Current version, observation and ordered members |
| Apply an edit batch | `POST /{collection_id}/edits` | Operation ID, original edit list, expected version and observation |
| Create from a [discovery proposal](https://docs.ferrexmedia.org/developer/semantic-discovery/) | `POST /live:create-from-proposal` | Request ID, reviewed proposal revision and membership |

### Interrupted saves

For a browse save or edit, keep the exact JSON and operation ID. Check `GET /authoring-operations/{operation_id}` for a receipt. A missing receipt can leave the result unknown. If `terminal_operation_resolution_v1` is advertised, read `GET /authoring-operations/{operation_id}/outcome`. Require a new user decision before `POST /authoring-operations/{operation_id}/resolve` because it can commit the original write. See [client retry rules](client-contracts.md#watch-history-progress-and-collection-edits).

For creation from a proposal, use `GET /live-creation-requests/{request_id}` to check the original save before retrying.

## Auth and routing

The following routes use the `/api/v1` prefix shown.

- `GET /api/v1/collections` lists collection summaries.
- `POST /api/v1/collections` creates a manual/dynamic collection definition. User-scoped requests default to the authenticated owner. Create a private or public collection, then use the visibility endpoint to select recipients.
- `GET /api/v1/collections/{collection_id}` loads detail expansions.
- `PUT /api/v1/collections/{collection_id}` updates metadata/rules.
- `DELETE /api/v1/collections/{collection_id}` deletes a definition with a JSON `DeleteCollectionRequest` body.
- `POST /api/v1/collections/{collection_id}/archive` archives or restores a definition.
- `GET /api/v1/collections/{collection_id}/items` lists members.
- `POST /api/v1/collections/{collection_id}/items:manual-add` adds manual members.
- `POST /api/v1/collections/{collection_id}/items:manual-remove` removes manual members.
- `POST /api/v1/collections/{collection_id}/items:reorder` persists manual ordering.
- `POST /api/v1/collections/rules:validate` validates rule DSL payloads.
- `POST /api/v1/collections/rules:preview` previews dynamic rule results.
- `POST /api/v1/collections/{collection_id}/rule:refresh` refreshes materialized dynamic collections.
- `GET /api/v1/shelves/placements` lists shelf placements with flat query fields.
- `POST /api/v1/shelves/placements:pin` pins or unpins a collection.
- `POST /api/v1/shelves/placements:reorder` reorders shelf placements.
- `GET /api/v1/collections/tmdb/lists` lists local TMDB collection/list candidates with flat query fields.
- `POST /api/v1/collections/tmdb/import` imports or refreshes a TMDB-backed collection and requires admin access.

## User collection visibility

Only the owner can change a user collection, its artwork or its audience. Private is the default. Public makes a collection readable to every signed-in user on this server. Shared makes it readable to the owner and the selected accounts. Library access remains in force for each reader. Watch filters use that reader's progress. System collections retain their own placement and permissions.

- `GET /api/v1/collections/{collection_id}/visibility` returns `visibility`, `revision`, `is_owner` and `can_share_with_users`. Only an owner with permission can see selected `shared_user_ids`. Readers cannot see other recipients.
- `GET /api/v1/sharing/users` returns active accounts other than the caller, with only `id`, `username` and `display_name`. An administrator must grant `users:share_with` to enable this picker or save a Shared audience. The built-in admin role has the grant. The ordinary user role lacks both this grant and administrative directory access. Existing explicit overrides and custom roles are preserved.
- `PUT /api/v1/collections/{collection_id}/visibility` replaces the selection atomically. Use the last settings revision as `expected_revision`. A stale write returns 409. Shared requires one or more distinct active accounts other than the owner. Private and Public take no recipients and clear prior grants. Owners who lose picker access can still switch to Private or Public.

```json
{
  "visibility": "shared",
  "expected_revision": 3,
  "shared_user_ids": ["dc382d16-723f-45d5-9642-f98623bf3eb8"]
}
```

## Query contract

List requests use flat URL query fields so reqwest clients and Axum handlers agree:

```text
GET /api/v1/collections?cursor=25&limit=10&kind=manual&media_type=movie&include_item_counts=true
GET /api/v1/collections/{collection_id}/items?cursor=1&limit=25&availability=available
GET /api/v1/shelves/placements?surface=home&shelf_key=home.collections&include_unpinned=false
GET /api/v1/collections/tmdb/lists?cursor=0&limit=25&import_kind=collection
```

Responses return `page.total`, `page.limit`, and optional `page.next_cursor`. Cursor values are zero-based offsets encoded as strings.

## Revision and error contract

For a revision-checked change, send the `expected_revision` from the relevant read. A stale revision returns `409 Conflict`. Reload the affected items and review the new state before retrying. Invalid manual operations can return `400 Bad Request` and missing collections return `404 Not Found`.

## Availability and data preservation

Manual membership rows intentionally do not cascade to media files. Listing in edit/admin contexts preserves unavailable, missing, tombstoned, and archived members so the UI can show recovery/removal choices instead of silently dropping user-managed rows. Normal read contexts filter to available members unless an explicit availability filter is supplied.

## Tests

Use a [disposable database](https://docs.ferrexmedia.org/developer/sqlx-postgres-workflow/). Run `cargo test --locked -p ferrex-core --features test-utils --test collection_repository --test collection_authoring_repository` for repository behavior and [the server tests](../crates/ferrex-server/tests/README.md) for routing.
