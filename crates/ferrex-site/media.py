"""Stage the reviewed web copies of See you at eight for the static publisher."""

import hashlib
from pathlib import Path
import tempfile
import time
from urllib.error import URLError
from urllib.request import Request, urlopen

ASSETS = Path(__file__).resolve().parent / "assets"
ORIGIN = "https://ferrex-site-films.pages.dev/quartet-87f23257"
FILES = {
    "ferrex-quartet-wide.mp4": (23666521, "ed1f7aa5492fd747432e4b8c728ba71a110bdbd36ebcc3659f921af6e50f837b"),
    "ferrex-quartet-wide.webm": (23518951, "0a4c50b61d01647599794019b3874e47bb89438272ea15b2e49082dfe9e359ad"),
}


def verify(data, name):
    size, digest = FILES[name]
    if len(data) != size or hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"Wrong size or SHA-256 for {name}")


def stage(name):
    path = ASSETS / name
    if path.is_symlink():
        raise ValueError(f"Unexpected link at {path}")
    if path.is_file():
        verify(path.read_bytes(), name)
        return
    url = f"{ORIGIN}/{name}"
    print(f"Fetching {name} from the film archive", flush=True)
    request = Request(url, headers={"User-Agent": "Ferrex-Site-Build"})
    for attempt in range(3):
        try:
            with urlopen(request, timeout=45) as response:
                if response.status != 200 or response.url != url:
                    raise ValueError(f"Unexpected response for {name}")
                data = response.read(FILES[name][0] + 1)
            break
        except (URLError, TimeoutError) as error:
            if attempt == 2:
                raise SystemExit(f"Could not fetch {name}: {error}") from None
            time.sleep(2 ** attempt)
    verify(data, name)
    # A failed download or interrupted write must never become a cached movie.
    with tempfile.TemporaryDirectory(dir=ASSETS) as tmp:
        staged = Path(tmp) / name
        staged.write_bytes(data)
        staged.replace(path)


if __name__ == "__main__":
    for movie in FILES:
        stage(movie)
