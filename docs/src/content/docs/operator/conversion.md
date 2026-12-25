---
title: "Converting films"
description: "What Ferrex does with films that a device cannot play, how to give the server graphics hardware on Docker, Unraid, NixOS, Linux and a Mac, and what to do when it is not used."
sidebar:
  order: 4
---

Ferrex plays a film as it is wherever it can. When a device cannot play a file, or the connection is too slow for it, the server changes as little as possible:

| What is missing on the device | What the server does | What the viewer loses |
| --- | --- | --- |
| The kind of file, such as MKV on an iPhone | Puts the same picture and sound into another container | Nothing |
| The sound format, such as DTS | Converts the sound and copies the picture | Little. Surround sound stays where the device can play it |
| The picture format or size | Converts the picture | Some detail |
| An HDR screen | Converts the picture to SDR | HDR |
| A fast enough connection | Sends a smaller picture until the connection recovers | Detail |

A converted picture has at most 60 frames a second, since few screens show more.

The player says in a few words what it shows. Its info icon tells the details and the reason. With the gauge icon a viewer chooses another quality. **Original** plays the file itself, even where the device says that it cannot. If the file really does not play, the film goes on converted.

Converting a picture is hard work. Graphics hardware from Intel, AMD, NVIDIA or Apple does it several times faster than a processor, and the server uses it without any settings as soon as it has access. Without graphics hardware the processor does everything. One with eight threads, such as a Core i7-8700K, manages two HD films at a time, or one 4K film that then comes in HD. With a slower one the picture gets smaller.

Nothing converted is stored. The server keeps a few minutes of a film in memory while someone watches it.

## See what your server uses

On the desktop, open **Settings → Server → Playback**. The page shows who watches what and how. Under **Converting with** it lists every device the server found, how fast it is, and what keeps it from being used. Choose **Test again** after a change. If other programs keep the machine busy meanwhile, the server repeats the test by itself in a quiet moment.

`ferrexctl hardware` tries the same from a shell and prints how fast each kind of conversion is. The sections below say how to run it on each platform.

```text
Intel graphics (renderD128 0000:00:02.0 8086:3e92)
    Intel iHD driver for Intel(R) Gen Graphics - 26.3.5 ()
    HD to H.264        14.8 times film speed
    HD to HEVC         5.6 times film speed
    4K HDR to 4K HDR   1.3 times film speed
    4K HDR to HD SDR   6.7 times film speed
    interlaced HD      13.6 times film speed
    HD from AV1        decoded by the processor
Processor with 8 threads
    HD to H.264        10.2 times film speed
    4K HDR to HD SDR   4.4 times film speed
```

AV1 is too new for many graphics devices. The processor then reads these films, and the device still does the rest.

### Hardware that was tried

How many times faster than the film each kind of conversion runs. The server measures its own hardware, so this only helps to choose some.

| Hardware | HD to H.264 | HD to HEVC | 4K HDR to 4K HDR | 4K HDR to HD SDR | Interlaced HD |
| --- | --- | --- | --- | --- | --- |
| Intel UHD 630 | 15 | 5.6 | 1.3 | 6.7 | 14 |
| AMD, the graphics inside a Ryzen 9 7950X | 7.4 | 11 | 2.8 | 3.1 | 7.3 |
| NVIDIA GeForce RTX 4070 Ti | 18 | 17 | 5.9 | 17 | 18 |
| Apple M2 Pro | 8.7 | 8.2 | 2.3 | 8.3 | 8.3 |
| Processor with 8 threads, a Core i7-8700K | 10 | – | – | 4.4 | – |
| Processor with 10 threads, an Apple M2 Pro | 32 | – | – | 11 | – |
| Processor with 32 threads, a Ryzen 9 7950X | 29 | – | – | 9.8 | – |

A dash means that the server does not test this on a processor. It can still do it.

Some films take longer than this, such as those with HLG colours or with Dolby Vision alone. The server counts that, and makes the picture smaller where it has to.

Newer Intel graphics, Intel Arc, AMD graphics cards and other NVIDIA cards have not been tried. They use the same drivers, and the server tests them before it relies on them.

## Docker

The image brings FFmpeg and the drivers for Intel and AMD graphics. The container only has to be given the device.

For Intel or AMD graphics:

```bash
docker compose -f docker-compose.yml -f docker-compose.graphics.yml up -d
```

For NVIDIA graphics, install NVIDIA's driver and the [NVIDIA Container Toolkit](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/install-guide.html) on the host first:

```bash
docker compose -f docker-compose.yml -f docker-compose.nvidia.yml up -d
```

A machine with both can use both files. `ferrexctl stack up` takes them from the environment: `FERREX_COMPOSE_FILES=docker-compose.graphics.yml`. Without Compose, add `--device /dev/dri` or `--gpus all` to `docker run`.

The server's account joins the groups that own the devices when the container starts. This also works with `PUID` and `PGID`. Two kinds of containers need the group from you:

- One started with `--user`: add `--group-add "$(stat -c %g /dev/dri/renderD128)"`.
- One that Podman runs without root: add `--group-add keep-groups`. Your own account has to be in the group.

To run the tests from a shell:

```bash
docker exec ferrex_media_server ferrex-entrypoint.sh ferrexctl hardware
```

Containers on a Mac cannot reach its graphics. [Run the server on the Mac itself](#mac) instead.

## Unraid

`/dev/dri` exists once Unraid has loaded the graphics driver. If it is missing, install the **Intel GPU TOP** or **Radeon TOP** plugin from Community Applications. For NVIDIA install the **Nvidia-Driver** plugin.

With the Compose stack, copy `docker-compose.graphics.yml` or `docker-compose.nvidia.yml` next to `docker-compose.yml` and start it as described for Docker.

With the container template, edit the container:

- **Intel and AMD:** choose **Add another Path, Port, Variable, Label or Device**, then the type **Device** and the value `/dev/dri`.
- **NVIDIA:** turn on the advanced view and add `--runtime=nvidia` to **Extra Parameters**. Add a variable `NVIDIA_VISIBLE_DEVICES` with the value `all`.

To run the tests from Unraid's terminal, with the name of your container:

```bash
docker exec ferrex ferrex-entrypoint.sh ferrexctl hardware
```

## NixOS

`services.ferrex` needs no settings for Intel and AMD graphics. The server's package brings FFmpeg and the drivers, and its account is in the `render` group. NVIDIA graphics need the machine's own driver:

```nix
nixpkgs.config.allowUnfree = true;
services.xserver.videoDrivers = [ "nvidia" ];
hardware.graphics.enable = true;
hardware.nvidia.open = true; # false for cards older than the GTX 16 series
```

To run the tests from a shell:

```bash
sudo -u ferrex ferrexctl hardware
```

## Linux without containers

Ferrex converts films with FFmpeg 7.1 or newer. On Debian and Ubuntu, install the build that the Docker image contains. It brings its own drivers for Intel and AMD:

```bash
release=trixie # Debian 13. Debian 12 is bookworm, Ubuntu 24.04 is noble.
file=jellyfin-ffmpeg8_8.1.3-2-${release}_amd64.deb
curl -fLO https://github.com/jellyfin/jellyfin-ffmpeg/releases/download/v8.1.3-2/$file
sudo apt install ./$file
```

Tell the server where it is:

```dotenv
FFMPEG_PATH=/usr/lib/jellyfin-ffmpeg/ffmpeg
FFPROBE_PATH=/usr/lib/jellyfin-ffmpeg/ffprobe
```

The server's account has to be in the group that owns `/dev/dri/renderD128`, which is usually `render`. Restart the server after `sudo usermod -aG render ACCOUNT`.

To run the tests from a shell, as that account:

```bash
sudo -u ACCOUNT ferrexctl hardware \
  --ffmpeg /usr/lib/jellyfin-ffmpeg/ffmpeg \
  --ffprobe /usr/lib/jellyfin-ffmpeg/ffprobe
```

On other distributions, install FFmpeg together with `intel-media-driver` for Intel or Mesa's VA-API driver for AMD.

## Mac

On Apple silicon the server uses the Mac's media engine when it runs on the Mac itself. Install the same FFmpeg build as on the other platforms:

```bash
folder=~/Library/Ferrex/ffmpeg
file=jellyfin-ffmpeg_8.1.3-2_portable_macarm64-gpl.tar.xz
curl -fLO https://github.com/jellyfin/jellyfin-ffmpeg/releases/download/v8.1.3-2/$file
mkdir -p $folder && tar -xf $file -C $folder
```

Then set `FFMPEG_PATH` and `FFPROBE_PATH` to `ffmpeg` and `ffprobe` in that folder. FFmpeg from Homebrew works too, but turns HDR into SDR on the processor.

To run the tests from a shell:

```bash
ferrexctl hardware --ffmpeg $folder/ffmpeg --ffprobe $folder/ffprobe
```

## When a device is not used

| What the page says | What to do |
| --- | --- |
| `/dev/dri/renderD128 does not exist here` | Give the container the device, as described above. Without a container, the kernel has not loaded the driver. |
| `This account may not open …` | Add the server's account to the group that the message names, then restart the server. |
| `Its driver is missing or too old` | Install the driver that the message names. The packages above bring it along. |
| `NVIDIA's video libraries are missing or too old` | Update NVIDIA's driver. In a container, check that the NVIDIA Container Toolkit is installed and that `NVIDIA_DRIVER_CAPABILITIES` contains `video`. |
| `The server or the whole machine stopped while it was tried` | Update the graphics driver. If nothing changes, delete `hardware.json` and restart the server, which then tries the device once more. The file is in `/app/cache/transcode` in a container, and otherwise in the folder that `TRANSCODE_CACHE_DIR` names. |
| `rests after failures` | The device failed while someone watched, so the next films go elsewhere for ten minutes. If it happens again, look for messages of the graphics driver in the kernel's log. |

**Limits** on the same page turn conversion off, set how many films are converted at the same time, and set the largest picture.

## When a Dolby Vision film is converted although the TV can show it

A TV box can send Dolby Vision and HDR only in some output modes, and it tells Ferrex what the present one carries. In any other mode HDR10 films lose their HDR, and films in nothing but Dolby Vision are converted.

1. Let the TV's HDMI input take the full data rate. LG calls that **HDMI Deep Color**, under **General → Devices → HDMI Settings**, and it has to be **4K**. Samsung calls it **HDMI UHD Color**, and Sony the **Enhanced** signal format.
2. Choose a mode with Dolby Vision on the box. On an NVIDIA Shield these are marked **Dolby Vision Ready**, under **Settings → Device Preferences → Display & Sound → Resolution**.
