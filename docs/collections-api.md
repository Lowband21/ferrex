# Collections API integration notes

Collections use the shared DTOs in `ferrex_api_types::api::types::collections` and the route constants in `ferrex_api_types::api::routes::v1::collections`.

## Auth and routing

All collection endpoints are protected by the normal v1 authenticated route layer.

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

Mutating requests accept `expected_revision`. A stale revision maps to HTTP `409 Conflict`; invalid manual-operation payloads map to `400 Bad Request`; missing collections map to `404 Not Found`. Desktop callers should reload detail/items after a conflict and retry from the current revision.

## Availability and data preservation

Manual membership rows intentionally do not cascade to media files. Listing in edit/admin contexts preserves unavailable, missing, tombstoned, and archived members so the UI can show recovery/removal choices instead of silently dropping user-managed rows. Normal read contexts filter to available members unless an explicit availability filter is supplied.

## Validation evidence

- SQLx offline metadata is checked in for the collection queries added by the stack.
- Core repository coverage exercises rule validation, deterministic sorting/limits, availability filtering, preserved unavailable members, TMDB/person filtering, pagination, materialization, and revision conflicts.
- Server route coverage exercises auth, create/add/duplicate/list pagination, availability filters, stale revision conflicts, and archive routing when a PostgreSQL test database with create-database permissions is available.
