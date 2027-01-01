"""Exercise the exported website. Run with Python and Playwright installed."""

import argparse
import re
from pathlib import Path
from threading import Thread
from urllib.parse import urlsplit
from urllib.request import Request, urlopen

from playwright.sync_api import expect, sync_playwright

from media import FILES, verify
from preview import Website, preview


class Files(Website):
    def log_message(self, *_):
        pass


def ready(page):
    page.evaluate("document.fonts.ready")
    page.evaluate("new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))")


def bounds(page, *, scripts=True):
    if scripts:
        ready(page)
    wide = page.evaluate("""() => {
        const bad = [];
        if (document.documentElement.scrollWidth > innerWidth + 1) bad.push('body');
        for (const node of document.querySelectorAll('h1, h2, p, label, nav a, main a, dt, dd, li, img, .expand')) {
            const r = node.getBoundingClientRect();
            if (r.width && (r.left < -1 || r.right > innerWidth + 1))
                bad.push(node.outerHTML.slice(0, 90));
        }
        for (const mark of document.querySelectorAll('.expand')) {
            const r = mark.getBoundingClientRect();
            if (!r.width) continue;
            for (const label of mark.closest('fieldset').querySelectorAll('label')) {
                if (label.getBoundingClientRect().right > r.left) bad.push(label.outerHTML);
            }
        }
        return bad;
    }""")
    assert not wide, (page.url, page.viewport_size, wide)


def capture(page, out, name, target=None):
    if not out:
        return
    if target:
        page.locator(target).evaluate("n => n.scrollIntoView({block:'center'})")
    else:
        page.evaluate("scrollTo(0,0)")
    page.mouse.move(0, 0)
    ready(page)
    page.screenshot(path=out / f"{name}.jpg", type="jpeg", quality=92)


def check_seeking(page, viewer):
    # Check both formats, including the WebM fallback for browsers without H.264.
    mp4 = viewer.locator("a").evaluate("a => a.href")
    for url in [mp4, mp4.removesuffix(".mp4") + ".webm"]:
        probe = page.request.get(url, headers={"Range": "bytes=0-7"})
        assert probe.status == 206 and len(probe.body()) == 8, (url, probe.status)
        assert probe.headers["content-range"].startswith("bytes 0-7/")
        if url.endswith(".mp4"):
            assert probe.body()[4:8] == b"ftyp"
        else:
            assert probe.body()[:4] == bytes.fromhex("1a45dfa3")


def check_release_choice(browser):
    """Exercise the Pages selector against fixtures without a network request."""
    page = browser.new_page()
    page.add_script_tag(path=Path(__file__).parent / "pages" / "releases.js")
    choices = page.evaluate("""async () => {
        const file = "ferrex-tv.apk";
        window.playerFiles = [file];
        const row = (tag, day = "01") => ({
            tag_name: tag, draft: false, prerelease: tag === "nightly",
            published_at: "2025-04-" + day + "T15:00:00Z",
            assets: [file, "SHA256SUMS"].map(name => ({
                state: "uploaded", size: 128, name,
                browser_download_url: releases + "/download/" + tag + "/" + name,
            })),
        });
        const daily = row("nightly"), first = row("v2.3.0"), next = row("v2.4.0", "08");
        const wrong = row("v2.5.0", "15");
        wrong.assets[0].browser_download_url = "https://example.org/other.apk";
        // Include the actual fetch options. An unsupported redirect mode
        // makes the whole guide silently fall back, even with a valid release.
        window.fetch = async (url, options) => {
            const name = url.replace("https://api.github.com/repos/Lowband21/ferrex/releases/", "");
            if (!(name in answers) || options.redirect !== "manual") throw new TypeError("Unexpected release request");
            return new Response(JSON.stringify(answers[name] ?? {}), { status: answers[name] ? 200 : answers.missing });
        };
        let answers = { latest: null, "tags/nightly": daily, missing: 404 };
        const live = await publishedBuilds();
        answers = { latest: next, "tags/nightly": daily };
        const both = await publishedBuilds();
        // A refused request says nothing about the weekly release: offer no nightly in its place.
        answers = { latest: null, "tags/nightly": daily, missing: 403 };
        const refused = await publishedBuilds();
        window.fetch = async () => new Response(JSON.stringify(daily), {
            status: 302, headers: { Location: "https://example.org/elsewhere" },
        });
        const redirected = await publishedBuilds();
        window.fetch = async () => { throw new TypeError("Offline"); };
        const offline = await publishedBuilds();
        const tv = row("v3.0.0");
        tv.assets.shift();
        const add = name => tv.assets.push({
            state: "uploaded", size: 321, name,
            browser_download_url: releases + "/download/v3.0.0/" + name,
        });
        playerFiles.push("ferrex-webos.json", "ferrex-player-webos-arm.ipk");
        add("ferrex-webos.json");
        if (chooseBuilds([tv]).selected) throw new Error("orphaned TV list");
        add("ferrex-player-webos-arm.ipk");
        if (chooseBuilds([tv]).selected) throw new Error("missing TV media sources");
        add("ferrex-webos-media.tar.gz");
        if (!chooseBuilds([tv]).selected) throw new Error("complete TV release missing");
        const rows = [
            [daily], [first], [daily, next, first], [wrong, daily],
            [{ ...first, draft: true }, { ...next, assets: next.assets.slice(0, 1) }],
            [row("v0.1.2-alpha"), { ...daily, prerelease: false }],
            [{ ...row("nightly-2.3.0"), prerelease: true }],
        ].map(chooseBuilds);
        return [...rows, live, both, refused, redirected, offline].map(({ selected, alternative }) =>
            [selected?.tag ?? null, Boolean(alternative)]
        );
    }""")
    assert choices == [
        ["nightly", False], ["v2.3.0", False], ["v2.4.0", True],
        ["nightly", False], [None, False], [None, False], [None, False],
        ["nightly", False], ["v2.4.0", True], [None, False], [None, False], [None, False],
    ], choices
    page.close()


def check_downloads(page):
    base = "https://github.com/Lowband21/ferrex/releases"
    section = page.locator("#players")
    offers = section.locator("a.download:visible")
    fallback = section.locator("[data-release=fallback]")
    expect(section.locator("dd a.inline")).to_have_count(6)
    expect(section.locator("[data-package]")).to_have_count(8)
    if not offers.count():
        expect(fallback).to_be_visible()
        expect(fallback.locator("a")).to_have_attribute("href", base)
        return
    expect(fallback).not_to_be_visible()
    notes = section.locator("[data-release=notes]")
    expect(notes).to_be_visible()
    tag = notes.get_attribute("href").removeprefix(base + "/tag/")
    assert re.fullmatch(r"nightly|v\d+\.\d+\.\d+", tag), tag
    expected = "Nightly prerelease" if tag == "nightly" else f"Weekly release {tag}"
    expect(section.locator("[data-release=edition]")).to_have_text(expected)
    for link in offers.all():
        name = link.get_attribute("data-package")
        expect(link).to_have_attribute("href", f"{base}/download/{tag}/{name}")


def check_scene(page, out, suffix):
    # Start from the link with the keyboard and exercise both ways out.
    button = page.locator(".play-scene")
    viewer = page.locator("#screening")
    film = viewer.locator("video")
    expect(viewer).not_to_be_visible()
    assert not film.evaluate("v => v.currentSrc || v.autoplay || v.poster || v.textTracks.length")
    seconds = int(button.get_attribute("data-seconds"))
    duration = f"{seconds // 60}:{seconds % 60:02d}"
    expect(button).to_have_text(duration)
    button.focus()
    page.keyboard.press("Enter")
    expect(viewer).to_be_visible()
    page.wait_for_function("""() => {
        const v = document.querySelector('#screening video');
        return v.error || (v.readyState >= 2 && v.currentTime > 0.05);
    }""")
    state = film.evaluate("""v => ({
        src: v.currentSrc, w: v.videoWidth, h: v.videoHeight, muted: v.muted,
        mp4: v.canPlayType('video/mp4; codecs="avc1.640028, mp4a.40.2"'),
        duration: v.duration, error: v.error && [v.error.code, v.error.message]
    })""")
    assert not state.get("error") and not state["muted"], state
    assert (state["w"], state["h"]) == (1920, 1080), state
    assert seconds == 62 and abs(state["duration"] - seconds) < 0.5, state
    expected = "mp4" if state["mp4"] else "webm"
    assert state["src"].endswith(f"/ferrex-quartet-wide.{expected}"), state
    expect(page.locator("#film-name")).to_have_text(f"See you at eight · {duration}")
    expect(film).to_have_attribute("poster", film.get_attribute("data-poster"))
    film.evaluate("v => v.querySelector('track').track.mode = 'showing'")
    page.wait_for_function("""() => {
        const track = document.querySelector('#screening track');
        return track.readyState === 2 && track.track.cues.length === 24;
    }""")
    print("User-initiated clip", state)
    film.evaluate("v => { v.pause(); v.currentTime = 22.8; }")
    page.wait_for_function("""() => {
        const v = document.querySelector('#screening video');
        const cue = v.querySelector('track').track.activeCues?.[0];
        return !v.seeking && cue?.line === 0 && cue.text.includes('Nine passengers');
    }""")
    bounds(page)
    if out:
        page.screenshot(path=out / f"scene{suffix}.jpg", type="jpeg", quality=92)
    viewport = page.viewport_size
    if viewport["width"] < viewport["height"]:
        page.set_viewport_size({"width": viewport["height"], "height": viewport["width"]})
        bounds(page)
        box = film.bounding_box()
        assert box["height"] > viewport["width"] * .8, box
        for control in (viewer.locator("a"), viewer.locator("button")):
            rect = control.bounding_box()
            assert rect["y"] + rect["height"] <= box["y"] + 1, rect
        assert film.evaluate("v => v.currentSrc") == state["src"]
        page.set_viewport_size(viewport)
    if page.context.browser.browser_type.name == "chromium":
        check_seeking(page, viewer)
    film.evaluate("v => { v.currentTime = v.duration - 1; }")
    page.wait_for_function("""() => {
        const v = document.querySelector('#screening video');
        return !v.seeking && v.readyState >= 2 && Math.abs(v.duration - 1 - v.currentTime) < .25;
    }""")
    expect(film.locator("track")).to_have_attribute("srclang", "en")
    page.wait_for_function("""() => {
        const cue = document.querySelector('#screening track').track.activeCues?.[0];
        return cue?.text.includes('Movie night, self-hosted');
    }""")
    page.keyboard.press("Escape")
    expect(viewer).not_to_be_visible()
    expect(button).to_be_focused()
    page.wait_for_function("""() => {
        const v = document.querySelector('#screening video');
        return v.paused && !v.hasAttribute('src') && v.readyState === 0 &&
               !v.poster && v.textTracks.length === 0;
    }""")
    hero = page.locator(".watch-film")
    expect(hero).to_have_attribute("href", button.get_attribute("href"))
    hero.click()
    expect(viewer).to_be_visible()
    expect(film.locator("track")).to_have_count(1)
    viewer.get_by_role("button", name="Close").click()
    expect(viewer).not_to_be_visible()
    expect(hero).to_be_focused()


def exercise(browser, base, width, height, out=None):
    page = browser.new_page(viewport={"width": width, "height": height}, reduced_motion="reduce")
    page.set_default_timeout(20_000)
    failed = []
    requested = []

    def response(r):
        # The site makes no blobs. These are WebKit's own, and they reach no server.
        if r.url.startswith("blob:" + base):
            return
        expected_404 = r.status == 404 and r.url == base + "gone/old/page/"
        if (r.status >= 400 and not expected_404) or not r.url.startswith(base):
            failed.append((r.status, r.url))

    page.on("request", lambda request: requested.append(urlsplit(request.url).path))
    page.on("response", response)
    page.on("pageerror", lambda e: failed.append(str(e)))
    home = page.goto(base)
    assert "default-src 'self'" in home.headers["content-security-policy"]
    bounds(page)
    expect(page.locator("h1")).to_have_count(1)
    expect(page.locator(".cinema img")).to_be_visible()
    source = page.locator(".cinema img").evaluate("n => n.currentSrc")
    assert ("countertop-" if width <= 620 else "together-") in source, source
    assert not any(s.endswith((".mp4", ".webm", ".vtt", "-4k.webp", "ferrex-quartet-wide.webp")) for s in requested)
    total = page.evaluate("""performance.getEntriesByType('resource')
        .concat(performance.getEntriesByType('navigation'))
        .reduce((size, res) => size + res.encodedBodySize, 0)""")
    print("First view", width, total, "bytes", requested)
    assert total < 950_000
    suffix = "-mobile" if width < 700 else ""
    capture(page, out, "home" + suffix)
    page.keyboard.press("Tab")
    expect(page.locator(".skip")).to_be_focused()
    page.keyboard.press("Enter")
    assert page.url.endswith("#main")
    check_scene(page, out, suffix)
    page.locator("#features").scroll_into_view_if_needed()
    page.evaluate("""async () => Promise.all([...document.images].map(n => {
        n.loading = 'eager';
        return n.decode();
    }))""")
    if width == 1440 and browser.browser_type.name == "chromium":
        # Confirm the actual files behind the 4K links after the loading check.
        # Decode one at a time. Eight concurrent 4K images can exhaust the
        # decoder's memory budget on small CI runners.
        sizes = page.evaluate("""async () => {
            const sizes = [];
            for (const link of document.querySelectorAll("a.capture")) {
                const img = new Image();
                img.src = link.href;
                await img.decode();
                sizes.push([img.naturalWidth, img.naturalHeight]);
                img.removeAttribute("src");
            }
            return sizes;
        }""")
        assert sizes == [[3840, 2160]] * 8, sizes
    capture(page, out, "devices" + suffix, "#devices")
    for name, file in [("route", "paired"), ("channel", "lineup"),
                       ("match", "harbour"), ("replay", "ticket")]:
        pair = page.locator("fieldset").filter(has=page.locator(f"#{name}-first"))
        first = pair.locator("input.first")
        second = pair.locator("input.second")
        if name == "match":
            credits = pair.locator("#match-credits")
            expect(credits).to_be_checked()
            expect(pair.locator(".credit-map")).to_be_visible()
            expect(pair.locator(".capture:visible")).to_have_count(0)
            expect(page.locator(".by-credit")).to_be_visible()
            expect(page.locator(".by-theme")).to_be_hidden()
            if width < 700:
                controls = pair.bounding_box()
                guide = page.locator("#connections .learn").bounding_box()
                assert controls["y"] + controls["height"] <= guide["y"]
            capture(page, out, "credits" + suffix, "#connections")
            credits.focus()
            page.keyboard.press("ArrowRight")
            expect(pair.locator(".credit-map")).to_be_hidden()
            expect(page.locator(".by-theme")).to_be_visible()
            expect(page.locator(".by-credit")).to_be_hidden()
            expect(pair.locator(".capture:visible")).to_have_attribute("href", "/assets/connections-4k.webp")
            capture(page, out, "themes" + suffix, "#connections")
        expect(first).to_be_checked()
        first.focus()
        page.keyboard.press("ArrowRight")
        expect(second).to_be_checked()
        expect(pair.locator(".capture:visible")).to_have_attribute("href", f"/assets/{file}-4k.webp")
        bounds(page)
        if name == "route":
            capture(page, out, "both" + suffix, "#devices")
        if name == "match":
            capture(page, out, "detail" + suffix, "#connections")
        pair.locator(f"label[for={name}-first]").click()
        expect(first).to_be_checked()
        expect(pair.locator(".capture:visible")).to_have_count(1)
    page.locator("label[for=match-credits]").click()
    expect(page.locator(".by-credit")).to_be_visible()
    expect(page.locator("#connections .credit-map")).to_be_visible()
    details = page.locator("#watch-party details")
    details.locator("summary").focus()
    page.keyboard.press("Enter")
    expect(details.locator("p").first).to_be_visible()
    bounds(page)
    capture(page, out, "timing" + suffix, ".timing")
    page.keyboard.press("Enter")
    expect(details.locator("p").first).to_be_hidden()
    capture(page, out, "party" + suffix, ".party-film")
    capture(page, out, "direct" + suffix, "#away")
    if width > 620:
        page.locator(".mast .server-link").click()
        assert page.url == base + "#server"
        expect(page.locator("#server")).to_be_in_viewport()
    expect(page.locator("#server .console")).to_have_attribute("href", "/assets/console.webp")
    capture(page, out, "console" + suffix, "#server")
    page.locator(".opening .button").click()
    assert page.url == base + "get-started/"
    bounds(page)
    capture(page, out, "setup" + suffix)
    for action, fragment in [(".button", "host"), (".tour", "players")]:
        page.locator(".setup-top " + action).click()
        assert page.url.endswith("/get-started/#" + fragment)
        expect(page.locator("#" + fragment)).to_be_in_viewport()
        if fragment == "host":
            expect(page.locator("#host li")).to_have_count(4)
            expect(page.locator("#host")).to_contain_text(":/media:ro")
            capture(page, out, "host" + suffix, "#host")
    page.locator("#players a[href='#connect']").click()
    assert page.url == base + "get-started/#connect"
    expect(page.locator("#connect")).to_be_in_viewport()
    capture(page, out, "join" + suffix, "#connect")
    page.locator(".mast .brand").click()
    assert page.url == base
    page.locator(".mast nav a[href='/get-started/#players']").click()
    assert page.url == base + "get-started/#players"
    expect(page.locator("#players")).to_be_in_viewport()
    check_downloads(page)
    capture(page, out, "players" + suffix, "#players")
    missing = page.goto(base + "gone/old/page/")
    assert missing.status == 404
    expect(page.locator("meta[name=robots]")).to_have_attribute("content", "noindex")
    bounds(page)
    page.locator(".mast .brand").click()
    assert page.url == base
    assert not failed, failed
    page.close()


def check(browser, base, out):
    for size in [(1440, 960), (390, 844)]:
        exercise(browser, base, *size, out)
    page = browser.new_page(java_script_enabled=False)
    for path in ["", "get-started/"]:
        print("Checking script-free layout", path or "/")
        page.goto(base + path)
        for width in [320, 360, 485, 600, 620, 621, 768, 1000, 1001, 1280, 1920]:
            page.set_viewport_size({"width": width, "height": 880})
            # Static layout can be measured without waiting on page scripts
            # or requestAnimationFrame, which is suspended in this context.
            bounds(page, scripts=False)
        if not path:
            for link in (".play-scene", ".watch-film"):
                assert page.locator(link).get_attribute("href").endswith("/ferrex-quartet-wide.mp4")
            expect(page.locator("#connections .credit-map")).to_be_visible()
            page.locator("label[for=match-second]").click()
            expect(page.locator(".by-theme")).to_be_visible()
            expect(page.locator(".credit-map")).to_be_hidden()
            expect(page.locator("#connections .capture:visible")).to_have_attribute("href", "/assets/harbour-4k.webp")
            page.locator(".opening .button").click()
            assert page.url == base + "get-started/"
    page.close()


def check_movie_delivery(base):
    # A player can receive the right status and still lose most of the
    # response. Read through the end, including when seeking on a cold edge.
    for name, (size, _) in FILES.items():
        url = base + "assets/" + name
        with urlopen(url, timeout=45) as response:
            assert response.status == 200
            data = response.read(size + 1)
            verify(data, name)
        for start in (0, size // 3, size - 256_000):
            request = Request(url, headers={"Range": f"bytes={start}-"})
            with urlopen(request, timeout=45) as response:
                assert response.status == 206, (name, start, response.status)
                assert response.headers["Content-Range"] == f"bytes {start}-{size - 1}/{size}"
                assert int(response.headers["Content-Length"]) == size - start
                assert response.read(size + 1) == data[start:], (name, start)
        print("Complete film and open-ended ranges passed", name)


def deployment(pw, base):
    """Check the Pages rules on the emulator or a deployment without following redirects."""
    http = pw.request.new_context(base_url=base)
    try:
        home = http.get("/")
        assert home.status == 200
        host = urlsplit(base).hostname
        if host != "127.0.0.1":
            blocked = "noindex" in home.headers.get("x-robots-tag", "").lower()
            assert blocked == host.endswith(".pages.dev"), host
        for path in ("install/compose/", "operator/conversion/", "start/devices/", "changelog.md"):
            reply = http.get("/" + path, max_redirects=0)
            assert reply.status == 301 and reply.headers.get("location") == "https://docs.ferrexmedia.org/" + path, path
        card = http.get("/assets/share.jpg")
        assert card.status == 200 and card.headers["content-type"].startswith("image/jpeg")
        assert http.get("/sitemap.xml").status == 200
        print("Pages headers, redirects, social card and sitemap passed")
    finally:
        http.dispose()


def run(base, screenshots, *, pages=False):
    with sync_playwright() as pw:
        if pages:
            deployment(pw, base)
            check_movie_delivery(base)
        for engine in [pw.chromium, pw.webkit, pw.firefox]:
            browser = engine.launch()
            try:
                if not pages:
                    check_release_choice(browser)
                check(browser, base, screenshots if engine == pw.chromium else None)
                print(engine.name, "passed")
            finally:
                browser.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--screenshots", type=Path)
    parser.add_argument("--origin", help="Test a Pages deployment or local Wrangler server")
    args = parser.parse_args()
    if args.screenshots:
        args.screenshots.mkdir(parents=True, exist_ok=True)
    if args.origin:
        url = urlsplit(args.origin)
        local = url.hostname == "127.0.0.1" and url.scheme == "http"
        hosted = url.scheme == "https" and url.hostname and (
            url.hostname == "ferrexmedia.org" or url.hostname.endswith(".pages.dev"))
        if not (local or hosted) or url.path.strip("/") or url.query or url.fragment or url.username:
            parser.error("Use the origin of the Ferrex site, a Pages preview or local Wrangler")
        run(args.origin.rstrip("/") + "/", args.screenshots, pages=True)
        return
    with preview(0, Files) as server:
        Thread(target=server.serve_forever, daemon=True).start()
        try:
            run(f"http://127.0.0.1:{server.server_port}/", args.screenshots)
        finally:
            server.shutdown()


if __name__ == "__main__":
    main()
