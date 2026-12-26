---
title: Mobile clients
description: Build Ferrex for Android, Android TV and iPhone and find the shared Rust and FlatBuffers contracts.
sidebar:
  order: 1
  label: Overview
---

To watch on a phone or TV, see [Choose a player](/start/players/) and [Connect a player](/start/).

## Build an app

- [Android and Android TV](https://github.com/Lowband21/ferrex/blob/main/mobile/android/README.md) share an Android project with separate phone and TV variants.
- [iPhone](https://github.com/Lowband21/ferrex/blob/main/mobile/ios/README.md) uses Swift and a Rust library built for Apple platforms.

## Change a client contract

Start with the [native client contract](https://github.com/Lowband21/ferrex/blob/main/docs/client-contracts.md) for device identity, session renewal, access checks, playback and caching. Hosts supply platform storage and playback. Shared [Rust libraries](/reference/rust-api/#native-clients) decode responses, handle presentation decisions and expose bindings through UniFFI.

Check the [HTTP route](/reference/api/) and its handler before choosing a decoder. For example, [device sign-in](/reference/mobile/device-auth-flatbuffers/) uses JSON. Some other endpoints support FlatBuffers. For binary changes, update the [schemas](https://github.com/Lowband21/ferrex/tree/main/mobile/shared/schemas) and follow the [binding generation guide](https://github.com/Lowband21/ferrex/blob/main/mobile/shared/codegen/README.md).
