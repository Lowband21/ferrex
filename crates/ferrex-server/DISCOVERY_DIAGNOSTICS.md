# Capture a private discovery trace

Use this Unix-only diagnostic build to inspect one [collection draft or refinement](https://docs.ferrexmedia.org/developer/semantic-discovery/). A trace can include prompts, titles, tool results, candidate selections, validation feedback, timings and usage. Store it privately and arrange deletion. Ferrex does not expire the files automatically.

## Prepare the server

Build `ferrex-server` with `--features discovery-diagnostics`. On Linux the flake provides `.#ferrex-server-discovery-diagnostics`. Normal builds leave capture disabled. Configure these variables on the diagnostic server.

| Variable | Value |
| --- | --- |
| `FERREX_DISCOVERY_DIAGNOSTICS_DIR` | Absolute path to a private directory |
| `FERREX_DISCOVERY_DIAGNOSTICS_ADMISSION_UIDS` | Comma-separated numeric IDs allowed to request captures. The service user is also allowed. |
| `FERREX_DISCOVERY_DIAGNOSTICS_SERVER_URL` | Loopback origin such as `http://127.0.0.1:3000`, without credentials, path, query or fragment |

Give the service user ownership of the root and its `admissions/` directory. Use the same trusted group and mode `2770` on both. Limit group membership to trusted operators. Ferrex creates capture directories with mode `0750` and files with `0640`.

Before preparing a capture, check `status/server.json` for `ready`, the expected feature and the exact server origin. Match the PID and process start time to the live diagnostic build. A previous process can leave a stale status file.

## Capture one request

1. Prepare the exact typed `DiscoveryRequest` or `DiscoveryRefinementRequest` and identify the authenticated owner. Serialize the public request as compact UTF-8 JSON with object keys sorted recursively. Calculate the lowercase SHA-256 digest of those bytes. See [request hashing and validation](../ferrex-core/src/application/intelligence_runtime/semantic_discovery/diagnostics.rs).
2. Before sending the request, atomically place `admissions/<request_id>.json` in the private root. Replace the placeholders below. Use a regular, single-link file of at most 8 KiB, mode `0640`, with an allowed owner and the configured group.

```json
{
  "version": 1,
  "owner_id": "account UUID",
  "request_id": "request UUID",
  "effective_request_sha256": "64 lowercase hexadecimal characters",
  "expires_at": "RFC3339 UTC timestamp within the next hour"
}
```

3. Send the prepared request once. The deadline controls admission. A mismatch disables the trace while ordinary request handling continues. Replays of an existing operation do not start a second capture. Tracing grants no extra permissions, credits or retries.

## Read the result

Check `status/<request_id>.json` for refusal or capture status. Events appear in numbered files under `runs/<run_id>/`. Read `manifest.json` for the counters, reason and `terminal_outcome`. A missing terminal outcome can mean the process exited early.

Each trace stops at 256 events, 64 MiB or one hour. An event over 2 MiB produces an omission record. An I/O failure or capacity limit can leave an incomplete trace even for a completed request. Provider annotations and transport credentials are excluded. Treat all captured application text as private.
