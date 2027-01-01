---
title: Video conversion
description: Find out why a stream needs conversion, give the server access to a GPU and test it in the console.
sidebar:
  order: 7
  label: Video conversion
---

Ferrex tries to play the original file. When the player or connection needs help, the server can use FFmpeg to convert just the parts that need it. Your media files stay unchanged.

| Problem | What the server can do |
| --- | --- |
| The player can't open the container | Repackage the same video and audio into a compatible container. |
| Unsupported audio | Convert audio and copy the video. |
| Unsupported video or display | Convert the video, reduce resolution or tone map HDR to SDR. |
| Slow connection | Send a smaller picture until the connection recovers. |

The server keeps a short buffer in memory. A viewer can inspect the stream or [change quality](/start/playback/#picture-quality) in the player.

## How Ferrex checks alternate audio mixes

For MKV and MP4 files at least a minute long, background inspection can compare a default soundtrack with up to three unidentified mixes in the same language. It samples up to 25 seconds across five scenes, stopping early if all alternatives differ. Playback can start before this finishes. The server stores the match result with the file's inspection data and discards the samples.

A short comparison can miss differences elsewhere in the film. For reliable selection, mark the main soundtrack as the default and label commentary and audio descriptions in the file. You can also [choose a soundtrack during playback](/start/playback/#audio-and-subtitles).

## Story replays

[Story](/start/story/) makes a separate video of up to 90 seconds. Even when the original plays directly, the server decodes the picture and sound to cut at the selected times. Copying from the nearest keyframe could show a scene the viewer skipped.

The server converts one replay at a time on the CPU. It counts toward the simultaneous conversion limit. If conversion is off or all slots are busy, the viewer can return to the original video. Replays use H.264 video up to 720p in SDR and stereo AAC sound. Use FFmpeg with `libx264`, `aac`, the `colorspace` filter and `mov_text` for captions.

Allow space in the server’s temporary directory for up to 64 MiB of intermediate clips, a finished video of up to 48 MiB and a small caption file. The server removes these files when the job ends. It keeps up to 128 MiB of private replays in memory for up to ten minutes. Two watch parties can each hold a separate replay. These limits cover the videos themselves. Allow additional memory for decoding and serving them.

Enable [Story (Experimental)](/operator/settings/#experimentalstory) to offer it on this server. Viewers can request the last exchange or browse silent pictures without enabling personal Story history. **Find my place** requests one JPEG at a time, up to 960 × 540 and 512 KiB. This uses the FFmpeg MJPEG encoder and an available conversion slot. Chapter timing, permitted subtitles and ordinary time intervals supply the steps. No new library scan is required. [Read dialogue for Story](/operator/settings/#subtitlesstoryembedded) lets the server read embedded text when a viewer requests a replay or thread. [Subtitle search](/operator/settings/#subtitlessearchenabled) controls the library index separately. See [Story data and deletion](/start/story/#delete-your-story-data) for what stays in the database and in backups.

## See what your server uses

1. Start a title on the target device. Open **Activity → Now** in the [console](/operator/console/) to see if it is being converted and why.
2. Open **Playback** to inspect the processor and graphics hardware. Select a device under **Devices** to see which files it can play. After changing drivers or permissions, choose **Test hardware** when no conversions are running.
3. Under **Limits**, check that conversion is enabled, then check the maximum resolution and number of simultaneous conversions. [Automatic limits](/operator/settings/#conversion) use the machine's test results.

`ferrexctl hardware` runs the hardware tests from a shell. Use the server account and the same FFmpeg build as the service. A measurement of **2 times playback** means the test processed two seconds of video per second. Actual speed depends on the file and other workloads. See [example measurements](#example-hardware-measurements).

## Docker

The image includes FFmpeg and the Intel and AMD drivers. Run the commands for your GPU in the folder with `docker-compose.yml`. Use the same combination of files when updating.

For Intel or AMD, check that `/dev/dri` exists on the host first.

```bash
curl -fLO https://raw.githubusercontent.com/Lowband21/ferrex/main/docker-compose.graphics.yml
docker compose -f docker-compose.yml -f docker-compose.graphics.yml up -d
```

For a custom Compose file, add `devices` to the `ferrex` service at the same level as `ports`.

```yaml
    devices:
      - /dev/dri:/dev/dri
```

For NVIDIA graphics, install NVIDIA's driver and the [NVIDIA Container Toolkit](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/install-guide.html) on the host first.

```bash
curl -fLO https://raw.githubusercontent.com/Lowband21/ferrex/main/docker-compose.nvidia.yml
docker compose -f docker-compose.yml -f docker-compose.nvidia.yml up -d
```

For multiple GPUs you can combine both overlays. Without Compose, add `--device /dev/dri` or `--gpus all` to `docker run`.

By default, the container adds the server account to the groups that own the devices. When overriding the user, check group access.

- With Docker `--user`, add `--group-add "$(stat -c %g /dev/dri/renderD128)"` for the matching render node.
- With rootless Podman, use `--group-add keep-groups`. Your account must belong to the device group.

Use `docker exec ferrex ferrexctl hardware` to check the standard container. For a Mac's media engine, [run the server directly](#mac).

## Unraid

Load the host's graphics driver before editing the Ferrex container. For Intel or AMD, the **Intel GPU TOP** or **Radeon TOP** plugin from Community Applications does that.

- **Intel and AMD** require a `/dev/dri` device. Select **Add another Path, Port, Variable, Label or Device**, choose **Device** and enter `/dev/dri`.
- For **NVIDIA**, check the Nvidia-Driver plugin, enable advanced view, add `--runtime=nvidia` to **Extra Parameters** and set `NVIDIA_VISIBLE_DEVICES` to `all`.

Apply the change. Open **Playback** and choose **Test hardware**.

## NixOS

The [NixOS module](/install/nixos/) gives the service access to the `render` group. The package includes FFmpeg and Intel and AMD drivers. For NVIDIA, configure the matching driver on the host. Run `sudo -u ferrex ferrexctl hardware` to verify access with the default service account.

## Linux without containers

Install FFmpeg and FFprobe together with the graphics drivers you need. Give the service account access to the render node (usually the `render` group). If the programs are outside the service’s search path, set `FFMPEG_PATH` and `FFPROBE_PATH` to their full paths and restart. For a build with the same features as the image, see [the packaged FFmpeg configuration](https://github.com/Lowband21/ferrex/blob/main/nix/ffmpeg.nix).

Test as the service account, substituting the installed paths.

```sh
ferrexctl hardware --ffmpeg /path/to/ffmpeg --ffprobe /path/to/ffprobe
```

## Mac

Run the server directly on an Apple silicon Mac to use its media engine. A Linux container on the Mac cannot use that hardware. Use an FFmpeg build with VideoToolbox support, set `FFMPEG_PATH` and `FFPROBE_PATH` and check the results with `ferrexctl hardware`.

## When a device is not used

| What the page says | What to do |
| --- | --- |
| `/dev/dri/renderD128 does not exist here` | Give the container the device, as described above. On a host, check the driver and which render nodes exist. |
| `This account may not open …` | Add the server's account to the group that the message names, then restart the server. |
| `Its driver is missing or too old` | Install the driver that the message names. Check the service environment as well as the host. |
| `NVIDIA's video libraries are missing or too old` | Update NVIDIA's driver. In a container, check that the NVIDIA Container Toolkit is installed and that `NVIDIA_DRIVER_CAPABILITIES` contains `video`. |
| `The server or the whole machine stopped while it was tried` | Update the graphics driver. If necessary, stop the server, move `hardware.json` aside and restart to test the device again. The file is in `/config/cache/transcode` in a container, and otherwise in the folder that `TRANSCODE_CACHE_DIR` names. |
| `rests after failures` | Ferrex avoids the device for ten minutes after a playback failure. For repeated failures, check the kernel log for driver errors. |

## Why a Dolby Vision film might be converted

Check that the TV’s HDMI input is in its enhanced or full-bandwidth mode and that the connected player is outputting a Dolby Vision mode. The server uses the capabilities reported by the player for the current output. Reopen the film and check **Activity → Now** for any remaining reason to convert.

Ultra HD Blu-ray copies hold Dolby Vision in two layers (profile 7). Few players take both. For the others, Ferrex repackages the film as profile 8.1 without converting the picture: the HDR10 layer with its Dolby Vision scene data. Detail that only the second layer has is left out.

## Example hardware measurements

Example measurements from the Ferrex hardware tests, in multiples of playback speed. Use your own server’s results to set limits.

| Hardware | HD to H.264 | HD to HEVC | 4K HDR to 4K HDR | 4K HDR to HD SDR | Interlaced HD |
| --- | --- | --- | --- | --- | --- |
| Intel UHD 630 | 15 | 5.6 | 1.3 | 6.7 | 14 |
| AMD Ryzen 9 7950X integrated graphics | 7.4 | 11 | 2.8 | 3.1 | 7.3 |
| NVIDIA GeForce RTX 4070 Ti | 18 | 17 | 5.9 | 17 | 18 |
| Apple M2 Pro | 8.7 | 8.2 | 2.3 | 8.3 | 8.3 |
| Core i7-8700K CPU, 8 threads | 10 | – | – | 4.4 | – |
| Apple M2 Pro CPU, 10 threads | 32 | – | – | 11 | – |
| Ryzen 9 7950X CPU, 32 threads | 29 | – | – | 9.8 | – |

A dash marks a test omitted on CPUs.

HLG and Dolby Vision sources can take longer. Ferrex can lower the output resolution when necessary.
