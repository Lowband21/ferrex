# Testing the native TV app

Use a separate test app for remote input, playback and the system video plane.
The production installer omits the exercises and generated media.

## Before connecting to a TV

From the repository root on x86-64 Linux, use the normal development shell
to test the pages and eight generated films against a simulated decoder.

```sh
nix develop .#ferrex-player -c cargo test --locked -p ferrex-tv-shell --features webos
nix develop .#ferrex-player -c bash scripts/qa/tv-shell --webos --device
```

The shell tests include both keyboard layouts. LG's SDL2 adds an input
source to key and text events, as documented in the open Homebrew NDK’s
[SDL struct fixes](https://github.com/webosbrew/meta-lg-webos-ndk/releases).
Check Back, play, pause, key repeats and text composition with literal
event data. The Linux exercise and the C6H use the same checks for the
scene log and 25 pictures. Only the set can verify its own jail and
decoder. Each exercise sends events through SDL. Check the physical
remote, the panel and the receiver separately.

Build the [webOS package](../../../nix/webos/README.md) and its separate
device test. The build fabricates its own media, checks the IPK, and runs the
controller tests without contacting a TV.

```sh
tester=$(nix build --no-link --print-out-paths .#ferrex-player-webos.device)
"$tester/bin/ferrex-webos-tv-check" --verify-only
```

## On one test set

Reserve the screen for about two minutes. The set must already allow an
SSH connection with access to the developer installer, application manager
and process information. Configure a launcher that runs SSH with the target
selected, forwards the command arguments and uses the saved host key. Keep
the credentials and network details outside this repository.

```sh
"$tester/bin/ferrex-webos-tv-check" --ssh /path/to/tv-ssh --wake /path/to/tv-wake --output ./tv-result
```

Omit `--wake` for a set that's already on. Choose a new output directory on
each run. The controller takes an exclusive lock on the host and reserves a
staging directory on the TV. An existing test installation blocks the run.
The check verifies the installed executable and both packaged libraries.
The system launches `org.ferrexmedia.c6.decoder` normally. The app waits
until the controller has verified the executable, jail, identity and absence
of capabilities. The app checks its identity again and uses a fresh profile.
The controller removes only its matching installation. A disconnect may
leave staging files or this app behind. Inspect the set before another run.

## Reading the result

* `device.log` contains page, decoder and timing measurements. Look at the
  pause, jump, standby and sound-change positions as well as the frame and
  packet counts. The standby exercise injects a visibility event.
* The 25 PNGs show 17 rendered pages and the app's overlays for eight
  films. The transparent region is where the hardware puts the picture.
  These images contain synthetic data. The test never captures the panel.
* `result.json` is written only after the exercise, image checks and
  removal have succeeded. It includes peak resident memory, elapsed time
  and the tested IPK's digest.

Use the [installation guide](../../../docs/src/content/docs/start/lg-tv.md)
for the regular build. Check panel modes, receiver output, real standby,
phone sign-in and the physical remote in person.
