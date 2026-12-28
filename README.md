<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="design/assets/brand/ferrex-dark.svg">
    <img src="design/assets/brand/ferrex.svg" alt="Ferrex" width="282">
  </picture>
</h1>

Ferrex is a self-hosted media server with native players for desktop, Android, Android TV and iPhone. Keep films and series on your own storage, browse them from the couch and resume on another screen.

[Documentation](https://docs.ferrexmedia.org/) · [Install the server](https://docs.ferrexmedia.org/install/) · [Choose a player](https://docs.ferrexmedia.org/start/players/) · [Changelog](https://docs.ferrexmedia.org/release/changelog/) · [Contribute](.github/CONTRIBUTING.md)

## Watch your library

- [Search for titles and people](https://docs.ferrexmedia.org/start/playback/), pick audio and subtitles, and [move playback between screens](https://docs.ferrexmedia.org/start/devices/).
- [Revisit a scene with Story](https://docs.ferrexmedia.org/start/story/), follow a phrase across episodes or make a cut without losing your place.
- [Explore shared credits](https://docs.ferrexmedia.org/start/connections/) or find a film that fits two people’s picks.
- [Build collections](https://docs.ferrexmedia.org/start/collections/) from individual picks, filters or a description when the server has discovery enabled.
- [Make a channel](https://docs.ferrexmedia.org/start/channels/) that alternates between series, or plan a fixed movie night.
- [Host a watch party](https://docs.ferrexmedia.org/start/watch-parties/) with a shared queue and separate viewing histories.

Ferrex is in active development. Check [platform requirements](https://docs.ferrexmedia.org/start/players/) and the assets on [GitHub Releases](https://github.com/Lowband21/ferrex/releases) for your build. Use the [server console](https://docs.ferrexmedia.org/operator/console/) in a browser or on desktop to monitor streams and correct library matches. Watch in a native player.

## Start a server with Docker Compose

On an x86-64 host, download the Compose file into an empty folder.

```sh
curl -fLO https://raw.githubusercontent.com/Lowband21/ferrex/main/docker-compose.yml
```

In `docker-compose.yml`, replace `./media` with your media folder. Keep `:/media:ro` so the mount stays read-only. Set `PUID` and `PGID` to a user and group that can read those files. The container includes PostgreSQL and FFmpeg. Keep `./config` on local storage.

```sh
docker compose up -d
docker compose logs -f ferrex
```

The first download is about 700 MB and can take a few minutes to unpack. Copy the setup code and press Ctrl+C to leave the log. Open [the console](http://localhost:3000) on the host or use the server's LAN address. Create the first administrator, [add a library](https://docs.ferrexmedia.org/operator/libraries/) and [connect a player](https://docs.ferrexmedia.org/start/).

You can [configure the server](https://docs.ferrexmedia.org/operator/configuration/) in the console or a file. The [settings reference](https://docs.ferrexmedia.org/operator/settings/) lists defaults and environment variables. Ferrex keeps [accounts and libraries on disk](https://docs.ferrexmedia.org/operator/server-folder/) to help recover from a lost database.

See [installation guides](https://docs.ferrexmedia.org/install/) for NAS systems, NixOS and other database options. Before opening remote access, review [server access](https://docs.ferrexmedia.org/operator/auth-security/), [backups](https://docs.ferrexmedia.org/operator/backups/) and [direct connections](https://docs.ferrexmedia.org/operator/direct-remote-access/).

## Develop

Start with the [developer guide](https://docs.ferrexmedia.org/developer/), [architecture](https://docs.ferrexmedia.org/developer/architecture/) or [documentation source](docs/README.md). Read the [contribution guide](.github/CONTRIBUTING.md) and [code of conduct](.github/CODE_OF_CONDUCT.md). [Report security issues privately](.github/SECURITY.md).

## License

Ferrex is available under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).

This product uses the TMDB API but is not endorsed or certified by TMDB. See [Trademarks](.github/TRADEMARKS.md).
