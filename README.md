<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="design/assets/brand/ferrex-dark.svg">
    <img src="design/assets/brand/ferrex.svg" alt="Ferrex" width="282">
  </picture>
</h1>

<p align="center">
  <strong>Your library, down to the scene.</strong>
</p>

<p align="center">
  A self-hosted media server written in Rust, with native players for desktop, phone and TV.
</p>

<p align="center">
  <strong><a href="#quick-start">Quick start</a></strong> ·
  <strong><a href="#native-players">Players</a></strong> ·
  <a href="https://docs.ferrexmedia.org/">Docs</a> ·
  <a href="https://github.com/Lowband21/ferrex/releases">Releases</a>
</p>

![Ferrex on desktop, TV and phone, browsing a library and exploring the films connected to Arrival.](docs/readme/players.webp)

## Find a film between two picks

You pick *Blade Runner 2049*. Someone else picks *Enchanted*. You have two hours.

Turn over a poster, open [Connections](https://docs.ferrexmedia.org/start/connections/) and add the other title. Choose **Find a film between**. If **Arrival** is in your library, it fits both picks with four minutes to spare.

![Arrival runs 116 minutes. It shares director Denis Villeneuve with Blade Runner 2049 and actor Amy Adams with Enchanted.](docs/readme/connections.svg)

You get the director of *Blade Runner 2049* and the star of *Enchanted*. Trace a longer chain of credits or follow a pairing as your library grows. Connections uses your catalog and needs no AI service.

## Watch together

Invite friends on your server to a [watch party](https://docs.ferrexmedia.org/start/watch-parties/) with a six-character code. Up to **10 screens** share one queue. Each viewer gets their own stream, keeps their own watch history and chooses their [audio and subtitles](https://docs.ferrexmedia.org/start/playback/#audio-and-subtitles).

![Three households see the same shooting star cross the sky, all following one party clock.](docs/readme/watch-party.svg)

Pause at 42:10. When your server receives **Play for all**, it starts the party clock immediately. A TV that gets the message 80 ms later aims for 42:10.080. If it has to buffer, the other screens keep playing while it catches up.

During steady playback, **In sync** means the player measured less than **15 ms** of drift from the party clock. If it can’t verify that closely, it can keep playing at **Best effort**.

<details>
<summary><strong>What keeps group playback latency low?</strong></summary>

Some systems build in time for the slowest connection. [Jellyfin SyncPlay 12.4](https://github.com/jellyfin/jellyfin/blob/v12.4/MediaBrowser.Controller/SyncPlay/GroupStates/PlayingGroupState.cs#L55-L68), for example, schedules a group resume [at least 500 ms ahead](https://github.com/jellyfin/jellyfin/blob/v12.4/Emby.Server.Implementations/SyncPlay/Group.cs#L90-L93), or twice the highest ping if longer.

Ferrex starts from the [time the server handles play, pause or seek](crates/ferrex-remote-core/src/hub/parties.rs) and sends the timeline over an open WebSocket. Each player [estimates server time](crates/ferrex-remote-core/src/timeline.rs) using the fastest of its last 16 round trips. It calculates the current position locally, even between updates.

A [shared Rust controller](crates/ferrex-remote-core/src/follow/party.rs) checks the position reported by the decoder. On supported devices it corrects small slips by briefly changing speed by up to 3%, then measures again at normal speed. It requires timing uncertainty of 15 ms or less to confirm sync.

In a run of the [four-player simulation](crates/ferrex-remote-core/tests/party_alignment.rs), seek times ranged from 60 to 430 ms. The largest offset from the party clock during the measured playback intervals was **about 40 ms**, less than one frame at 24 fps. On real devices, the network and decoder also affect how soon you see the first frame.

</details>

### Keep watching in the kitchen

Making popcorn? Open [Devices](https://docs.ferrexmedia.org/start/devices/) on your phone. **Add** the kitchen TV to keep the movie playing in both rooms, or **Move** it mid-scene to leave the living room quiet. Your phone stays in control.

![The Android phone offers Add and Move for the kitchen. Android TV shows the living room and kitchen playing The Crossing in sync.](docs/readme/devices.jpg)

## Program your own TV

*“Alternate two episodes of Signal Grove with two of Out of Range. Start at the beginning and keep this rewatch separate.”*

Build a [personal channel](https://docs.ferrexmedia.org/start/channels/) by hand or, with discovery enabled, [describe it on desktop](https://docs.ferrexmedia.org/start/channels/#build-a-channel-from-an-idea). Check the shows and episode order before you save.

![Evening stories resumes Signal Grove at 17:36, then plays the second episode and two episodes of Out of Range.](docs/readme/channels.svg)

Ferrex remembers the rotation, resumes mid-episode and picks up new episodes as they arrive. Move to another screen and the lineup follows. Share the channel with a watch party and the group gets a copy, so you keep your place.

A channel can also follow a [collection](https://docs.ferrexmedia.org/start/collections/). Pick titles yourself, save a search or ask discovery for *three seaside mysteries under 100 minutes*. For movie night, save a fixed lineup so tomorrow’s additions won’t change tonight’s plan.

### Watch a broadcast

Open **Channels → Live TV** to see what’s on, rewind a goal or set a series recording. Close every player and the server keeps recording. Missed the start? Open **Recordings** and watch from the beginning while the programme is still on. Once it finishes, pick up on another screen or watch together.

[Connect your tuner or IPTV source](https://docs.ferrexmedia.org/operator/live-tv/) and choose a writable folder for recordings. Your existing media folders can stay read-only.

## Pick up the story

**Resume** takes you back to where you stopped. **Catch me up** shows you how you got there.

It’s episode three. Someone mentions a brass key at the station. You’ve heard about that key before, but when? With the experimental [Story](https://docs.ferrexmedia.org/start/story/) feature turned on, pause and choose **Show me why**.

![At 03:21 in episode one, a character says, “If I miss the last train, leave the brass key under the clock.”](docs/readme/story.svg)

Ferrex can replay the conversation from episode one with the original picture and sound, then return you to the moment you paused. **Catch me up** skips unwatched gaps by default. In a party where everyone has Story on, **Catch us up** replays only scenes the whole group has seen.

With text subtitles, you can follow a phrase across episodes. You can also [make your own cut](https://docs.ferrexmedia.org/start/story/#make-a-cut-or-a-callback) and share the edit instructions without sending the video.

## Stream straight from home

With [direct access](https://docs.ferrexmedia.org/operator/direct-remote-access/) enabled, open a private Ferrex link in a native player or scan the server’s QR code on your phone. Sign in with your usual account.

Your server and player can both connect out to an [optional setup relay](https://docs.ferrexmedia.org/reference/direct-access/#optional-relay-assisted-setup). It helps them find a direct path through their routers **without manual port forwarding** on compatible networks.

![The home server and player contact the relay for setup. A separate direct QUIC connection carries the stream between them.](docs/readme/direct.svg)

Once connected, your server streams straight to the player over encrypted QUIC. The relay never carries your media. If a direct UDP path can’t open, Ferrex reports **No direct route**.

### Sign in to Android TV with your phone

Skip typing a server address and password with the remote. On the same local network, use an Android phone or iPhone already signed in to Ferrex.

1. **Send the connection.** Scan the QR code in the TV’s server chooser. Confirm on your phone to send the server address.
2. **Approve sign-in.** Check the TV name and code on your phone, then approve the separate [sign-in request](https://docs.ferrexmedia.org/start/#set-up-android-tv).

If the TV already knows the server, choose **Get a code** on the TV and open **Account → Sign in to a TV** on your phone.

## Native players

[Connect a native player](https://docs.ferrexmedia.org/start/) to watch. Use a browser to manage the server. Ferrex is in active development and available builds vary by [release](https://github.com/Lowband21/ferrex/releases). Check the [platform guide](https://docs.ferrexmedia.org/start/players/) before installing.

| Platform | What to look for |
| --- | --- |
| Linux | Flatpak or Nix. AMD graphics with Mesa RADV and Vulkan 1.3. HDR on compatible Wayland setups. |
| Windows | x86-64 installer or portable ZIP. Requires a Vulkan 1.3 driver. |
| macOS | Apple silicon. HDR adapts to the active display. |
| Android | Separate [phone and Android TV builds](mobile/android/README.md) for Android 9 and later. |
| iPhone | iOS 17 or later. Requires a [signed build](mobile/ios/README.md). |

<details>
<summary><strong>See the players on desktop, Android and TV</strong></summary>

**Desktop and Android.** Turn over a poster to see its actions. On the phone, *Dune* and *Nocturnal Animals* offer another route to *Arrival*.

<p align="center">
  <a href="docs/readme/desktop.jpg"><img src="docs/readme/desktop.jpg" width="75%" alt="The Arrival poster turned over on desktop, with Connections selected."></a>
  <a href="docs/readme/for-two.jpg"><img src="docs/readme/for-two.jpg" width="22%" alt="Connections on Android showing how Arrival matches Dune and Nocturnal Animals under a two-hour limit."></a>
</p>

**TV mode.** What makes the *After dark* collection stand out? Denis Villeneuve directed three of its eight films, but only one of the other 72 films in this library.

![TV mode suggests Arrival for a collection that already includes Blade Runner 2049, Prisoners and Sicario.](docs/readme/tv.jpg)

</details>

## Run the server

Open the [server console](https://docs.ferrexmedia.org/operator/console/) in a browser or the desktop player. In this sample household, *Arrival* plays directly, *Spirited Away* keeps HDR on a slower connection and only the audio changes for *The Truman Show*.

![The console shows three active streams, conversion capacity, storage, library scans and a failed backup.](docs/readme/console.webp)

| Area | What you can do |
| --- | --- |
| Playback | See why a stream needs conversion in **Activity → Now**. Play the original file or repackage it without re-encoding. |
| Transcoding | Convert audio alone, adapt video to the connection or use [hardware acceleration and HDR-to-SDR tone mapping](https://docs.ferrexmedia.org/operator/conversion/). |
| Libraries | [Resolve conflicting matches](https://docs.ferrexmedia.org/operator/libraries/), connect media importers and [announce new titles](https://docs.ferrexmedia.org/operator/connections/). |
| Sign-in | Protect password sign-ins with [an authenticator app](https://docs.ferrexmedia.org/operator/auth-security/#two-factor-authentication) or connect an [OpenID provider](https://docs.ferrexmedia.org/operator/auth-security/#openid-connect). |
| Accounts | [Set permissions](https://docs.ferrexmedia.org/operator/auth-security/) for each library and choose who can host or join a watch party. |
| Recovery | Rebuild accounts, libraries and matches from the [server folder](https://docs.ferrexmedia.org/operator/server-folder/). Keep [backups](https://docs.ferrexmedia.org/operator/backups/) for history, collections and channels. |
| Deployment | [Run Ferrex](https://docs.ferrexmedia.org/install/) in one container, on a NAS or as a NixOS service. |

## Quick start

On an x86-64 host with Docker Compose, download [docker-compose.yml](docker-compose.yml) into an empty folder. One container includes Ferrex, PostgreSQL and FFmpeg.

```sh
curl -fLO https://raw.githubusercontent.com/Lowband21/ferrex/main/docker-compose.yml
```

Replace `./media` with your media folder, keeping `:/media:ro` to mount it read-only. Set `PUID` and `PGID` to the IDs of a user and group that can read it. Keep `./config` on local storage. On Windows, [use a managed volume](https://docs.ferrexmedia.org/install/compose/#docker-desktop-on-windows).

```sh
docker compose up -d
docker compose logs -f ferrex
```

The first download is about 700 MB. Copy the setup code from the log, then press Ctrl+C. Open [the console](http://localhost:3000) on the host or use its LAN address.

1. Create the first administrator. In **Metadata**, add a [TMDB API key](https://www.themoviedb.org/settings/api) for titles, artwork and credits.
2. [Add separate libraries](https://docs.ferrexmedia.org/operator/libraries/) for films and series.
3. [Sign in on a player](https://docs.ferrexmedia.org/start/) and choose a title.

[Docker Compose](https://docs.ferrexmedia.org/install/compose/) · [Unraid](https://docs.ferrexmedia.org/install/unraid/) · [TrueNAS](https://docs.ferrexmedia.org/install/truenas/) · [Synology](https://docs.ferrexmedia.org/install/synology/) · [NixOS](https://docs.ferrexmedia.org/install/nixos/) · [Settings reference](https://docs.ferrexmedia.org/operator/settings/)

## Build and contribute

The Rust server indexes your files in PostgreSQL and serves the [HTTP API](https://docs.ferrexmedia.org/reference/api/) with Axum. The [desktop player](crates/ferrex-player/README.md) pairs Iced with mpv. Kotlin and Swift use [Rust bindings](https://docs.ferrexmedia.org/reference/mobile/). The WebAssembly console shares its state and actions with the desktop console.

Why decode a replay when the original file plays directly? Story [decodes and trims the picture and sound](https://docs.ferrexmedia.org/operator/conversion/#story-replays) at the chosen times because starting at the nearest keyframe could reveal a scene you skipped.

[Architecture](https://docs.ferrexmedia.org/developer/architecture/) · [Developer guide](https://docs.ferrexmedia.org/developer/) · [Documentation source](docs/README.md) · [Changelog](https://docs.ferrexmedia.org/release/changelog/)

[Contributing](.github/CONTRIBUTING.md) · [Code of conduct](.github/CODE_OF_CONDUCT.md) · [Report a security issue privately](.github/SECURITY.md)

## License

Ferrex is available under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).

This product uses the TMDB API but is not endorsed or certified by TMDB. See [Trademarks](.github/TRADEMARKS.md).
