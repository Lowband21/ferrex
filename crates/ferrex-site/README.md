# Ferrex website

[ferrexmedia.org](https://ferrexmedia.org/) introduces Ferrex and helps people start a server or connect to one. The Rust executable uses Dioxus to render static HTML. The [server console](../ferrex-web/) and [documentation](../../docs/) have their own builds.

## Run it

Use the workspace Rust toolchain, Python 3.10 or later and [just](https://just.systems/). From the repository root, run

```sh
just site-check
just site-preview
```

Open [the preview](http://127.0.0.1:8080/) and [setup guide](http://127.0.0.1:8080/get-started/). Stop the server with Ctrl+C. `just site-build` replaces `crates/ferrex-site/dist/`. The first build downloads about 45 MiB of film assets. The build checks their SHA-256 digests on every run. For a manual build run `python3 crates/ferrex-site/media.py` and then `cargo run --locked -p ferrex-site`. Serve this directory at the root of a domain. The Python preview serves the site with the global response headers, 404 page and video byte ranges. Cloudflare adds the host-specific headers, legacy redirects and current player downloads. The local server lets a player request a section of a video when seeking.

To repeat the browser tests in an isolated Python environment after a build, run

```sh
python3 -m venv /tmp/ferrex-site-tests
. /tmp/ferrex-site-tests/bin/activate
python -m pip install playwright==1.66.1
python -m playwright install
python crates/ferrex-site/trial.py
```

On a new Linux runner, [install the browser dependencies](https://playwright.dev/python/docs/ci) too. Pass `--screenshots DIR` to save desktop and phone views outside the published folder.

## Edit the pages

- `src/home.rs` and `src/setup.rs` contain the page components. `src/shell.rs` owns navigation, common links and metadata. Keep installation details in the [guides](../../docs/src/content/docs/).
- `src/main.rs` lists the page assets and calls `src/film.rs` for the featured movie. Put finished files in `assets/` and include their names in the corresponding module. Keep the folder free of source media, account data and build output.
- Only the optional movie viewer uses JavaScript. The pages, screenshot selectors, video link and setup paths work without it. Keep movie files and 4K views out of the initial download.
- The first Connections example uses original illustrations for three real films. The Themes and Film details tabs use a fictional library, as do the other player views. The [sample server console and direct access diagram](../../docs/readme/) come from the repository tour and are copied into the site at build time.
- The Devices images place the native Android TV dialog over a movie still. The Story images pair the player controls with frames from a test movie. The room scenes are illustrations, with original 3D sets, animation and generated artwork. The 62-second film *See you at eight* uses staged playback with sample titles. The score is an edit of the finale from Dvořák’s String Quartet No. 12, performed by the Musopen String Quartet ([recording and public-domain dedication](https://commons.wikimedia.org/wiki/File:Dvo%C5%99%C3%A1k_-_String_Quartet_No._12_in_F_major,_Op._96_%27American%27_-_IV._Finale._Vivace_ma_non_troppo_%28Musopen_String_Quartet%29.flac)). Inter ships with its [font license](assets/OFL.txt). The generator copies the shared [Ferrex wordmark and icons](../../design/assets/brand/). The [project trademark policy](../../.github/TRADEMARKS.md) applies to the Ferrex brand.

## Change the featured film

The hero link and the play button on the artwork open the same film. All screens play the entire 1920 × 1080 composition. The phone has its own cover image. The native player starts only on request. It prefers the MP4, with a WebM version for browsers without H.264. With scripting disabled both links open the MP4 directly.

1. Prepare a fast-start H.264/AAC MP4, a VP9/Opus WebM and a timed English WebVTT file. Keep the picture and soundtrack identical between formats. Leave room beneath the [25 MiB Pages limit](https://developers.cloudflare.com/pages/platform/limits/). Store only public delivery copies in the film archive. Keep the masters private.
2. Use a new path for each edit. The current [build inputs](https://ferrex-site-films.pages.dev/quartet-87f23257/ferrex-quartet-wide.mp4) live in a dedicated Pages project. Update the exact URL, byte lengths and SHA-256 digests in [media.py](media.py). The downloaded files in `assets/` stay out of Git. A checkout with matching files staged can build offline. The published site serves the verified copies from its own domain.
3. Update the title, stem, running time, accessible description, music credit and captions in [src/film.rs](src/film.rs) and `assets/`. Update the expected cues and times in [check.py](check.py) and [trial.py](trial.py). Test both links, keyboard focus, seeking, the last cue, native controls and both phone orientations.
4. Retain the old inputs to support rollbacks. A failed download or digest check stops the build. To recover a cold build, stage copies that match the pinned digests or restore the archive.

## Cloudflare Pages

Use a dedicated [Pages project for this site in the monorepo](https://developers.cloudflare.com/pages/configuration/monorepos/). Leave the project and custom domain for [Ferrex Docs](https://docs.ferrexmedia.org/) unchanged.

| Git integration setting | Value |
| --- | --- |
| Repository | `Lowband21/ferrex` |
| Production branch | `main` |
| Framework preset | None |
| Root | Repository root |
| Build command | `bash crates/ferrex-site/pages/build.sh` |
| Build output directory | `crates/ferrex-site/dist` |
| Environment | `SKIP_DEPENDENCY_INSTALL=1` |
| Include build paths | `crates/ferrex-site/*`, `design/assets/brand/*`, `docs/readme/console.webp`, `docs/readme/direct.svg`, `Cargo.toml`, `Cargo.lock` |

Use the current [Linux build image](https://developers.cloudflare.com/pages/configuration/build-image/). The build script uses Cargo when present. On a Pages x86-64 image without Cargo it verifies a pinned rustup installer and installs a minimal toolchain in a temporary directory. The build needs no Ferrex server, media library or API keys.

The generator produces static HTML and media. `pages/pack.py` adds a [Pages Function](https://developers.cloudflare.com/pages/functions/advanced-mode/) and limits its [routes](https://developers.cloudflare.com/pages/functions/routing/) to the setup guide and two movie files. Requests to these routes count toward Functions usage. The homepage, artwork, documentation redirects and captions are static.

- On `/get-started/`, `pages/releases.js` reads the [latest GitHub release](https://docs.github.com/en/rest/releases/releases#get-the-latest-release) and the one tagged `nightly` with a 1.5 second timeout and requests five minutes of edge caching. The [HTML rewriter](https://developers.cloudflare.com/workers/runtime-apis/html-rewriter/) enables only packages listed in `src/setup.rs` that have been uploaded with a checksum file. A numbered weekly release takes priority. Until one is available, a published nightly is identified as a prerelease. The build guides and GitHub Releases link work on a plain static host or when the listing is unavailable. The browser needs no script for downloads.
- For movies, `pages/video.js` passes complete files through native streams. Pages may ignore a `Range` header, so the first seek at an edge stores a complete copy in the [Cache API](https://developers.cloudflare.com/workers/runtime-apis/cache/). The cache key includes the file’s SHA-256 digest. Further seeks can use the cached bytes. If the cache is unavailable, the handler reads a single size-limited movie to return the requested section. Playback needs no storage credentials. The film archive is used only at build time.

To test the Pages package locally, run the build command above and then `wrangler pages dev crates/ferrex-site/dist --ip 127.0.0.1 --port 8434`. Run `python crates/ferrex-site/trial.py --origin http://127.0.0.1:8434` from another shell. Running `just site-build` again will replace the package with the plain static site.

### Preview and publish

1. Build the website on the project’s Pages URL before attaching a public domain. For an existing project, use a preview deployment. Check the deployment’s commit against the intended release. The website CI job also saves its checked static files as `ferrex-site` on main. Run `python crates/ferrex-site/trial.py --origin https://YOUR-PROJECT.pages.dev` against the deployed preview. This also checks the redirect destinations, crawler policy, sitemap and social card. The test downloads both movies and compares open-ended range responses with the original bytes.
2. Check `/` and `/get-started/` on desktop and phone. Check the player links against the public assets and checksums for the indicated release. Play the showcase from both controls, enable English captions, seek near the end and check the keyboard controls and 4K images. Verify `/install/compose/` and `/operator/conversion/` redirect to the same paths on the docs host. An unknown address should return the Ferrex 404 page with status 404. The Pages URL should return `X-Robots-Tag: noindex`.
3. Record the previous domain attachment and DNS records. Attach `ferrexmedia.org` through the project's [Custom domains](https://developers.cloudflare.com/pages/configuration/custom-domains/) settings. Confirm that the proposed DNS record points to the verified Pages hostname. The Pages API alone leaves DNS unchanged. Verify HTTPS, the website and setup path, the social image and the existing documentation domain. Repeat the browser check with `--origin https://ferrexmedia.org`. The public homepage should be indexable. Preserve any existing `www` redirect at the zone level.
4. For a content regression, [roll back](https://developers.cloudflare.com/pages/configuration/rollbacks/) to the previous successful production deployment and repeat the checks. For a first cutover or routing error, restore the previous domain attachment and DNS records instead. Keep the prior origin available until checks pass.

Cloudflare reads `_headers`, `_redirects`, `_routes.json` and `_worker.js` from the built root. The redirect list covers the guide sections formerly published at the main domain, including Markdown changelog downloads.
