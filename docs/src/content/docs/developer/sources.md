---
title: Titles from other systems
description: How Ferrex keeps titles, cuts and sources apart, how to add another kind of provider and what two servers say to each other.
sidebar:
  order: 8.7
  label: Sources
---

Ferrex can play films that are not on its own disks. An administrator [connects a provider or a friend's server](/operator/sources/) for that. The code keeps three things apart.

- A **title** is a film or an episode in a library. It owns the watch history and its place in every list.
- An **edition** is one cut of a title with a timeline of its own. A position, an opening to skip or a chapter means nothing in another cut.
- A **source** can play one edition. It is a file here, a file on a friend's server or a provider's stream, and it can come and go without changing the title.

A system that has sources is an **origin**. What it lists is an **offer**. Offers stay outside the library until a rule or an administrator takes them in.

## From an offer to a screen

1. **List.** The server [reads a catalogue](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-server/src/infra/origins/refresh.rs) in batches and keeps it in `origin_offers`. A look that breaks off withdraws nothing, and neither does one that finds less than half of what was there.
2. **Take in.** The database function `origin_standing` says for every offer whether it belongs in a library, under which rule, or why not. It is the only place that knows this. The console asks it with changed rules to show what they would do. For each offer that is wanted, the server [asks TMDB who that is](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-server/src/infra/origins/take.rs). A doubtful one waits in **Review** for an administrator. The title is stored in the same way as one that a scan has found. Its row in `media_files` has an `origin_id` and a made-up path. If a library has the title already, the file joins it there. As soon as somebody decides something, the round that runs ends after its current title and the next one begins: first what leaves, then the titles that somebody has decided about one by one, then all others.
3. **Choose.** An app names the file that a title goes by and asks how to play it. The server [picks one of the title's sources](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-server/src/infra/playback/sources.rs) under that name, so an app needs to know nothing about any of this. Another cut, a clearly smaller picture or an unmeasured file never plays unless the viewer agrees.
4. **Pass on.** The server [opens the source](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-server/src/infra/origins/stream.rs) and sends the bytes to the player. When the connection breaks, it goes on at the same byte. If a file stays broken, the server asks the origin for the account before it calls the whole origin away. FFmpeg has no network. It [reads the film from one local port](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-server/src/infra/origins/window.rs) under a name that nobody can guess.

Everything that lists titles reads the library and never asks an origin. So one that is away slows nothing down.

## Add another kind of provider

1. Implement [`Provider`](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-sources/src/provider.rs) in `ferrex-sources`. It signs in, lists sections and titles, reads the episodes of a series and opens a part of a file.
2. Send every request through a [`Fence`](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-sources/src/fence.rs). An administrator chooses the address of a provider, but not where that sends the server from there.
3. Turn every failure into a [`SourceError`](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-sources/src/error.rs). It has no room for text from outside, because an address or an answer can repeat the login. Keep logins in a `Secret`.
4. Add the kind to `origins.kind` in a migration, to `Kind` in `ferrex-core` and `ferrex-console`, and to `Origins::get`, which makes the connection.
5. Test it against a small server in the test itself, as [`tests/xtream.rs`](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-sources/tests/xtream.rs) does. Include answers that are broken, endless or cut off.

Matching, rules, the choice of a source, conversion and the console work for it without changes.

## What two servers say to each other

The routes under `/api/v1/peer` answer only over a [direct connection](/reference/direct-access/). There the server knows the key of the caller before the first byte of a request. On every other way in, these routes are not there.

| Request | What it does |
| --- | --- |
| `POST /join` | Uses an invitation. It works for one server, which gets nothing until the owner agrees. |
| `GET /share` | Tells whether the share is active, its limits and its libraries and collections. |
| `GET /titles?of=films` | A page of films, or of series with `of=series`. `after` asks for the next page. |
| `GET /series/{id}/episodes` | Every shared episode of a series. |
| `GET /files/{id}` | A file or a part of it. `X-Ferrex-Viewer` has an alias for the person who watches. Without one, there is a single byte. |
| `POST /leave` | Ends the share from the side that uses it. |

- What is in a share is decided in one place, the database view `shared_files`. It holds only files of this server itself, so nothing can be passed on twice.
- A name, a path, an account or another share never appears in an answer. For whatever is not in the share, the answer is the same as for something that does not exist.
- The two servers can have different versions. Whatever is new has to be optional, and an offer that a server does not understand is left out.

## Try all of it

On Linux with KVM, `nix build .#ferrex-server-neighbours -L` runs two households with a server each, a provider and Dispatcharr in virtual machines. [The story](https://github.com/Lowband21/ferrex/blob/main/nix/trial/neighbours/story.py) goes from the first invitation to a copy of one's own, with outages, limits and a catalogue of 100,000 films on the way.
