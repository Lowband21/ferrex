# Ferrex website

[ferrexmedia.org](https://ferrexmedia.org/) introduces Ferrex and helps people start a server or connect to one. The Rust executable uses Dioxus to render static HTML. The [server console](../ferrex-web/) and [documentation](../../docs/) have their own builds.

## Run it

Use the workspace Rust toolchain, Python 3.10 or later and [just](https://just.systems/). From the repository root, run

```sh
just site-check
just site-preview
```

Open [the preview](http://127.0.0.1:8080/) and [setup guide](http://127.0.0.1:8080/get-started/). Stop the server with Ctrl+C. `just site-build` replaces `crates/ferrex-site/dist/`. The equivalent build command is `cargo run --locked -p ferrex-site`. Serve this directory at the root of a domain. The Python preview serves the site with the global response headers, 404 page and video byte ranges. Cloudflare adds the host-specific headers, legacy redirects and current player downloads. The local server lets a player request a section of a video when seeking.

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
- The Devices images place the native Android TV dialog over a movie still. The Story images pair the player controls with frames from a test movie. The room scenes are illustrations, with original 3D sets, animation and generated artwork. The short film is silent. Inter ships with its [font license](assets/OFL.txt). The generator copies the shared [Ferrex wordmark and icons](../../design/assets/brand/). The [project trademark policy](../../.github/TRADEMARKS.md) applies to the Ferrex brand.

## Change the featured film

The home page, dialog and fallback link share one definition in [src/film.rs](src/film.rs). Update the title, runtime in whole seconds, accessible description, note, posters and file stem together. For a stem of `evening`, supply these exports in `assets/` before the build.

- `evening-wide.mp4` and `evening-wide.webm` use 16:9 framing. `evening-tall.mp4` and `evening-tall.webm` use 9:16 framing. Both edits share timing. The browser fetches one file on play.
- Use H.264 with the index at the front of the MP4 and VP9 for WebM. For a film with sound, use AAC and Opus respectively. Set `CAPTIONS` to `Some("evening.en.vtt")` for timed English WebVTT captions.
- Keep each export below the [Pages asset limit](https://developers.cloudflare.com/pages/platform/limits/). A 50-second film at 3.2 Mbit/s plus 144 kbit/s stereo takes about 20 MiB. Keep full-quality masters outside the site. The screenshots and the six-second film fit within 512 KiB per file. For larger films, stage verified exports as build inputs before running the generator or confirm that the repository accepts the delivery files.
- If the exports ship in Git, update the four movie exceptions in the [root ignore file](../../.gitignore) to match their exact names. Remove the old files. Keep source footage and edits outside this folder.
- Run the browser tests with both orientations. Check the captions and final frame against the master. The static check verifies both file formats. The browser tests compare the displayed time with the actual playback duration and load captions when supplied.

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

The generator produces static HTML and media. `pages/pack.py` adds a [Pages Function](https://developers.cloudflare.com/pages/functions/advanced-mode/) and limits its [routes](https://developers.cloudflare.com/pages/functions/routing/) to the setup guide and four movie files. Requests to these routes count toward Functions usage. The homepage, artwork, documentation redirects and captions are static.

- On `/get-started/`, `pages/releases.js` reads the [public GitHub releases](https://docs.github.com/en/rest/releases/releases#list-releases) with a 1.5 second timeout and requests five minutes of edge caching. The [HTML rewriter](https://developers.cloudflare.com/workers/runtime-apis/html-rewriter/) enables only packages listed in `src/setup.rs` that have been uploaded with a checksum file. A numbered weekly release takes priority. Until one is available, a published nightly is identified as a prerelease. The build guides and GitHub Releases link work on a plain static host or when the listing is unavailable. The browser needs no script for downloads.
- For movies, `pages/video.js` streams the requested byte range from the same deployment so a viewer can seek without waiting for the entire file. Neither handler requires credentials or a separate storage service.

To test the Pages package locally, run the build command above and then `wrangler pages dev crates/ferrex-site/dist --ip 127.0.0.1 --port 8434`. Run `python crates/ferrex-site/trial.py --origin http://127.0.0.1:8434` from another shell. Running `just site-build` again will replace the package with the plain static site.

### Preview and publish

1. Build the website on the project’s Pages URL before attaching a public domain. For an existing project, use a preview deployment. Check the deployment’s commit against the intended release. The website CI job also saves its checked static files as `ferrex-site` on main. Run `python crates/ferrex-site/trial.py --origin https://YOUR-PROJECT.pages.dev` against the deployed preview. This also checks the redirect destinations, crawler policy, sitemap and social card.
2. Check `/` and `/get-started/` on desktop and phone. Check the player links against the public assets and checksums for the indicated release. Play the video, seek near the end and check the keyboard controls and 4K images. Verify `/install/compose/` and `/operator/conversion/` redirect to the same paths on the docs host. An unknown address should return the Ferrex 404 page with status 404. The Pages URL should return `X-Robots-Tag: noindex`.
3. Record the previous domain attachment and DNS records. Attach `ferrexmedia.org` through the project's [Custom domains](https://developers.cloudflare.com/pages/configuration/custom-domains/) settings. Confirm that the proposed DNS record points to the verified Pages hostname. The Pages API alone leaves DNS unchanged. Verify HTTPS, the website and setup path, the social image and the existing documentation domain. Repeat the browser check with `--origin https://ferrexmedia.org`. The public homepage should be indexable. Preserve any existing `www` redirect at the zone level.
4. For a content regression, [roll back](https://developers.cloudflare.com/pages/configuration/rollbacks/) to the previous successful production deployment and repeat the checks. For a first cutover or routing error, restore the previous domain attachment and DNS records instead. Keep the prior origin available until checks pass.

Cloudflare reads `_headers`, `_redirects`, `_routes.json` and `_worker.js` from the built root. The redirect list covers the guide sections formerly published at the main domain, including Markdown changelog downloads.
