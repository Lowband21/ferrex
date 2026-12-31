"""A film database that knows the titles of the shelf."""

import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

SHELF = json.load(open(sys.argv[1]))
FILMS = {one["id"]: one for one in SHELF["films"]}
SERIES = {one["id"]: one for one in SHELF["series"]}
ENGLISH = {"english_name": "English", "iso_639_1": "en", "name": "English"}
PEOPLE = sorted(
    {
        name
        for one in SHELF["films"] + SHELF["series"]
        for name in one["with"] + [one.get("by", one["with"][0])]
    }
)


def person(name, **more):
    return {
        "id": 5000 + PEOPLE.index(name),
        "name": name,
        "original_name": name,
        "adult": False,
        "gender": 0,
        "popularity": 1.0,
        "profile_path": None,
        "known_for_department": "Acting",
        "credit_id": f"{PEOPLE.index(name):024x}",
    } | more


def credits(one):
    cast = [
        person(name, character="", order=place, cast_id=place)
        for place, name in enumerate(one["with"])
    ]
    crew = []
    if "by" in one:
        crew = [person(one["by"], job="Director", department="Directing")]
    return {"id": one["id"], "cast": cast, "crew": crew}


def short(one):
    return {
        "id": one["id"],
        "original_language": "en",
        "overview": "",
        "adult": False,
        "genre_ids": [],
        "popularity": 1.0,
        "vote_average": 7.0,
        "vote_count": 100,
        "poster_path": None,
        "backdrop_path": None,
    }


def short_film(one):
    return short(one) | {
        "title": one["title"],
        "original_title": one["title"],
        "release_date": f"{one['year']}-05-05",
        "video": False,
    }


def short_series(one):
    return short(one) | {
        "name": one["title"],
        "original_name": one["title"],
        "first_air_date": f"{one['year']}-05-05",
        "origin_country": ["FR"],
    }


def film(one):
    return short_film(one) | {
        "belongs_to_collection": None,
        "budget": 0,
        "revenue": 0,
        "genres": [{"id": 35, "name": "Comedy"}],
        "homepage": "",
        "imdb_id": f"tt{one['id']:07}",
        "production_companies": [],
        "production_countries": [],
        "runtime": one["minutes"],
        "spoken_languages": [ENGLISH],
        "status": "Released",
        "tagline": "",
        "credits": credits(one),
        "alternative_titles": {"titles": []},
    }


def series(one):
    season = {
        "id": one["id"] * 100 + 1,
        "season_number": 1,
        "name": "Season 1",
        "overview": "",
        "air_date": None,
        "episode_count": one["episodes"],
        "poster_path": None,
        "vote_average": 0.0,
    }
    return short_series(one) | {
        "created_by": [],
        "episode_run_time": [one["minutes"]],
        "genres": [],
        "homepage": "",
        "in_production": False,
        "languages": ["en"],
        "last_air_date": None,
        "last_episode_to_air": None,
        "next_episode_to_air": None,
        "networks": [],
        "number_of_episodes": one["episodes"],
        "number_of_seasons": 1,
        "production_companies": [],
        "production_countries": [],
        "seasons": [season],
        "spoken_languages": [ENGLISH],
        "status": "Ended",
        "tagline": "",
        "type": "Scripted",
        "credits": credits(one),
    }


def episode(one, number):
    return {
        "id": one["id"] * 10000 + 100 + number,
        "season_number": 1,
        "episode_number": number,
        "name": f"Part {number}",
        "overview": "",
        "air_date": f"{one['year']}-05-05",
        "production_code": "",
        "runtime": one["minutes"],
        "still_path": None,
        "vote_average": 7.0,
        "vote_count": 10,
        "show_id": one["id"],
        "crew": [],
        "guest_stars": [],
    }


def letters(text):
    return "".join(one for one in text.lower() if one.isalnum())


def search(kind, query):
    wanted = letters(query.get("query", [""])[0])
    names = ["year", "primary_release_year", "first_air_date_year"]
    year = next((query[name][0] for name in names if name in query), None)
    shelf, short = {
        "movie": (FILMS, short_film),
        "tv": (SERIES, short_series),
    }[kind]
    found = [
        short(one)
        for one in shelf.values()
        if wanted in letters(one["title"])
        and year in (None, str(one["year"]))
    ]
    return {
        "page": 1,
        "total_pages": 1,
        "total_results": len(found),
        "results": found,
    }


def answer(path, query):
    """What it says about a path. A title that it does not know is a
    `KeyError`, and so is a question that it does not know."""
    match path:
        case ["authentication"]:
            return {"success": True}
        case ["search", kind]:
            return search(kind, query)
        case ["movie", number]:
            return film(FILMS[int(number)])
        case ["movie", number, "credits"]:
            return credits(FILMS[int(number)])
        case ["tv", number]:
            return series(SERIES[int(number)])
        case ["tv", number, "credits" | "aggregate_credits"]:
            return credits(SERIES[int(number)])
        case ["tv", number, "season", "1"]:
            one = SERIES[int(number)]
            every = range(1, one["episodes"] + 1)
            return {
                "_id": f"{number}-1",
                "id": one["id"] * 100 + 1,
                "season_number": 1,
                "name": "Season 1",
                "overview": "",
                "air_date": f"{one['year']}-05-05",
                "poster_path": None,
                "vote_average": 0.0,
                "episodes": [episode(one, place) for place in every],
            }
        case ["tv", number, "season", "1", "episode", place]:
            one = SERIES[int(number)]
            if int(place) <= one["episodes"]:
                return episode(one, int(place))
    raise KeyError(path)


class Database(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        address = urlparse(self.path)
        path = address.path.strip("/").split("/")[1:]
        try:
            code, said = 200, answer(path, parse_qs(address.query))
        except (KeyError, ValueError):
            code, said = 404, {"success": False, "status_code": 34}
        body = json.dumps(said).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


ThreadingHTTPServer(("", int(sys.argv[2])), Database).serve_forever()
