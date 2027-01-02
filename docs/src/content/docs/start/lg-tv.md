---
title: Ferrex on LG TV
description: Install Ferrex through Homebrew Channel on an LG C6H, connect a phone and check picture, sound and live channels.
sidebar:
  order: 3
  label: LG TV
---

The first target is the **LG C6H with webOS 26**. The native app uses Ferrex's TV screens and the television's hardware player. Earlier versions of webOS and other sets are untested.

## Install and update

You'll need [Homebrew Channel](https://github.com/webosbrew/webos-homebrew-channel), a Ferrex server and an account. Ferrex runs as an ordinary app. It needs no root access or SSH. There is no LG Content Store release.

1. On the [release page](https://github.com/Lowband21/ferrex/releases), look for both `ferrex-webos.json` and `ferrex-player-webos-arm.ipk`. A release without the pair doesn't include this TV build.
2. In Homebrew Channel, add the Ferrex repository using the **link to the JSON file**. To follow weekly releases use the following address once the latest release includes the TV build.

   ```text
   https://github.com/Lowband21/ferrex/releases/latest/download/ferrex-webos.json
   ```

3. Select **Ferrex** in that repository, check the version and install. Homebrew Channel checks the IPK against the SHA-256 in the list. Launch Ferrex from Home.
4. For updates, refresh the same repository and install the newer version over the existing app. A link copied from a numbered release stays on that release. If you prefer testing builds, the [nightly list](https://github.com/Lowband21/ferrex/releases/download/nightly/ferrex-webos.json) follows the nightly build when available.

Use a repository you trust. If the checksum fails, refresh the list before trying again. A release may have changed during the download. Leave the installed copy in place until the check succeeds.

## Sign in from a phone

1. Sign in to Ferrex on an Android phone or iPhone. Use the same local network as the TV.
2. In the TV's server chooser, connect with your phone. Scan the TV's code in Ferrex on the phone and confirm which server to send. You can also enter the server address on the TV.
3. On the sign-in screen, scan the second code or enter it in **Account → Sign in to a TV** on the phone. Check that the device name and code match before approving.

Sending the address and signing in are separate steps. Your sign-in stays in the TV's private profile. Sign out before giving the set to someone else.

## Watch

Use the arrows and **OK** to open a title. **Back** closes the controls or returns to the previous screen. Use the playback controls to seek, change the soundtrack or choose subtitles. After standby, press **Play** to resume. A new audio format or a return from standby can briefly restart the picture at a nearby keyframe.

| What you're watching | What to expect |
| --- | --- |
| SDR, HDR10, HLG | The TV selects the picture mode. Check the banner when playback starts. |
| Dolby Vision | Profiles 5 and 8 go to the TV. Profile 7 uses the HDR10 base layer and profile 8.1 metadata. |
| AAC, Dolby Digital, Dolby Digital Plus | The TV handles the compressed sound. For Atmos in Dolby Digital Plus, check the receiver's input display and the audio path from the set. |
| TrueHD, DTS or FLAC | The server converts unsupported sound. Lossless passthrough is unavailable. |
| Live TV | If a channel needs different sound or picture, the server can convert the stream for the TV while other screens and the recording keep their source. |

For a film that won't start, check the server's [conversion settings](/operator/conversion/) and the network connection. A busy server may need capacity to convert a channel in real time.

You can [move playback between screens](/start/devices/) or [join a watch party](/start/watch-parties/). When you join a running party, the TV can wait briefly at the next keyframe while the other screens catch up. It follows by pausing and jumping. It can't make fine speed corrections, so synchronization is approximate. The TV doesn't show ending preview pictures or Story replays.
