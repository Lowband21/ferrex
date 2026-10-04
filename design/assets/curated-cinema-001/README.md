# Curated cinema fixture 001

Ten real films with artwork drawn for this repository, used by native previews,
the component gallery and tests. Titles, directors, years, genres and runtimes
are facts about the films; the short copy is our own. None of the pictures shows
a poster, still, logo or lettering of the film it stands for.

`make_art.py` computes every picture from seeds and palettes and sets the titles
in Inter (`design/assets/fonts`, OFL 1.1). The artwork is licensed like the rest
of the repository, MIT OR Apache-2.0. The script's first lines say how to run it.
It also draws the two Android fixtures: `phone-browse-044`, a copy of these
pictures, and `collection-save-001`.

`manifest.json` is the interface for previews. Every picture has a relative path,
its dimensions, MIME type and SHA-256. The dimensions differ on purpose, so that
layouts have to crop or letterbox:

- **Blade Runner 2049** has a wider portrait than the others, 1400x1866.
- **The Grand Budapest Hotel** is only 509x755: enough for a poster tile, not for
  a large hero.
- **Stalker** is the large one, 1944x2844.
- **The Fall** has a PNG poster with flat colours. All others are JPEG.
- **Annihilation** has a backdrop far wider than 16:9, 1920x750.

The pictures range from nearly black to nearly white, with soft and hard edges,
to test text and controls over them. No watch history, progress, availability or
ratings are included.

Never add posters, stills or logos of real productions here: the repository is
public. To add a film, give it a composition and a palette in `make_art.py`.
