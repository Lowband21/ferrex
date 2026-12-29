"""Drive the embedded Channel Lab in the same engines as the server console."""

from datetime import datetime, timedelta, timezone
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

NOW = datetime(2026, 1, 1, tzinfo=timezone.utc)
MEDIA = {"Movie": "one"}
ITEM = {"reference": "a", "media": {"media_id": MEDIA, "title": "First"}}
PROPOSAL = {
    "mode": "deterministic", "candidate_id": "sample", "recipe_id": "recipe",
    "recipe_revision": 1, "selection_hash": "selection", "snapshot_hash": "sample",
    "candidate_hash": "candidates", "policy": {}, "items": [ITEM],
    "alternates": [], "excluded_refs": [], "locked_refs": [],
}
POLICY = ("default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' blob:; "
          "connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'")


class Workspace:
    def __init__(self):
        self.looks = 0
        self.previews = 0

    def serve(self, route):
        path = urlsplit(route.request.url).path
        if path in ("/lab/", "/lab/lab.js", "/lab/lab.css"):
            asset = path.split("/")[-1] or "index.html"
            route.fulfill(path=Path(__file__).with_name(asset), headers={"Content-Security-Policy": POLICY})
            return
        data = {
            "/api/v1/auth/login": {"access_token": "sample"},
            "/api/v1/users/me": {"username": "A very long administrator name"},
            "/api/v1/channel-recipes": [{"id": "recipe", "title": "Late nights"}],
            "/api/v1/lab/snapshots": [{"id": "snapshot", "library_id": "films"}],
            "/api/v1/lab/candidates/sample": {"rows": [ITEM], "id": "sample", "snapshot_id": "snapshot"},
            "/api/v1/channel-proposals/left": dict(PROPOSAL, id="left", status="succeeded"),
        }.get(path, [])
        if path == "/api/v1/channel-proposals/right":
            self.looks += 1
            if self.looks == 2:
                route.fulfill(status=503, json={"error": "Proposal updates unavailable"})
                return
            status = "running" if self.looks < 4 else "succeeded"
            data = dict(PROPOSAL, id="right", status=status)
        if path == "/api/v1/channels/preview":
            self.previews += 1
            if self.previews == 1:
                route.fulfill(status=400, json={"error": "Cannot preview <sample>. " * 80})
                return
            request = route.request.post_data_json
            data = {
                "schema_version": 1, "preview_id": "read", "content_hash": "preview",
                "expires_at": int(NOW.timestamp()) + 180, "entries": [],
                "request": dict(request, additional_library_ids=[], policy={"max_entries": 50, "repeat": "stop"}),
                "authoring_provenance": dict(PROPOSAL, proposal_id="left", library_id="films",
                                             media_ids=[MEDIA], locked_media_ids=[]),
                "warnings": ["Unavailable title", "Incomplete metadata"],
            }
        route.fulfill(json={"status": "success", "data": data})


def position(node):
    return node.evaluate("el => el.getBoundingClientRect().top + scrollY")


def visit(browser):
    page = browser.new_page(viewport={"width": 1280, "height": 800})
    page.set_default_timeout(15_000)
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.route("**/*", Workspace().serve)
    page.clock.install(time=NOW)
    page.clock.pause_at(NOW + timedelta(minutes=1))
    page.goto("https://ferrex.test/lab/#/compare/left/right")
    page.get_by_label("Username").fill("editor")
    page.get_by_label("Password").fill("sample")
    page.get_by_role("button", name="Sign in").click()
    field = page.locator("textarea").first
    field.fill("Keep this draft")
    field.evaluate("el => el.setSelectionRange(3, 8)")
    before = position(field)
    issues = page.locator("#issues")
    modal = page.locator("#feedback")
    toast = page.locator(".toast")
    page.clock.fast_forward(2100)
    expect(issues).to_have_accessible_name("Channel issues (1)")
    expect(toast).to_contain_text("paused")
    expect(modal).not_to_be_visible()
    expect(field).to_be_focused()
    assert position(field) == before
    issues.click()
    expect(modal).to_contain_text("Proposal updates unavailable")
    page.keyboard.press("Escape")
    expect(modal).not_to_be_visible()
    page.get_by_role("button", name="Check now").click()
    expect(issues).to_have_accessible_name("Channel issues (0)")
    field.focus()
    field.evaluate("el => el.setSelectionRange(3, 8)")
    page.clock.fast_forward(2100)
    expect(page.locator("textarea")).to_have_count(2)
    expect(field).to_be_focused()
    assert field.evaluate("el => [el.selectionStart, el.selectionEnd]") == [3, 8]
    expect(field).to_have_value("Keep this draft")
    page.mouse.move(0, 0)
    page.clock.fast_forward(9000)
    expect(toast).not_to_be_visible()
    field.evaluate("el => el.form.requestSubmit()")
    expect(toast).to_contain_text("Feedback recorded")
    expect(field).to_be_focused()
    page.clock.fast_forward(5000)
    expect(toast).not_to_be_visible()

    page.set_viewport_size({"width": 360, "height": 640})
    review = page.locator(".channel-review").first
    name = review.get_by_label("Channel name")
    submit = review.get_by_role("button", name="Review lineup")
    review.evaluate("el => el.scrollIntoView({block: 'center'})")
    top = position(submit)
    name.fill("")
    expect(submit).to_be_disabled()
    assert abs(position(submit) - top) < 0.25, (position(submit), top)
    name.fill("Late nights")
    original = submit.bounding_box()
    submit.click()
    expect(modal).to_be_visible()
    expect(modal).to_have_attribute("role", "alertdialog")
    expect(modal).to_contain_text("Cannot preview <sample>")
    expect(modal.get_by_role("button")).to_be_focused()
    box = modal.bounding_box()
    assert abs(box["x"] * 2 + box["width"] - 360) < 2
    assert abs(box["y"] * 2 + box["height"] - 640) < 2
    page.keyboard.press("Escape")
    expect(name).to_be_focused()
    expect(name).to_have_value("Late nights")
    assert submit.bounding_box() == original, (original, submit.bounding_box())
    assert abs(position(submit) - top) < 0.25, (position(submit), top)
    submit.click()
    expect(issues).to_have_accessible_name("Channel issues (2)")
    expect(modal).not_to_be_visible()
    expect(review).not_to_contain_text("Unavailable title")
    issues.click()
    expect(modal).to_contain_text("Unavailable title")
    expect(modal).to_contain_text("Incomplete metadata")
    modal.get_by_role("button").click()
    save = review.get_by_role("button", name="Save channel")
    expect(save).to_be_enabled()
    field.focus()
    page.clock.fast_forward(180_000)
    expect(save).to_be_disabled()
    expect(issues).to_have_accessible_name("Channel issues (3)")
    expect(field).to_be_focused()
    expect(modal).not_to_be_visible()
    page.get_by_role("button", name="Sign out").click()
    expect(issues).to_have_accessible_name("Channel issues (0)")
    expect(toast).not_to_be_visible()
    assert not errors, errors
    page.close()


if __name__ == "__main__":
    with sync_playwright() as engines:
        for engine in (engines.chromium, engines.firefox, engines.webkit):
            print("Channel Lab on", engine.name, flush=True)
            browser = engine.launch()
            try:
                visit(browser)
            finally:
                browser.close()
