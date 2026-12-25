"""Puts a title into the database of a program from programs.py. It must not
run meanwhile.

usage: shelve films|series
"""

import sqlite3
import sys

ADDED = "2026-12-01 00:00:00Z"


def put(database, table, values):
    """Adds a row. What the program needs besides is empty."""
    row = {}
    columns = database.execute(f'PRAGMA table_info("{table}")').fetchall()
    for _, name, kind, needed, default, is_key in columns:
        if name in values:
            row[name] = values[name]
        elif needed and default is None and not is_key:
            row[name] = 0 if "INT" in kind or "NUM" in kind else ""
    names = ", ".join(f'"{name}"' for name in row)
    marks = ", ".join("?" * len(row))
    add = f'INSERT INTO "{table}" ({names}) VALUES ({marks})'
    return database.execute(add, list(row.values())).lastrowid


def films(database):
    about = {
        "TmdbId": 19,
        "ImdbId": "tt0017136",
        "Title": "Metropolis",
        "SortTitle": "metropolis",
        "CleanTitle": "metropolis",
        "OriginalTitle": "Metropolis",
        "CleanOriginalTitle": "metropolis",
        "OriginalLanguage": 4,
        "Status": 3,
        "Year": 1927,
        # Whatever is much shorter than the film counts as a sample.
        "Runtime": 1,
        "LastInfoSync": ADDED,
        "Images": "[]",
        "Genres": "[]",
        "Keywords": "[]",
        "Recommendations": "[]",
        "Ratings": "{}",
    }
    film = {
        "MovieMetadataId": put(database, "MovieMetadata", about),
        "Path": "/srv/media/films/Metropolis (1927)",
        "Monitored": 1,
        "QualityProfileId": 1,
        "MinimumAvailability": 3,
        "Added": ADDED,
        "Tags": "[]",
    }
    put(database, "Movies", film)


def series(database):
    about = {
        "TvdbId": 334824,
        "TmdbId": 70523,
        "ImdbId": "tt5753856",
        "Title": "Dark",
        "TitleSlug": "dark",
        "SortTitle": "dark",
        "CleanTitle": "dark",
        "OriginalLanguage": 4,
        "Status": 1,
        "Year": 2017,
        "Runtime": 1,
        "Path": "/srv/media/series/Dark",
        "Monitored": 1,
        "SeasonFolder": 1,
        "QualityProfileId": 1,
        "LastInfoSync": ADDED,
        "Added": ADDED,
        "Images": "[]",
        "Genres": "[]",
        "Actors": "[]",
        "Tags": "[]",
        "Ratings": "{}",
        "Seasons": '[{"seasonNumber":1,"monitored":true,"images":[]}]',
    }
    first = {
        "SeriesId": put(database, "Series", about),
        "SeasonNumber": 1,
        "EpisodeNumber": 1,
        "Title": "Geheimnisse",
        "AirDate": "2017-12-01",
        "AirDateUtc": "2017-12-01 08:00:00Z",
        "Runtime": 1,
        "Monitored": 1,
        "Images": "[]",
        "Ratings": "{}",
    }
    put(database, "Episodes", first)


KEPT = {
    "films": (films, "/var/lib/radarr/.config/Radarr/radarr.db"),
    "series": (series, "/var/lib/sonarr/.config/NzbDrone/sonarr.db"),
}


if __name__ == "__main__":
    how, place = KEPT[sys.argv[1]]
    with sqlite3.connect(place) as kept:
        how(kept)
    kept.close()
