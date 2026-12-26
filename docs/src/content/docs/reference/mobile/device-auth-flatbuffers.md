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
| `POST /login` | `DeviceAuthToken` for a password sign-in |
| `POST /pin/challenge` | `PinChallengeResponse` |
| `POST /pin` | `DeviceAuthToken` for a PIN sign-in |
| `GET /status?device_id={id}` | `DeviceAuthStatus` for the signed-in user |
| `GET /list` | The user's registered devices |
| `PATCH /list` | Confirmation of a device rename |
| `POST /revoke` or `POST /remove` | Confirmation of revocation or removal |

## JSON and FlatBuffers

`GET /api/v1/setup/status` negotiates the response. `POST /api/v1/auth/login` and `POST /api/v1/auth/refresh` support JSON and FlatBuffers requests and responses. Set `Content-Type` for the request body and `Accept` for the response. For binary messages use `application/x-flatbuffers` and the endpoint's root table in [auth.fbs](https://github.com/Lowband21/ferrex/blob/main/mobile/shared/schemas/auth.fbs).

A plain `/auth/login` session lacks the device binding required for remote control. Refresh preserves an existing binding. The schema also defines device tables, but the device handlers above accept JSON only. See the [login and refresh handlers](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-server/src/handlers/users/auth/handlers.rs) for format selection.
