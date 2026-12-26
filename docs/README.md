# Ferrex documentation

[docs.ferrexmedia.org](https://docs.ferrexmedia.org/) is the [Starlight](https://starlight.astro.build/) site. Edit [the guides](src/content/docs/) here. [Writing and testing documentation](https://docs.ferrexmedia.org/developer/documentation/) explains page structure, redirects and the generated settings reference.

## Preview changes

From the repository root on Linux, use either Nix development shell.

```sh
nix develop .#server
just docs-install
just docs-dev
```

Open the local address in the output. Stop with Ctrl+C. Before submitting, run the following commands.

```sh
just docs-check
just docs-build
just docs-preview
```

Without Nix, use Node.js 24 and Corepack. Run these commands **inside `docs/`** so Corepack reads the [pnpm version](package.json).

```sh
cd docs
corepack pnpm install --frozen-lockfile
corepack pnpm run check
corepack pnpm run build
corepack pnpm run preview
```

The build writes `docs/dist/` and [checks links](scripts/check-links.mjs) in the built HTML, including local targets, fragments and repository paths. It also checks documentation URLs in READMEs, Help, issue forms and package metadata offline. Verify third-party links manually. Every night, and when started by hand on `main`, [CI](../.github/workflows/ci.yml) saves the checked `ferrex-docs` artifact for seven days. Serve its contents at the root of `https://docs.ferrexmedia.org/`. Publishing is separate.

## How the changelog stays current

The [changelog](https://docs.ferrexmedia.org/release/changelog/) and [full Markdown download](https://docs.ferrexmedia.org/changelog.md) update at site build time. Use a full Git checkout, as in [CI](../.github/workflows/ci.yml). The [generator](scripts/changelog.mjs) reads the [archive](../CHANGELOG.md) and adds first-parent changes after its checkpoint. If a public import changed commit IDs, the build looks for the commit that introduced the checkpoint. Source archives and shallow clones missing the checkpoint show the saved history.

The generator uses exact version refs when available. To add versions to a public checkout, set `FERREX_DOCS_RELEASES` to the absolute path of an exported `releases.json` with `commit` and `version` fields per release. A revision without a version keeps its short commit ID. The build writes only to the docs output. It never commits a new version or changes package inputs.

## Link to a guide

Use full URLs with a trailing slash from the project website, apps and READMEs. Prefer the guide URL over a heading that may change.

| Topic | Destination |
| --- | --- |
| Getting started | [Choose a player](https://docs.ferrexmedia.org/start/players/) · [Connect](https://docs.ferrexmedia.org/start/) · [Install a server](https://docs.ferrexmedia.org/install/) |
| Playback | [Search and watch](https://docs.ferrexmedia.org/start/playback/) · [Move between screens](https://docs.ferrexmedia.org/start/devices/) · [Watch parties](https://docs.ferrexmedia.org/start/watch-parties/) |
| Discovery | [Explore connections](https://docs.ferrexmedia.org/start/connections/) · [Build a collection from an idea](https://docs.ferrexmedia.org/start/collections/#build-a-collection-from-an-idea) |
| Organizing a library | [Collections](https://docs.ferrexmedia.org/start/collections/) · [Channels](https://docs.ferrexmedia.org/start/channels/) |
| Running a server | [Console](https://docs.ferrexmedia.org/operator/console/) · [Libraries](https://docs.ferrexmedia.org/operator/libraries/) · [Remote access](https://docs.ferrexmedia.org/operator/direct-remote-access/) · [Conversion](https://docs.ferrexmedia.org/operator/conversion/) · [Notifications and API keys](https://docs.ferrexmedia.org/operator/connections/) |
| What’s new | [Changelog](https://docs.ferrexmedia.org/release/changelog/) |
| Contributing | [Development](https://docs.ferrexmedia.org/developer/) · [API](https://docs.ferrexmedia.org/reference/api/) |

The short Markdown files alongside this README preserve older repository links. The detailed [client](client-contracts.md), [channel](channels-api.md) and [collection](collections-api.md) contracts live here alongside the site.
