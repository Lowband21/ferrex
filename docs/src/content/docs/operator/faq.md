---
title: Common questions
description: Troubleshoot first sign-in, missing libraries, playback, permissions and server configuration.
sidebar:
  order: 13
  label: FAQ
---

## Why does my browser show a console?

The browser manages the server. Use a [native player](/start/players/) to watch. If a server built from source says it has no browser console, use the desktop console or [serve the web build](/developer/#run-the-server).

## Where is my setup code?

For Compose, run `docker compose logs ferrex`. Use the latest code. A configured setup token takes its place, including on [NixOS](/install/nixos/). If an existing server unexpectedly asks for setup, check the [server folder and database](/operator/server-folder/) before creating an account.

## What’s the default server port?

TCP `3000`, for example `http://nas:3000`. In a container, change the host port on the left of the mapping, such as `8080:3000`. On NixOS, set `services.ferrex.port`. For other installations, see **Network → Port** in the [console](/operator/console/). [Direct access](/operator/direct-remote-access/) uses a separate UDP listener.

## Where do I configure environment variables?

Most installations need none. The [console](/operator/console/) lets you change unlocked settings. Set [environment variables](/operator/settings/) in the service or container configuration to lock values.

For the [development stack](/developer/#development-stack), `just config` creates `.env` from [the template](https://github.com/Lowband21/ferrex/blob/main/.env.example). A server using that file reads `SERVER_PORT` and `SERVER_HOST`. See [configuration and precedence](/operator/configuration/).

## Why is my library empty?

Check **Libraries** for the scan status and folder path, then **Review** for files that couldn't be read or matched. If only one account is affected, check its library access in **People**. See [libraries and matching](/operator/libraries/).

## Why are films behind symbolic links missing?

A link can lead outside a library's permissions. Ferrex skips symbolic links and lists the affected folders under **Review → Cannot be read**. [Add the actual media folder](/operator/libraries/#add-and-scan) to the library.

## Do I need to install a video player?

Ferrex's desktop packages include mpv. If playback fails, check the [player requirements](/start/players/#desktop) and the server's [conversion status](/operator/conversion/#see-what-your-server-uses).

## Where does desktop playback work?

[Compare Linux, Windows and Apple silicon](/start/players/#desktop), including graphics and HDR requirements.

## How do I play on another device?

[Move or add a screen](/start/devices/) signed in to your account. To continue later, use [Resume](/start/playback/#play-or-resume).

## How do I invite someone to watch with me?

[Start a watch party](/start/watch-parties/) for people with their own accounts on your server.

## How do we keep watching together?

[Add movies, episodes or channels to the queue](/start/watch-parties/#plan-the-next-few-titles).

## What if one screen falls behind?

Try **Resync here** on that screen. See [party troubleshooting](/start/watch-parties/#if-a-screen-falls-behind).

## How do I adjust server logging verbosity?

Open **All settings → Log → Detail**. The [log level](/operator/settings/#log) changes immediately. For the development stack, use `ferrexctl stack up --rust-log debug`. Review reports for private names, paths and addresses before sharing.

## Is there a quick way to try Ferrex without real media?

[Demo mode](/operator/demo-mode/) creates a disposable library with placeholder files. Playback requires real media.

## Where can I find help with a source build?

See the [developer setup](/developer/), [SQLx workflow](/developer/sqlx-postgres-workflow/) and [player UI tests](/developer/ui-testing-workflow/).

## Where can I report issues or check known issues?

Search [GitHub Issues](https://github.com/Lowband21/ferrex/issues) and include the client, server version and steps to reproduce. [Report vulnerabilities privately](/reference/project-policies/#security-policy).
