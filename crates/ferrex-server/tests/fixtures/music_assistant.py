"""Exercise Music Assistant 2.10.15's OpenSubsonic client on a local test server.

Use an isolated interpreter with py-opensonic==10.4.1. Set FERREX_OPENSONIC_PYTHON
to that interpreter when running the ignored catalog_music_provider_pages test.
Optionally set FERREX_MA_OPENSONIC_SOURCE to the trusted opensubsonic provider
directory from Music Assistant server 2.10.15 (commit 34a324d2bd8b4d3c27b7998d4d42d665074bf957)
and install music-assistant-models==1.1.205 into the same virtual environment.
This imports the upstream provider and parsers in the test process. No real
server, credential, device or media library is used here.
"""

import asyncio
from importlib import import_module
from importlib.metadata import version
import json
import logging
from time import monotonic
from pathlib import Path
import sys
from types import ModuleType, SimpleNamespace
from urllib.parse import urlsplit

import aiohttp
from libopensonic import AsyncConnection, Extensions


_started = monotonic()


def report(step):
    # Only report named stages. URLs and provider exceptions can include keys.
    print(f"{monotonic() - _started:.2f}s {step}", flush=True)


async def verify():
    assert version("py-opensonic") == "10.4.1"
    fixture = json.load(sys.stdin)
    origin = urlsplit(fixture["url"])
    assert origin.scheme == "http" and origin.hostname == "127.0.0.1" and origin.port
    client = AsyncConnection(
        "http://127.0.0.1",
        api_key=fixture["key"],
        port=origin.port,
        server_path="",
        use_get=True,
        app_name="Music Assistant",
    )
    try:
        assert await client.ping()
        extensions = await client.get_open_subsonic_extensions()
        assert any(v.name == Extensions.SONG_LYRICS for v in extensions)
        report("Provider authenticated and discovered lyrics")
        artists = await client.get_artists()
        assert artists.index and any(row.artist for row in artists.index)
        albums = await client.get_album_list2(ltype="alphabeticalByArtist", size=500, offset=0)
        assert albums
        assert not await client.get_album_list2(ltype="frequent", size=10)
        assert not await client.get_album_list2(ltype="alphabeticalByArtist", size=500, offset=500)
        ids = set()
        intervals = {}
        for at, expected in [(0, 500), (500, 3), (1000, 0)]:
            result = await client.search3(
                query="", artist_count=0, album_count=0, song_offset=at, song_count=500
            )
            songs = result.song or []
            assert len(songs) == expected
            ids.update(song.id for song in songs)
            for row in songs:
                if row.title in {"First interval", "Tail interval"}:
                    intervals[row.title] = row.id
        assert len(ids) == 503 and fixture["item"] in ids
        assert len(set(intervals.values())) == 2
        tail = await client.get_song(intervals["Tail interval"])
        assert tail.duration == 2 and tail.suffix == "flac"
        sheets = await client.get_lyrics_by_song_id(tail.id)
        assert len(sheets) == 2 and all(sheet.synced for sheet in sheets)
        report("Provider paged 503 distinct tracks including two disc intervals and two lyric sheets")
        song = await client.get_song(fixture["item"])
        assert song.title == "Here" and song.album_id and song.cover_art
        art = await client.get_cover_art(song.cover_art)
        assert (await art.content.read()).startswith(b"\xff\xd8")
        assert await client.get_album(song.album_id)
        await client.get_album_info2(aid=song.album_id)
        assert song.artist_id
        assert await client.get_artist(artist_id=song.artist_id)
        await client.get_artist_info2(aid=song.artist_id)
        lines = await client.get_lyrics_by_song_id(song.id)
        assert lines and lines[0].synced
        playlists = await client.get_playlists()
        # The key sees an import, two opted-in playlists and the authorized
        # audio subset of a published collection.
        visible = fixture["lists"]
        assert {p.id for p in playlists} == set(visible.values())
        for kind, quantity in (("import", 2), ("fixed", 2001), ("smart", 503), ("collection", 3)):
            playlist = await client.get_playlist(visible[kind])
            order = [row.id for row in playlist.entry]
            assert len(order) == quantity
            if kind == "smart":
                assert set(order) == ids
            else:
                assert order == [song.id] * quantity
        report("Provider resolved cover, album, artist, lyrics and repeated playlist entries")
        async with aiohttp.ClientSession(trust_env=False) as session:
            for fmt in [None, "raw"]:
                url, _ = client.get_stream_url(song.id, tformat=fmt, estimate_length=True)
                check = urlsplit(str(url))
                assert check.scheme == "http" and check.netloc == origin.netloc
                async with session.get(
                    url, headers={"Range": "bytes=0-3"}, allow_redirects=False
                ) as stream:
                    assert stream.status == 206 and await stream.read() == b"fLaC"
        report("Provider playback and raw seek passed")
    finally:
        await client.cleanup()
    if len(sys.argv) > 1:
        await verify_provider(fixture, origin, Path(sys.argv[1]).resolve())


def provider_type(folder):
    """Supply only the provider's host services, never its HTTP or model layer.

    No process scheduler, controller, cache or podcast content is needed to
    read these fixtures. The simple labels here have no version or MBID.
    """
    assert version("music-assistant-models") == "1.1.205"

    def supply(name, **members):
        module = ModuleType(name)
        module.__dict__.update(members)
        sys.modules[name] = module
        return module

    assert (folder / "sonic_provider.py").is_file() and (folder / "parsers.py").is_file()
    supply("music_assistant", __path__=[])
    supply("music_assistant.constants", CONF_PORT="port", CONF_PATH="path", CONF_PASSWORD="password",
           CONF_USERNAME="username", UNKNOWN_ARTIST="Unknown Artist")
    supply("music_assistant.controllers", __path__=[])
    supply("music_assistant.controllers.cache", use_cache=lambda *args, **kwargs: lambda method: method)
    supply("music_assistant.helpers", __path__=[])
    supply("music_assistant.helpers.podcast_parsers", rank_episodes_by_date=None)
    supply("music_assistant.helpers.tags", clean_mbid=lambda value, *args: value)
    supply("music_assistant.helpers.util", parse_title_and_version=lambda value: (value, ""))
    supply("music_assistant.models", __path__=[])
    supply("music_assistant.models.music_provider", MusicProvider=object)
    supply("fixture_provider", __path__=[str(folder)])
    return import_module("fixture_provider.sonic_provider").OpenSonicProvider


async def verify_provider(fixture, origin, folder):
    from music_assistant_models.enums import MediaType

    config = {"baseURL": "http://127.0.0.1", "port": origin.port, "path": "",
              "api_key": fixture["key"], "pagination_size": 500, "recommendation_count": 10,
              "request_raw_file": True}
    provider = provider_type(folder)()
    provider.logger = logging.getLogger("fixture")
    provider.logger.disabled = True
    provider.get_setup_value = config.get
    provider.config = SimpleNamespace(get_value=config.get)
    # The real provider schedules track analysis on the host. Record its
    # arguments and await each task. Decoding and gain calculation still run
    # in the pinned provider and its installed dependencies.
    jobs = []
    levels = {}

    async def level(item, instance, track, album):
        assert instance == provider.instance_id
        levels[item] = track, album

    def schedule(call):
        job = asyncio.create_task(call)
        jobs.append(job)
        return job

    provider.mass = SimpleNamespace(
        create_task=schedule,
        streams=SimpleNamespace(audio_analysis=SimpleNamespace(set_track_loudness=level)),
    )
    provider.domain = "opensubsonic"
    provider.instance_id = "ferrex_test"
    provider.translation_owner = "ferrex_test"
    try:
        await provider.handle_async_init()
        assert [a async for a in provider.get_library_artists()]
        assert [a async for a in provider.get_library_albums()]
        report("Music Assistant opened its library and album index")
        songs = []
        async for song in provider.get_library_tracks():
            songs.append(song)
            if len(songs) in {1, 100, 250, 500}:
                report(f"Music Assistant read {len(songs)} tracks with metadata")
        assert len(songs) == len({s.item_id for s in songs}) == 503
        await asyncio.gather(*jobs)
        assert levels[fixture["item"]][0] == -14.5
        report("Music Assistant 2.10.15 provider parsed 503 tracks and delivered ReplayGain")
        track = await provider.get_track(fixture["item"])
        assert track.name == "Here" and track.album and track.artists and track.metadata.lrc_lyrics
        assert await provider.get_artist(track.artists[0].item_id)
        assert await provider.get_album(track.album.item_id)
        report("Music Assistant resolved the recording, artist and release")
        assert await provider.get_album_tracks(track.album.item_id)
        report("Music Assistant read the full album")
        results = await provider.search("Here", [MediaType.TRACK])
        assert any(t.item_id == track.item_id for t in results.tracks)
        image = await provider.resolve_image(next(iter(track.metadata.images)).path)
        assert image.startswith(b"\xff\xd8")
        playlists = [p async for p in provider.get_library_playlists()]
        visible = fixture["lists"]
        assert {p.item_id for p in playlists} == set(visible.values())
        for kind, count in (("import", 2), ("fixed", 2001), ("smart", 503), ("collection", 3)):
            # This provider consumes one complete response. Check every
            # numbered occurrence, including duplicates across chunks.
            rows = await provider.get_playlist_tracks(visible[kind])
            report(f"Music Assistant read the {kind} list ({len(rows)} entries)")
            assert [row.position for row in rows] == list(range(1, count + 1))
            assert not await provider.get_playlist_tracks(visible[kind], page=1)
            ids = [row.item_id for row in rows]
            if kind == "smart":
                assert set(ids) == {s.item_id for s in songs}
            else:
                assert ids == [track.item_id] * count
        report("Music Assistant read an M3U, 2001 repeated entries, 503 live rule results and the authorized part of a mixed collection")
        tail = next(s for s in songs if s.name == "Tail interval")
        tail = await provider.get_track(tail.item_id)
        assert tail.duration == 2 and tail.metadata.lrc_lyrics
        async with aiohttp.ClientSession(trust_env=False) as session:
            for item in (track, tail):
                details = await provider.get_stream_details(item.item_id, MediaType.TRACK)
                assert details.can_seek and details.allow_seek
                stream = urlsplit(str(details.path))
                assert stream.scheme == "http" and stream.netloc == origin.netloc
                async with session.get(str(details.path), headers={"Range": "bytes=0-3"}, allow_redirects=False) as response:
                    assert response.status == 206 and await response.read() == b"fLaC"
        report("Music Assistant provider search, credits, artwork, timed lyrics, repeated entries and disc seeking passed")
    finally:
        await asyncio.gather(*jobs)
        if getattr(provider, "conn", None):
            await provider.conn.cleanup()


if __name__ == "__main__":
    try:
        asyncio.run(verify())
    except Exception as exc:
        # The remote library can include a full request URI in an exception.
        # Neither arguments nor URI values belong in test output.
        if isinstance(exc, AttributeError) and isinstance(exc.name, str) and exc.name.isidentifier():
            print(f"Missing provider attribute {exc.name[:60]}")
        trace = exc.__traceback__
        while trace:
            file = Path(trace.tb_frame.f_code.co_filename).name
            if file in {"music_assistant.py", "sonic_provider.py", "parsers.py"}:
                print(f"Provider fixture {file} line {trace.tb_lineno} ({type(exc).__name__})")
            trace = trace.tb_next
        sys.exit(1)
