"""What somebody does on the console, in a real browser.

usage: visit PART [WORD]
"""

import re
import subprocess
import sys
from pathlib import Path

from playwright.sync_api import Error, expect, sync_playwright

# Most people come over plain HTTP from another device. A browser trusts that
# less than what runs on its own machine.
HOME = "http://192.168.1.1:3000"
PASSWORD = "a long Password 4 trials"
# Who is signed in, for the next visit.
COOKIES = Path("/tmp/cookies.json")
PICTURES = Path("/tmp/pictures")
# A page has this long, in milliseconds.
PATIENCE = 30_000


class Visit:
    """A page, and what it complains about."""

    def __init__(self, browser, pictures, cookies=None):
        self.browser, self.pictures = browser, pictures
        size = {"width": 1440, "height": 900}
        self.context = browser.new_context(
            locale="en-GB", viewport=size, storage_state=cookies
        )
        self.page = self.context.new_page()
        self.page.set_default_timeout(PATIENCE)
        self.details = self.page.get_by_label("Details")
        self.said = []
        self.page.on("pageerror", lambda error: self.said.append(str(error)))
        self.page.on("console", self.hear)

    def hear(self, line):
        if line.type == "error":
            self.said.append(line.text)

    def arrive(self):
        """Opens the console. Nothing answers while the server starts."""
        for _ in range(60):
            try:
                self.page.goto(HOME)
                return
            except Error:
                self.page.wait_for_timeout(2_000)
        raise AssertionError(f"nothing answers at {HOME}")

    def keep(self, name):
        # Buttons change their colour within a tenth of a second.
        self.page.wait_for_timeout(200)
        self.page.screenshot(path=self.pictures / f"{name}.png")

    def open(self, name):
        pages = self.page.get_by_label("Pages")
        pages.get_by_role("button", name=name).click()

    def press(self, name, within=None):
        within = within or self.page
        within.get_by_role("button", name=name, exact=True).click()

    def answer(self, name):
        """Says yes to a question."""
        self.press(name, self.page.get_by_role("alertdialog"))

    def write(self, name, words):
        self.page.get_by_label(name, exact=True).fill(words)

    def sees(self, words):
        expect(self.page.get_by_text(words).first).to_be_visible()

    def sign_in(self, name):
        self.write("Name", name)
        self.write("Password", PASSWORD)
        self.press("Sign in")

    def comes_in(self):
        """Opens the page as Anna, who may have to sign in again."""
        self.arrive()
        pages = self.page.get_by_label("Pages")
        door = self.page.get_by_text("Sign in")
        expect(pages.or_(door).first).to_be_visible(timeout=120_000)
        if not pages.is_visible():
            self.sign_in("anna")


def first_evening(visit, code):
    """From an empty server to its first library."""
    page = visit.page
    visit.arrive()
    visit.sees("This server is new")
    visit.write("Setup code", "NOT-THE-CODE")
    visit.write("Name", "Anna")
    visit.write("Password", PASSWORD)
    visit.press("Create account")
    expect(page.get_by_role("alert")).to_be_visible()
    visit.keep("wrong-code")
    visit.write("Setup code", code)
    visit.press("Create account")
    visit.sees("Two steps to the first film")
    visit.keep("two-steps")
    # The overview offers it in several places until there is one.
    page.get_by_role("button", name="Add a library").first.click()
    visit.press("films", visit.details)
    # It takes the folder that is shown.
    visit.sees("/films")
    visit.press("Take this folder")
    visit.press("Save")
    visit.sees("Films is there and is being scanned")
    visit.keep("library")
    # The film is only a line of text, so the scan cannot read it. The page
    # asks once when it opens, and the menu counts what there is to see.
    review = page.get_by_label("Pages").get_by_role("button", name="Review")
    expect(review).to_contain_text(re.compile(r"\d"), timeout=120_000)
    review.click()
    visit.sees("Metropolis")
    visit.keep("review")


def stops_a_film(visit):
    page = visit.page
    page.goto(HOME)
    visit.sees("Watching now")
    film = page.get_by_role("button", name="film.mkv")
    expect(film).to_be_visible()
    visit.keep("overview")
    film.click()
    visit.sees("Why it is not the original")
    visit.keep("activity")
    visit.press("Stop")
    visit.answer("Stop")
    visit.sees("Stopped")
    expect(film).to_have_count(0)


def changes_a_setting(visit):
    page = visit.page
    page.goto(HOME)
    visit.open("Libraries")
    scanning = page.get_by_role("tab", name="Folders and scanning")
    scanning.click()
    every = page.get_by_label("Time between checks", exact=True)
    # As NixOS declares it.
    expect(every).to_have_value("2")
    every.fill("5")
    visit.sees("1 change not applied yet")
    visit.press("Apply")
    expect(page.get_by_text("Applied", exact=True)).to_be_visible()
    visit.keep("setting")
    page.reload()
    scanning.click()
    expect(every).to_have_value("5")
    visit.open("Playback")
    locked = page.get_by_label("At the same time", exact=True)
    expect(locked).not_to_be_editable()
    visit.sees("Locked by NixOS")
    visit.keep("locked")


def adds_a_person(visit):
    visit.page.goto(HOME)
    visit.open("People")
    visit.press("Add a person")
    visit.write("Name", "Ben")
    visit.write("Password", PASSWORD)
    visit.press("Save", visit.details)
    visit.sees("Ben is saved")
    visit.keep("people")
    ben = Visit(visit.browser, visit.pictures)
    ben.page.goto(HOME)
    ben.sign_in("ben")
    ben.sees("Ben may watch here, but not look after the server.")
    ben.keep("only-watches")
    visit.said += ben.said


def connects(visit):
    """Sends messages somewhere, and lets a program in. Returns its key."""
    page, details = visit.page, visit.details
    page.goto(HOME)
    visit.open("Connections")
    page.get_by_role("tab", name="Messages").click()
    visit.press("Add a place")
    details.get_by_role("radio", name="Webhook").click()
    details.get_by_label("Address", exact=True).fill("http://127.0.0.1:9000/")
    visit.press("Send a test", details)
    visit.sees("See whether it arrives")
    visit.press("Save", details)
    visit.sees("Webhook is saved")
    visit.keep("messages")
    page.get_by_role("tab", name="Keys").click()
    visit.press("Make a key")
    details.get_by_label("Name", exact=True).fill("Homepage")
    visit.press("Make the key", details)
    visit.sees("Nobody can see it again")
    visit.keep("key")
    key = details.get_by_text("ferrex_").inner_text()
    visit.press("Done", details)
    return key


def goes_back(visit):
    """Brings somebody back with a backup from before they were deleted."""
    page, details = visit.page, visit.details
    page.goto(HOME)
    visit.open("Backups")
    visit.press("Back up now")
    # After five minutes the server also makes its daily one.
    page.get_by_role("button", name="2 accounts").first.click()
    with page.expect_download() as download:
        visit.press("Download", details)
    kept = visit.pictures / "backup.tar"
    download.value.save_as(kept)
    visit.keep("backup")

    visit.open("People")
    page.get_by_role("button", name="Ben").click()
    visit.press("Delete", details)
    visit.answer("Delete")
    expect(page.get_by_role("button", name="Ben")).to_have_count(0)

    # The one that left the house is as good as the one that did not.
    visit.open("Backups")
    with page.expect_file_chooser() as chooser:
        visit.press("Bring one in")
    chooser.value.set_files(kept)
    visit.sees("The backup is with the others")
    kept.unlink()
    page.get_by_role("button", name="2 accounts").first.click()
    visit.press("Restore", details)
    visit.keep("restore")
    visit.answer("Restore")
    visit.sees("The server starts again")
    page.wait_for_timeout(10_000)
    visit.keep("starts-again")
    visit.comes_in()
    visit.open("People")
    expect(page.get_by_role("button", name="Ben")).to_be_visible()
    visit.keep("ben-is-back")


def backs_up(visit):
    """Makes a backup of a server that only Anna uses."""
    visit.comes_in()
    visit.open("Backups")
    visit.sees("When and where")
    backups = visit.page.get_by_role("button", name="1 account")
    known = backups.count()
    visit.press("Back up now")
    expect(backups.nth(known)).to_be_visible(timeout=120_000)
    visit.keep("backups")


def finds_everything(visit, change="Added the library Films"):
    """What the first evening left is there, whatever happened since."""
    visit.comes_in()
    visit.open("Libraries")
    films = visit.page.get_by_role("button", name="Films", exact=True)
    expect(films).to_be_visible()
    visit.keep("libraries")
    # Accounts and libraries are in files as well, but this is not.
    visit.open("People")
    visit.page.get_by_role("tab", name="Changes").click()
    visit.sees(change)
    visit.keep("changes")


def reads_the_record(visit):
    visit.page.goto(HOME)
    visit.open("People")
    visit.page.get_by_role("tab", name="Changes").click()
    for change in ["Deleted the account ben", "Created the account ben"]:
        visit.sees(change)
    visit.keep("changes")


def outlives_the_server(visit):
    """The page says when the server is gone, and goes on when it is back."""

    def system(what):
        subprocess.run(["systemctl", what, "ferrex-server"], check=True)

    page = visit.page
    page.goto(HOME)
    visit.sees("Watching now")
    gone = page.get_by_text("The server does not answer")
    system("stop")
    expect(gone).to_be_visible()
    visit.keep("gone")
    system("start")
    expect(gone).to_have_count(0, timeout=120_000)
    visit.open("Jobs")
    visit.sees("Every day")
    visit.keep("back")


def every_page(visit):
    """Each page fits into a window, and on a phone."""
    page = visit.page
    # Only another page than the open one changes the address.
    page.goto(f"{HOME}/#settings")
    pages = page.get_by_label("Pages")
    expect(pages).to_be_visible()
    places = []
    for button in pages.get_by_role("button").all():
        button.click()
        places.append(page.evaluate("location.hash.slice(1)"))
    assert len(set(places)) == len(places) > 10, places
    for name, across, down in [("large", 1440, 900), ("phone", 390, 844)]:
        page.set_viewport_size({"width": across, "height": down})
        for place in places:
            page.goto(f"{HOME}/#{place}")
            page.wait_for_timeout(500)
            visit.keep(f"{name}-{place}")
            assert page.evaluate(
                "document.documentElement.scrollWidth <= innerWidth"
            ), f"{place} is wider than a {name}"


def starts_from_nothing(visit):
    page = visit.page
    page.goto(HOME)
    visit.open("Backups")
    visit.press("Start from nothing")
    visit.keep("start-from-nothing")
    visit.answer("Delete everything")
    # The page may notice that nobody has an account any more before it hears
    # that the server starts again.
    new = page.get_by_text("This server is new")
    expect(new).to_be_visible(timeout=120_000)
    visit.keep("new-again")


PARTS = [
    first_evening,
    stops_a_film,
    changes_a_setting,
    adds_a_person,
    connects,
    goes_back,
    backs_up,
    finds_everything,
    reads_the_record,
    outlives_the_server,
    every_page,
    starts_from_nothing,
]
# Whoever is not signed in is refused, and so is a wrong code. While the
# server is away, nothing answers. Everything else is a fault.
KNOWN = ["401", "403", "ERR_CONNECTION_", "ERR_EMPTY_RESPONSE"]


def main(name, *words):
    part = {part.__name__: part for part in PARTS}[name.replace("-", "_")]
    pictures = PICTURES / name
    pictures.mkdir(parents=True, exist_ok=True)
    cookies = COOKIES if COOKIES.exists() else None
    expect.set_options(timeout=PATIENCE)
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch()
        visit = Visit(browser, pictures, cookies)
        try:
            print(part(visit, *words) or "")
        except Exception:
            visit.keep("failed")
            print("--- shown", visit.page.inner_text("body"), sep="\n")
            print("--- said", *visit.said, sep="\n")
            raise
        visit.context.storage_state(path=COOKIES)
        browser.close()
    faults = [
        line for line in visit.said if not any(one in line for one in KNOWN)
    ]
    assert not faults, faults


if __name__ == "__main__":
    main(*sys.argv[1:])
