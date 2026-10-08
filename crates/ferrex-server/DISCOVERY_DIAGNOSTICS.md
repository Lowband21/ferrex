# Private discovery diagnostics

This optional facility captures one explicitly admitted production Discover or
Refine/Continue operation. It does not authorize execution, change retries, or
change credit allowances. Default builds have no capture filesystem/environment
access. Build the server with `--features discovery-diagnostics` to include it.

Set `FERREX_DISCOVERY_DIAGNOSTICS_DIR` to an absolute private directory and
`FERREX_DISCOVERY_DIAGNOSTICS_ADMISSION_UIDS` to comma-separated numeric launcher
UIDs. Also set `FERREX_DISCOVERY_DIAGNOSTICS_SERVER_URL` to the actual loopback
HTTP(S) API origin, for example `http://127.0.0.1:3000`. Missing, remote or
credential-bearing URLs refuse readiness/capture; the launcher must match this
origin against its prepared request binding before granting dispatch.
The service UID is also permitted. Root and `admissions/` must be owned by
the service, with the same explicitly provisioned group (the root GID is the
allowlist), mode 2770, and no other access. Provision `ferrex-discovery` as that
group, allowing the operator to create admission files. Capture directories are
service-owned 0750 and files 0640 with that group. Symlinks, other-accessible
paths, group-writable admission files, wrong GIDs and unlisted file owners are
refused. The shared group is a trusted local operator boundary, not a sandbox
against a malicious group member racing directory renames.

After runtime construction, `status/server.json` reports `status: "ready"`,
`feature: "discovery-diagnostics"`, PID, Linux process start ticks, configured server_url and timestamp.
Preflight must check the live service PID/start identity and package attestation;
a stale readiness file alone proves nothing. Invalid roots fail closed with a
fixed diagnostic log reason. No secret configuration is included.

Before the genuine native controller dispatches its prepared request, atomically
publish `admissions/<request_id>.json`, mode 0640, with this schema:

```json
{"version":1,"request_id":"UUID","owner_id":"UUID","effective_request_sha256":"64 lowercase hex characters","expires_at":"RFC3339 UTC"}
```

Owner is the authenticated account. Hash the exact typed public
`DiscoveryRequest` or `DiscoveryRefinementRequest` as recursively sorted compact
JSON (UTF-8), with ordinary SHA-256 and lowercase hex, without a domain prefix.
The server hashes before any refinement transformation by admitting against the
wire DTO after ordinary preparation. The server additionally records its
inherited/effective request. Admission expiry must be future and no more than one
hour away; it gates admission only. A request body mismatch disables capture,
never execution. The driver must prepare and attest the exact request first.
Historical/idempotently replayed operations are not recaptured.

`status/<request_id>.json` reports active, refused or terminal capture status,
fixed refusal/inactive reason, bound owner/request/hash/proposal/run IDs, and
counters. Evidence goes to `runs/<run_id>/0000.json` etc., published atomically
without replacement. Existing run evidence is never overwritten. `manifest.json`
always carries independent `terminal_outcome`, including when a limit prevented
recording terminal event payload. A crashed process leaves a nonterminal
manifest; preflight/readers must not call that a completed capture.

Limits are 256 events, 64 MiB/run, 2 MiB/event and a 60 minute admitted lifetime.
Oversize events become explicit omission records with original byte count/hash.
Other limits or I/O failure stop capture with a fixed reason. No automatic
retention deletion occurs. Operator owns retention of private evidence.

Capture includes typed model-visible messages/tool calls/results, planner drafts,
revisions, exact predicate IDs and private validation feedback, candidate evidence
bindings, classifier judgments, timings and existing numeric usage/receipts.
Provider-native message annotations, hidden reasoning, auth headers and transport
configuration are never copied. Public request and model text can contain private
user/catalog information: these files are intentionally private, not public logs.
No extra model requests, retries, paid research, or public API fields are added.
