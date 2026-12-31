# iPhone client internals

Use this guide when changing the [iPhone app](README.md). The [shared client contract](../../docs/client-contracts.md) defines wire formats and recovery across mobile platforms.

## Launch and identity

[FerrexClientApp](App/FerrexApp/FerrexClientApp.swift) opens the client root. [ClientComposition](Sources/FerrexClient/Composition/ClientComposition.swift) chooses the session and data sources at launch.

- A normal launch uses a verified server session. Browse, Home, detail, search, collection drafts and playback use that account's library access.
- Hosted app tests start with an inert session. A debug launch with `-FerrexDevelopmentComposition` uses sample data and in-memory sign-in. Use it to review layouts. It has no live player or server connection.
- Keep Rust presentation handles on one main-actor host and deliver events in order. Call asynchronous binding methods without blocking the UI. On loss of access, stop the connection and await shutdown. Cancelling the view's task alone can leave network work running.

Restore authenticated navigation before resolving content links. Recheck the active account, server and permitted libraries after any asynchronous read. Keep credentials, connection URLs and private links out of logs.

## Library and artwork

[Data](Sources/FerrexClient/Data/) synchronizes library tables and joins them to catalog, Home and detail responses decoded by `ferrex-client-core`. A request must use the active session's authority. Reject late responses after an account change. Treat a missing entry and an explicit denial differently.

[Artwork](Sources/FerrexClient/Artwork/) reads image manifests and blobs and manages memory and disk caches. Test a cold launch, a warm cache, a changed image and a change of account. Check that a reused cell cannot display the previous item's image.

## Colors and wallpaper

People choose colors and a wallpaper in the desktop app, and the server keeps them with the account. [Look](Sources/FerrexClient/Look/) asks for them while the app is in front and keeps the last ones on the phone, so that they are there before the first frame and after signing out. A failed request changes nothing and is never shown.

Take each color from a [FerrexColorRole](Sources/FerrexDesign/Palette/FerrexColorRole.swift) where it is drawn. A color in a stored property does not follow a change. Put a [FerrexGround](Sources/FerrexDesign/Layout/FerrexGround.swift) behind each page for the canvas and the wallpaper. Title pages, sheets and the player have no wallpaper. The system draws titles, lists and forms in white, black and gray whatever the look is, so set a title with [ferrexPageTitle](Sources/FerrexDesign/Layout/FerrexPageTitle.swift), and use a [FerrexList or FerrexForm](Sources/FerrexDesign/Layout/FerrexList.swift) in a sheet. The [page tests](AppTests/Look/LookPagesTests.swift) find what keeps an old color.

## Playback

[Player](Sources/FerrexClient/Player/) asks the shared play-intent controller for the starting point. A normal resume reads current progress. An explicit start position, start over or retry retains the chosen position. Abandon the launch if the page or session has changed.

The server can offer an original file or a converted stream. The app uses AVPlayer and [VLCKit](Dependencies/VLCKit.md). On a server without a playback plan, the client uses its synchronized media information to choose an engine. Preserve the logical movie or episode identity when changing files or engines.

A title can have several files that play it. The server plays the one that the viewer picked, or another that is as good while nothing comes from the first, and the app goes on naming the title by the file it asked for. Where another cut begins, the server's answer wins over the position that the app had in mind. While `otherFile` is set, leave out whatever is known by its time in the title's own file, such as openings, credits and Story.

Another cut would put people out of step. In a room or on a channel the app says so to the server (`together`), and only the cut of the title's own file plays, whatever the viewer picked before. A room that begins around another cut changes over to that one, or ends playback with the server's words if nothing has it. Nobody chooses a source there, nor while a title moves between devices. A start from **Find my place** needs that cut too, but only until it plays.

When a title ends, the player stays open on [a page of its own](Sources/FerrexClient/Player/PlayerCut.swift). After an episode it shows a moment of what has played beside the next episode. That starts by itself unless autoplay is off, the viewer asked to stop or their own order stops there. For its first moments, and later in the controls, the viewer can go back while the next episode waits at its picture. If it cannot open, the page keeps the ending and another try. A party, a channel and a move between devices keep their own transitions.

- Pictures come only from frames that were on this screen in this sitting. They stay in memory and go with the player. Do not store, send or log them.
- Show no title, summary or picture of an episode that has not played. Its season and episode numbers are enough.
- An order that could not be read is not the end of a series. Say **Caught up** only when the order is known, and **Series finale** only when the library's information confirms it.
- [A replay](Sources/FerrexFoundation/Lifecycle/NativeExcerpt.swift) has a player and a ticket of its own. It opens no viewing and writes no progress. Any command to the title that waits, an interruption or a loss of access ends it.
- AVPlayer and VLCKit hand out pictures and end a clip in different ways. Test a change with both.

[WatchParty](Sources/FerrexClient/WatchParty/) shares the remote timeline. Only the current engine should report progress. Check leaving a party, changing tracks, interruptions and returning to the originating page on both local and converted media.

## Durable writes

The session owner records accepted writes in `Application Support/FerrexWrites/operations.sqlite` before sending them. This journal lives outside the replaceable content caches. Keep it intact across outages, token changes and app restarts. A storage error must surface before an unsaved event is sent.

Each entry belongs to a server, account, device, sign-in scope and library grant. Signing out pauses delivery. A new verified session with the same grant can resume it. A different grant cannot replay the work. Keep credentials and resolved server URLs out of the journal.

| Operation | Recovery rule |
| --- | --- |
| Player observation | Open a viewing on the first confirmed sample. Advance with revisioned receipts. |
| Manual watch action | Retry the recorded command. Have the viewer review a conflict before replacing it. |
| Collection edit | Retain the reviewed operation and check its status before offering a resolution. |

Retain the operation's lowercase UUID and exact request bytes. A lost response can follow a successful change. Refreshing a credential must not cause an independent second mutation. An explicit server outcome settles the original attempt.

When adding a write type, implement a versioned `JournalFamily` in [Writes](Sources/FerrexFoundation/Writes/), register it with `NativeWrites` and expose a typed owner method. Test a dropped response, relaunch, sign-out, changed grants and late replies. Verify that a PIN session cannot resume password-only work.
