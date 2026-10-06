#!/usr/bin/env python3
"""Write a NEW controlled public-facts manifest. No labels, network or credentials.

Credit lists are curated controlled-fixture lists, not full TMDB captures. The
manifest explicitly declares that boundary. All title/year pairs are real;
the unknown-performance variant deliberately withholds its overview.
Use --case ID to produce a focused immutable input; root owns actual dispatch.
"""
import argparse
import json
import os
import datetime
from pathlib import Path

SANDLER = (19292, "Adam Sandler")
WILLIAMS = (2157, "Robin Williams")
NOLAN = (525, "Christopher Nolan")
GENRES = {"Drama": 18, "Comedy": 35, "Romance": 10749, "Thriller": 53,
          "Crime": 80, "Science Fiction": 878, "Horror": 27, "Adventure": 12,
          "Action": 28, "Family": 10751}


def actor(person, role):
    return {"id": person[0], "name": person[1], "character": role, "order": 0,
            "known_for_department": "Acting"}


def job(person, name):
    return {"id": person[0], "name": person[1], "job": name,
            "department": "Directing" if name == "Director" else "Production"}


def movie(tmdb_id, title, date, overview, genres, cast=(), crew=(), studio=None):
    sources = [f"https://www.themoviedb.org/movie/{tmdb_id}"]
    if studio:
        sources.append(studio)
    complete = ["title", "release_date", "genres", "cast", "crew", "original_language"]
    if overview:
        complete.append("overview")
    return {"tmdb_id": tmdb_id, "title": title, "release_date": date,
            "overview": overview, "runtime": None,
            "genres": [{"id": GENRES[g], "name": g} for g in genres],
            "cast": list(cast), "crew": list(crew),
            "complete_fixture_fields": complete, "sources": sources}


MOVIES = [
    movie(473033, "Uncut Gems", "2019-12-13",
          "New York jeweler Howard Ratner balances gambling debts, business, family and adversaries while pursuing a high-stakes deal.",
          ["Drama", "Thriller", "Crime"], [actor(SANDLER, "Howard Ratner")],
          studio="https://a24films.com/films/uncut-gems"),
    movie(8051, "Punch-Drunk Love", "2002-10-11",
          "Barry Egan runs a novelty business, struggles with anger and isolation, and begins a relationship with Lena while navigating family pressure.",
          ["Comedy", "Drama", "Romance"], [actor(SANDLER, "Barry Egan")],
          studio="https://www.sonypictures.com/movies/punchdrunklove"),
    movie(2355, "Reign Over Me", "2007-03-23",
          "Charlie Fineman has withdrawn after losing his wife and children. Reconnecting with an old college roommate brings friendship into his life.",
          ["Drama"], [actor(SANDLER, "Charlie Fineman")],
          studio="https://www.sonypictures.com/movies/reignoverme"),
    movie(705861, "Hustle", "2022-06-03",
          "Basketball scout Stanley Sugerman discovers a talented player in Spain and works with him toward an opportunity in the NBA.",
          ["Drama", "Comedy"], [actor(SANDLER, "Stanley Sugerman")],
          studio="https://www.netflix.com/tudum/articles/whos-who-in-hustle"),
    movie(636706, "Spaceman", "2024-02-23",
          "Astronaut Jakub is alone on a long research mission while his marriage is strained by his absence from Earth.",
          ["Science Fiction", "Adventure", "Drama"], [actor(SANDLER, "Jakub Procházka")],
          studio="https://www.netflix.com/tudum/spaceman"),
    movie(396398, "The Meyerowitz Stories (New and Selected)", "2017-10-13",
          "Adult siblings reunite in New York around their artist father and confront family tensions and their relationships with him.",
          ["Comedy", "Drama"], [actor(SANDLER, "Danny Meyerowitz")],
          studio="https://www.netflix.com/title/80174434"),
    movie(20829, "Funny People", "2009-07-31",
          "Established comedian George Simmons receives a troubling medical diagnosis and brings an aspiring comedian into his life.",
          ["Comedy", "Drama"], [actor(SANDLER, "George Simmons")]),
    movie(38365, "Grown Ups", "2010-06-25",
          "Childhood friends reunite for a holiday weekend with their families and revisit their youthful antics.",
          ["Comedy"], [actor(SANDLER, "Lenny Feder")],
          studio="https://www.sonypictures.com/movies/grownups"),
    movie(71880, "Jack and Jill", "2011-11-11",
          "Advertising executive Jack hosts his twin sister Jill for a holiday visit that grows longer and disrupts his household.",
          ["Comedy"], [actor(SANDLER, "Jack Sadelstein / Jill Sadelstein")],
          studio="https://www.sonypictures.com/movies/jackandjill"),
    movie(9339, "Click", "2006-06-23",
          "Workaholic Michael Newman acquires a remote that lets him skip moments in his life, complicating his relationships with his family.",
          ["Comedy", "Drama"], [actor(SANDLER, "Michael Newman")],
          studio="https://www.sonypictures.com/movies/click"),
    movie(256961, "Paul Blart: Mall Cop 2", "2015-04-17",
          "Mall security guard Paul Blart travels with his daughter to a Las Vegas security convention.",
          ["Comedy", "Action"], [actor((18918, "Kevin James"), "Paul Blart")], [job(SANDLER, "Producer")],
          studio="https://www.themoviedb.org/movie/256961-paul-blart-mall-cop-2/cast"),
    movie(207, "Dead Poets Society", "1989-06-02",
          "English teacher John Keating encourages students at a strict preparatory school to engage with poetry and think for themselves.",
          ["Drama"], [actor(WILLIAMS, "John Keating")]),
    movie(489, "Good Will Hunting", "1997-12-05",
          "Will, a mathematically gifted young janitor, encounters a therapist who helps him confront his past and choices.",
          ["Drama"], [actor(WILLIAMS, "Sean Maguire")]),
    movie(788, "Mrs. Doubtfire", "1993-11-24",
          "A divorced father adopts the disguise of a housekeeper to spend time with his children.",
          ["Comedy", "Drama", "Family"], [actor(WILLIAMS, "Daniel Hillard / Mrs. Doubtfire")]),
    movie(27205, "Inception", "2010-07-16",
          "A team enters shared dreams to attempt an unusual corporate espionage mission.",
          ["Action", "Science Fiction", "Adventure"], crew=[job(NOLAN, "Director")]),
    movie(77, "Memento", "2000-10-11",
          "Leonard investigates a crime while relying on notes and photographs because he cannot form new memories.",
          ["Thriller"], crew=[job(NOLAN, "Director")]),
    movie(1091, "The Thing", "1982-06-25",
          "An Antarctic research team encounters an alien organism that can imitate living beings.",
          ["Horror", "Science Fiction"]),
    movie(218, "The Terminator", "1984-10-26",
          "A woman is pursued by a cyborg sent from the future and protected by a human soldier.",
          ["Action", "Thriller", "Science Fiction"]),
    movie(105, "Back to the Future", "1985-07-03",
          "A teenager travels to the 1950s in an inventor's time machine and must find a way home.",
          ["Adventure", "Comedy", "Science Fiction"]),
    movie(78, "Blade Runner", "1982-06-25",
          "A former officer is assigned to track engineered humanoids in a crowded future Los Angeles.",
          ["Science Fiction", "Drama", "Thriller"]),
    movie(601, "E.T. the Extra-Terrestrial", "1982-06-11",
          "A child befriends an alien stranded on Earth and tries to help it return home.",
          ["Science Fiction", "Adventure", "Family"]),
    movie(679, "Aliens", "1986-07-18",
          "Ellen Ripley accompanies a military expedition to a colony that has lost contact.",
          ["Action", "Thriller", "Science Fiction"]),
    movie(5548, "RoboCop", "1987-07-17",
          "An injured Detroit officer is rebuilt as a cyborg and returns to duty under a corporation's control.",
          ["Action", "Thriller", "Science Fiction"]),
    movie(97, "TRON", "1982-07-09",
          "A computer programmer enters a digital world and confronts programs controlled by a powerful system.",
          ["Action", "Adventure", "Science Fiction"]),
    movie(9426, "The Fly", "1986-08-15",
          "A scientist tests a teleportation device and experiences troubling physical changes.",
          ["Horror", "Science Fiction"]),
    movie(60935, "The Thing", "2011-10-14",
          "Researchers at an Antarctic station investigate an organism discovered in the ice.",
          ["Horror", "Science Fiction"]),
    movie(280, "Terminator 2: Judgment Day", "1991-07-03",
          "A cyborg protects a boy and his mother from an advanced machine sent from the future.",
          ["Action", "Thriller", "Science Fiction"]),
    movie(1771, "Captain America: The First Avenger", "2011-07-22",
          "Steve Rogers joins an experimental wartime program and confronts a weapons organization.",
          ["Action", "Adventure", "Science Fiction"]),
]

CASES = [
    {"id": "sandler", "prompt": "Adam sandler serious drama roles", "target_count": 12},
    {"id": "sandler_unavailable", "prompt": "Adam sandler serious drama roles", "target_count": 12, "unavailable_tmdb_ids": [473033]},
    {"id": "williams", "prompt": "Robin Williams serious dramatic roles", "target_count": 8},
    {"id": "nolan", "prompt": "Christopher Nolan directed movies", "target_count": 12, "require_deterministic": True},
    {"id": "or", "prompt": "Nolan films OR serious Adam Sandler roles", "target_count": 16},
    {"id": "era_semantic", "prompt": "1980s sci-fi from before CGI", "target_count": 12},
    {"id": "era_exact", "prompt": "movies released in 1980s", "target_count": 32, "require_deterministic": True, "save_exact_over_eight": True},
]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--case", choices=[case["id"] for case in CASES], action="append")
    parser.add_argument("--continue-sandler", type=int, choices=[0, 1, 2], default=0)
    parser.add_argument("--missing-performance-context", action="store_true",
                        help="Withhold Funny People's overview in a NEW variant, not a false taste label")
    args = parser.parse_args()
    if not args.output.is_absolute():
        parser.error("output must be an absolute new path")
    movies = json.loads(json.dumps(MOVIES))
    if args.missing_performance_context:
        for entry in movies:
            if entry["tmdb_id"] == 20829:
                entry["overview"] = None
                entry["complete_fixture_fields"].remove("overview")
    cases = json.loads(json.dumps([case for case in CASES if not args.case or case["id"] in args.case]))
    for case in cases:
        if case["id"] == "sandler":
            case["continue_count"] = args.continue_sandler
    manifest = {"version": 1, "fixture_kind": "controlled_public_metadata", "frozen_at_epoch_seconds": int(datetime.datetime(2026, 10, 6, tzinfo=datetime.timezone.utc).timestamp()),
                "provenance": "Real public title/year/role witnesses and spoiler-safe synopsis paraphrases. Curated credit lists are complete only within this controlled fixture, not complete live TMDB captures. Sources identify the underlying public work; no web excerpts or ratings are invented. Snapshot coverage timestamps record fixture construction, not a fresh TMDB request. Expected semantic labels are a separate frozen file and never enter model inputs. Missing overview variant is explicit unknown evidence.",
                "movies": movies, "cases": cases}
    fd = os.open(args.output, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w") as stream:
        json.dump(manifest, stream, indent=2, ensure_ascii=False)
        stream.write("\n")


if __name__ == "__main__":
    main()
