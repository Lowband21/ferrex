---
title: Device sign-in formats
description: Which sign-in endpoints use JSON, where FlatBuffers works and how a native device session differs from a password session.
sidebar:
  order: 2
---

Use a device session for native playback and remote control. Keep the stable client device ID separate from the device session ID assigned by the server. See the [native client contract](https://github.com/Lowband21/ferrex/blob/main/docs/client-contracts.md) for enrollment, refresh and TV approval.

## JSON device endpoints

These paths are relative to `/api/v1/auth/device`. Use `application/json`. Success responses wrap the listed value in `ApiResponse`. The [device handlers](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-server/src/handlers/users/auth/device_handlers.rs) define the request fields.

| Request | Result |
| --- | --- |
| `POST /users` | `KnownDeviceProfilesResponse` for profile selection |
| `POST /login` | `DeviceAuthToken` for a password or provider sign-in |
| `POST /pin/challenge` | `PinChallengeResponse` |
| `POST /pin` | `DeviceAuthToken` for a PIN sign-in |
| `GET /enrollment?device_id={id}` | PIN and trust state for this full device session |
| `POST /enrollment/challenge` | One-use challenge to create or verify a PIN |
| `POST /enrollment` | PIN enrollment status and operation result |
| `GET /status?device_id={id}` | `DeviceAuthStatus` for the signed-in user |
| `GET /list` | The user's registered devices |
| `PATCH /list` | Confirmation of a device rename |
| `POST /revoke` or `POST /remove` | Confirmation of revocation or removal |

## Additional sign-in methods

For a local password, HTTP 428 requests an authenticator or recovery code. Send a new `POST /login` with the same credentials, device fields and a string field `two_factor_code`. Preserve leading zeros. A wrong or reused code fails with HTTP 401. No device trust or tokens are granted by the first step.

When `GET /api/v1/setup/status` includes `oidc_player_url`, offer the user that address in a browser. The browser receives a single-use code that expires in two minutes. Submit it as `oidc_code` with the device fields. Omit the username, password and local verification code. If re-verifying a signed-in person to remember a device, also send `expected_user_id` with the Ferrex account UUID. A mismatch consumes the code without registering the device.

Always specify `remember_device` and supply an Ed25519 public key when remembering. Treat a successful full login and its device binding as you would after password sign-in. Keep credentials and codes out of logs and saved form state. If the response is lost, start again with a fresh code.

On a remembered sign-in, `pin_enrollment` tells the player to `verify_existing` or `create_if_absent`. The legacy `requires_pin_setup` and `device_registration.pin_configured` fields describe whether the account has a PIN. A new device can still require verification when `requires_pin_setup` is false. Verify an existing PIN with one entry. Only ask for a new PIN and confirmation if the account has none. Use the [device enrollment protocol](https://github.com/Lowband21/ferrex/blob/main/docs/client-contracts.md) with the server's `device_session_id`. The server checks the purpose and PIN state again. Never turn a failed verification into a change of PIN.

## JSON and FlatBuffers

`GET /api/v1/setup/status` negotiates the response. `POST /api/v1/auth/login` and `POST /api/v1/auth/refresh` support JSON and FlatBuffers requests and responses. Set `Content-Type` for the request body and `Accept` for the response. For binary messages use `application/x-flatbuffers` and the endpoint's root table in [auth.fbs](https://github.com/Lowband21/ferrex/blob/main/mobile/shared/schemas/auth.fbs).

For a FlatBuffers password login that returns HTTP 428, repeat the request with the code in the `X-Ferrex-OTP` header. Keep that header out of proxy logs. Provider sign-in and device enrollment use JSON.

A plain `/auth/login` session lacks the device binding required for remote control. Refresh preserves an existing binding. The schema also defines device tables, but the device handlers above accept JSON only. See the [login and refresh handlers](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-server/src/handlers/users/auth/handlers.rs) for format selection.
